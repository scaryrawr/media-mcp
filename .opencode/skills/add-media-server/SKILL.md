---
name: add-media-server
description: "Use when adding a new media family/server to the media-mcp MCP server — video, music, embeddings, or any new OpenAI-compatible media type — following the image/tts/stt pattern: env-var config, capability trait, provider, tool family module, registration, and hermetic tests."
---

# Add a media server

The code calls a "media server" a *tool family*: one media type's tools plus
its provider (image, TTS, STT today). Every family self-activates — with no
model configured it contributes no tool routes at all, so unconfigured media
is never advertised.

Read one existing family end-to-end before starting, and copy the closest
shape:

| Shape | Family | Files |
| --- | --- | --- |
| JSON request → raw bytes response | TTS | `src/tts_server.rs`, `src/providers/openai_tts.rs` |
| multipart request → JSON response | STT | `src/stt_server.rs`, `src/providers/openai_stt.rs` |
| JSON + multipart, multi-file outputs | Image | `src/image_server.rs`, `src/providers/openai_image.rs` |

## Workflow

Work through the steps in order.

1. **Config** — `src/config.rs`: add `<FAMILY>_MODEL: Option<String>` using
   the same `.ok().filter(|model| !model.trim().is_empty())` pattern as
   `tts_model`, so whitespace-only counts as unset.

2. **Capabilities** — `src/capabilities.rs`: add neutral params/result types
   (raw bytes + `mime_type`, or structured data), then an
   `#[async_trait] pub trait <Family>Provider: Send + Sync` with
   `fn name(&self) -> &str` and one method per operation returning
   `Result<_, MediaError>`. No MCP types, no HTTP, no config in this file.
   Use `MediaError::Unsupported` only for operations a provider truly cannot
   perform.

3. **Provider** — `src/providers/openai_<family>.rs`, declared in
   `src/providers/mod.rs`. Own every backend concern: request against
   `config.base_url` (trim trailing `/`), Bearer auth when `config.api_key`
   is non-blank, `reqwest::Client::new()` with no timeout, and map every
   failure to `MediaError::{InvalidRequest, Configuration, Upstream}`. Handle
   non-2xx statuses, JSON error envelopes arriving on a 2xx response (detect
   by `Content-Type`), and empty success bodies.

4. **Providers struct** — `src/media_server.rs`: add
   `<family>: Option<Arc<dyn <Family>Provider>>` to `Providers` and its
   `Debug` impl. That is the only change `media_server.rs` ever needs. Then
   update every `Providers { ... }` literal — `grep -rn "Providers {" src
   tests` finds them all, including the test helpers in every family module
   and the construction in `main.rs`.

5. **Tool family** — `src/<family>_server.rs`:
   - `pub(crate) fn <family>_tool_family(providers: &Providers) ->
     Vec<ToolRoute<MediaServer>>`: return `Vec::new()` when
     `providers.<family>.is_none()`, otherwise one `ToolRoute::new` per tool.
   - An `impl MediaServer` block with `#[tool(description = "...")]` handlers
     taking `Parameters(request)` and `cancellation: CancellationToken`:
     validate input (`non_empty`, `expand_tilde`, read files with
     `McpError::invalid_params`), dispatch through `run_cancellable`, and
     return pretty-printed JSON via `serde_json::json!`.
   - In-process tests: a stub provider pinning registration (tools present
     when configured, absent when not) and a recording provider asserting the
     params reach the provider unchanged. Copy the `mod tests` pattern from
     `src/tts_server.rs`.

6. **Registration** — `src/main.rs`: add `mod <family>_server;`, construct
   the provider only when `config.<family>_model.is_some()`, pass it in
   `Providers`, and append `<family>_server::<family>_tool_family` to the
   families vec.

7. **E2E tests** — `tests/e2e.rs`: spawn the binary with cleared env and
   `BASE_URL=http://127.0.0.1:9/v1` (port 9, nothing listens), then assert
   the exact advertised tool names with the new variable set, unset, and
   whitespace-only. Add the new tools to
   `all_models_configured_registers_every_tool`. Never call a real media API.

8. **Docs** — update the README tool list, env-var table, and client config
   example; add the new env variable to `.pi/mcp.json` for local debugging.

9. **Gates** — run `cargo fmt --check`,
   `cargo clippy --all-targets -- -D warnings`, and `cargo test` (fully
   hermetic) before finishing. The stop-validation plugin and
   `hooks/pre-commit` re-run the fmt and clippy gates automatically.

## Invariants

- Unconfigured family ⇒ zero advertised tools; never ship a tool that can
  only fail at call time.
- `media_server.rs` stays media-type-agnostic: only the `Providers` field is
  added there, no family logic.
- `capabilities.rs` and `providers/` stay MCP-agnostic: bytes, neutral
  params, `MediaError`. Only family modules and `media_server.rs` touch MCP
  types.
- Keep the manual `ToolRouter` assembly in `MediaServer::tool_router()`; do
  not replace it with the `#[tool_router]` derive — families are conditional.
- No HTTP client timeout; local generation can take very long and callers
  bound it.
- Parse backend responses tolerantly: timing, speakers, and extra keys are
  optional and model-dependent.
