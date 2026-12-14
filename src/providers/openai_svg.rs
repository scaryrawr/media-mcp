//! Image-to-SVG provider for OpenAI-compatible chat endpoints serving
//! vision-language models trained to redraw images as SVG (e.g. Baidu's
//! Unlimited-SVG behind vLLM).
//!
//! Conversion is a chat completion: the source image travels as a base64
//! `image_url` part next to the model's fixed inference prompt, and the
//! completion text carries the SVG. The model's expected input shape is part
//! of the backend contract, so the provider prepares the image the way the
//! reference inference pipeline does — EXIF orientation applied, transparency
//! composited onto white (so alpha does not turn black), the long edge
//! rescaled to 2048 px, and the result centered on a gray 2048×2048 canvas —
//! then posts it to `/chat/completions`.
//!
//! The completion text is scanned for the first complete `<svg>...</svg>`
//! element and validated as XML before being returned; a generation that
//! rambles or truncates fails loudly instead of saving broken markup.

use async_trait::async_trait;
use base64::Engine as _;
use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb, RgbaImage};
use serde_json::{Value, json};

use crate::capabilities::{GeneratedSvg, ImageToSvgParams, MediaError, SourceImage, SvgProvider};
use crate::config::Config;

/// The model's trained inference prompt: its chat template expects the image
/// followed by exactly this text. It is not caller-configurable.
const INFERENCE_PROMPT: &str = "<image> SVG:";

/// Output cap matching the reference inference recipe — complex SVGs run
/// well past 10k tokens.
const MAX_OUTPUT_TOKENS: u32 = 30_000;

/// The reference pipeline centers the image on a gray 2048×2048 canvas.
const CANVAS_SIZE: u32 = 2048;
const CANVAS_COLOR: Rgb<u8> = Rgb([127, 127, 127]);

pub struct OpenAiSvgProvider {
    config: Config,
    http: reqwest::Client,
}

impl OpenAiSvgProvider {
    pub fn new(config: Config) -> Self {
        // No client timeout: tracing a complex image can generate tens of
        // thousands of tokens and take a very long time, and callers apply
        // their own bounds.
        let http = reqwest::Client::new();
        Self { config, http }
    }

    fn svg_model(&self) -> Result<&str, MediaError> {
        self.config.svg_model.as_deref().ok_or_else(|| {
            MediaError::Configuration(
                "no SVG model configured; set the SVG_MODEL environment variable".to_string(),
            )
        })
    }
}

#[async_trait]
impl SvgProvider for OpenAiSvgProvider {
    fn name(&self) -> &str {
        "openai"
    }

