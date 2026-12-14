//! Speech-to-text tools for the MCP media server.
//!
//! This module owns the whole STT tool family: the `transcribe_audio` tool,
//! its request schema, and every transcription-specific detail (source file
//! loading and result serialization) and declares its own activation via
//! [`stt_tool_family`]: no routes at all when no STT provider is configured,
//! so unconfigured transcription tools are never advertised. `MediaServer`
//! in `media_server` hosts the MCP handler and stays unaware of any of it.

use crate::capabilities::{SourceAudio, SttProvider, TranscribeParams, Transcript};
use crate::media_server::{MediaServer, Providers, expand_tilde, non_empty, run_cancellable};
use rmcp::{
    ErrorData as McpError, handler::server::router::tool::ToolRoute,
    handler::server::wrapper::Parameters, schemars, tool,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct TranscribeAudioRequest {
    #[schemars(
        description = "Absolute path to a local audio file (.wav, .mp3, .m4a, .flac, .ogg, ...) or video file (.mp4, .mov, .mkv, .webm, ...) to transcribe; the backend extracts the audio track from video. ~ is expanded to the home directory."
    )]
    pub audio_path: String,
    #[schemars(
        description = "Language hint for the recording, e.g. \"en\" or \"fr\". Omit to let the model detect the language."
    )]
    pub language: Option<String>,
    #[schemars(
        description = "Optional text to bias recognition toward specific vocabulary, spellings, names, or style, e.g. technical terms or product names. Backends without biasing support ignore it."
    )]
    pub prompt: Option<String>,
}

/// The STT tool family: contributes `transcribe_audio`, and no routes at all
/// when no STT provider is configured.
pub(crate) fn stt_tool_family(providers: &Providers) -> Vec<ToolRoute<MediaServer>> {
    if providers.stt.is_none() {
        return Vec::new();
    }
    vec![ToolRoute::new(
        MediaServer::transcribe_audio_tool_attr(),
        MediaServer::transcribe_audio,
    )]
}

impl MediaServer {
    #[tool(
        description = "Transcribe speech to text from a local audio or video file using the configured \
                       speech-to-text provider. Returns the transcript as JSON: the full text, the \
                       detected language, and the audio duration in seconds. When the model provides \
                       timing, a segments array is included with start/end seconds (and speaker labels \
                       when reported) for each sentence or phrase, so callers can tell when things were \
                       said — useful for video analysis, captions, and meeting notes."
    )]
    pub async fn transcribe_audio(
        &self,
        Parameters(request): Parameters<TranscribeAudioRequest>,
        cancellation: CancellationToken,
    ) -> Result<String, McpError> {
        let provider = self.stt_provider()?;
        let audio = read_audio_source(&request.audio_path)?;
        let language = non_empty(request.language.as_deref()).map(str::to_string);
        let prompt = non_empty(request.prompt.as_deref()).map(str::to_string);

        let transcript = run_cancellable(
            &cancellation,
            provider.transcribe(TranscribeParams {
                audio,
                language,
                prompt,
            }),
            "transcription",
        )
        .await?;

        result_json(provider.name(), &transcript)
    }

    fn stt_provider(&self) -> Result<&dyn SttProvider, McpError> {
        self.providers
            .stt
            .as_deref()
            .ok_or_else(|| McpError::internal_error("no speech-to-text provider configured", None))
    }
}

/// Load the source audio (or video) from disk. The file name travels with
/// the bytes: backends pick their decoder from the extension, routing video
/// containers through ffmpeg.
fn read_audio_source(audio_path: &str) -> Result<SourceAudio, McpError> {
    let path = audio_path.trim();
    if path.is_empty() {
        return Err(McpError::invalid_params(
            "audio_path must not be empty",
            None,
        ));
    }
    let expanded = expand_tilde(path);
    let bytes = std::fs::read(&expanded).map_err(|e| {
        McpError::invalid_params(format!("could not read audio file `{expanded}`: {e}"), None)
    })?;
    if bytes.is_empty() {
        return Err(McpError::invalid_params(
            format!("audio file `{expanded}` is empty"),
            None,
        ));
    }
    let file_name = std::path::Path::new(&expanded)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "audio".to_string());
    Ok(SourceAudio { bytes, file_name })
}

