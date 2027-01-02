# media-mcp

An MCP server written in [Blood](https://github.com/anomalyco/blood), using
[blood-mcp-sdk](https://github.com/scaryrawr/blood-mcp-sdk), that gives MCP clients media tools — image
generation/editing, image-to-SVG tracing, text-to-speech, and speech-to-text
— backed by an OpenAI-compatible API (e.g. omlx). Generated media files are
saved to local storage and returned as absolute paths; transcripts are
returned inline.

## Tools

When configured, the server exposes up to five tools:

- **`generate_image`** — create one or more images from a text prompt.
- **`edit_image`** — edit one or more existing images with a text prompt;
  source files are never modified.
- **`image_to_svg`** — trace a local image into a structured, editable SVG
  using a vision-language model (e.g. `Unlimited-SVG`); the result is
  validated before it is saved.
- **`generate_speech`** — synthesize speech audio from text.
- **`transcribe_audio`** — transcribe a local audio or video file to text.
  Returns the transcript, detected language, and duration, plus segments
  when the model reports them — timed spans and/or speaker turns.

The server describes its own parameters, so your MCP client sees the full
schemas when it lists the tools. Image, SVG, and speech tools save results to
local files and return their absolute paths as JSON; `transcribe_audio`
returns the transcript itself as JSON.

## Skills

For clients that support the MCP Skills extension
(`io.modelcontextprotocol/skills`), the server publishes one skill for each
configured tool family. A skill appears only when its matching tool family is
registered, so `skills/list` always matches `tools/list`:

| Skill | Exposed when | Covers |
| --- | --- | --- |
| `image-generation` | `IMAGE_MODEL` is set | `generate_image`, `edit_image` |
| `image-to-svg` | `SVG_MODEL` is set | `image_to_svg` |
| `speech-generation` | `TTS_MODEL` is set | `generate_speech` |
| `audio-transcription` | `STT_MODEL` is set | `transcribe_audio` |

Each skill is served as `skill://media-mcp/<name>/SKILL.md` with a complete
manifest and YAML frontmatter (`name`, `description`), plus concise guidance on
arguments, result shapes, and follow-up workflows. The server advertises
`resources` support so modern clients can call `skills/list`, `skills/get`,
`resources/read`, and `resources/directory/read` (with `directoryRead: true`).
Legacy clients that do not implement the extension can still discover the
same `SKILL.md` files through standard `resources/list` and `resources/read`.
Reading a skill does not activate tools or grant extra permissions.

## Install

Requires **Blood 0.0.30** and Clang 16+ on x86-64, or Clang 18+ (Apple
Clang 17+ on macOS) on arm64. Supported hosts are macOS arm64 (macOS 15+) and
Linux x86-64/arm64. Install Blood from its
[verified release archives](https://github.com/anomalyco/blood/releases/tag/v0.0.30)
or its official installer, then build from a clone:

```sh
git clone https://github.com/scaryrawr/media-mcp
cd media-mcp
blood pkg fetch
blood build -o build/media-mcp
```

Run `build/media-mcp`, or copy it to a directory on your `PATH` under the
name `media-mcp`. It is a native executable and does not require the Blood
compiler at runtime. HTTP/HTTPS, redirects, image
processing, and protocol handling all run in Blood using its built-in packages.
There is no runtime dependency on curl or any other HTTP command-line tool.
The MCP SDK is vendored at `vendor/blood-mcp-sdk` from commit `ecac420` with
the single Blood 0.0.29 YAML compatibility edit documented in its `ORIGIN.md`.
Blood package contents are pinned in `package.lock`, and the toolchain in
`workspace.blood`.

## Configure

The server loads an optional `.env` in its working directory. Real environment
variables (including an MCP client's `env` block) override `.env`; built-in
defaults have the lowest precedence. See [.env.example](.env.example).

| Variable      | Required         | Default                     | Description                                             |
| ------------- | ---------------- | --------------------------- | ------------------------------------------------------- |
| `IMAGE_MODEL` | to expose tools  | —                           | Image model to use, e.g. `Qwen-Image-2.1-Turbo`.        |
| `TTS_MODEL`   | to expose tools  | —                           | Text-to-speech model to use, e.g. `tts-1`.              |
| `STT_MODEL`   | to expose tools  | —                           | Speech-to-text model to use, e.g. `whisper-1`.          |
| `SVG_MODEL`   | to expose tools  | —                           | Image-to-SVG model to use, e.g. `Unlimited-SVG`.        |
| `BASE_URL`    | no               | `http://127.0.0.1:8000/v1` | OpenAI-compatible API base URL.                         |
| `API_KEY`     | no               | —                           | Sent as `Authorization: Bearer` when set.               |

**The image tools only appear when `IMAGE_MODEL` is set, `generate_speech`
only appears when `TTS_MODEL` is set, `transcribe_audio` only appears when
`STT_MODEL` is set, and `image_to_svg` only appears when `SVG_MODEL` is
set.** Without the matching variable the server advertises no tools for that
family at all, rather than tools that always fail. The backend does not need
to be running at startup — it is only contacted when a tool is called.

## Connect a client

The server speaks MCP over stdio. Existing initialization-based clients
(2024-11-05, 2025-03-26, 2025-06-18) are supported through a narrow handshake
bridge. New clients can use the SDK's stateless 2026-07-28 protocol with
per-request metadata and `server/discover`. Tool schemas and dispatch use the
SDK in both modes. Modern discovery advertises tools, resources, and the
`io.modelcontextprotocol/skills` extension; legacy initialization advertises
tools and resources, with each skill's `SKILL.md` exposed as a resource.
Example client configuration:

```json
{
  "mcpServers": {
    "media": {
      "command": "media-mcp",
      "env": {
        "BASE_URL": "http://127.0.0.1:8000/v1",
        "IMAGE_MODEL": "Qwen-Image-2.1-Turbo",
        "TTS_MODEL": "tts-1",
        "STT_MODEL": "whisper-1",
        "SVG_MODEL": "Unlimited-SVG"
      }
    }
  }
}
```

If your MCP client can't resolve `media-mcp` from your shell `PATH`, use the
absolute path printed by `which media-mcp`. A working example for the Pi
coding agent ships in [.pi/mcp.json](.pi/mcp.json).

## Behavior notes

- **No server-side timeout.** Local media generation can take several minutes;
  give your MCP client a generous request timeout (the Pi config uses 900s).
- **Cancellation** stops the server waiting on the upstream API, but the
  backend may still finish the request.
- Skills are built in memory at startup from the same configuration as the
  tools; no skill files are read from the host, and changing environment
  variables requires restarting the server.
- `~` in `output_path` and source paths is expanded to `$HOME`.
- Without `output_path`, files land in the system temp directory with a
  timestamp-based name and an extension matching the media format.
- Incoming lines are bounded to 1 MiB and the reader queues at most 128
  requests. CRLF and fragmented UTF-8 are supported; truncated lines at EOF
  are rejected. Input reading continues during media calls so cancellation
  cancels the HTTP task and closes its socket without saving a cancelled result.
- HTTP uses Blood's native reactor with no connect/header/body/total request
  deadline. Responses are bounded to 256 MiB. Redirects strip credentials
  across origins and reject HTTPS-to-HTTP downgrades; HTTPS validates peer
  certificates against the system trust roots using Blood's pure-Blood
  `tls.Unaudited` layer. That TLS implementation is unaudited and not intended
  for production or untrusted networks; use a trusted local proxy or an
  audited TLS backend for exposed deployments. Local/private HTTP backends
  are allowed to preserve support for oMLX and other local servers.
- SVG inputs are decoded in Blood, EXIF-oriented, flattened onto white,
  bicubic-resized, and centered on a gray 2048×2048 canvas. DTD declarations
  are rejected; generated SVG must have balanced, lexically valid XML tags
  and valid entity/character references. The native decoder supports PNG,
  JPEG, WebP, GIF, BMP, QOI, PPM, TGA 2.0 with its footer, and TIFF 6.0
  (first page; not BigTIFF or tiled), up to 32 million source pixels.
  Footerless TGA and unsupported TIFF variants are rejected.
- Blood, its TLS implementation, and the SDK are pre-alpha and not
  security-audited. Only configured
  local clients should access this server; its tools can read and write local
  files and send their contents to your configured backend.

## Contributing

See [AGENTS.md](AGENTS.md) for development commands, architecture notes, and
test conventions.

```sh
blood test
blood check
blood lint
blood build -o build/media-mcp
# Black-box tool-registration contracts, no backend needed:
python3 tests/e2e.py --server build/media-mcp
# Mock HTTP backend: all five tools, both protocols, failures and cancellation:
python3 tests/blood_interop.py --server build/media-mcp
```

The executable test harnesses use only Python's standard library. Each server
runs with an empty `PATH` and a cleared environment in an isolated working
directory. The tool-registration suite preserves the original 11 black-box
cases and their legacy MCP handshake; no real media backend is needed.
