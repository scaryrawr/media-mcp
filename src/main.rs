use std::sync::Arc;

use anyhow::Result;
use media_server::MediaServer;
use rmcp::{ServiceExt, transport::stdio};

mod capabilities;
mod config;
mod image_server;
mod media_server;
mod providers;
mod stt_server;
mod svg_server;
mod tts_server;

#[tokio::main]
async fn main() -> Result<()> {
    // Per-developer settings (.env, gitignored; see .env.example) fill in
    // variables the server was started without. dotenvy never overwrites a
    // variable already set in the real environment, so exports always win.
    let _ = dotenvy::from_filename(".env");
    let config = config::Config::from_env();
    // Without a model the provider can only fail every call, so don't pass
    // one: MediaServer then registers no tools for that family at all.
    let image = if config.image_model.is_some() {
        Some(Arc::new(providers::openai_image::OpenAiImageProvider::new(
            config.clone(),
        )) as Arc<dyn capabilities::ImageProvider>)
    } else {
        None
    };
    let stt = if config.stt_model.is_some() {
        Some(Arc::new(providers::openai_stt::OpenAiSttProvider::new(
            config.clone(),
        )) as Arc<dyn capabilities::SttProvider>)
    } else {
        None
    };
    let svg = if config.svg_model.is_some() {
        Some(Arc::new(providers::openai_svg::OpenAiSvgProvider::new(
            config.clone(),
        )) as Arc<dyn capabilities::SvgProvider>)
    } else {
        None
    };
    let tts = if config.tts_model.is_some() {
        Some(
            Arc::new(providers::openai_tts::OpenAiTtsProvider::new(config))
                as Arc<dyn capabilities::TtsProvider>,
        )
    } else {
        None
    };
    let media_server = MediaServer::new(
        media_server::Providers {
            image,
            tts,
            stt,
            svg,
        },
        vec![
            image_server::image_tool_family,
            tts_server::tts_tool_family,
            stt_server::stt_tool_family,
            svg_server::svg_tool_family,
        ],
    );
    let service = media_server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
