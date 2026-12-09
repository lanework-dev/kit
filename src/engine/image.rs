//! read_image: a picture shrunk for an agent to look at.
//!
//! A screenshot costs an agent about `width * height / 750` tokens, so a
//! 2880 px wide one is mostly spent on pixels it cannot use. This reads a PNG
//! or JPEG, scales it down so its longest side is at most `max_edge` (never
//! up), and encodes it again as small as it will go: JPEG (quality 80) or
//! PNG, whichever is smaller (PNG only when it has transparency).
//!
//! - The file is only read. The copy is returned in memory; `lwk image`
//!   writes it (`crate::image_cmd`), never over the original.
//! - Pure Rust (`image` with the png and jpeg codecs only).
//! - Refused: a file over [`FILE_MAX`], a picture over [`PIXELS_MAX`], and
//!   anything that is not a PNG or a JPEG, all as `invalid`.

use super::types::KitError;
use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader};
use serde::Serialize;
use serde_json::Value;
use std::io::Cursor;
use std::path::Path;

/// The largest file read, in bytes.
pub const FILE_MAX: u64 = 25 * 1024 * 1024;
/// The most pixels decoded (an 8192 x 8192 picture).
pub const PIXELS_MAX: u64 = 8_192 * 8_192;
/// JPEG quality of the copy.
const JPEG_QUALITY: u8 = 80;

/// A picture, shrunk.
#[derive(Debug)]
pub struct Shrunk {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    /// The file extension that goes with `mime`.
    pub extension: &'static str,
    pub width: u32,
    pub height: u32,
    pub original_width: u32,
    pub original_height: u32,
    pub original_bytes: u64,
}

impl Shrunk {
    /// `2880x1800, 412345 bytes -> 1024x640, 85000 bytes (jpeg)`.
    pub fn summary(&self) -> String {
        format!(
            "original {}x{}, {} bytes -> {}x{}, {} bytes ({})",
            self.original_width,
            self.original_height,
            self.original_bytes,
            self.width,
            self.height,
            self.bytes.len(),
            self.extension,
        )
    }
}

/// The answer as the socket and `lwk serve` carry it (an MCP server turns
/// `data` and `mimeType` into an image block).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    mime_type: &'static str,
    data: String,
    width: u32,
    height: u32,
    bytes: usize,
    original_width: u32,
    original_height: u32,
    original_bytes: u64,
    summary: String,
}

/// `file`'s picture, its longest side at most `max_edge`.
pub fn shrink(file: &Path, max_edge: u32) -> Result<Shrunk, KitError> {
    let meta = std::fs::metadata(file)?;
    if meta.len() > FILE_MAX {
        return Err(KitError::invalid(format!(
            "That file is {} bytes; read_image takes {FILE_MAX} at most.",
            meta.len()
        )));
    }
    let original = std::fs::read(file)?;
    let format = match image::guess_format(&original) {
        Ok(format @ (ImageFormat::Png | ImageFormat::Jpeg)) => format,
        _ => return Err(KitError::invalid("That file is not a PNG or JPEG image.")),
    };
    let not_readable =
        |error: image::ImageError| KitError::invalid(format!("That image cannot be read: {error}"));
    let (width, height) = ImageReader::with_format(Cursor::new(&original), format)
        .into_dimensions()
        .map_err(not_readable)?;
    if u64::from(width) * u64::from(height) > PIXELS_MAX {
        return Err(KitError::invalid(format!(
            "That image is {width}x{height}; read_image takes {PIXELS_MAX} pixels at most."
        )));
    }
    let mut picture =
        image::load_from_memory_with_format(&original, format).map_err(not_readable)?;
    let longest = width.max(height);
    if longest > max_edge {
        let scale = f64::from(max_edge) / f64::from(longest);
        let to = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        picture = picture.resize_exact(to(width), to(height), FilterType::Lanczos3);
    }
    let (encoded, mime, extension) = encode(&picture)?;
    // Not scaled, and already smaller than a new copy: the picture as it is.
    let kept = longest <= max_edge && original.len() <= encoded.len();
    let (bytes, mime, extension) = if kept {
        match format {
            ImageFormat::Jpeg => (original.clone(), "image/jpeg", "jpeg"),
            _ => (original.clone(), "image/png", "png"),
        }
    } else {
        (encoded, mime, extension)
    };
    Ok(Shrunk {
        bytes,
        mime,
        extension,
        width: picture.width(),
        height: picture.height(),
        original_width: width,
        original_height: height,
        original_bytes: original.len() as u64,
    })
}

