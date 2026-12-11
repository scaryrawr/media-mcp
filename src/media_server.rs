use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::capabilities::{
    EditImageParams, GenerateImageParams, GeneratedImage, ImageProvider, MediaError, SourceImage,
};
use rmcp::{
    ErrorData as McpError, handler::server::router::tool::ToolRouter,
    handler::server::wrapper::Parameters, schemars, tool, tool_handler,
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct GenerateImageRequest {
    #[schemars(
        description = "Text prompt describing the image to generate. Be specific: subject, setting, style, and mood."
    )]
    pub prompt: String,
    #[schemars(
        description = "Output dimensions as WIDTHxHEIGHT, e.g. 1024x1024 (square), 1024x1792 (portrait), 1792x1024 (landscape). Defaults to 1024x1024."
    )]
    pub size: Option<String>,
    #[schemars(description = "Number of images to generate (1-4). Defaults to 1.")]
    pub n: Option<u32>,
    #[schemars(
        description = "Absolute file path to save the generated image(s) to. When several images are generated, index suffixes (_1, _2, ...) are appended. Defaults to a file in the system temporary directory."
    )]
    pub output_path: Option<String>,
}

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct EditImageRequest {
    #[schemars(
        description = "Editing instructions. State what must change and explicitly preserve important subject details such as pose, clothing, crop, camera angle, and text."
    )]
    pub prompt: String,
    #[schemars(
        description = "Absolute paths to one or more source image files (.png, .jpg, .jpeg, .webp). The prompt applies across all inputs; source files are never modified."
    )]
    pub images: Vec<String>,
    #[schemars(
        description = "Output dimensions as WIDTHxHEIGHT. Omit to keep the source image's dimensions."
    )]
    pub size: Option<String>,
    #[schemars(description = "Number of edited images to produce (1-4). Defaults to 1.")]
    pub n: Option<u32>,
    #[schemars(
        description = "Absolute file path to save the edited image(s) to. When several images are produced, index suffixes (_1, _2, ...) are appended. Defaults to a file in the system temporary directory."
    )]
    pub output_path: Option<String>,
}

/// Injected media capabilities. `MediaServer` hosts the MCP tool surface and
/// delegates all media work to these providers; it holds no backend-specific
/// configuration of its own.
#[derive(Clone)]
pub struct Providers {
    pub image: Option<Arc<dyn ImageProvider>>,
}

impl std::fmt::Debug for Providers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Providers")
            .field(
                "image",
                &self.image.as_ref().map(|provider| provider.name()),
            )
            .finish()
    }
}

#[derive(Clone)]
pub struct MediaServer {
    providers: Providers,
}

impl std::fmt::Debug for MediaServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaServer")
            .field("providers", &self.providers)
            .finish()
    }
}

impl MediaServer {
    pub fn new(providers: Providers) -> Self {
        Self { providers }
    }

    #[tool(
        description = "Generate image(s) from a text prompt using the configured image provider. \
                       Saves each image to a local file and returns their absolute paths. \
                       Use edit_image to modify existing images."
    )]
    pub async fn generate_image(
        &self,
        Parameters(request): Parameters<GenerateImageRequest>,
        cancellation: CancellationToken,
    ) -> Result<String, McpError> {
        let provider = self.image_provider()?;
        let count = validate_count(request.n)?;
        let size = non_empty(request.size.as_deref()).unwrap_or("1024x1024");

        let images = run_cancellable(
            &cancellation,
            provider.generate(GenerateImageParams {
                prompt: request.prompt,
                size: Some(size.to_string()),
                n: count,
            }),
            "image generation",
        )
        .await?;
        let paths = save_images(&images, request.output_path.as_deref())?;

        result_json(provider.name(), Some(size), &paths)
    }

    #[tool(
        description = "Edit one or more existing images with a text prompt using the configured image provider. \
                       Provide absolute paths to source image files (.png, .jpg, .jpeg, .webp); the prompt applies \
                       across all inputs. Saves the result to a local file and returns its absolute path."
    )]
    pub async fn edit_image(
        &self,
        Parameters(request): Parameters<EditImageRequest>,
        cancellation: CancellationToken,
    ) -> Result<String, McpError> {
        let provider = self.image_provider()?;
        if request.images.is_empty() {
            return Err(McpError::invalid_params(
                "at least one source image is required",
                None,
            ));
        }
        let count = validate_count(request.n)?;

        let mut sources = Vec::with_capacity(request.images.len());
        for path in &request.images {
            sources.push(read_source_image(path)?);
        }
        let size = non_empty(request.size.as_deref()).map(str::to_string);

        let images = run_cancellable(
            &cancellation,
            provider.edit(EditImageParams {
                prompt: request.prompt,
                sources,
                size: size.clone(),
                n: count,
            }),
            "image editing",
        )
        .await?;
        let paths = save_images(&images, request.output_path.as_deref())?;

        result_json(provider.name(), size.as_deref(), &paths)
    }
}

impl MediaServer {
    /// Build this server's tool surface. Image tools are registered only when
    /// an image provider is configured, so a server without one advertises no
    /// tools instead of tools that would always fail at call time.
    fn tool_router(&self) -> ToolRouter<Self> {
        let mut router = ToolRouter::new();
        if self.providers.image.is_some() {
            router = router
                .with_route((Self::generate_image_tool_attr(), Self::generate_image))
                .with_route((Self::edit_image_tool_attr(), Self::edit_image));
        }
        router
    }