fn result_json(provider: &str, transcript: &Transcript) -> Result<String, McpError> {
    let mut output = serde_json::json!({
        "provider": provider,
        "language": transcript.language,
        "duration_seconds": transcript.duration,
        "text": transcript.text,
    });
    // Segments appear only when the backend reported timing or speaker turns;
    // a plain transcript stays compact.
    if !transcript.segments.is_empty() {
        output["segments"] = serde_json::json!(
            transcript
                .segments
                .iter()
                .map(|segment| serde_json::json!({
                    "start_seconds": segment.start,
                    "end_seconds": segment.end,
                    "speaker": segment.speaker,
                    "text": segment.text,
                }))
                .collect::<Vec<_>>()
        );
    }

    serde_json::to_string_pretty(&output).map_err(|e| McpError::internal_error(e.to_string(), None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{MediaError, TranscriptSegment};
    use rmcp::ServerHandler;
    use std::path::PathBuf;
    use std::sync::Arc;

    struct StubSttProvider;

    #[async_trait::async_trait]
    impl SttProvider for StubSttProvider {
        fn name(&self) -> &str {
            "stub"
        }

        async fn transcribe(&self, _: TranscribeParams) -> Result<Transcript, MediaError> {
            unreachable!("tests only inspect the tool surface")
        }
    }

    /// Records the `TranscribeParams` it was called with and answers with a
    /// fixed transcript, so tests can assert on what the tool boundary
    /// forwards to providers and what it returns to clients.
    struct RecordingSttProvider {
        transcript: Transcript,
        captured: std::sync::Mutex<Option<TranscribeParams>>,
    }

    impl RecordingSttProvider {
        fn new(transcript: Transcript) -> Arc<Self> {
            Arc::new(Self {
                transcript,
                captured: std::sync::Mutex::new(None),
            })
        }

        fn captured(&self) -> Option<TranscribeParams> {
            self.captured.lock().expect("capture lock").clone()
        }
    }

    #[async_trait::async_trait]
    impl SttProvider for RecordingSttProvider {
        fn name(&self) -> &str {
            "stub"
        }

        async fn transcribe(&self, params: TranscribeParams) -> Result<Transcript, MediaError> {
            *self.captured.lock().expect("capture lock") = Some(params);
            Ok(self.transcript.clone())
        }
    }

    fn timed_transcript() -> Transcript {
        Transcript {
            text: "hello world".to_string(),
            language: Some("en".to_string()),
            duration: Some(1.5),
            segments: vec![
                TranscriptSegment {
                    start: Some(0.0),
                    end: Some(0.7),
                    speaker: None,
                    text: "hello".to_string(),
                },
                TranscriptSegment {
                    start: Some(0.7),
                    end: Some(1.5),
                    speaker: Some("SPEAKER_0".to_string()),
                    text: "world".to_string(),
                },
            ],
        }
    }

    fn plain_transcript() -> Transcript {
        Transcript {
            text: "hello world".to_string(),
            language: None,
            duration: None,
            segments: Vec::new(),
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

    fn write_temp_audio(label: &str, contents: &[u8]) -> PathBuf {
        let path = unique_temp_path(label);
        std::fs::write(&path, contents).expect("write temp audio file");
        path
    }

    fn server_with(provider: Arc<dyn SttProvider>) -> MediaServer {
        MediaServer::new(
            Providers {
                image: None,
                tts: None,
                stt: Some(provider),
                svg: None,
            },
            vec![stt_tool_family],
        )
    }

    #[test]
    fn stt_tools_are_registered_when_a_provider_is_configured() {
        let server = MediaServer::new(
            Providers {
                image: None,
                tts: None,
                stt: Some(Arc::new(StubSttProvider)),
                svg: None,
            },
            vec![stt_tool_family],
        );
        assert!(server.get_tool("transcribe_audio").is_some());
    }

    #[test]
    fn stt_tools_are_not_registered_without_a_provider() {
        let server = MediaServer::new(
            Providers {
                image: None,
                tts: None,
                stt: None,
                svg: None,
            },
            vec![stt_tool_family],
        );
        assert!(server.get_tool("transcribe_audio").is_none());
    }

    #[tokio::test]
    async fn the_audio_source_and_hints_reach_the_provider_and_segments_are_returned() {
        let audio_path = write_temp_audio("input.wav", b"fake-audio-bytes");
        let provider = RecordingSttProvider::new(timed_transcript());
        let server = server_with(provider.clone());

        let result = server
            .transcribe_audio(
                Parameters(TranscribeAudioRequest {
                    audio_path: audio_path.display().to_string(),
                    language: Some("en".to_string()),
                    prompt: Some("technical terms".to_string()),
                }),
                CancellationToken::new(),
            )
            .await
            .expect("transcription succeeds");

        let params = provider.captured().expect("provider was called");
        assert_eq!(params.audio.bytes, b"fake-audio-bytes");
        assert_eq!(
            params.audio.file_name,
            audio_path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("temp file has a name")
        );
        assert_eq!(params.language.as_deref(), Some("en"));
        assert_eq!(params.prompt.as_deref(), Some("technical terms"));

        let output: serde_json::Value = serde_json::from_str(&result).expect("result is JSON");
        assert_eq!(output["provider"], serde_json::json!("stub"));
        assert_eq!(output["language"], serde_json::json!("en"));
        assert_eq!(output["duration_seconds"], serde_json::json!(1.5));
        assert_eq!(output["text"], serde_json::json!("hello world"));
        let segments = output["segments"].as_array().expect("segments present");
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0]["start_seconds"], serde_json::json!(0.0));
        assert_eq!(segments[0]["end_seconds"], serde_json::json!(0.7));
        assert_eq!(segments[0]["speaker"], serde_json::json!(null));
        assert_eq!(segments[0]["text"], serde_json::json!("hello"));
        assert_eq!(segments[1]["speaker"], serde_json::json!("SPEAKER_0"));
        assert_eq!(segments[1]["text"], serde_json::json!("world"));

        std::fs::remove_file(&audio_path).ok();
    }

    #[tokio::test]
    async fn a_plain_transcript_omits_segments_and_null_metadata() {
        let audio_path = write_temp_audio("plain.wav", b"fake-audio-bytes");
        let provider = RecordingSttProvider::new(plain_transcript());
        let server = server_with(provider.clone());

        let result = server
            .transcribe_audio(
                Parameters(TranscribeAudioRequest {
                    audio_path: audio_path.display().to_string(),
                    language: None,
                    prompt: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect("transcription succeeds");

        let output: serde_json::Value = serde_json::from_str(&result).expect("result is JSON");
        assert_eq!(output["text"], serde_json::json!("hello world"));
        assert_eq!(output["language"], serde_json::json!(null));
        assert_eq!(output["duration_seconds"], serde_json::json!(null));
        assert!(
            output.get("segments").is_none(),
            "segments must be omitted for a plain transcript: {result}"
        );

        // Blank hints are treated as absent, not forwarded as empty strings.
        let params = provider.captured().expect("provider was called");
        assert!(params.language.is_none());
        assert!(params.prompt.is_none());

        std::fs::remove_file(&audio_path).ok();
    }

    #[tokio::test]
    async fn missing_audio_file_is_rejected() {
        let server = server_with(Arc::new(StubSttProvider));
        let error = server
            .transcribe_audio(
                Parameters(TranscribeAudioRequest {
                    audio_path: unique_temp_path("missing").display().to_string(),
                    language: None,
                    prompt: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect_err("a missing audio file must be rejected");
        assert!(
            error.message.contains("could not read audio file"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn empty_audio_file_is_rejected() {
        let audio_path = write_temp_audio("empty.wav", b"");
        let server = server_with(Arc::new(StubSttProvider));
        let error = server
            .transcribe_audio(
                Parameters(TranscribeAudioRequest {
                    audio_path: audio_path.display().to_string(),
                    language: None,
                    prompt: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect_err("an empty audio file must be rejected");
        assert!(
            error.message.contains("is empty"),
            "unexpected error: {error}"
        );

        std::fs::remove_file(&audio_path).ok();
    }
}
