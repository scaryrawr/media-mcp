//! Image-to-SVG tools for the MCP media server.
//!
//! This module owns the whole SVG tool family: the `image_to_svg` tool, its
//! request schema, and every SVG-specific detail (source image loading,
//! output file writing, result serialization, temperature validation) and
//! declares its own activation via [`svg_tool_family`]: no routes at all when
//! no SVG provider is configured, so unconfigured SVG tools are never
//! advertised. `MediaServer` in `media_server` hosts the MCP handler and
//! stays unaware of any of it.

use std::path::PathBuf;

use crate::capabilities::{ImageToSvgParams, SourceImage, SvgProvider};
use crate::media_server::{MediaServer, Providers, expand_tilde, non_empty, run_cancellable};
use rmcp::{
    ErrorData as McpError, handler::server::router::tool::ToolRoute,
    handler::server::wrapper::Parameters, schemars, tool,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct ImageToSvgRequest {
    #[schemars(
        description = "Absolute path to a local image file (.png, .jpg, .jpeg, .webp, ...) to trace into SVG; the source file is never modified. ~ is expanded to the home directory."
    )]
    pub image_path: String,
    #[schemars(
        description = "Sampling temperature for the conversion. Omit for deterministic (greedy) output. Keep it low (0-0.3) for images that need exact detail — CAD drawings, diagrams, charts, text — and raise it (0.5-0.8) for natural scenes and photos to avoid repetitive loops."
    )]
    pub temperature: Option<f64>,
    #[schemars(
        description = "Absolute file path to save the SVG to. Defaults to a file in the system temporary directory."
    )]
    pub output_path: Option<String>,
}

/// The SVG tool family: contributes `image_to_svg`, and no routes at all
/// when no SVG provider is configured.
pub(crate) fn svg_tool_family(providers: &Providers) -> Vec<ToolRoute<MediaServer>> {
    if providers.svg.is_none() {
        return Vec::new();
    }
    vec![ToolRoute::new(
        MediaServer::image_to_svg_tool_attr(),
        MediaServer::image_to_svg,
    )]
}

impl MediaServer {
    #[tool(
        description = "Trace a local image into a structured, editable SVG using the configured \
                       image-to-SVG provider — a vision-language model (e.g. Unlimited-SVG) that \
                       redraws images as vector graphics. Well suited to icons, logos, diagrams, \
                       charts, and photos that need to scale. The result is validated as SVG and \
                       saved to a local file, whose absolute path is returned."
    )]
    pub async fn image_to_svg(
        &self,
        Parameters(request): Parameters<ImageToSvgRequest>,
        cancellation: CancellationToken,
    ) -> Result<String, McpError> {
        let provider = self.svg_provider()?;
        let image = read_source_image(&request.image_path)?;
        let temperature = validate_temperature(request.temperature)?;

        let svg = run_cancellable(
            &cancellation,
            provider.image_to_svg(ImageToSvgParams { image, temperature }),
            "SVG conversion",
        )
        .await?;
        let path = save_svg(&svg.svg, request.output_path.as_deref())?;

        result_json(provider.name(), temperature, &path)
    }

    fn svg_provider(&self) -> Result<&dyn SvgProvider, McpError> {
        self.providers
            .svg
            .as_deref()
            .ok_or_else(|| McpError::internal_error("no SVG provider configured", None))
    }
}

/// Load the source image from disk. The provider re-encodes it into its
/// model's expected input shape, so only the bytes matter from here on; the
/// MIME type travels along as a hint for backends that read it.
fn read_source_image(image_path: &str) -> Result<SourceImage, McpError> {
    let path = image_path.trim();
    if path.is_empty() {
        return Err(McpError::invalid_params(
            "image_path must not be empty",
            None,
        ));
    }
    let expanded = expand_tilde(path);
    let bytes = std::fs::read(&expanded).map_err(|e| {
        McpError::invalid_params(
            format!("could not read source image `{expanded}`: {e}"),
            None,
        )
    })?;
    if bytes.is_empty() {
        return Err(McpError::invalid_params(
            format!("source image `{expanded}` is empty"),
            None,
        ));
    }
    Ok(SourceImage {
        bytes,
        mime_type: mime_type_for_path(&expanded).to_string(),
    })
}

fn mime_type_for_path(path: &str) -> &'static str {
    match path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("tif") | Some("tiff") => "image/tiff",
        _ => "image/png",
    }
}

