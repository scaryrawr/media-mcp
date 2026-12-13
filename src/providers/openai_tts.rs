//! Text-to-speech provider for OpenAI-compatible speech endpoints
//! (e.g. omlx).
//!
//! Synthesis posts JSON to `/audio/speech`; unlike the image endpoints, the
//! success response body is the raw audio bytes themselves, with the format
//! signalled by the response's `Content-Type`. Servers that answer a failed
//! synthesis with a JSON error envelope instead of audio are detected by
//! content type and surfaced as upstream errors.
//!
//! Voice cloning rides along as `ref_audio` (base64-encoded clip) plus
//! `ref_text` (its transcript) — an oMLX extension to the speech API that
//! other OpenAI-compatible servers ignore when cloning is unsupported.

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};

use crate::capabilities::{GeneratedAudio, MediaError, SpeechParams, TtsProvider};
use crate::config::Config;

pub struct OpenAiTtsProvider {
    config: Config,
    http: reqwest::Client,
}

impl OpenAiTtsProvider {
    pub fn new(config: Config) -> Self {
        // No client timeout: synthesizing long text can take a very long
        // time, and callers apply their own bounds.
        let http = reqwest::Client::new();
        Self { config, http }
    }

    fn tts_model(&self) -> Result<&str, MediaError> {
        self.config.tts_model.as_deref().ok_or_else(|| {
            MediaError::Configuration(
                "no TTS model configured; set the TTS_MODEL environment variable".to_string(),
            )
        })
    }
}

#[async_trait]
impl TtsProvider for OpenAiTtsProvider {
    fn name(&self) -> &str {
        "openai"
    }

    async fn speak(&self, params: SpeechParams) -> Result<GeneratedAudio, MediaError> {
        let model = self.tts_model()?;
        if params.text.trim().is_empty() {
            return Err(MediaError::InvalidRequest(
                "text to synthesize must not be empty".to_string(),
            ));
        }

        let mut body = json!({
            "model": model,
            "input": params.text,
        });
        if let Some(voice) = params.voice {
            body["voice"] = json!(voice);
        }
        if let Some(instructions) = params.instructions {
            body["instructions"] = json!(instructions);
        }
        // Voice cloning: an oMLX extension. The clip travels base64-encoded
        // alongside its transcript; servers without cloning support ignore
        // both fields.
        if let Some(reference) = params.reference_audio {
            body["ref_audio"] =
                json!(base64::engine::general_purpose::STANDARD.encode(&reference.bytes));
            body["ref_text"] = json!(reference.transcript);
        }

        let url = format!(
            "{}/{}",
            self.config.base_url.trim_end_matches('/'),
            "audio/speech"
        );
        let mut request = self.http.post(&url).json(&body);
        let api_key = self
            .config
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());
        if let Some(api_key) = api_key {
            request = request.bearer_auth(api_key);
        }

        let response = request
            .send()
            .await
            .map_err(|e| MediaError::Upstream(format!("audio API request to {url} failed: {e}")))?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        let bytes = response
            .bytes()
            .await
            .map_err(|e| MediaError::Upstream(format!("failed to read audio API response: {e}")))?;

        if !status.is_success() {
            return Err(MediaError::Upstream(format!(
                "audio API failed ({status}): {}",
                String::from_utf8_lossy(&bytes)
            )));
        }
        // A successful status can still carry a JSON error envelope instead
        // of audio bytes; detect it by content type before treating the body
        // as media. Servers differ in the envelope: OpenAI-compatible ones
        // use `error.message`, FastAPI-based ones (e.g. omlx) use `detail`.
        if content_type.starts_with("application/json") {
            let payload = String::from_utf8_lossy(&bytes);
            if let Ok(parsed) = serde_json::from_str::<Value>(&payload) {
                let message = parsed
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .or_else(|| parsed.get("detail").and_then(Value::as_str));
                if let Some(message) = message {
                    return Err(MediaError::Upstream(format!(
                        "error from audio API: {message}"
                    )));
                }
            }
            return Err(MediaError::Upstream(format!(
                "audio API response did not contain audio data: {payload}"
            )));
        }
        // Parity with the image provider: a success status with an empty
        // body is still a failure, not a silent 0-byte file.
        if bytes.is_empty() {
            return Err(MediaError::Upstream(
                "audio API returned no audio data".to_string(),
            ));
        }

        let mime_type = if content_type.starts_with("audio/") {
            content_type
        } else {
            "audio/mpeg".to_string()
        };
        Ok(GeneratedAudio {
            bytes: bytes.to_vec(),
            mime_type,
        })
    }
}
