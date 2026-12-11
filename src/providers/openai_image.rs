//! Image provider for OpenAI-compatible image endpoints (e.g. omlx).
//!
//! Generation posts JSON to `/images/generations`; editing posts
//! official OpenAI-style `multipart/form-data` to `/images/edits` (one file
//! upload per source image). omlx accepts both dialects, and multipart is
//! the format api.openai.com and most OpenAI-compatible servers expect.
//! Both request `b64_json` responses and fall back to downloading `url`
//! responses.

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::capabilities::{
    EditImageParams, GenerateImageParams, GeneratedImage, ImageProvider, MediaError,
};
use crate::config::Config;
use base64::Engine as _;

pub struct OpenAiImageProvider {
    config: Config,
    http: reqwest::Client,
}

impl OpenAiImageProvider {
    pub fn new(config: Config) -> Self {
        // No client timeout: local generation and editing can take a very
        // long time, and callers apply their own bounds.
        let http = reqwest::Client::new();
        Self { config, http }
    }

    fn image_model(&self) -> Result<&str, MediaError> {
        self.config.image_model.as_deref().ok_or_else(|| {
            MediaError::Configuration(
                "no image generation model configured; set the IMAGE_MODEL environment variable"
                    .to_string(),
            )
        })
    }

    /// POST builder for an image endpoint, with Bearer auth applied when an
    /// API key is configured. Returns the endpoint URL alongside the builder
    /// so transport errors can name it.
    fn request(&self, endpoint: &str) -> (String, reqwest::RequestBuilder) {
        let url = format!(
            "{}/{}",
            self.config.base_url.trim_end_matches('/'),
            endpoint
        );
        let mut request = self.http.post(&url);
        let api_key = self
            .config
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());
        if let Some(api_key) = api_key {
            request = request.bearer_auth(api_key);
        }
        (url, request)
    }

    /// Send an image request and collect the returned images, decoding
    /// `b64_json` items or downloading `url` items.
    async fn collect_images(
        &self,
        url: &str,
        request: reqwest::RequestBuilder,
    ) -> Result<Vec<GeneratedImage>, MediaError> {
        let response = request
            .send()
            .await
            .map_err(|e| MediaError::Upstream(format!("image API request to {url} failed: {e}")))?;
        let status = response.status();
        let payload = response
            .text()
            .await
            .map_err(|e| MediaError::Upstream(format!("failed to read image API response: {e}")))?;
        if !status.is_success() {
            return Err(MediaError::Upstream(format!(
                "image API failed ({status}): {payload}"
            )));
        }

        let parsed: Value = serde_json::from_str(&payload)
            .map_err(|e| MediaError::Upstream(format!("image API returned invalid JSON: {e}")))?;
        if let Some(error) = parsed.get("error").filter(|error| !error.is_null()) {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            return Err(MediaError::Upstream(format!(
                "error from image API: {message}"
            )));
        }
        let data = parsed
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if data.is_empty() {
            return Err(MediaError::Upstream(format!(
                "image API response did not contain any data: {payload}"
            )));
        }

        let mut images = Vec::with_capacity(data.len());
        for item in &data {
            images.push(self.fetch_image(item).await?);
        }
        Ok(images)
    }

    async fn fetch_image(&self, item: &Value) -> Result<GeneratedImage, MediaError> {
        if let Some(data) = item
            .get("b64_json")
            .and_then(Value::as_str)
            .filter(|data| !data.is_empty())
        {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|e| {
                    MediaError::Upstream(format!("image API returned invalid base64 data: {e}"))
                })?;
            return Ok(GeneratedImage {
                bytes,
                mime_type: "image/png".to_string(),
            });
        }
        if let Some(url) = item
            .get("url")
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
        {
            let response = self.http.get(url).send().await.map_err(|e| {
                MediaError::Upstream(format!("image download from {url} failed: {e}"))
            })?;
            if !response.status().is_success() {
                return Err(MediaError::Upstream(format!(
                    "image download from {url} failed ({})",
                    response.status()
                )));
            }
            let mime_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .map(|value| value.split(';').next().unwrap_or("").trim().to_string())
                .filter(|value| value.starts_with("image/"))
                .unwrap_or_else(|| "image/png".to_string());
            let bytes = response.bytes().await.map_err(|e| {
                MediaError::Upstream(format!("image download from {url} failed: {e}"))
            })?;
            return Ok(GeneratedImage {
                bytes: bytes.to_vec(),
                mime_type,
            });
        }
        Err(MediaError::Upstream(
            "image API response data item contained neither b64_json nor url".to_string(),
        ))
    }
}

#[async_trait]
impl ImageProvider for OpenAiImageProvider {
    fn name(&self) -> &str {
        "openai"
    }

    async fn generate(
        &self,
        params: GenerateImageParams,
    ) -> Result<Vec<GeneratedImage>, MediaError> {
        let model = self.image_model()?;
        let mut body = json!({
            "prompt": params.prompt,
            "model": model,
            "n": params.n,
            "response_format": "b64_json",
        });
        if let Some(size) = params.size.as_deref() {
            body["size"] = json!(size);
        }
        let (url, request) = self.request("images/generations");
        self.collect_images(&url, request.json(&body)).await
    }

    async fn edit(&self, params: EditImageParams) -> Result<Vec<GeneratedImage>, MediaError> {
        let model = self.image_model()?;
        if params.sources.is_empty() {
            return Err(MediaError::InvalidRequest(
                "at least one source image is required".to_string(),
            ));
        }

        let mut form = reqwest::multipart::Form::new()
            .text("prompt", params.prompt)
            .text("model", model.to_string())
            .text("n", params.n.to_string())
            .text("response_format", "b64_json");
        if let Some(size) = params.size.as_deref() {
            form = form.text("size", size.to_string());
        }
        for (index, source) in params.sources.into_iter().enumerate() {
            let mime_type = source.mime_type;
            let part = reqwest::multipart::Part::bytes(source.bytes)
                .file_name(format!("image_{index}.{}", extension_for_mime(&mime_type)))
                .mime_str(&mime_type)
                .map_err(|e| {
                    MediaError::InvalidRequest(format!(
                        "invalid source image MIME type `{mime_type}`: {e}"
                    ))
                })?;
            form = form.part("image[]", part);
        }

        let (url, request) = self.request("images/edits");
        self.collect_images(&url, request.multipart(form)).await
    }
}

fn extension_for_mime(mime_type: &str) -> &'static str {
    match mime_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "png",
    }
}
