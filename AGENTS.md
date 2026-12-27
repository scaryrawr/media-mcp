# AGENTS.md

`media-mcp` is a native Blood MCP stdio server using
`scaryrawr/blood-mcp-sdk`. The implementation lives in `blood/`, with pinned
dependencies in `package.blood` and `package.lock`. Build with
`blood build -o build/media-mcp` (Blood 0.0.24, Clang 16+). Runtime HTTP/HTTPS
uses Blood's native `http` package, with no subprocesses or HTTP CLI dependencies.
Local client wiring lives in `.mcp.json` and `.pi/mcp.json`.

## Configuration

- `blood/config.blood` reads configuration once at startup. `BASE_URL`
  defaults to `http://127.0.0.1:8000/v1`; `API_KEY` is optional Bearer auth.
  `IMAGE_MODEL`, `TTS_MODEL`, `STT_MODEL`, and `SVG_MODEL` activate families.
- Precedence: real environment (including an MCP client's `env` block) >
  optional gitignored `.env` in the working directory > built-in defaults.
  `.env.example` documents the variables. Never read or log the user's `.env`
  while debugging.
- The committed client configs carry no `env` values; preserve that baseline.
- Unset or whitespace-only models register **no tools** for their family,
  rather than tools that always fail. `tests/e2e.py` pins this invariant.
- The backend need not be running at startup; only tool calls contact it.

## Architecture

- `blood/server.blood`: conditional catalog composition and effectful SDK
  dispatch. `image.blood`, `tts.blood`, `stt.blood`, and `svg.blood` own each
  family, its request schema, validation, backend payloads, and results.
- `blood/transport.blood`: native `http.Client` requests, multipart
  construction, and binary/JSON responses. `main.blood` wires the HTTP reactor
  and redirect middleware, allowing local HTTP/private IPs and
  certificate-checked HTTPS. Response cap: 256 MiB. Deliberately no
  connect/header/body/total request timeout: local generation can take a long
  time and callers bound it.
- `blood/runtime.blood`: bounded concurrent input reader and cooperative
  cancellation. A cancelled call cancels the HTTP task scope, closes its
  socket, and suppresses its reply; the backend may still finish the work.
  `Control` is shareable across scoped tasks. Incoming lines: 1 MiB; queue:
  128 requests. Reject duplicate live IDs and truncated lines at EOF.
- `blood/compat.blood`: only legacy handshake/metadata translation. Do not
  fork or duplicate the SDK's tools/schema/protocol implementation.
- `blood/files.blood`: tilde expansion, absolute output paths, and indexed
  output suffixes. Source files must not be modified by ordinary edits.
- Image generation posts JSON to `/images/generations`; editing posts
  multipart to `/images/edits` with one `image[]` part per source.
- Speech synthesis posts JSON to `/audio/speech`, whose success body is raw
  audio bytes, not JSON. Voice cloning sends `ref_audio` base64 and `ref_text`.
- Transcription posts multipart to `/audio/transcriptions`. Parse timing and
  speakers tolerantly; optional fields and extra backend keys are normal.
- SVG tracing posts chat completion JSON to `/chat/completions`, using the
  fixed `<image> SVG:` prompt and a base64 image. Prepare it with EXIF
  orientation, alpha on white, bicubic resize, and a gray 2048-square canvas.
  Extract the first complete SVG and validate before saving it. TIFF is not
  supported by the native image decoder.

## Checks

Inner loop: `blood test`. Finish with:

1. `blood check`
2. `blood lint`
3. `blood build -o build/media-mcp`
4. `python3 tests/e2e.py --server build/media-mcp`
5. `python3 tests/blood_interop.py --server build/media-mcp`

Run Blood commands serially: their default store updates can supersede a
concurrent test selection. CI runs the same gates and Blood unit tests.

Two local mechanisms rerun the check/lint gates:

- `.opencode/plugins/blood-checks/index.ts` runs them when an agent turn ends.
  On failure it injects a stop-validation hand-back (up to three per turn).
  Fix the reported findings and rerun the commands; do not disable checks or
  suppress findings.
- `hooks/pre-commit` runs the same gates when enabled with
  `git config core.hooksPath hooks`.

## Tests

- `blood test` is hermetic. Sibling `*_tests.blood` files cover registration,
  schemas, request/response parsing, file naming, SVG preparation/validation,
  and cancellation state.
- `tests/e2e.py` preserves the original 11 executable tool-registration
  contracts and the same legacy MCP handshake. Each test spawns the built
  binary with cleared environment and isolated working directory, so a stray
  `.env` cannot leak configuration. Port 9 is used for an unreachable backend;
  the tests never call a media API. Preserve these requests and expected tools
  when extending the server.
- `tests/blood_interop.py` uses a local mock HTTP backend and Python's standard
  library to cover all five tools, both protocols, failures, redirects, and
  cancellation before headers and during body reads. The server runs with an
  empty PATH to prevent HTTP executable dependencies.
- No services, credentials, or real model calls are needed for either suite.
