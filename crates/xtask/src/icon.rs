//! `cargo xtask icon`: renders the app icon (the blue hexagon mark with the
//! white chevron, same geometry and colours as ui/brand/vrv-reborn-logo.svg)
//! into ui/brand/vrv.ico (16-256 px: exe, Explorer, taskbar pins) and
//! ui/brand/icon-256.png (the window icon the Slint UI embeds).
use std::io::Cursor;

use image::ExtendedColorType;
use image::codecs::ico::{IcoEncoder, IcoFrame};
use tiny_skia::{Color, FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, Point, Shader, SpreadMode, Transform};

use crate::util::app_dir;
use crate::{Args, Result};

// SVG geometry (viewBox units): hexagon 140 x 160, chevron inside.
const HEX: [(f32, f32); 6] = [(70.0, 0.0), (140.0, 40.0), (140.0, 120.0), (70.0, 160.0), (0.0, 120.0), (0.0, 40.0)];
const CHEV: [(f32, f32); 6] = [(28.0, 76.0), (70.0, 98.0), (112.0, 76.0), (112.0, 106.0), (70.0, 128.0), (28.0, 106.0)];
const TOP: (u8, u8, u8) = (0x6F, 0xD3, 0xFF);
const BOTTOM: (u8, u8, u8) = (0x2F, 0x8B, 0xFF);
const SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

/// Straight (not premultiplied) RGBA pixels of the mark at `size` x `size`.
fn render(size: u32) -> Result<Vec<u8>> {
    let s = size as f32;
    let mut pix = Pixmap::new(size, size).ok_or("pixmap")?;
    // Fit the 140 x 160 hexagon into the square with a 4% margin.
    let margin = 0.04 * s;
    let scale = (s - 2.0 * margin) / 160.0;
    let (ox, oy) = ((s - 140.0 * scale) / 2.0, (s - 160.0 * scale) / 2.0);
    let path = |poly: &[(f32, f32)]| {
        let mut pb = PathBuilder::new();
        for (i, (x, y)) in poly.iter().enumerate() {
            let (px, py) = (ox + x * scale, oy + y * scale);
            if i == 0 { pb.move_to(px, py) } else { pb.line_to(px, py) }
        }
        pb.close();
        pb.finish()
    };
    // Linear gradient along the SVG's (0,0) -> (0.4,1) bounding-box direction:
    // t = (0.4 * nx + ny) / 1.16 with nx, ny the position inside the box.
    let (a, b) = (0.4 / (140.0 * scale), 1.0 / (160.0 * scale));
    let k = 1.16 / (a * a + b * b);
    let shader = LinearGradient::new(
        Point::from_xy(ox, oy),
        Point::from_xy(ox + a * k, oy + b * k),
        vec![
            GradientStop::new(0.0, Color::from_rgba8(TOP.0, TOP.1, TOP.2, 255)),
            GradientStop::new(1.0, Color::from_rgba8(BOTTOM.0, BOTTOM.1, BOTTOM.2, 255)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .ok_or("gradient")?;
    let mut paint = Paint { shader, anti_alias: true, ..Default::default() };
    pix.fill_path(&path(&HEX).ok_or("hexagon")?, &paint, FillRule::Winding, Transform::identity(), None);
    paint.shader = Shader::SolidColor(Color::WHITE);
    pix.fill_path(&path(&CHEV).ok_or("chevron")?, &paint, FillRule::Winding, Transform::identity(), None);
    // Pixmap stores premultiplied colour; files want straight alpha.
    Ok(pix.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect())
}

pub fn run(_args: &Args) -> Result {
    let brand = app_dir().join(r"ui\brand");
    let mut frames = Vec::new();
    for size in SIZES {
        let rgba = render(size)?;
        if size == 256 {
            image::save_buffer(brand.join("icon-256.png"), &rgba, size, size, ExtendedColorType::Rgba8).map_err(|e| e.to_string())?;
        }
        frames.push(IcoFrame::as_png(&rgba, size, size, ExtendedColorType::Rgba8).map_err(|e| e.to_string())?);
    }
    let mut ico = Cursor::new(Vec::new());
    IcoEncoder::new(&mut ico).encode_images(&frames).map_err(|e| e.to_string())?;
    std::fs::write(brand.join("vrv.ico"), ico.into_inner()).map_err(|e| e.to_string())?;
    eprintln!("wrote {}\\vrv.ico ({} sizes) and icon-256.png", brand.display(), SIZES.len());
    Ok(())
}
