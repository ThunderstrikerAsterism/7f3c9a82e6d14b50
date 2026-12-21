use resvg::{tiny_skia, usvg};
use std::{error::Error, fs, path::Path};

const SIZES: [u32; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];
const WINDOW_SIZE: u32 = 48;

pub fn generate(svg: &str, out: &Path) -> Result<(), Box<dyn Error>> {
    let tree = usvg::Tree::from_data(&fs::read(svg)?, &usvg::Options::default())?;
    if tree.size().width() != tree.size().height() {
        return Err("Asterism icon source must have a square canvas".into());
    }
    let mut ico = vec![0, 0, 1, 0];
    ico.extend_from_slice(&(SIZES.len() as u16).to_le_bytes());
    let mut offset: u32 = (6 + 16 * SIZES.len()).try_into()?;
    let mut frames = Vec::with_capacity(SIZES.len());
    for size in SIZES {
        let mut canvas = tiny_skia::Pixmap::new(size, size).ok_or("icon canvas allocation failed")?;
        let scale = size as f32 / tree.size().width();
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut canvas.as_mut());
        let png = canvas.encode_png()?;
        if size == WINDOW_SIZE {
            fs::write(out.join("Asterism-Window-Icon.png"), &png)?;
        }
        let length: u32 = png.len().try_into()?;
        // ICO stores 256 as zero in the two one-byte size fields.
        ico.extend_from_slice(&[size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend_from_slice(&length.to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset = offset.checked_add(length).ok_or("icon frame offset overflow")?;
        frames.push(png);
    }
    for frame in frames {
        ico.extend_from_slice(&frame);
    }
    fs::write(out.join("Asterism.ico"), ico)?;
    Ok(())
}
