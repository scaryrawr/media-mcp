# AGENTS.md

`media-mcp`: Rust binary crate implementing an MCP stdio server (via `rmcp`)
that exposes image generation/editing tools backed by an OpenAI-compatible
image API (e.g. omlx). Local MCP client wiring (debug binary, model, env)
lives in `.pi/mcp.json`.

## Configuration (`src/config.rs`, env vars read once at startup)

- `BASE_URL` (default `http://127.0.0.1:8000/v1`), `API_KEY` (optional Bearer),
  `IMAGE_MODEL`.
- Key invariant: with `IMAGE_MODEL` unset or whitespace-only the server
  registers **no tools at all**, instead of tools that always fail at call
  time. `tests/e2e.rs` pins this; preserve it.

## Architecture notes

- `src/capabilities.rs` is deliberately MCP-agnostic: providers exchange plain
  bytes and neutral params and report `MediaError`; only `src/media_server.rs`
  maps errors to MCP and assembles the tool surface. Each media family owns
  its tools in a sibling module (`src/image_server.rs`) and contributes them
  as a `ToolFamily` fn passed to `MediaServer::new` (see
  `image_server::image_tool_family`), so `media_server.rs` never names a media
  type. Keep backend concerns out of `media_server.rs`, MCP types out of
  `capabilities.rs`/`providers/`.
- Tool registration is a manual `ToolRouter` assembled in
  `MediaServer::tool_router()` from the registered `ToolFamily` fns, not the
  `#[tool_router]` derive, because families are conditional on their provider
  being configured (a family returns no routes when unconfigured). Don't
  replace it with the derive.
- `src/providers/openai_image.rs`: generation posts JSON to `/images/generations`;
  editing posts multipart to `/images/edits` (one `image[]` part per source).
  The HTTP client has no timeout on purpose — local generation can take very
  long and callers bound it; don't add one.
- MCP request cancellation drops the in-flight provider future
  (`run_cancellable` in `media_server.rs`); the upstream backend may still
  finish the work.

## Stop validation (OpenCode plugin)

`.opencode/plugins/rust-checks/index.ts` runs `cargo fmt --check` and
`cargo clippy --all-targets -- -D warnings` when an agent turn ends in this
project. On failure it injects a "Stop validation failed" hand-back with the
findings (up to 3 hand-backs per turn). If you receive that hand-back, fix the
reported findings and rerun the checks — the pre-commit hook enforces the same
gates.

## Tests

- `cargo test` is fully hermetic — no backend or services needed.
  `tests/e2e.rs` spawns the built binary (`CARGO_BIN_EXE_media-mcp`) with a
  cleared environment and a raw JSON-RPC handshake, asserting only which tools
  are advertised for a given env. It never calls an image API; follow the same
  pattern for new e2e cases.
