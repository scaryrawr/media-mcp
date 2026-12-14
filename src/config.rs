#[derive(Clone, Debug)]
pub struct Config {
    pub base_url: String,
    pub api_key: Option<String>,
    pub image_model: Option<String>,
    pub tts_model: Option<String>,
    pub stt_model: Option<String>,
    pub svg_model: Option<String>,
}

impl Config {
    pub fn from_env() -> Self {
        Self {
            base_url: std::env::var("BASE_URL")
                .unwrap_or_else(|_| "http://127.0.0.1:8000/v1".to_string()),
            api_key: std::env::var("API_KEY").ok(),
            image_model: std::env::var("IMAGE_MODEL")
                .ok()
                .filter(|model| !model.trim().is_empty()),
            tts_model: std::env::var("TTS_MODEL")
                .ok()
                .filter(|model| !model.trim().is_empty()),
            stt_model: std::env::var("STT_MODEL")
                .ok()
                .filter(|model| !model.trim().is_empty()),
            svg_model: std::env::var("SVG_MODEL")
                .ok()
                .filter(|model| !model.trim().is_empty()),
        }
    }
}
