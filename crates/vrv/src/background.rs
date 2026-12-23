//! Your own picture behind VRV's pages (Settings > Appearance). VRV keeps a
//! copy in its data folder, scaled down to what its window needs, so the
//! picture stays when the original is moved or deleted; Reset removes the
//! copy. Plain Rust: app.rs draws it.

use std::path::{Path, PathBuf};

use slint::{Rgba8Pixel, SharedPixelBuffer};

/// The longest side VRV keeps: a 2560x1440 window shows it pixel for pixel,
/// and it is 15 MB in memory instead of 33 for a 4K one.
pub const MAX_EDGE: u32 = 2560;
/// The pictures VRV reads.
pub const EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];
/// How far the dimming goes (text stays readable on a bright picture).
pub const MAX_DIM: f32 = 0.9;

/// VRV's copy of the picture.
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("background.jpg")
}

fn pixels(img: &image::RgbImage) -> SharedPixelBuffer<Rgba8Pixel> {
    let rgba = image::DynamicImage::ImageRgb8(img.clone()).into_rgba8();
    SharedPixelBuffer::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height())
}

/// A picture by what it is, not by its extension, turned the way it was taken
/// (a phone writes down how it was held).
fn read(bytes: &[u8]) -> image::ImageResult<image::DynamicImage> {
    use image::ImageDecoder;
    let mut d = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?.into_decoder()?;
    let turned = d.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(d)?;
    img.apply_orientation(turned);
    Ok(img)
}

/// Reads the picture at `source` (by what it is, not by its extension),
/// scales it down to MAX_EDGE on its longer side, and saves it as VRV's
/// background. The original isn't touched.
pub fn save(source: &Path, data_dir: &Path) -> Result<SharedPixelBuffer<Rgba8Pixel>, String> {
    let bytes = std::fs::read(source).map_err(|e| format!("Couldn't open the picture: {e}"))?;
    let img = read(&bytes).map_err(|_| "VRV can't read this picture. JPEG, PNG and WebP work.".to_string())?;
    let img = if img.width().max(img.height()) > MAX_EDGE { img.resize(MAX_EDGE, MAX_EDGE, image::imageops::FilterType::Lanczos3) } else { img };
    let rgb = img.into_rgb8();
    if rgb.width() == 0 || rgb.height() == 0 {
        return Err("This picture is empty.".into());
    }
    // Written beside it first, so a failed save leaves the old picture.
    let to = path(data_dir);
    let tmp = to.with_extension("tmp");
    let write = || -> Result<(), String> {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp).map_err(|e| e.to_string())?);
        rgb.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92)).map_err(|e| e.to_string())?;
        std::io::Write::flush(&mut out).map_err(|e| e.to_string())?;
        drop(out);
        std::fs::rename(&tmp, &to).map_err(|e| e.to_string())
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Couldn't save the picture in VRV's folder: {e}")
    })?;
    Ok(pixels(&rgb))
}

/// VRV's copy, for the window (None: there is none, or it can't be read).
pub fn load(data_dir: &Path) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let bytes = std::fs::read(path(data_dir)).ok()?;
    image::load_from_memory(&bytes).ok().map(|i| pixels(&i.into_rgb8()))
}

/// Reset: VRV's copy goes (your own file was never touched).
pub fn remove(data_dir: &Path) {
    let _ = std::fs::remove_file(path(data_dir));
}

/// The dimming as the slider sets it: 0 to MAX_DIM.
pub fn dim(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, MAX_DIM) } else { 0.6 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_is_turned_the_right_way() {
        let mut plain = Vec::new();
        image::RgbImage::from_fn(60, 40, |x, _| image::Rgb(if x < 30 { [255, 0, 0] } else { [0, 0, 255] })).write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut plain, 95)).unwrap();
        // Its Exif says 6: turn it a quarter to the right.
        let exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let head = [&[0xFF, 0xE1][..], &(exif.len() as u16 + 2).to_be_bytes(), exif].concat();
        let img = read(&[&plain[..2], &head, &plain[2..]].concat()).unwrap().into_rgb8();
        assert_eq!((img.width(), img.height()), (40, 60));
        assert!(img.get_pixel(20, 10)[0] > 200 && img.get_pixel(20, 50)[2] > 200);
        assert_eq!(read(&plain).unwrap().width(), 60);
    }

    #[test]
    fn keeps_a_scaled_copy_and_resets() {
        let dir = std::env::temp_dir().join(format!("vrv-background-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A wide picture, bigger than VRV keeps, saved as PNG under a name that says JPEG.
        let big = image::RgbImage::from_fn(2880, 720, |x, y| image::Rgb([(x / 12) as u8, (y / 3) as u8, 120]));
        let source = dir.join("wallpaper.jpg");
        big.save_with_format(&source, image::ImageFormat::Png).unwrap();
        let px = save(&source, &dir).unwrap();
        assert_eq!((px.width(), px.height()), (2560, 640));
        assert!(path(&dir).is_file() && source.is_file());
        assert!(!path(&dir).with_extension("tmp").exists());
        let again = load(&dir).unwrap();
        assert_eq!((again.width(), again.height()), (2560, 640));
        // A small picture stays its size.
        let small = dir.join("small.png");
        image::RgbImage::from_pixel(320, 200, image::Rgb([10, 20, 30])).save(&small).unwrap();
        let px = save(&small, &dir).unwrap();
        assert_eq!((px.width(), px.height()), (320, 200));
        // Not a picture: an error, and the picture before it stays.
        let text = dir.join("notes.png");
        std::fs::write(&text, b"not a picture").unwrap();
        assert!(save(&text, &dir).unwrap_err().contains("can't read"));
        assert_eq!(load(&dir).map(|p| p.width()), Some(320));
        assert!(save(&dir.join("missing.png"), &dir).is_err());
        remove(&dir);
        assert!(load(&dir).is_none() && small.is_file());
        assert_eq!((dim(0.3), dim(5.0), dim(-1.0), dim(f32::NAN)), (0.3, 0.9, 0.0, 0.6));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
