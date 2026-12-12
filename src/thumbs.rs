//! Thumbnail loading off the UI thread. Images are downscaled to the size they
//! are drawn at, so a 1280x720 (or 3000x3000 cover) never stays in memory.

use std::io::{Cursor, Read};
use std::sync::mpsc;
use std::time::Duration;

use slint::{Rgba8Pixel, SharedPixelBuffer};

pub type Pixels = SharedPixelBuffer<Rgba8Pixel>;

const MAX_DOWNLOAD: u64 = 10 * 1024 * 1024;

pub struct Request {
    pub key: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
}

/// One worker thread so a long queue does not open a dozen connections at once.
pub fn spawn_worker<F>(on_done: F) -> mpsc::Sender<Request>
where
    F: Fn(String, Option<Pixels>) + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<Request>();
    std::thread::spawn(move || {
        for req in rx {
            let pixels = fetch(&req.url).and_then(|bytes| decode_cover(&bytes, req.width, req.height));
            on_done(req.key, pixels);
        }
    });
    tx
}

fn fetch(url: &str) -> Option<Vec<u8>> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let response = ureq::get(url)
        .set("User-Agent", "Fetch")
        .timeout(Duration::from_secs(15))
        .call()
        .ok()?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_DOWNLOAD)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// Decode and crop-to-fill `width` x `height`, like CSS `object-fit: cover`.
pub fn decode_cover(bytes: &[u8], width: u32, height: u32) -> Option<Pixels> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let rgba = image
        .resize_to_fill(width, height, image::imageops::FilterType::Triangle)
        .to_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_crops_to_requested_size() {
        let source = image::RgbaImage::from_pixel(640, 480, image::Rgba([10, 20, 30, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(source)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let pixels = decode_cover(&png, 192, 108).expect("decodes");
        assert_eq!((pixels.width(), pixels.height()), (192, 108));
        assert!(decode_cover(b"not an image", 192, 108).is_none());
    }
}