/// Sampling temperatures outside the 0–2 range OpenAI-compatible servers
/// accept are rejected here with a clear message instead of an opaque
/// upstream error.
fn validate_temperature(temperature: Option<f64>) -> Result<Option<f64>, McpError> {
    match temperature {
        Some(value) if value.is_finite() && (0.0..=2.0).contains(&value) => Ok(Some(value)),
        Some(value) => Err(McpError::invalid_params(
            format!("temperature must be between 0 and 2, got {value}"),
            None,
        )),
        None => Ok(None),
    }
}

/// Write the traced SVG to disk, returning its absolute path.
fn save_svg(svg: &str, output_path: Option<&str>) -> Result<String, McpError> {
    let path = resolve_output_path(output_path);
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
    std::fs::write(&path, svg).map_err(|e| {
        McpError::internal_error(
            format!("could not write SVG to `{}`: {e}", path.display()),
            None,
        )
    })?;
    let written = std::fs::canonicalize(&path).unwrap_or(path);
    Ok(written.display().to_string())
}

fn resolve_output_path(output_path: Option<&str>) -> PathBuf {
    if let Some(path) = non_empty(output_path) {
        return PathBuf::from(expand_tilde(path));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!("media-mcp-{nanos}.svg"))
}

fn result_json(provider: &str, temperature: Option<f64>, path: &str) -> Result<String, McpError> {
    let output = serde_json::json!({
        "provider": provider,
        "temperature": temperature,
        "svg": path,
    });

    serde_json::to_string_pretty(&output).map_err(|e| McpError::internal_error(e.to_string(), None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{GeneratedSvg, MediaError};
    use rmcp::ServerHandler;
    use std::sync::Arc;

    struct StubSvgProvider;

    #[async_trait::async_trait]
    impl SvgProvider for StubSvgProvider {
        fn name(&self) -> &str {
            "stub"
        }

        async fn image_to_svg(&self, _: ImageToSvgParams) -> Result<GeneratedSvg, MediaError> {
            unreachable!("tests only inspect the tool surface")
        }
    }

    /// Records the `ImageToSvgParams` it was called with so tests can assert
    /// on what the tool boundary forwards to providers.
    #[derive(Default)]
    struct RecordingSvgProvider {
        captured: std::sync::Mutex<Option<ImageToSvgParams>>,
    }

    impl RecordingSvgProvider {
        fn captured(&self) -> Option<ImageToSvgParams> {
            self.captured.lock().expect("capture lock").clone()
        }
    }

    #[async_trait::async_trait]
    impl SvgProvider for RecordingSvgProvider {
        fn name(&self) -> &str {
            "stub"
        }

        async fn image_to_svg(&self, params: ImageToSvgParams) -> Result<GeneratedSvg, MediaError> {
            *self.captured.lock().expect("capture lock") = Some(params);
            Ok(GeneratedSvg {
                svg: "<svg><path d=\"M0 0h1v1H0z\"/></svg>".to_string(),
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

    fn write_temp_image(label: &str, contents: &[u8]) -> PathBuf {
        let path = unique_temp_path(label);
        std::fs::write(&path, contents).expect("write temp image file");
        path
    }

    fn server_with(provider: Arc<dyn SvgProvider>) -> MediaServer {
        MediaServer::new(
            Providers {
                image: None,
                tts: None,
                stt: None,
                svg: Some(provider),
            },
            vec![svg_tool_family],
        )
    }

    #[test]
    fn svg_tools_are_registered_when_a_provider_is_configured() {
        let server = MediaServer::new(
            Providers {
                image: None,
                tts: None,
                stt: None,
                svg: Some(Arc::new(StubSvgProvider)),
            },
            vec![svg_tool_family],
        );
        assert!(server.get_tool("image_to_svg").is_some());
    }

    #[test]
    fn svg_tools_are_not_registered_without_a_provider() {
        let server = MediaServer::new(
            Providers {
                image: None,
                tts: None,
                stt: None,
                svg: None,
            },
            vec![svg_tool_family],
        );
        assert!(server.get_tool("image_to_svg").is_none());
    }

    #[tokio::test]
    async fn the_source_image_and_temperature_reach_the_provider_and_the_svg_is_saved() {
        let image_path = write_temp_image("input.png", b"fake-image-bytes");
        let output_path = unique_temp_path("output.svg");
        let provider = Arc::new(RecordingSvgProvider::default());
        let server = server_with(provider.clone());

        let result = server
            .image_to_svg(
                Parameters(ImageToSvgRequest {
                    image_path: image_path.display().to_string(),
                    temperature: Some(0.4),
                    output_path: Some(output_path.display().to_string()),
                }),
                CancellationToken::new(),
            )
            .await
            .expect("conversion succeeds");

        let params = provider.captured().expect("provider was called");
        assert_eq!(params.image.bytes, b"fake-image-bytes");
        assert_eq!(params.image.mime_type, "image/png");
        assert_eq!(params.temperature, Some(0.4));

        assert_eq!(
            std::fs::read_to_string(&output_path).expect("read written SVG"),
            "<svg><path d=\"M0 0h1v1H0z\"/></svg>"
        );
        let output: serde_json::Value = serde_json::from_str(&result).expect("result is JSON");
        assert_eq!(output["provider"], serde_json::json!("stub"));
        assert_eq!(output["temperature"], serde_json::json!(0.4));
        assert_eq!(
            output["svg"],
            serde_json::json!(
                std::fs::canonicalize(&output_path)
                    .expect("canonicalize output")
                    .display()
                    .to_string()
            )
        );

        std::fs::remove_file(&image_path).ok();
        std::fs::remove_file(&output_path).ok();
    }

    #[tokio::test]
    async fn without_a_temperature_the_provider_gets_none_and_a_default_path_is_used() {
        let image_path = write_temp_image("plain.png", b"fake-image-bytes");
        let provider = Arc::new(RecordingSvgProvider::default());
        let server = server_with(provider.clone());

        let result = server
            .image_to_svg(
                Parameters(ImageToSvgRequest {
                    image_path: image_path.display().to_string(),
                    temperature: None,
                    output_path: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect("conversion succeeds");

        let params = provider.captured().expect("provider was called");
        assert_eq!(params.temperature, None);

        let output: serde_json::Value = serde_json::from_str(&result).expect("result is JSON");
        let svg_path = output["svg"].as_str().expect("svg path").to_string();
        assert!(svg_path.ends_with(".svg"), "unexpected path: {svg_path}");
        assert!(std::path::Path::new(&svg_path).exists());

        std::fs::remove_file(&image_path).ok();
        std::fs::remove_file(&svg_path).ok();
    }

    #[tokio::test]
    async fn out_of_range_temperature_is_rejected() {
        let image_path = write_temp_image("temp.png", b"fake-image-bytes");
        let server = server_with(Arc::new(StubSvgProvider));
        for temperature in [2.5, -0.1, f64::NAN] {
            let error = server
                .image_to_svg(
                    Parameters(ImageToSvgRequest {
                        image_path: image_path.display().to_string(),
                        temperature: Some(temperature),
                        output_path: None,
                    }),
                    CancellationToken::new(),
                )
                .await
                .expect_err("an out-of-range temperature must be rejected");
            assert!(
                error
                    .message
                    .contains("temperature must be between 0 and 2"),
                "unexpected error: {error}"
            );
        }
        std::fs::remove_file(&image_path).ok();
    }

    #[tokio::test]
    async fn missing_source_image_is_rejected() {
        let server = server_with(Arc::new(StubSvgProvider));
        let error = server
            .image_to_svg(
                Parameters(ImageToSvgRequest {
                    image_path: unique_temp_path("missing").display().to_string(),
                    temperature: None,
                    output_path: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect_err("a missing source image must be rejected");
        assert!(
            error.message.contains("could not read source image"),
            "unexpected error: {error}"
        );
    }

    #[tokio::test]
    async fn empty_source_image_is_rejected() {
        let image_path = write_temp_image("empty.png", b"");
        let server = server_with(Arc::new(StubSvgProvider));
        let error = server
            .image_to_svg(
                Parameters(ImageToSvgRequest {
                    image_path: image_path.display().to_string(),
                    temperature: None,
                    output_path: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect_err("an empty source image must be rejected");
        assert!(
            error.message.contains("is empty"),
            "unexpected error: {error}"
        );

        std::fs::remove_file(&image_path).ok();
    }

    #[tokio::test]
    async fn blank_image_path_is_rejected() {
        let server = server_with(Arc::new(StubSvgProvider));
        let error = server
            .image_to_svg(
                Parameters(ImageToSvgRequest {
                    image_path: "   ".to_string(),
                    temperature: None,
                    output_path: None,
                }),
                CancellationToken::new(),
            )
            .await
            .expect_err("a blank image path must be rejected");
        assert!(
            error.message.contains("image_path must not be empty"),
            "unexpected error: {error}"
        );
    }
}