    fn image_provider(&self) -> Result<&dyn ImageProvider, McpError> {
        self.providers
            .image
            .as_deref()
            .ok_or_else(|| McpError::internal_error("no image provider configured", None))
    }
}

#[tool_handler(router = self.tool_router())]
impl rmcp::ServerHandler for MediaServer {}

/// Await a provider call, dropping it if the client cancels the MCP request.
/// Dropping the future closes the in-flight HTTP request, so this server stops
/// waiting on upstream work (the backend may still finish it on its side).
async fn run_cancellable<T, F>(
    cancellation: &CancellationToken,
    call: F,
    operation: &str,
) -> Result<T, McpError>
where
    F: std::future::Future<Output = Result<T, MediaError>>,
{
    tokio::select! {
        result = call => result.map_err(to_mcp_error),
        _ = cancellation.cancelled() => Err(McpError::invalid_request(
            format!("{operation} cancelled by client"),
            None,
        )),
    }
}

fn to_mcp_error(error: MediaError) -> McpError {
    match error {
        MediaError::InvalidRequest(message) | MediaError::Unsupported(message) => {
            McpError::invalid_params(message, None)
        }
        MediaError::Configuration(message) | MediaError::Upstream(message) => {
            McpError::internal_error(message, None)
        }
    }
}

fn result_json(provider: &str, size: Option<&str>, paths: &[String]) -> Result<String, McpError> {
    let output = serde_json::json!({
        "provider": provider,
        "size": size,
        "images": paths,
    });

    serde_json::to_string_pretty(&output).map_err(|e| McpError::internal_error(e.to_string(), None))
}

/// Write each generated image to disk, returning absolute paths. When more
/// than one image is written, index suffixes (`_1`, `_2`, ...) are appended
/// to the file stem.
fn save_images(
    images: &[GeneratedImage],
    output_path: Option<&str>,
) -> Result<Vec<String>, McpError> {
    let default_mime = images
        .first()
        .map(|image| image.mime_type.as_str())
        .unwrap_or("image/png");
    let base = resolve_output_path(output_path, default_mime);
    if let Some(parent) = base.parent() {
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

    let mut paths = Vec::with_capacity(images.len());
    for (index, image) in images.iter().enumerate() {
        let path = output_for_index(&base, index, images.len());
        std::fs::write(&path, &image.bytes).map_err(|e| {
            McpError::internal_error(
                format!("could not write image to `{}`: {e}", path.display()),
                None,
            )
        })?;
        let written = std::fs::canonicalize(&path).unwrap_or(path);
        paths.push(written.display().to_string());
    }
    Ok(paths)
}

fn resolve_output_path(output_path: Option<&str>, mime_type: &str) -> PathBuf {
    if let Some(path) = non_empty(output_path) {
        return PathBuf::from(expand_tilde(path));
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    let extension = match mime_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "png",
    };
    std::env::temp_dir().join(format!("media-mcp-{nanos}.{extension}"))
}

fn output_for_index(output: &Path, index: usize, count: usize) -> PathBuf {
    if count <= 1 {
        return output.to_path_buf();
    }
    let stem = output
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("image");
    let extension = output
        .extension()
        .and_then(OsStr::to_str)
        .map(|extension| format!(".{extension}"))
        .unwrap_or_else(|| ".png".to_string());
    output.with_file_name(format!("{stem}_{}{extension}", index + 1))
}

fn read_source_image(path: &str) -> Result<SourceImage, McpError> {
    let path = expand_tilde(path);
    let bytes = std::fs::read(&path).map_err(|e| {
        McpError::invalid_params(format!("could not read source image `{path}`: {e}"), None)
    })?;
    Ok(SourceImage {
        bytes,
        mime_type: mime_type_for_path(&path).to_string(),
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
        _ => "image/png",
    }
}

fn expand_tilde(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var("HOME")
            .map(|home| format!("{home}/{rest}"))
            .unwrap_or_else(|_| path.to_string()),
        None => path.to_string(),
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn validate_count(n: Option<u32>) -> Result<u32, McpError> {
    match n.unwrap_or(1) {
        count @ 1..=4 => Ok(count),
        other => Err(McpError::invalid_params(
            format!("n must be between 1 and 4, got {other}"),
            None,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::ServerHandler;

    struct StubImageProvider;

    #[async_trait::async_trait]
    impl ImageProvider for StubImageProvider {
        fn name(&self) -> &str {
            "stub"
        }

        async fn generate(
            &self,
            _: GenerateImageParams,
        ) -> Result<Vec<GeneratedImage>, MediaError> {
            unreachable!("tests only inspect the tool surface")
        }

        async fn edit(&self, _: EditImageParams) -> Result<Vec<GeneratedImage>, MediaError> {
            unreachable!("tests only inspect the tool surface")
        }
    }

    #[test]
    fn image_tools_are_registered_when_a_provider_is_configured() {
        let server = MediaServer::new(Providers {
            image: Some(Arc::new(StubImageProvider)),
        });
        assert!(server.get_tool("generate_image").is_some());
        assert!(server.get_tool("edit_image").is_some());
    }

    #[test]
    fn image_tools_are_not_registered_without_a_provider() {
        let server = MediaServer::new(Providers { image: None });
        assert!(server.get_tool("generate_image").is_none());
        assert!(server.get_tool("edit_image").is_none());
    }
}
