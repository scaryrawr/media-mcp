# media-mcp

An MCP server that gives any MCP client media tools — image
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

## Install

Requires a Rust toolchain (1.88+); installation compiles from source:

```sh
cargo install --git https://github.com/scaryrawr/media-mcp
```

The `media-mcp` binary lands in `~/.cargo/bin` — make sure that's on your
`PATH`. To work from a local clone instead, use `cargo build --release` and
run `target/release/media-mcp`.

## Configure

The server is configured entirely with environment variables:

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

The server speaks MCP over stdio. Example client configuration:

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
- `~` in `output_path` and source paths is expanded to `$HOME`.
- Without `output_path`, files land in the system temp directory with a
  timestamp-based name and an extension matching the media format.

## Contributing

See [AGENTS.md](AGENTS.md) for development commands, architecture notes, and
test conventions.
