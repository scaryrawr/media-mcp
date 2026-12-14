//! Media capability traits injected into the media server.
//!
//! This layer is deliberately MCP-agnostic: providers exchange plain bytes
//! and neutral parameters, own their backend configuration, and surface
//! problems as [`MediaError`], which the tool boundary maps onto MCP errors.

use async_trait::async_trait;

/// Errors raised by media capabilities, mapped to MCP errors at the tool boundary.
#[derive(Debug)]
pub enum MediaError {
    /// The caller's request was invalid (maps to MCP `invalid_params`).
    InvalidRequest(String),
    /// The capability cannot perform this operation (maps to MCP `invalid_params`).
    #[expect(
        dead_code,
        reason = "reserved for providers that cannot perform a specific operation, e.g. a model without selective-edit support"
    )]
    Unsupported(String),
    /// Required configuration is missing (maps to MCP `internal_error`).
    Configuration(String),
    /// The upstream media API failed (maps to MCP `internal_error`).
    Upstream(String),
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MediaError::InvalidRequest(message)
            | MediaError::Unsupported(message)
            | MediaError::Configuration(message)
            | MediaError::Upstream(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for MediaError {}

/// A source image handed to a capability as raw bytes with a MIME type.
#[derive(Debug, Clone)]
pub struct SourceImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

/// An image produced by a capability.
#[derive(Debug, Clone)]
pub struct GeneratedImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

/// Parameters for text-to-image generation.
#[derive(Debug, Clone)]
pub struct GenerateImageParams {
    pub prompt: String,
    pub size: Option<String>,
    pub n: u32,
}

/// Parameters for editing one or more source images.
#[derive(Debug, Clone)]
pub struct EditImageParams {
    pub prompt: String,
    pub sources: Vec<SourceImage>,
    pub size: Option<String>,
    pub n: u32,
}

/// An injectable image generation/editing capability (for example an
/// OpenAI-compatible image endpoint). Implementations own their configuration,
/// model selection, and transport details.
#[async_trait]
pub trait ImageProvider: Send + Sync {
    /// Short identifier used in status reports and tool results (e.g. `omlx`).
    fn name(&self) -> &str;

    /// Generate one or more images from a text prompt.
    async fn generate(
        &self,
        params: GenerateImageParams,
    ) -> Result<Vec<GeneratedImage>, MediaError>;

    /// Edit one or more source images according to a text prompt.
    async fn edit(&self, params: EditImageParams) -> Result<Vec<GeneratedImage>, MediaError>;
}

/// An audio clip produced by a capability.
#[derive(Debug, Clone)]
pub struct GeneratedAudio {
    pub bytes: Vec<u8>,
    pub mime_type: String,
}

/// A reference audio clip for voice cloning, paired with the transcript of
/// what is spoken in it. The two are only meaningful together — without the
/// transcript the backend cannot align the clip to the voice it clones — so
/// they travel as one unit instead of two independent options.
#[derive(Debug, Clone)]
pub struct ReferenceAudio {
    pub bytes: Vec<u8>,
    pub transcript: String,
}

/// Parameters for text-to-speech synthesis.
#[derive(Debug, Clone)]
pub struct SpeechParams {
    pub text: String,
    pub voice: Option<String>,
    pub instructions: Option<String>,
    /// Voice-cloning reference. Providers without cloning support simply
    /// ignore it.
    pub reference_audio: Option<ReferenceAudio>,
}

/// An injectable text-to-speech capability (for example an OpenAI-compatible
/// speech endpoint). Implementations own their configuration, model selection,
/// and transport details.
#[async_trait]
pub trait TtsProvider: Send + Sync {
    /// Short identifier used in status reports and tool results (e.g. `omlx`).
    fn name(&self) -> &str;

    /// Synthesize one audio clip from text.
    async fn speak(&self, params: SpeechParams) -> Result<GeneratedAudio, MediaError>;
}

/// An audio or video source handed to a transcription capability as raw bytes
/// with the original file name. Backends pick their decoder from the file
/// name's extension — video containers are routed through ffmpeg so the
/// audio track is extracted before transcription.
#[derive(Debug, Clone)]
pub struct SourceAudio {
    pub bytes: Vec<u8>,
    pub file_name: String,
}

/// One piece of a transcript: a timed span (when the backend reports timing)
/// or a speaker turn (when it reports speakers), carrying the text spoken in
/// it. Which fields are filled in is up to the backend and its model.
#[derive(Debug, Clone)]
pub struct TranscriptSegment {
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub speaker: Option<String>,
    pub text: String,
}

/// The result of transcribing audio: the full text plus whatever structure
/// the backend could provide — detected language, audio duration, and timed
/// or speaker-attributed segments.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub text: String,
    pub language: Option<String>,
    pub duration: Option<f64>,
    pub segments: Vec<TranscriptSegment>,
}

/// Parameters for speech-to-text transcription.
#[derive(Debug, Clone)]
pub struct TranscribeParams {
    pub audio: SourceAudio,
    /// Language hint for the recording; `None` lets the backend detect it.
    pub language: Option<String>,
    /// Optional text to bias recognition toward specific vocabulary,
    /// spellings, or style; backends without a biasing hook ignore it.
    pub prompt: Option<String>,
}

/// An injectable speech-to-text capability (for example an OpenAI-compatible
/// transcription endpoint). Implementations own their configuration, model
/// selection, and transport details.
#[async_trait]
pub trait SttProvider: Send + Sync {
    /// Short identifier used in status reports and tool results (e.g. `omlx`).
    fn name(&self) -> &str;

    /// Transcribe one audio (or video) source into text.
    async fn transcribe(&self, params: TranscribeParams) -> Result<Transcript, MediaError>;
}

/// An SVG produced by a capability: validated markup, ready to save or render.
#[derive(Debug, Clone)]
pub struct GeneratedSvg {
    pub svg: String,
}

/// Parameters for image-to-SVG conversion.
#[derive(Debug, Clone)]
pub struct ImageToSvgParams {
    /// The image to trace. Providers prepare it for their model's expected
    /// input shape before inference.
    pub image: SourceImage,
    /// Sampling temperature; `None` means greedy (deterministic) output.
    pub temperature: Option<f64>,
}

/// An injectable image-to-SVG capability (for example an OpenAI-compatible
/// chat backend serving a vision-language model trained to redraw images as
/// SVG, such as Unlimited-SVG). Implementations own their configuration,
/// model selection, input preparation, and transport details.
#[async_trait]
pub trait SvgProvider: Send + Sync {
    /// Short identifier used in status reports and tool results (e.g. `openai`).
    fn name(&self) -> &str;

    /// Trace one source image into SVG markup.
    async fn image_to_svg(&self, params: ImageToSvgParams) -> Result<GeneratedSvg, MediaError>;
}