    async fn image_to_svg(&self, params: ImageToSvgParams) -> Result<GeneratedSvg, MediaError> {
        let model = self.svg_model()?;
        // The provider re-encodes the source into the model's expected input
        // shape, so the caller's MIME type is only a hint and is not used.
        let SourceImage { bytes, .. } = params.image;
        let png = prepare_image(&bytes)?;

        let body = json!({
            "model": model,
            "messages": [{
                "role": "user",
                "content": [
                    {
                        "type": "image_url",
                        "image_url": {
                            "url": format!(
                                "data:image/png;base64,{}",
                                base64::engine::general_purpose::STANDARD.encode(&png)
                            ),
                        },
                    },
                    {"type": "text", "text": INFERENCE_PROMPT},
                ],
            }],
            "temperature": params.temperature.unwrap_or(0.0),
            "max_tokens": MAX_OUTPUT_TOKENS,
        });

        let url = format!(
            "{}/{}",
            self.config.base_url.trim_end_matches('/'),
            "chat/completions"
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
            .map_err(|e| MediaError::Upstream(format!("chat API request to {url} failed: {e}")))?;
        let status = response.status();
        let payload = response
            .text()
            .await
            .map_err(|e| MediaError::Upstream(format!("failed to read chat API response: {e}")))?;
        if !status.is_success() {
            return Err(MediaError::Upstream(format!(
                "chat API failed ({status}): {payload}"
            )));
        }

        let parsed: Value = serde_json::from_str(&payload)
            .map_err(|e| MediaError::Upstream(format!("chat API returned invalid JSON: {e}")))?;
        // A success status can still carry a JSON error envelope instead of a
        // completion; detect it before treating the body as one. Servers
        // differ in the envelope: OpenAI-compatible ones use `error.message`,
        // FastAPI-based ones (e.g. omlx) use `detail`.
        let completion = match completion_content(&parsed) {
            Some(completion) => completion,
            None => {
                let message = parsed
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .or_else(|| parsed.get("detail").and_then(Value::as_str));
                return Err(match message {
                    Some(message) => {
                        MediaError::Upstream(format!("error from chat API: {message}"))
                    }
                    None => MediaError::Upstream(format!(
                        "chat API response did not contain a completion: {}",
                        preview(&payload)
                    )),
                });
            }
        };

        let svg = extract_svg(&completion).ok_or_else(|| {
            MediaError::Upstream(format!(
                "the model did not produce a complete <svg>...</svg> element; \
                 output started with: {}",
                preview(&completion)
            ))
        })?;
        roxmltree::Document::parse(svg)
            .map_err(|e| MediaError::Upstream(format!("the model produced malformed SVG: {e}")))?;

        Ok(GeneratedSvg {
            svg: svg.to_string(),
        })
    }
}

/// Pull the completion text out of a chat completion response. Most
/// OpenAI-compatible servers return `choices[0].message.content` as a string;
/// a few return it as an array of content parts, so their text pieces are
/// joined. An empty completion counts as no completion.
fn completion_content(parsed: &Value) -> Option<String> {
    let content = parsed.pointer("/choices/0/message/content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => return None,
    };
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

/// The first complete `<svg>...</svg>` element in the completion text — the
/// counterpart of the reference pipeline's `<svg\b.*?</svg>` (DOTALL) scan:
/// the opening tag must end at a word boundary (so `<svgfoo` does not match),
/// and the first closing tag after it ends the element.
fn extract_svg(text: &str) -> Option<&str> {
    let start = find_open_tag(text)?;
    let close = "</svg>";
    let end = start + text[start..].find(close)? + close.len();
    Some(&text[start..end])
}

fn find_open_tag(text: &str) -> Option<usize> {
    let open = "<svg";
    let mut from = 0;
    while let Some(found) = text[from..].find(open) {
        let start = from + found;
        let after = start + open.len();
        // The `\b` in the reference regex: the next character must not
        // continue the tag name.
        let boundary = text[after..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if boundary {
            return Some(start);
        }
        from = after;
    }
    None
}

/// A bounded, single-line view of model output for error messages: full
/// generations run to tens of thousands of tokens, and an MCP error is not
/// the place to dump them.
fn preview(text: &str) -> String {
    const LIMIT: usize = 160;
    let mut preview: String = text
        .chars()
        .take(LIMIT + 1)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if preview.chars().count() > LIMIT {
        preview.pop();
        preview.push('…');
    }
    preview
}

/// Prepare the source image the way the reference inference pipeline does:
/// apply the EXIF orientation, composite transparency onto white (so alpha
/// does not turn black), rescale the long edge to [`CANVAS_SIZE`] pixels —
/// upscaling small images and shrinking large ones alike — and center the
/// result on a gray [`CANVAS_SIZE`]×[`CANVAS_SIZE`] canvas. The model was
/// trained on exactly this input shape.
fn prepare_image(bytes: &[u8]) -> Result<Vec<u8>, MediaError> {
    let image = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| {
            MediaError::InvalidRequest(format!("could not identify the source image: {e}"))
        })?
        .decode()
        .map_err(|e| {
            MediaError::InvalidRequest(format!("could not decode the source image: {e}"))
        })?;
    let image = apply_exif_orientation(image, bytes);
    let flat = flatten_onto_white(&image);
    let (width, height) = (flat.width(), flat.height());
    if width == 0 || height == 0 {
        return Err(MediaError::InvalidRequest(
            "the source image has zero dimensions".to_string(),
        ));
    }

    // Fit the long edge to the canvas, preserving the aspect ratio.
    let scale = CANVAS_SIZE as f64 / f64::from(width.max(height));
    let fitted_width = scale_to_canvas(f64::from(width) * scale);
    let fitted_height = scale_to_canvas(f64::from(height) * scale);
    // CatmullRom is the image crate's bicubic-family filter; the reference
    // pipeline resizes with PIL's BICUBIC.
    let fitted = image::imageops::resize(
        &flat,
        fitted_width,
        fitted_height,
        image::imageops::FilterType::CatmullRom,
    );

    let mut canvas = ImageBuffer::from_pixel(CANVAS_SIZE, CANVAS_SIZE, CANVAS_COLOR);
    image::imageops::overlay(
        &mut canvas,
        &fitted,
        i64::from((CANVAS_SIZE - fitted_width) / 2),
        i64::from((CANVAS_SIZE - fitted_height) / 2),
    );

    let mut png = Vec::new();
    DynamicImage::ImageRgb8(canvas)
        .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| MediaError::Upstream(format!("could not encode the prepared image: {e}")))?;
    Ok(png)
}

fn scale_to_canvas(scaled: f64) -> u32 {
    (scaled.round() as u32).clamp(1, CANVAS_SIZE)
}

/// Composite every pixel onto white so transparent regions trace on a white
/// background instead of turning black.
fn flatten_onto_white(image: &DynamicImage) -> image::RgbImage {
    let rgba = image.to_rgba8();
    let mut flat = image::RgbImage::new(rgba.width(), rgba.height());
    for (pixel, source) in flat.pixels_mut().zip(rgba.pixels()) {
        let [r, g, b, a] = source.0;
        pixel.0 = [
            over_onto_white(r, a),
            over_onto_white(g, a),
            over_onto_white(b, a),
        ];
    }
    flat
}

/// Source-over blend of one channel onto white: fully transparent stays
/// white, fully opaque stays the channel value.
fn over_onto_white(channel: u8, alpha: u8) -> u8 {
    let alpha = u16::from(alpha);
    let value = u16::from(channel) * alpha + 255 * (255 - alpha);
    ((value + 127) / 255) as u8
}

/// Apply the EXIF orientation tag so photos shot in portrait or landscape
/// orientations trace upright. Images without (or with unreadable) EXIF pass
/// through unchanged.
fn apply_exif_orientation(image: DynamicImage, bytes: &[u8]) -> DynamicImage {
    let Some(orientation) = exif_orientation(bytes) else {
        return image;
    };
    // The image crate's transforms preserve the input's pixel type;
    // DynamicImage exposes Rgba<u8>, so the oriented result is wrapped back
    // into one.
    DynamicImage::ImageRgba8(orient(image.to_rgba8(), orientation))
}

/// Apply one EXIF orientation value. The mapping mirrors PIL's
/// `ImageOps.exif_transpose` (values 2–8), expressed with the image crate's
/// flips and quarter turns; the diagonal flips (5, 7) compose from a flip
/// plus a quarter turn. Unknown values leave the image untouched.
fn orient(image: RgbaImage, orientation: u32) -> RgbaImage {
    match orientation {
        2 => image::imageops::flip_horizontal(&image),
        3 => image::imageops::rotate180(&image),
        4 => image::imageops::flip_vertical(&image),
        5 => image::imageops::rotate90(&image::imageops::flip_vertical(&image)),
        6 => image::imageops::rotate90(&image),
        7 => image::imageops::rotate90(&image::imageops::flip_horizontal(&image)),
        8 => image::imageops::rotate270(&image),
        _ => image,
    }
}

fn exif_orientation(bytes: &[u8]) -> Option<u32> {
    let mut cursor = std::io::Cursor::new(bytes);
    let exif = exif::Reader::new().read_from_container(&mut cursor).ok()?;
    let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?;
    field.value.get_uint(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(image: DynamicImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("encode PNG");
        bytes
    }

    fn decode_png(bytes: &[u8]) -> image::RgbImage {
        image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .expect("PNG is guessable")
            .decode()
            .expect("PNG decodes")
            .to_rgb8()
    }

    #[test]
    fn prepared_images_are_2048_square_with_transparency_on_white() {
        // A fully transparent 4×4 image: flattened onto white it is pure
        // white, and upscaling it to fill the canvas leaves no gray padding.
        let transparent = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([255, 0, 0, 0]),
        ));
        let png = prepare_image(&png_bytes(transparent)).expect("prepare transparent image");
        let prepared = decode_png(&png);
        assert_eq!((prepared.width(), prepared.height()), (2048, 2048));
        for x in [0, 1024, 2047] {
            for y in [0, 1024, 2047] {
                assert_eq!(prepared.get_pixel(x, y).0, [255, 255, 255]);
            }
        }
    }

