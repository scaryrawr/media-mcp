# AGENTS.md

`media-mcp`: native Blood MCP stdio server using `scaryrawr/blood-mcp-sdk`.
The current implementation lives in `blood/`, with a pinned `package.blood`
and `package.lock`. Build with `blood build -o build/media-mcp` (Blood 0.0.24).
Runtime HTTP/HTTPS uses Blood's native `http` package, with no subprocesses.
The Rust code below is
retained as a migration reference and contract-test harness.

## Blood implementation

- `blood/config.blood`: startup dotenv/environment merging; blank models
  disable their families. Never read or log the user's `.env` while debugging.
- `blood/server.blood`: catalog composition and effectful SDK dispatch.
  `image.blood`, `tts.blood`, `stt.blood`, and `svg.blood` own each family.
- `blood/transport.blood`: native `http.Client` requests, multipart
  construction, binary/JSON responses; deliberately no request timeout.
  `main.blood` wires the HTTP reactor and redirect middleware, allowing local
  HTTP/private IPs and certificate-checked HTTPS. Response cap: 256 MiB.
- `blood/runtime.blood`: bounded concurrent input reader and cooperative
  cancellation; a cancelled call cancels the HTTP task scope, closes its
  socket and suppresses its reply. `Control` is shareable across scoped tasks.
- `blood/compat.blood`: only legacy handshake/metadata translation. Do not
  fork or duplicate the SDK's tools/schema/protocol implementation.
- `blood/files.blood`: tilde expansion, absolute output paths and suffixes.

Inner loop: `blood test`. Finish with `blood check`, `blood lint`, and
`blood build -o build/media-mcp`. Run Blood commands serially: their default
store updates can supersede a concurrent test selection.

Keep the original black-box tests in `tests/e2e.rs`. Run them against the
Blood executable with
`MEDIA_MCP_TEST_BIN="$PWD/build/media-mcp" cargo test --test e2e`.
Only the harness's executable selector differs from the original; don't
weaken requests/assertions to make the port pass. Additional mock-backend
tests: `python3 tests/blood_interop.py --server build/media-mcp`. The compiled
server runs with an empty PATH to prevent HTTP executable dependencies. No services,
credentials, or real model calls are needed. Run the Rust gates below too
while the reference implementation remains in the repository.

## Rust reference

The original Rust binary crate implements an MCP stdio server (via `rmcp`)
that exposes media tools — image generation/editing, image-to-SVG tracing,
text-to-speech, and speech-to-text — backed by an OpenAI-compatible API
(e.g. omlx). Local MCP client wiring (debug binary, model, env) lives in
`.pi/mcp.json`.

## Configuration (`src/config.rs`, env vars read once at startup)

- `BASE_URL` (default `http://127.0.0.1:8000/v1`), `API_KEY` (optional Bearer),
  `IMAGE_MODEL`, `TTS_MODEL`, `STT_MODEL`, `SVG_MODEL`.
- Before reading env, `main` loads a gitignored `.env` from the working
  directory (dotenvy); `.env.example` documents the variables. Precedence,
  strongest first: real environment variables (shell exports, an MCP
  client's `env` block) > `.env` > built-in defaults. The committed
  `.mcp.json` / `.pi/mcp.json` carry **no** `env` values so the baseline
  doesn't drift per developer, but an `env` block there is fully supported
  and overrides `.env` for anyone who prefers JSON config over shell env.
- Key invariant: with `IMAGE_MODEL` unset or whitespace-only the server
  registers **no image tools at all**, likewise **no TTS tools** when
  `TTS_MODEL` is unset or whitespace-only, **no STT tools** when
  `STT_MODEL` is unset or whitespace-only, and **no SVG tools** when
  `SVG_MODEL` is unset or whitespace-only — instead of tools that always
  fail at call time. `tests/e2e.rs` pins this; preserve it.

## Architecture notes

- `src/capabilities.rs` is deliberately MCP-agnostic: providers exchange plain
  bytes and neutral params and report `MediaError`; only `src/media_server.rs`
  maps errors to MCP and assembles the tool surface. Each media family owns
  its tools in a sibling module (`src/image_server.rs`, `src/tts_server.rs`,
  `src/stt_server.rs`, `src/svg_server.rs`) and contributes them as a
  `ToolFamily` fn registered in `main.rs` and passed to `MediaServer::new`
  (see `image_server::image_tool_family`, `tts_server::tts_tool_family`,
  `stt_server::stt_tool_family`, `svg_server::svg_tool_family`), so
  `media_server.rs` never names a media type. Keep backend concerns out of `media_server.rs`, MCP types out of
  `capabilities.rs`/`providers/`.
- Tool registration is a manual `ToolRouter` assembled in
  `MediaServer::tool_router()` from the registered `ToolFamily` fns, not the
  `#[tool_router]` derive, because families are conditional on their provider
  being configured (a family returns no routes when unconfigured). Don't
  replace it with the derive.
- `src/providers/openai_image.rs`: generation posts JSON to `/images/generations`;
  editing posts multipart to `/images/edits` (one `image[]` part per source).
  `src/providers/openai_tts.rs`: synthesis posts JSON to `/audio/speech`, and
  the success body is the raw audio bytes (format from the response
  `Content-Type`), not JSON. `src/providers/openai_stt.rs`: transcription
  posts multipart to `/audio/transcriptions`; the JSON response carries the
  transcript plus optional language/duration/segments, and segment timing is
  backend- and model-dependent, so segments parse tolerantly (timing and
  speaker optional, extra keys dropped). `src/providers/openai_svg.rs`:
  tracing posts a chat completion to `/chat/completions` — the source image
  as a base64 `image_url` part plus the model's fixed inference prompt
  (`<image> SVG:`) — after preparing the image the way the model's reference
  pipeline does (EXIF orientation, alpha onto white, long edge to 2048,
  centered on a gray 2048×2048 canvas); the first complete `<svg>...</svg>`
  in the completion text is extracted and XML-validated before being
  returned. The HTTP client has no timeout on purpose — local generation can
  take very long and callers bound it; don't add one.
- MCP request cancellation drops the in-flight provider future
  (`run_cancellable` in `media_server.rs`); the upstream backend may still
  finish the work.

## Checks

CI (`.github/workflows/ci.yml`, on PRs) runs, in order:

1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings`
3. `cargo test`

Run the same gates yourself before finishing a change. Two local mechanisms
re-run them and hand findings back:

- Stop-validation plugin (`.opencode/plugins/rust-checks/index.ts`): runs the
  fmt and clippy gates (not tests) when an agent turn ends in this project.
  On failure it injects a "Stop validation failed" hand-back with the findings
  (up to 3 hand-backs per turn). If you receive that hand-back, fix the
  reported findings and rerun the failing commands yourself to confirm they
  pass.
- `hooks/pre-commit`: the same fmt + clippy gates, but git does not activate
  it until you run `git config core.hooksPath hooks`.

## Tests

- `cargo test` is fully hermetic — no backend or services needed.
  - `tests/e2e.rs` spawns the built binary (`CARGO_BIN_EXE_media-mcp`) with a
    cleared environment, an isolated temp working directory (so a stray `.env`
    in the checkout can't leak config in), and a raw JSON-RPC handshake, asserting only which
    tools are advertised for a given env. It never calls a media API; follow
    the same pattern for new e2e cases.
  - In-process tests in `src/image_server.rs`, `src/tts_server.rs`,
    `src/stt_server.rs`, and `src/svg_server.rs` pin the same
    tool-registration behavior with a stub provider — no process spawn, so
    they're the fast place to assert new tool-surface rules.
