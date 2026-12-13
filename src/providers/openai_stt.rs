//! Speech-to-text provider for OpenAI-compatible transcription endpoints
//! (e.g. omlx).
//!
//! Transcription posts official OpenAI-style `multipart/form-data` to
//! `/audio/transcriptions`: the recording travels as one file upload part,
//! with the model and optional language/prompt as form fields. The success
//! response is JSON: the full transcript text plus, when the backend can
//! provide it, the detected language, the audio duration, and segments.
//! Segment timing is backend- and model-dependent (sentence-level for some
//! models, speaker turns for others), so segments are parsed tolerantly and
//! anything a backend leaves out stays `None`.
//!
//! `response_format` is sent as `verbose_json`: real OpenAI-compatible
//! servers only include segments for that format, and oMLX includes them
//! regardless (it ignores the field).

use async_trait::async_trait;
use serde_json::Value;

use crate::capabilities::{
    MediaError, SourceAudio, SttProvider, TranscribeParams, Transcript, TranscriptSegment,
};
use crate::config::Config;

pub struct OpenAiSttProvider {
    config: Config,
    http: reqwest::Client,
}

impl OpenAiSttProvider {
    pub fn new(config: Config) -> Self {
        // No client timeout: transcribing long recordings can take a very
        // long time, and callers apply their own bounds.
        let http = reqwest::Client::new();
        Self { config, http }
    }

    fn stt_model(&self) -> Result<&str, MediaError> {
        self.config.stt_model.as_deref().ok_or_else(|| {
            MediaError::Configuration(
                "no speech-to-text model configured; set the STT_MODEL environment variable"
                    .to_string(),
            )
        })
    }
}

#[async_trait]
impl SttProvider for OpenAiSttProvider {
    fn name(&self) -> &str {
        "openai"
    }

    async fn transcribe(&self, params: TranscribeParams) -> Result<Transcript, MediaError> {
        let model = self.stt_model()?;
        let SourceAudio { bytes, file_name } = params.audio;

        let mut form = reqwest::multipart::Form::new()
            .part(
                "file",
                reqwest::multipart::Part::bytes(bytes).file_name(file_name),
            )
            .text("model", model.to_string())
            .text("response_format", "verbose_json");
        if let Some(language) = params.language {
            form = form.text("language", language);
        }
        if let Some(prompt) = params.prompt {
            form = form.text("prompt", prompt);
        }

        let url = format!(
            "{}/{}",
            self.config.base_url.trim_end_matches('/'),
            "audio/transcriptions"
        );
        let mut request = self.http.post(&url).multipart(form);
        let api_key = self
            .config
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());
        if let Some(api_key) = api_key {
            request = request.bearer_auth(api_key);
        }

        let response = request.send().await.map_err(|e| {
            MediaError::Upstream(format!("transcription API request to {url} failed: {e}"))
        })?;
        let status = response.status();
        let payload = response.text().await.map_err(|e| {
            MediaError::Upstream(format!("failed to read transcription API response: {e}"))
        })?;
        if !status.is_success() {
            return Err(MediaError::Upstream(format!(
                "transcription API failed ({status}): {payload}"
            )));
        }

        let parsed: Value = serde_json::from_str(&payload).map_err(|e| {
            MediaError::Upstream(format!("transcription API returned invalid JSON: {e}"))
        })?;
        // A success status can still carry a JSON error envelope instead of
        // a transcript; detect it before treating the body as one. Servers
        // differ in the envelope: OpenAI-compatible ones use
        // `error.message`, FastAPI-based ones (e.g. omlx) use `detail`.
        let has_text = parsed.get("text").and_then(Value::as_str).is_some();
        let has_segments = parsed.get("segments").and_then(Value::as_array).is_some();
        if !has_text && !has_segments {
            let message = parsed
                .pointer("/error/message")
                .and_then(Value::as_str)
                .or_else(|| parsed.get("detail").and_then(Value::as_str));
            return Err(match message {
                Some(message) => {
                    MediaError::Upstream(format!("error from transcription API: {message}"))
                }
                None => MediaError::Upstream(format!(
                    "transcription API response did not contain a transcript: {payload}"
                )),
            });
        }

        Ok(Transcript {
            text: parsed
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            language: parsed
                .get("language")
                .and_then(Value::as_str)
                .map(str::to_string),
            duration: parsed.get("duration").and_then(Value::as_f64),
            segments: parsed
                .get("segments")
                .and_then(Value::as_array)
                .map(|segments| parse_segments(segments.as_slice()))
                .unwrap_or_default(),
        })
    }
}

/// Map the backend's segments onto neutral ones. Backends differ in what
/// they report — Whisper-style backends time each segment, Parakeet times
/// each sentence, Nemotron attributes speaker turns — so timing and speaker
/// stay optional, and any extra keys (e.g. Parakeet's per-sentence token
/// alignments) are dropped rather than forwarded. Segments whose text is
/// empty (e.g. pure silence markers) are dropped too; if every segment is
/// dropped the transcript simply reports no segments.
fn parse_segments(value: &[Value]) -> Vec<TranscriptSegment> {
    value
        .iter()
        .filter_map(|segment| {
            let text = segment.get("text").and_then(Value::as_str)?.trim();
            if text.is_empty() {
                return None;
            }
            Some(TranscriptSegment {
                start: segment.get("start").and_then(Value::as_f64),
                end: segment.get("end").and_then(Value::as_f64),
                speaker: segment
                    .get("speaker")
                    .and_then(|speaker| match speaker {
                        Value::Null => None,
                        Value::String(speaker) => Some(speaker.clone()),
                        other => Some(other.to_string()),
                    })
                    .filter(|speaker| !speaker.is_empty()),
                text: text.to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Backends differ in segment shapes; the parser must keep timing and
    /// speakers when present (in any JSON flavor), drop noise, and never
    /// invent values.
    #[test]
    fn segments_keep_timing_and_speakers_and_drop_noise() {
        let parsed = parse_segments(&[
            // Timed segment with an extra key that must not be forwarded.
            json!({"text": "hello", "start": 0.0, "end": 1.5, "tokens": [{"id": 1}]}),
            // Untimed segment with a numeric speaker, untrimmed text.
            json!({"text": " world", "speaker": 0}),
            // A JSON-null speaker stays unattributed, not the string "null".
            json!({"text": "attribution only", "speaker": null}),
            // Blank text and text-less timing are dropped.
            json!({"text": "   "}),
            json!({"start": 2.0, "end": 3.0}),
        ]);

        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].text, "hello");
        assert_eq!(parsed[0].start, Some(0.0));
        assert_eq!(parsed[0].end, Some(1.5));
        assert_eq!(parsed[0].speaker, None);
        assert_eq!(parsed[1].text, "world");
        assert_eq!(parsed[1].start, None);
        assert_eq!(parsed[1].end, None);
        assert_eq!(parsed[1].speaker.as_deref(), Some("0"));
        assert_eq!(parsed[2].text, "attribution only");
        assert_eq!(parsed[2].speaker, None);
    }
}