/// `picture` as the smaller of JPEG and PNG; PNG alone when any pixel is
/// not opaque.
fn encode(picture: &DynamicImage) -> Result<(Vec<u8>, &'static str, &'static str), KitError> {
    let failed = |error: image::ImageError| KitError::internal(format!("encoding failed: {error}"));
    let translucent =
        picture.color().has_alpha() && picture.to_rgba8().pixels().any(|pixel| pixel.0[3] != 255);
    let png = |picture: &DynamicImage| -> Result<Vec<u8>, KitError> {
        let mut out = Vec::new();
        let encoder =
            PngEncoder::new_with_quality(&mut out, CompressionType::Default, PngFilter::Adaptive);
        if translucent {
            picture
                .to_rgba8()
                .write_with_encoder(encoder)
                .map_err(failed)?;
        } else {
            picture
                .to_rgb8()
                .write_with_encoder(encoder)
                .map_err(failed)?;
        }
        Ok(out)
    };
    let png = png(picture)?;
    if translucent {
        return Ok((png, "image/png", "png"));
    }
    let mut jpeg = Vec::new();
    picture
        .to_rgb8()
        .write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY))
        .map_err(failed)?;
    Ok(if jpeg.len() < png.len() {
        (jpeg, "image/jpeg", "jpeg")
    } else {
        (png, "image/png", "png")
    })
}

/// read_image's result for `file`: see [`Answer`].
pub fn read_image(file: &Path, max_edge: usize) -> Result<Value, KitError> {
    let shrunk = shrink(file, max_edge as u32)?;
    let answer = Answer {
        mime_type: shrunk.mime,
        data: base64::engine::general_purpose::STANDARD.encode(&shrunk.bytes),
        width: shrunk.width,
        height: shrunk.height,
        bytes: shrunk.bytes.len(),
        original_width: shrunk.original_width,
        original_height: shrunk.original_height,
        original_bytes: shrunk.original_bytes,
        summary: shrunk.summary(),
    };
    serde_json::to_value(answer).map_err(|error| KitError::internal(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn dir(tag: &str) -> std::path::PathBuf {
        let base =
            std::env::temp_dir().join(format!("lwk-test-image-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    /// A noisy picture, so that it does not compress away.
    fn noisy(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            Rgb([(x * 7 + y * 3) as u8, (x ^ y) as u8, (x * y) as u8])
        })
    }

    #[test]
    fn a_big_picture_is_scaled_to_the_longest_edge_and_the_original_is_untouched() {
        let base = dir("scale");
        let file = base.join("big.png");
        noisy(2000, 1000).save(&file).unwrap();
        let before = std::fs::read(&file).unwrap();
        let shrunk = shrink(&file, 1024).unwrap();
        assert_eq!((shrunk.width, shrunk.height), (1024, 512));
        assert_eq!(
            (shrunk.original_width, shrunk.original_height),
            (2000, 1000)
        );
        assert_eq!(shrunk.original_bytes, before.len() as u64);
        assert!(shrunk.bytes.len() < before.len());
        assert!(shrunk.summary().starts_with("original 2000x1000, "));
        let back = image::load_from_memory(&shrunk.bytes).unwrap();
        assert_eq!((back.width(), back.height()), (1024, 512));
        assert_eq!(std::fs::read(&file).unwrap(), before);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_small_picture_is_never_scaled_up() {
        let base = dir("small");
        let file = base.join("small.png");
        noisy(300, 200).save(&file).unwrap();
        let shrunk = shrink(&file, 1024).unwrap();
        assert_eq!((shrunk.width, shrunk.height), (300, 200));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn transparency_stays_png() {
        let base = dir("alpha");
        let file = base.join("alpha.png");
        RgbaImage::from_fn(1500, 100, |x, _| {
            Rgba([200, 10, 10, if x < 700 { 0 } else { 255 }])
        })
        .save(&file)
        .unwrap();
        let shrunk = shrink(&file, 1024).unwrap();
        assert_eq!(shrunk.mime, "image/png");
        let back = image::load_from_memory(&shrunk.bytes).unwrap().to_rgba8();
        assert_eq!(back.get_pixel(0, 0).0[3], 0);
        assert_eq!(back.get_pixel(1023, 0).0[3], 255);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_photo_goes_out_as_jpeg() {
        let base = dir("jpeg");
        let file = base.join("photo.png");
        noisy(1600, 800).save(&file).unwrap();
        let shrunk = shrink(&file, 1024).unwrap();
        assert_eq!(shrunk.mime, "image/jpeg");
        assert_eq!(shrunk.extension, "jpeg");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn what_is_not_a_png_or_jpeg_is_refused() {
        let base = dir("bad");
        let text = base.join("a.png");
        std::fs::write(&text, "not an image").unwrap();
        let error = shrink(&text, 1024).unwrap_err();
        assert_eq!(error.code, super::super::types::KitErrorCode::Invalid);
        assert_eq!(error.message, "That file is not a PNG or JPEG image.");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_answer_carries_the_picture_as_base64() {
        let base = dir("answer");
        let file = base.join("a.png");
        noisy(1200, 600).save(&file).unwrap();
        let answer = read_image(&file, 600).unwrap();
        assert_eq!(answer["width"], 600);
        assert_eq!(answer["height"], 300);
        assert_eq!(answer["originalWidth"], 1200);
        let data = base64::engine::general_purpose::STANDARD
            .decode(answer["data"].as_str().unwrap())
            .unwrap();
        assert_eq!(data.len() as u64, answer["bytes"].as_u64().unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }
}