    #[test]
    fn the_long_edge_fills_the_canvas_and_the_rest_is_gray() {
        // 4096×1024 shrinks to 2048×512 and centers vertically: rows
        // 768..1279 carry the image, everything else is the gray canvas.
        let wide = DynamicImage::ImageRgb8(ImageBuffer::from_pixel(4096, 1024, Rgb([0, 0, 255])));
        let png = prepare_image(&png_bytes(wide)).expect("prepare wide image");
        let prepared = decode_png(&png);
        assert_eq!((prepared.width(), prepared.height()), (2048, 2048));
        assert_eq!(prepared.get_pixel(0, 0).0, [127, 127, 127]);
        assert_eq!(prepared.get_pixel(1024, 767).0, [127, 127, 127]);
        assert_eq!(prepared.get_pixel(1024, 768).0, [0, 0, 255]);
        assert_eq!(prepared.get_pixel(1024, 1279).0, [0, 0, 255]);
        assert_eq!(prepared.get_pixel(1024, 1280).0, [127, 127, 127]);
    }

    #[test]
    fn orientation_values_map_onto_the_expected_transforms() {
        // Red on the left, blue on the right.
        let mut pixels = RgbaImage::new(2, 1);
        pixels.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        pixels.put_pixel(1, 0, image::Rgba([0, 0, 255, 255]));

        // 3: a half turn swaps left and right.
        let half = orient(pixels.clone(), 3);
        assert_eq!(half.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(half.get_pixel(1, 0).0, [255, 0, 0, 255]);

        // 6: a quarter turn stands the image up, red on top.
        let quarter = orient(pixels.clone(), 6);
        assert_eq!((quarter.width(), quarter.height()), (1, 2));
        assert_eq!(quarter.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(quarter.get_pixel(0, 1).0, [0, 0, 255, 255]);

        // 2: a horizontal mirror swaps the columns.
        let mirrored = orient(pixels, 2);
        assert_eq!(mirrored.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(mirrored.get_pixel(1, 0).0, [255, 0, 0, 255]);
    }

    /// A minimal little-endian TIFF carrying one IFD entry: Orientation
    /// (0x0112) = 6. Pins the EXIF read path end to end.
    #[test]
    fn exif_orientation_is_read_from_a_tiff_container() {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0"); // little-endian TIFF header
        tiff.extend_from_slice(&8u32.to_le_bytes()); // first IFD at offset 8
        tiff.extend_from_slice(&1u16.to_le_bytes()); // one directory entry
        tiff.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation tag
        tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        tiff.extend_from_slice(&1u32.to_le_bytes()); // one value
        tiff.extend_from_slice(&6u32.to_le_bytes()); // value 6, padded to 4 bytes
        tiff.extend_from_slice(&0u32.to_le_bytes()); // no next IFD

        assert_eq!(exif_orientation(&tiff), Some(6));
    }

    #[test]
    fn the_first_complete_svg_element_is_extracted() {
        let text = "Here you go:\n<svg xmlns=\"http://www.w3.org/2000/svg\">\n<path d=\"M0 0h1\"/>\n</svg>\nAll done!";
        assert_eq!(
            extract_svg(text),
            Some("<svg xmlns=\"http://www.w3.org/2000/svg\">\n<path d=\"M0 0h1\"/>\n</svg>")
        );
    }

    #[test]
    fn truncated_or_missing_svgs_are_not_extracted() {
        // No element at all.
        assert_eq!(extract_svg("I cannot draw that image."), None);
        // An opening tag whose generation truncated before its closing tag.
        assert_eq!(extract_svg("<svg viewBox=\"0 0 1 1\">"), None);
        // A longer tag name does not start an element (the reference's `\b`).
        assert_eq!(extract_svg("<svgfoo></svg>"), None);
    }
}
