import { execFile } from "node:child_process"
import { createHash } from "node:crypto"
import { existsSync, readFileSync } from "node:fs"
import { dirname, join } from "node:path"

import { Plugin } from "@opencode/plugin"

// Stop validation: the same gates CI runs (.github/workflows/ci.yml) and
// hooks/pre-commit enforces, applied when a session's turn ends so nothing
// reaches a commit that the agent left with Blood check or lint failures.
const CHECKS = [
  { label: "blood check", args: ["check"] },
  { label: "blood lint", args: ["lint"] },
]

// Hand-backs per turn before giving up, so a finding the agent cannot fix
// does not loop forever.
const MAX_HANDBACKS = 3
const OUTPUT_CAP = 4000
const CHECK_TIMEOUT_MS = 300_000

const hashID = (sessionID: string, kind: string) =>
  `msg_${createHash("sha256").update(`${sessionID}\u0000${kind}`).digest("hex").slice(0, 32)}`

// This plugin's hand-back messages are the only ones with these IDs, so an
// enqueued item can be recognized as a hand-back without trusting metadata.
const handbackIDs = (sessionID: string) =>
  Array.from({ length: MAX_HANDBACKS }, (_, index) => hashID(sessionID, `handback-${index + 1}`))

function pinnedToolchain(root: string): string | undefined {
  for (const manifest of ["package.blood", "workspace.blood"]) {
    try {
      const source = readFileSync(join(root, manifest), "utf8")
      const match = /^\s*toolchain:\s*"([^"]+)"/m.exec(source)

      if (match?.[1]) return match[1]
    } catch {
      continue
    }
  }

  return undefined
}

function runBlood(args: readonly string[], cwd: string) {
  const pinned = pinnedToolchain(cwd)
  const env = pinned && !process.env.BLOOD_TOOLCHAIN ? { ...process.env, BLOOD_TOOLCHAIN: pinned } : process.env

  return new Promise<{ failed: boolean; output: string }>((resolve) => {
    execFile(
      "blood",
      [...args],
      { cwd, env, timeout: CHECK_TIMEOUT_MS, maxBuffer: 10 * 1024 * 1024 },
      (error, stdout, stderr) => {
        const output = [stdout, stderr].filter(Boolean).join("\n").trim() || error?.message || ""

        resolve({ failed: error !== null, output })
      },
    )
  })
}

function findBloodRoot(start: string): string | undefined {
  let dir = start

  for (;;) {
    if (existsSync(join(dir, "package.blood"))) return dir

    const parent = dirname(dir)
    if (parent === dir) return undefined

    dir = parent
  }
}

function clip(text: string): string {
  return text.length <= OUTPUT_CAP ? text : `${text.slice(0, OUTPUT_CAP)}\n... (truncated)`
}

export default Plugin.define({
  id: "blood-checks",
  async setup(ctx) {
    const projectDir = ctx.location.directory
    const active = new Set<string>()
    const controller = new AbortController()

    const stateKey = (sessionID: string) => `blood-checks.state.${sessionID}`

    const loadState = async (sessionID: string) => {
      // ctx.storage hands back untyped JSON; parse the one field this plugin
      // persists here, at the I/O boundary, defaulting to zero on drift.
      const stored = await ctx.storage.get(stateKey(sessionID))

      let handbacks = 0

      const candidate = stored && typeof stored === "object" && "handbacks" in stored ? stored.handbacks : undefined

      if (typeof candidate === "number" && Number.isInteger(candidate) && candidate >= 0) handbacks = candidate

      return { handbacks }
    }

    const isRelevantSession = async (sessionID: string) => {
      const session = await ctx.session.get({ sessionID })

      return (
        !session.parentID &&
        session.time?.archived !== true &&
        session.projectID === ctx.location.project.id
      )
    }

    const stopCheck = async (sessionID: string) => {
      const root = findBloodRoot(projectDir)

      if (!root) return

      const failures: string[] = []

      for (const check of CHECKS) {
        const result = await runBlood(check.args, root)

        if (result.failed) failures.push(`${check.label} failed:\n${clip(result.output)}`)
      }

      if (failures.length === 0) {
        await ctx.storage.remove(stateKey(sessionID))
        return
      }

      const { handbacks } = await loadState(sessionID)
      if (handbacks >= MAX_HANDBACKS) {
        throw new Error(
          [
            `Stop validation still had findings after ${MAX_HANDBACKS} hand-backs.`,
            "Stopping to avoid a loop.",
            "",
            ...failures,
          ].join("\n"),
        )
      }

      const next = handbacks + 1
      await ctx.session.synthetic({
        id: hashID(sessionID, `handback-${next}`),
        sessionID,
        text: [
          "Stop validation failed. Fix the reported Blood check and lint findings, then rerun",
          "the failing commands yourself to confirm they pass before finishing. Do not disable",
          "the checks, suppress findings, or make unrelated changes.",
          "",
          ...failures,
        ].join("\n"),
      })
      await ctx.storage.set(stateKey(sessionID), { handbacks: next })
    }

    const idle = await ctx.session.hook("experimental.idle", async ({ sessionID }) => {
      if (!(await isRelevantSession(sessionID))) return

      await stopCheck(sessionID)
    })

    const events = ctx.event.subscribe({
      signal: controller.signal,
      types: [
        "session.execution.started",
        "session.execution.succeeded",
        "session.execution.failed",
        "session.execution.interrupted",
        "session.inbox.enqueued",
      ],
    })

    const consume = (async () => {
      try {
        for await (const event of events) {
          try {
            if (event.type === "session.execution.started") {
              active.add(event.data.sessionID)
              continue
            }

            if (
              event.type === "session.execution.succeeded" ||
              event.type === "session.execution.failed" ||
              event.type === "session.execution.interrupted"
            ) {
              active.delete(event.data.sessionID)
              continue
            }

            if (event.type !== "session.inbox.enqueued") continue

            // A fresh real user prompt starts a new turn: reset the hand-back
            // budget. Hand-backs (recognized by ID) and prompts queued while
            // the session is busy are not fresh.
            const { sessionID, item } = event.data
            if (item.type !== "user") continue
            if (handbackIDs(sessionID).includes(item.id)) continue
            if (active.has(sessionID)) continue
            if (!(await isRelevantSession(sessionID))) continue

            await ctx.storage.remove(stateKey(sessionID))
          } catch (cause) {
            console.error("[blood-checks] event failed:", cause)
          }
        }
      } catch (cause) {
        if (!controller.signal.aborted) console.error("[blood-checks] event stream stopped:", cause)
      }
    })()

    return async () => {
      controller.abort()
      await idle.dispose()
      await consume
    }
  },
})
