use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{ImageFormat, RgbaImage};

pub const ICON_SPECS: [(&str, u32, bool); 4] = [
    ("icon-192.png", 192, false),
    ("icon-512.png", 512, false),
    ("icon-maskable-192.png", 192, true),
    ("icon-maskable-512.png", 512, true),
];

pub const MAX_UPLOAD_BYTES: usize = 5 * 1024 * 1024;

pub fn icons_dir(project_root: &Path) -> PathBuf {
    project_root.join("data").join("pwa_icons")
}

pub fn fallback_icons_dir(project_root: &Path) -> PathBuf {
    project_root.join("frontend").join("dist").join("icons")
}

pub fn icon_filenames() -> impl Iterator<Item = &'static str> {
    ICON_SPECS.iter().map(|(name, _, _)| *name)
}

pub fn has_custom_icon(project_root: &Path) -> bool {
    icons_dir(project_root).join(ICON_SPECS[0].0).exists()
}

pub fn resolve_icon_path(project_root: &Path, filename: &str) -> Option<PathBuf> {
    if !icon_filenames().any(|name| name == filename) {
        return None;
    }
    let custom = icons_dir(project_root).join(filename);
    if custom.exists() {
        return Some(custom);
    }
    let fallback = fallback_icons_dir(project_root).join(filename);
    fallback.exists().then_some(fallback)
}

fn round_aspect(number: f64, key: impl Fn(f64) -> f64) -> u32 {
    let (floor, ceil) = (number.floor(), number.ceil());
    let pick = if key(ceil) < key(floor) { ceil } else { floor };
    (pick as u32).max(1)
}

fn thumbnail_size(width: u32, height: u32, target: u32) -> (u32, u32) {
    if width <= target && height <= target {
        return (width, height);
    }
    let (mut x, mut y) = (target, target);
    let aspect = f64::from(width) / f64::from(height);
    if f64::from(x) / f64::from(y) >= aspect {
        let yf = f64::from(y);
        x = round_aspect(yf * aspect, |n| (aspect - n / yf).abs());
    } else {
        let xf = f64::from(x);
        y = round_aspect(
            xf / aspect,
            |n| {
                if n == 0.0 { 0.0 } else { (aspect - xf / n).abs() }
            },
        );
    }
    (x, y)
}

fn muldiv255(a: u32, b: u32) -> u8 {
    let tmp = a * b + 128;
    (((tmp >> 8) + tmp) >> 8) as u8
}

fn render(source: &RgbaImage, size: u32, maskable: bool) -> RgbaImage {
    let target = if maskable {
        (f64::from(size) * 0.7) as u32
    } else {
        size
    };
    let (width, height) = thumbnail_size(source.width(), source.height(), target);
    let fitted = if (width, height) == source.dimensions() {
        source.clone()
    } else {
        image::imageops::resize(source, width, height, FilterType::Lanczos3)
    };
    let mut canvas = RgbaImage::new(size, size);
    let left = (size.saturating_sub(width)) / 2;
    let top = (size.saturating_sub(height)) / 2;
    for (x, y, pixel) in fitted.enumerate_pixels() {
        let mask = u32::from(pixel[3]);
        let blended = image::Rgba(pixel.0.map(|channel| muldiv255(u32::from(channel), mask)));
        if left + x < size && top + y < size {
            canvas.put_pixel(left + x, top + y, blended);
        }
    }
    canvas
}

pub fn save_icon(project_root: &Path, raw: &[u8]) -> anyhow::Result<()> {
    let source = image::load_from_memory(raw)?.to_rgba8();
    let dir = icons_dir(project_root);
    std::fs::create_dir_all(&dir)?;
    for (filename, size, maskable) in ICON_SPECS {
        let rendered = render(&source, size, maskable);
        let tmp_path = dir.join(format!(".{filename}.tmp"));
        rendered.save_with_format(&tmp_path, ImageFormat::Png)?;
        std::fs::rename(&tmp_path, dir.join(filename))?;
    }
    Ok(())
}
