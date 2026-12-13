//! Derive a small, non-persistent preview from the exact revision in the message.
//! Do not put these bytes in the message payload, model prompt, database, or backup.
use agent_storage::Store;
use anyhow::Result;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, codecs::jpeg::JpegEncoder, imageops};
use std::io::Cursor;
use tokio::sync::Semaphore;

const EDGE: u32 = 288;
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 16_777_216;
const MEMORY: u64 = 72 * 1024 * 1024;
static DECODERS: Semaphore = Semaphore::const_new(1);

pub async fn read(db: Store, id: String, version: i64) -> Result<Option<Vec<u8>>> {
    // Reserve before fetching the original. Several phones may open a long thread at once.
    let permit = DECODERS.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let file = db.content(&id, Some(version))?;
        if !file.document.mime.starts_with("image/") {
            return Ok(None);
        }
        Ok(reduce(&file.data))
    })
    .await?
}

fn reduce(input: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(input))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if !(1..=MAX_PIXELS).contains(&pixels) || decoder.total_bytes() > MEMORY {
        return None;
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let decoded = DynamicImage::from_decoder(decoder).ok()?;
    let mut small = if width.max(height) > EDGE {
        decoded.thumbnail(EDGE, EDGE)
    } else {
        decoded
    };
    small.apply_orientation(orientation);
    // White background for transparent charts. Encode only pixels, dropping EXIF metadata.
    let mut background =
        image::RgbaImage::from_pixel(small.width(), small.height(), image::Rgba([255; 4]));
    imageops::overlay(&mut background, &small, 0, 0);
    let rgb = DynamicImage::ImageRgba8(background).into_rgb8();
    let mut output = Vec::new();
    JpegEncoder::new_with_quality(&mut output, 82)
        .encode_image(&rgb)
        .ok()?;
    (output.len() <= 128 * 1024).then_some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, ImageFormat};
    fn fixture(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(width, height)
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn keeps_aspect_ratio_and_flattens_transparent_background() {
        let result = reduce(&fixture(576, 192, ImageFormat::Png)).unwrap();
        let decoded = image::load_from_memory_with_format(&result, ImageFormat::Jpeg).unwrap();
        assert_eq!(decoded.dimensions(), (EDGE, 96));
        assert!(decoded.to_rgb8().get_pixel(20, 20)[0] > 248);
    }

    #[test]
    fn tiny_photos_are_not_upscaled() {
        for format in [
            ImageFormat::Png,
            ImageFormat::Gif,
            ImageFormat::WebP,
            ImageFormat::Jpeg,
        ] {
            let result = reduce(&fixture(7, 15, format)).unwrap();
            assert_eq!(
                image::load_from_memory(&result).unwrap().dimensions(),
                (7, 15)
            );
        }
    }

    #[test]
    fn skips_corrupt_and_out_of_bounds_input() {
        assert!(reduce(b"no photo").is_none());
        assert!(reduce(&fixture(MAX_SIDE + 1, 1, ImageFormat::Png)).is_none());
        let mut broken = fixture(32, 32, ImageFormat::Png);
        broken.truncate(23);
        assert!(reduce(&broken).is_none());
    }
}
