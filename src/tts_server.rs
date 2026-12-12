//! Text-to-speech tools for the MCP media server.
//!
//! This module owns the whole TTS tool family: the `generate_speech` tool,
//! its request schema, and every audio-specific detail (output file naming
//! and writing, result serialization) and declares its own activation via
//! [`tts_tool_family`]: no routes at all when no TTS provider is
//! configured, so unconfigured audio tools are never advertised. `MediaServer`
//! in `media_server` hosts the MCP handler and stays unaware of any of it.

use std::path::PathBuf;

use crate::capabilities::{GeneratedAudio, SpeechParams, TtsProvider};
use crate::media_server::{MediaServer, Providers, expand_tilde, non_empty, run_cancellable};
use rmcp::{
    ErrorData as McpError, handler::server::router::tool::ToolRoute,
    handler::server::wrapper::Parameters, schemars, tool,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GenerateSpeechRequest {
    #[schemars(
        description = "The text to synthesize into speech. It is spoken as written, so punctuation and spelling control the delivery."
    )]
    pub text: String,
    #[schemars(
        description = "Voice to use. Voice names depend on the configured model (OpenAI-compatible backends often accept preset names like alloy or coral), so omit when unsure to use the provider's default voice."
    )]
    pub voice: Option<String>,
    #[schemars(
        description = "Natural-language direction for how the text is spoken: tone, accent, emotional range, intonation, pacing, whispering, e.g. \"Speak in a cheerful and positive tone.\" Only supported by TTS models that accept style instructions."
    )]
    pub instructions: Option<String>,
    #[schemars(
        description = "Absolute file path to save the audio to. Defaults to a file in the system temporary directory."
    )]
    pub output_path: Option<String>,
}

/// The TTS tool family: contributes `generate_speech`, and no routes at all
/// when no TTS provider is configured.
pub(crate) fn tts_tool_family(providers: &Providers) -> Vec<ToolRoute<MediaServer>> {
    if providers.tts.is_none() {
        return Vec::new();
    }
    vec![ToolRoute::new(
        MediaServer::generate_speech_tool_attr(),
        MediaServer::generate_speech,
    )]
}

impl MediaServer {
    #[tool(
        description = "Generate speech audio from text using the configured text-to-speech provider. \
                       Saves the audio to a local file and returns its absolute path. \
                       Useful for read-aloud text, voiceovers, and audio responses."
    )]
    pub async fn generate_speech(
        &self,
        Parameters(request): Parameters<GenerateSpeechRequest>,
        cancellation: CancellationToken,
    ) -> Result<String, McpError> {
        let provider = self.tts_provider()?;
        if request.text.trim().is_empty() {
            return Err(McpError::invalid_params("text must not be empty", None));
        }
        let voice = non_empty(request.voice.as_deref()).map(str::to_string);
        let instructions = non_empty(request.instructions.as_deref()).map(str::to_string);

        let audio = run_cancellable(
            &cancellation,
            provider.speak(SpeechParams {
                text: request.text,
                voice: voice.clone(),
                instructions,
            }),
            "speech synthesis",
        )
        .await?;
        let path = save_speech(&audio, request.output_path.as_deref())?;

        result_json(provider.name(), voice.as_deref(), &path)
    }

    fn tts_provider(&self) -> Result<&dyn TtsProvider, McpError> {
        self.providers
            .tts
            .as_deref()
            .ok_or_else(|| McpError::internal_error("no text-to-speech provider configured", None))
    }
}

fn result_json(provider: &str, voice: Option<&str>, path: &str) -> Result<String, McpError> {
    let output = serde_json::json!({
        "provider": provider,
        "voice": voice,
        "audio": path,
    });

    serde_json::to_string_pretty(&output).map_err(|e| McpError::internal_error(e.to_string(), None))
}

/// Write the synthesized audio to disk, returning its absolute path.
fn save_speech(audio: &GeneratedAudio, output_path: Option<&str>) -> Result<String, McpError> {
    let path = resolve_output_path(output_path, &audio.mime_type);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            McpError::internal_error(
                format!(
                    "could not create output directory `{}`: {e}",
                    parent.display()
                ),
                None,
            )
        })?;
    }
    std::fs::write(&path, &audio.bytes).map_err(|e| {
        McpError::internal_error(
            format!("could not write audio to `{}`: {e}", path.display()),
            None,
        )
    })?;
    let written = std::fs::canonicalize(&path).unwrap_or(path);
    Ok(written.display().to_string())
}

fn resolve_output_path(output_path: Option<&str>, mime_type: &str) -> PathBuf {
    if let Some(path) = non_empty(output_path) {
        return PathBuf::from(expand_tilde(path));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    let extension = extension_for_mime(mime_type);
    std::env::temp_dir().join(format!("media-mcp-{nanos}.{extension}"))
}

fn extension_for_mime(mime_type: &str) -> &'static str {
    match mime_type {
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/opus" => "opus",
        "audio/ogg" => "ogg",
        "audio/aac" => "aac",
        "audio/mp4" => "m4a",
        "audio/pcm" | "audio/l16" => "pcm",
        _ => "mp3",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::MediaError;
    use rmcp::ServerHandler;
    use std::sync::Arc;

    struct StubTtsProvider;

    #[async_trait::async_trait]
    impl TtsProvider for StubTtsProvider {
        fn name(&self) -> &str {
            "stub"
        }

        async fn speak(&self, _: SpeechParams) -> Result<GeneratedAudio, MediaError> {
            unreachable!("tests only inspect the tool surface")
        }
    }

    #[test]
    fn tts_tools_are_registered_when_a_provider_is_configured() {
        let server = MediaServer::new(
            Providers {
                image: None,
                tts: Some(Arc::new(StubTtsProvider)),
            },
            vec![tts_tool_family],
        );
        assert!(server.get_tool("generate_speech").is_some());
    }

    #[test]
    fn tts_tools_are_not_registered_without_a_provider() {
        let server = MediaServer::new(
            Providers {
                image: None,
                tts: None,
            },
            vec![tts_tool_family],
        );
        assert!(server.get_tool("generate_speech").is_none());
    }

    #[test]
    fn extension_follows_the_audio_mime_type() {
        assert_eq!(extension_for_mime("audio/mpeg"), "mp3");
        assert_eq!(extension_for_mime("audio/mp3"), "mp3");
        assert_eq!(extension_for_mime("audio/wav"), "wav");
        assert_eq!(extension_for_mime("audio/x-wav"), "wav");
        assert_eq!(extension_for_mime("audio/wave"), "wav");
        assert_eq!(extension_for_mime("audio/flac"), "flac");
        assert_eq!(extension_for_mime("audio/x-flac"), "flac");
        assert_eq!(extension_for_mime("audio/opus"), "opus");
        assert_eq!(extension_for_mime("audio/ogg"), "ogg");
        assert_eq!(extension_for_mime("audio/aac"), "aac");
        assert_eq!(extension_for_mime("audio/mp4"), "m4a");
        assert_eq!(extension_for_mime("audio/pcm"), "pcm");
        assert_eq!(extension_for_mime("audio/l16"), "pcm");
        // Unknown or absent MIME types fall back to the most common default.
        assert_eq!(extension_for_mime("video/webm"), "mp3");
        assert_eq!(extension_for_mime(""), "mp3");
    }
}
