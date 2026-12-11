# AGENTS.md

`media-mcp`: Rust binary crate implementing an MCP stdio server (via `rmcp`)
that exposes image generation/editing tools backed by an OpenAI-compatible
image API (e.g. omlx). Rust edition 2024 (Rust 1.85+).

## Commands

- `cargo run` speaks MCP over stdio: run bare, it just blocks on stdin. Drive
  it with an MCP client; local wiring lives in `.pi/mcp.json` (debug binary,
  `IMAGE_MODEL=Qwen-Image-2.1-Turbo`, backend on port 8000).
- `cargo test` — unit tests plus `tests/e2e.rs`; fully hermetic (no backend,
  no services). Focused: `cargo test --test e2e` or `cargo test <name>`.
- CI gate on PRs, same as `hooks/pre-commit`: `cargo fmt --check` →
  `cargo clippy --all-targets -- -D warnings` → `cargo test`. The hook runs
  only fmt + clippy and is enabled in this clone via `core.hooksPath=hooks`.
  Run `cargo fmt` after edits; if the hook blocks a commit, fix the drift or
  clippy warning rather than bypassing it.

## Configuration (`src/config.rs`, env vars read once at startup)

- `BASE_URL` (default `http://127.0.0.1:8000/v1`), `API_KEY` (optional Bearer),
  `IMAGE_MODEL`.
- Key invariant: with `IMAGE_MODEL` unset or whitespace-only the server
  registers **no tools at all**, instead of tools that always fail at call
  time. `tests/e2e.rs` pins this; preserve it.

## Architecture notes

- `src/capabilities.rs` is deliberately MCP-agnostic: providers exchange plain
  bytes and neutral params and report `MediaError`; only `src/media_server.rs`
  maps errors to MCP and owns the tool surface. Keep backend concerns out of
  `media_server.rs`, MCP types out of `capabilities.rs`/`providers/`.
- Tool registration is a manual `ToolRouter` in `MediaServer::tool_router()`,
  not the `#[tool_router]` derive, because image tools are conditional on a
  provider being configured. Don't replace it with the derive.
- `src/providers/openai_image.rs`: generation posts JSON to `/images/generations`;
  editing posts multipart to `/images/edits` (one `image[]` part per source).
  The HTTP client has no timeout on purpose — local generation can take very
  long and callers bound it; don't add one.
- MCP request cancellation drops the in-flight provider future
  (`run_cancellable` in `media_server.rs`); the upstream backend may still
  finish the work.

## Tests

- `tests/e2e.rs` spawns the built binary (`CARGO_BIN_EXE_media-mcp`) with a
  cleared environment and a raw JSON-RPC handshake, asserting only which tools
  are advertised for a given env. It never calls an image API; follow the same
  hermetic pattern for new e2e cases.
