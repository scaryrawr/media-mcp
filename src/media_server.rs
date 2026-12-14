//! MCP tool surface for media capabilities.
//!
//! [`MediaServer`] is the single MCP handler: it holds the injected
//! [`Providers`], assembles the tool router from the [`ToolFamily`]
//! functions it was constructed with, and provides the plumbing shared by
//! all families — cancellation, MCP error mapping, and small string/path
//! helpers. Families never live here: each media type owns its tools in a
//! sibling module (image tools in [`crate::image_server`], speech tools in
//! [`crate::tts_server`], transcription tools in [`crate::stt_server`], SVG
//! tools in [`crate::svg_server`]) and contributes them as a family function,
//! so adding media support never grows this file.

use std::sync::Arc;

use crate::capabilities::{ImageProvider, MediaError, SttProvider, SvgProvider, TtsProvider};
use rmcp::{
    ErrorData as McpError,
    handler::server::router::tool::{ToolRoute, ToolRouter},
    tool_handler,
};
use tokio_util::sync::CancellationToken;

/// Injected media capabilities. `MediaServer` hosts the MCP tool surface and
/// delegates all media work to these providers; it holds no backend-specific
/// configuration of its own.
#[derive(Clone)]
pub struct Providers {
    pub image: Option<Arc<dyn ImageProvider>>,
    pub tts: Option<Arc<dyn TtsProvider>>,
    pub stt: Option<Arc<dyn SttProvider>>,
    pub svg: Option<Arc<dyn SvgProvider>>,
}

impl std::fmt::Debug for Providers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Providers")
            .field(
                "image",
                &self.image.as_ref().map(|provider| provider.name()),
            )
            .field("tts", &self.tts.as_ref().map(|provider| provider.name()))
            .field("stt", &self.stt.as_ref().map(|provider| provider.name()))
            .field("svg", &self.svg.as_ref().map(|provider| provider.name()))
            .finish()
    }
}

/// Contributes the MCP tool routes for one media family (images, TTS, STT,
/// and SVG today; video, ... tomorrow). A family inspects the [`Providers`]
/// and returns its routes — or none at all when its provider is not
/// configured, so an unconfigured family is simply never advertised.
pub type ToolFamily = fn(&Providers) -> Vec<ToolRoute<MediaServer>>;

#[derive(Clone)]
pub struct MediaServer {
    /// Crate-visible so tool-family modules (e.g. `image_server`) can reach
    /// the providers they dispatch to.
    pub(crate) providers: Providers,
    families: Vec<ToolFamily>,
}

impl std::fmt::Debug for MediaServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaServer")
            .field("providers", &self.providers)
            .field("families", &self.families.len())
            .finish()
    }
}

impl MediaServer {
    pub fn new(providers: Providers, families: Vec<ToolFamily>) -> Self {
        Self {
            providers,
            families,
        }
    }

    /// Build this server's tool surface by asking every registered family
    /// for its routes. Families self-activate — they return no routes when
    /// their provider is missing — so a server without any configured
    /// providers advertises no tools instead of tools that would always
    /// fail at call time.
    fn tool_router(&self) -> ToolRouter<Self> {
        let mut router = ToolRouter::new();
        for family in &self.families {
            for route in family(&self.providers) {
                router.add_route(route);
            }
        }
        router
    }
}

#[tool_handler(router = self.tool_router())]
impl rmcp::ServerHandler for MediaServer {}

/// Await a provider call, dropping it if the client cancels the MCP request.
/// Dropping the future closes the in-flight HTTP request, so this server stops
/// waiting on upstream work (the backend may still finish it on its side).
pub(crate) async fn run_cancellable<T, F>(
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

pub(crate) fn to_mcp_error(error: MediaError) -> McpError {
    match error {
        MediaError::InvalidRequest(message) | MediaError::Unsupported(message) => {
            McpError::invalid_params(message, None)
        }
        MediaError::Configuration(message) | MediaError::Upstream(message) => {
            McpError::internal_error(message, None)
        }
    }
}

pub(crate) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

pub(crate) fn expand_tilde(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var("HOME")
            .map(|home| format!("{home}/{rest}"))
            .unwrap_or_else(|_| path.to_string()),
        None => path.to_string(),
    }
}
