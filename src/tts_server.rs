//! Text-to-speech tools for the MCP media server.
//!
//! This module owns the whole TTS tool family: the `generate_speech` tool,
//! its request schema, and every audio-specific detail (output file naming
//! and writing, result serialization) and declares its own activation via
//! [`tts_tool_family`]: no routes at all when no TTS provider is
//! configured, so unconfigured audio tools are never advertised. `MediaServer`
//! in `media_server` hosts the MCP handler and stays unaware of any of it.

use std::path::PathBuf;

use crate::capabilities::{GeneratedAudio, ReferenceAudio, SpeechParams, TtsProvider};
use crate::media_server::{MediaServer, Providers, expand_tilde, non_empty, run_cancellable};
use rmcp::{
    ErrorData as McpError, handler::server::router::tool::ToolRoute,
    handler::server::wrapper::Parameters, schemars, tool,
};
use tokio_util::sync::CancellationToken;

// Voice-cloning reference as the caller provides it: the clip and its
// transcript are one unit, so they form a single object with both fields
// required — a half pair cannot be expressed in the schema, and one sent
// anyway fails deserialization before the tool handler runs. The
// caller-facing wording lives in the field descriptions and on the
// `reference_audio` field of `GenerateSpeechRequest`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ReferenceAudioInput {
    #[schemars(
        description = "Absolute path to a local audio file containing the voice to clone, e.g. a clip taken from existing video."
    )]
    pub path: String,
    #[schemars(
        description = "Transcript of the reference audio: exactly what is spoken in it. The backend uses it to align the clip with the voice it clones."
    )]
    pub transcript: String,
}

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
        description = "Voice cloning: the reference clip and its transcript, which must be provided together inside this object. Only supported by some backends (e.g. oMLX); others may ignore it or reject the request."
    )]
    pub reference_audio: Option<ReferenceAudioInput>,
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
                       Useful for read-aloud text, voiceovers, and audio responses. \
                       To clone a voice, set reference_audio to the clip's path and its transcript \
                       (they always go together; supported by some backends, e.g. oMLX)."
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
        let reference_audio = read_reference_audio(request.reference_audio)?;

        let audio = run_cancellable(
            &cancellation,
            provider.speak(SpeechParams {
                text: request.text,
                voice: voice.clone(),
                instructions,
                reference_audio,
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

/// Load the voice-cloning reference from disk. The request schema already
/// makes the clip and its transcript one required pair, so the pairing
/// itself cannot go wrong; what's left is to reject blank values — the
/// object's presence is an explicit intent to clone, and silently ignoring
/// a blank half would defeat it.
fn read_reference_audio(
    reference: Option<ReferenceAudioInput>,
) -> Result<Option<ReferenceAudio>, McpError> {
    let Some(reference) = reference else {
        return Ok(None);
    };
    let path = reference.path.trim();
    if path.is_empty() {
        return Err(McpError::invalid_params(
            "reference_audio.path must not be empty",
            None,
        ));
    }
    let transcript = reference.transcript.trim();
    if transcript.is_empty() {
        return Err(McpError::invalid_params(
            "reference_audio.transcript must not be empty (it must be the transcript of the reference audio)",
            None,
        ));
    }
    let expanded = expand_tilde(path);
    let bytes = std::fs::read(&expanded).map_err(|e| {
        McpError::invalid_params(
            format!("could not read reference audio `{expanded}`: {e}"),
            None,
        )
    })?;
    if bytes.is_empty() {
        return Err(McpError::invalid_params(
            format!("reference audio `{expanded}` is empty"),
            None,
        ));
    }
    Ok(Some(ReferenceAudio {
        bytes,
        transcript: transcript.to_string(),
    }))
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

    /// Records the `SpeechParams` it was called with so tests can assert on
    /// what the tool boundary forwards to providers.
    #[derive(Default)]
    struct RecordingTtsProvider {
        captured: std::sync::Mutex<Option<SpeechParams>>,
    }

    impl RecordingTtsProvider {
        fn captured(&self) -> Option<SpeechParams> {
            self.captured.lock().expect("capture lock").clone()
        }
    }

    #[async_trait::async_trait]
    impl TtsProvider for RecordingTtsProvider {
        fn name(&self) -> &str {
            "stub"
        }

        async fn speak(&self, params: SpeechParams) -> Result<GeneratedAudio, MediaError> {
            *self.captured.lock().expect("capture lock") = Some(params);
            Ok(GeneratedAudio {
                bytes: b"stub audio".to_vec(),
                mime_type: "audio/mpeg".to_string(),
            })
        }
    }

    /// A path in the system temp directory that nothing else uses, so tests
    /// can create and clean up their own files.
    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("media-mcp-test-{label}-{nanos}"))
    }

    fn server_with(provider: Arc<dyn TtsProvider>) -> MediaServer {
        MediaServer::new(
            Providers {
                image: None,
                tts: Some(provider),
                stt: None,
                svg: None,
            },
            vec![tts_tool_family],
        )
    }

    #[test]
    fn tts_tools_are_registered_when_a_provider_is_configured() {
        let server = MediaServer::new(
            Providers {
                image: None,
                tts: Some(Arc::new(StubTtsProvider)),
                stt: None,
                svg: None,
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
                stt: None,
                svg: None,
            },
            vec![tts_tool_family],
        );
        assert!(server.get_tool("generate_speech").is_none());
    }

    /// The schema makes the clip and its transcript one required pair, so a
    /// half pair is rejected at deserialization — before the handler runs.
    #[test]
    fn half_reference_pairs_fail_to_deserialize() {
        let missing_transcript = serde_json::from_str::<GenerateSpeechRequest>(
            r#"{"text": "hi", "reference_audio": {"path": "/tmp/voice.wav"}}"#,
        )
        .expect_err("reference_audio without its transcript must not deserialize");
        assert!(
            missing_transcript.to_string().contains("transcript"),
            "unexpected error: {missing_transcript}"
        );

        let missing_path = serde_json::from_str::<GenerateSpeechRequest>(
            r#"{"text": "hi", "reference_audio": {"transcript": "the words in the clip"}}"#,
        )
        .expect_err("reference_audio without its path must not deserialize");
        assert!(
            missing_path.to_string().contains("path"),
            "unexpected error: {missing_path}"
        );

        let complete: GenerateSpeechRequest = serde_json::from_str(
            r#"{"text": "hi", "reference_audio": {"path": "/tmp/voice.wav", "transcript": "the words in the clip"}}"#,
        )
        .expect("the full pair deserializes");
        let reference = complete.reference_audio.expect("reference present");
        assert_eq!(reference.path, "/tmp/voice.wav");
        assert_eq!(reference.transcript, "the words in the clip");
    }

    #[tokio::test]
    async fn blank_reference_values_are_rejected() {
        let server = server_with(Arc::new(StubTtsProvider));
        for reference in [
            ReferenceAudioInput {
                path: "  ".to_string(),
                transcript: "the words in the clip".to_string(),
            },
            ReferenceAudioInput {
                path: "/nonexistent/voice.wav".to_string(),
                transcript: "  ".to_string(),
            },
        ] {
            let error = server
                .generate_speech(
                    Parameters(GenerateSpeechRequest {
                        text: "Hello world".to_string(),
                        voice: None,
                        instructions: None,
                        reference_audio: Some(reference),
                        output_path: None,
                    }),
                    CancellationToken::new(),
                )
                .await
                .expect_err("blank reference values must be rejected");
            assert!(
                error.message.contains("must not be empty"),
                "unexpected error: {error}"
            );
        }
    }

    #[tokio::test]
    async fn speech_without_reference_audio_skips_cloning() {
        let provider = Arc::new(RecordingTtsProvider::default());
        let server = server_with(provider.clone());
        let output_path = unique_temp_path("output.mp3");

        let result = server
            .generate_speech(
                Parameters(GenerateSpeechRequest {
                    text: "Hello world".to_string(),
                    voice: None,
                    instructions: None,
                    reference_audio: None,
                    output_path: Some(output_path.display().to_string()),
                }),
                CancellationToken::new(),
            )
            .await;

        assert!(result.is_ok(), "expected success, got {result:?}");
        let params = provider.captured().expect("provider was called");
        assert!(params.reference_audio.is_none());
        std::fs::remove_file(&output_path).ok();
    }

    #[tokio::test]
    async fn reference_audio_with_transcript_is_passed_to_the_provider() {
        let reference_path = unique_temp_path("reference.wav");
        std::fs::write(&reference_path, b"reference-audio").expect("write reference file");
        let output_path = unique_temp_path("output.mp3");

        let provider = Arc::new(RecordingTtsProvider::default());
        let server = server_with(provider.clone());

        let result = server
            .generate_speech(
                Parameters(GenerateSpeechRequest {
                    text: "Hello world".to_string(),
                    voice: None,
                    instructions: None,
                    reference_audio: Some(ReferenceAudioInput {
                        path: reference_path.display().to_string(),
                        transcript: "the words in the clip".to_string(),
                    }),
                    output_path: Some(output_path.display().to_string()),
                }),
                CancellationToken::new(),
            )
            .await;

        assert!(result.is_ok(), "expected success, got {result:?}");
        assert_eq!(
            std::fs::read(&output_path).expect("read written audio"),
            b"stub audio"
        );

        let params = provider.captured().expect("provider was called");
        assert_eq!(params.text, "Hello world");
        let reference = params
            .reference_audio
            .expect("reference audio reached the provider");
        assert_eq!(reference.bytes, b"reference-audio");
        assert_eq!(reference.transcript, "the words in the clip");

        std::fs::remove_file(&reference_path).ok();
        std::fs::remove_file(&output_path).ok();
    }

    #[tokio::test]
    async fn unreadable_reference_audio_file_is_rejected() {
        let server = server_with(Arc::new(StubTtsProvider));
        let error = server
            .generate_speech(
                Parameters(GenerateSpeechRequest {
                    text: "Hello world".to_string(),
                    voice: None,
                    instructions: None,
                    reference_audio: Some(ReferenceAudioInput {
                        path: unique_temp_path("missing").display().to_string(),
                        transcript: "the words in the clip".to_string(),
                    }),
                    output_path: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect_err("a missing reference audio file must be rejected");
        assert!(
            error.message.contains("could not read reference audio"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn empty_reference_audio_file_is_rejected() {
        let reference_path = unique_temp_path("empty.wav");
        std::fs::write(&reference_path, []).expect("write empty reference file");

        let server = server_with(Arc::new(StubTtsProvider));
        let error = server
            .generate_speech(
                Parameters(GenerateSpeechRequest {
                    text: "Hello world".to_string(),
                    voice: None,
                    instructions: None,
                    reference_audio: Some(ReferenceAudioInput {
                        path: reference_path.display().to_string(),
                        transcript: "the words in the clip".to_string(),
                    }),
                    output_path: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect_err("an empty reference audio file must be rejected");
        assert!(
            error.message.contains("is empty"),
            "unexpected error: {error}"
        );

        std::fs::remove_file(&reference_path).ok();
    }

    /// The advertised schema must make the pair a unit: `reference_audio` is
    /// an object whose `path` and `transcript` are both required plain
    /// strings, so a half pair is not expressible by clients.
    #[test]
    fn advertised_schema_requires_the_full_reference_pair() {
        let schema = serde_json::to_value(rmcp::schemars::schema_for!(GenerateSpeechRequest))
            .expect("schema serializes");
        let definition = &schema["$defs"]["ReferenceAudioInput"];
        let required = definition["required"].as_array().expect("required fields");
        for field in ["path", "transcript"] {
            assert!(
                required.iter().any(|entry| entry == field),
                "{field} must be required, got {required:?}"
            );
            assert_eq!(
                definition["properties"][field]["type"],
                serde_json::json!("string"),
                "{field} must be a plain string, not an optional"
            );
        }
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
