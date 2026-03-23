use image::{ImageBuffer, Rgba};
use pixel_core::Document;
use pixel_ops::Rgba8;
use std::path::Path;

pub fn render_to_png(
    document: &Document,
    output: &Path,
    scale: u32,
) -> Result<(), image::ImageError> {
    let scale = scale.max(1);
    let composite = document.composite_pixels();
    let mut image = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(
        document.size.width * scale,
        document.size.height * scale,
    );
    for y in 0..document.size.height {
        for x in 0..document.size.width {
            let pixel = composite[y as usize * document.size.width as usize + x as usize];
            for dy in 0..scale {
                for dx in 0..scale {
                    image.put_pixel(
                        x * scale + dx,
                        y * scale + dy,
                        Rgba([pixel.r, pixel.g, pixel.b, pixel.a]),
                    );
                }
            }
        }
    }
    image.save(output)
}

pub fn render_ansi_preview(document: &Document) -> String {
    let composite = document.composite_pixels();
    let width = document.size.width as usize;
    let height = document.size.height as usize;
    let mut output = String::new();

    for y in (0..height).step_by(2) {
        for x in 0..width {
            let top = composite[y * width + x];
            let bottom = if y + 1 < height {
                composite[(y + 1) * width + x]
            } else {
                Rgba8::TRANSPARENT
            };
            output.push_str(&format!(
                "\x1b[38;2;{};{};{}m\x1b[48;2;{};{};{}m▀",
                top.r, top.g, top.b, bottom.r, bottom.g, bottom.b
            ));
        }
        output.push_str("\x1b[0m\n");
    }

    output
}
