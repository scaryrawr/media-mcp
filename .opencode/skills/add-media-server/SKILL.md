---
name: add-media-server
description: "Use when adding a new media family/server to the Blood media-mcp server — video, music, embeddings, or another OpenAI-compatible media type — following its conditional model config, family module, native HTTP, SDK registration, and hermetic tests."
---

# Add a media server

A media server is a tool family: one media type's tools and backend behavior.
With no model configured, it contributes no advertised tools.

Load the Blood skill, read `AGENTS.md`, and read the closest family end-to-end:

| Shape | Family | Files |
| --- | --- | --- |
| JSON request, raw bytes response | TTS | `blood/tts.blood` |
| Multipart request, JSON response | STT | `blood/stt.blood` |
| JSON/multipart, multiple file outputs | Image | `blood/image.blood` |
| Chat completion, validated markup | SVG | `blood/svg.blood` |

## Workflow

1. **Config** — add `<family>_model: Option<str>` in `blood/config.blood`,
   include `<FAMILY>_MODEL` in the dotenv/environment key list, and use
   `media.non_empty` so blank values count as unset. Preserve environment >
   `.env` > defaults precedence.
2. **Family** — add `blood/<family>.blood` under `namespace media.<family>`.
   Export `tools() -> Vec<mcp.Tool>` with descriptive input schemas and an
   effectful operation such as `run(config, args, context) -> str`.
   Also export `skill() -> mcp.skills.File` returning `SKILL.md` via
   `mcp.skills.File.text`, with YAML frontmatter (`name` matching the parent
   directory, plus a concise `description`) and guidance covering arguments,
   result JSON shape, and follow-up workflows. Decode typed arguments with
   `media.json.decode`, validate source inputs, and return serialized
   tool-result JSON. Keep family logic in this module.
3. **Backend** — reuse `media.transport.post` or `Multipart` rather than
   implementing HTTP again. Native HTTP owns URL construction, Bearer auth,
   binary responses, status checks, redirects, response limits, and cancellation.
   Handle family-specific JSON error envelopes, missing data, and empty bodies.
   No curl, subprocesses, or request timeouts. Use `media.files` for paths and
   output saving; check cancellation before saving a result.
4. **Registration** — in `blood/server.blood`, append the family's tools only
   when its model is configured, and add its operation to `App.run` dispatch.
   Do not duplicate the SDK's schema validation or protocol dispatcher. In
   `blood/skills.blood`, register the family's skill under
   `skill://media-mcp/<skill-name>` only when the same model is configured,
   keeping registration order deterministic (alphabetical by skill name).
5. **Unit tests** — add sibling `*_tests.blood` tests covering argument/schema
   rules, backend parsing, request construction, and output behavior. Extend
   `blood/server_tests.blood` for conditional registration and schema validity,
   and `blood/skills_tests.blood` for the new skill's conditional presence,
   manifest, and tool-name content. Native HTTP has `http.Client.Stub` for
   hermetic transport tests.
6. **Executable contracts** — extend `tests/e2e.py` with exact tool names and
   skill names for the new model configured, missing, and whitespace-only.
   Update the all-models cases and legacy resource discovery. Keep cleared
   environments, isolated working directories, and the raw legacy handshake.
   Never call a real media backend in this suite.
7. **Mock backend** — extend `tests/blood_interop.py` for success, malformed or
   failed backend replies, and cancellation in both protocol modes. The compiled
   server must work with an empty PATH. Use only Python's standard library.
8. **Docs** — update the README tool list, skills table, env-var table, and
   client example, plus `.env.example`. Do not add developer-specific `env`
   values to the committed `.mcp.json` or `.pi/mcp.json`.
9. **Gates** — use `blood test` in the inner loop. Finish with `blood check`,
   `blood lint`, `blood build -o build/media-mcp`, and both Python executable
   suites. Run Blood commands serially. The stop-validation plugin and
   pre-commit hook rerun check/lint automatically when active.

## Invariants

- Unconfigured family means zero advertised tools and zero skills, not tools or
  skills that always fail.
- Keep each family's `SKILL.md` content beside its tool definitions so the
  skill catalog follows registration rather than hand-maintained duplicates.
- Keep backend payloads, parsing, and output details within the family module.
- Preserve the SDK boundary and legacy bridge; adding a family must not change
  MCP handshake or cancellation behavior.
- Long local generation has no server-side request deadline; callers bound it.
- Backend timing, speakers, and extra fields are optional and model-dependent.
- Never modify source files as a side effect of ordinary editing.
