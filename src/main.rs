use std::sync::Arc;

use anyhow::Result;
use media_server::MediaServer;
use rmcp::{ServiceExt, transport::stdio};

mod capabilities;
mod config;
mod image_server;
mod media_server;
mod providers;

#[tokio::main]
async fn main() -> Result<()> {
    let config = config::Config::from_env();
    // Without a model the provider can only fail every call, so don't pass
    // one: MediaServer then registers no image tools at all.
    let image = if config.image_model.is_some() {
        Some(
            Arc::new(providers::openai_image::OpenAiImageProvider::new(config))
                as Arc<dyn capabilities::ImageProvider>,
        )
    } else {
        None
    };
    let media_server = MediaServer::new(
        media_server::Providers { image },
        vec![image_server::image_tool_family],
    );
    let service = media_server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
