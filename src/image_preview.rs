use crate::i18n::tr;
use anyhow::{Context, Result, ensure};
use gpui::RenderImage;
use image::{DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use resvg::{tiny_skia, usvg};
use std::{
    io::Cursor,
    path::Path,
    sync::{Arc, OnceLock},
};

const MAX_EDGE: u32 = 2048;
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;

pub struct ImagePreview {
    pub image: Arc<RenderImage>,
    pub dimensions: (u32, u32),
    pub deleted: bool,
}

pub fn supported(name: &str) -> bool {
    let extension = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    extension.eq_ignore_ascii_case("svg")
        || ImageFormat::from_extension(extension).is_some_and(|format| format.reading_enabled())
}

impl ImagePreview {
    pub fn decode(name: &str, data: &[u8], deleted: bool) -> Result<Self> {
        let path = Path::new(name);
        let (mut pixels, dimensions) = if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("svg"))
        {
            render_svg(data)?
        } else {
            let format = ImageFormat::from_path(path)?;
            let decoder = ImageReader::with_format(Cursor::new(data), format).into_decoder()?;
            let (w, h) = decoder.dimensions();
            ensure!(
                u64::from(w) * u64::from(h) <= 40_000_000
                    && decoder.total_bytes() <= 192 * 1024 * 1024,
                tr!(
                    "The decoded image exceeds the size limit",
                    "画像の展開サイズが上限を超えています"
                )
            );
            let mut image = DynamicImage::from_decoder(decoder)?;
            if w.max(h) > MAX_EDGE {
                image = image.thumbnail(MAX_EDGE, MAX_EDGE);
            }
            (image.into_rgba8(), (w, h))
        };
        for pixel in pixels.pixels_mut() {
            pixel.0.swap(0, 2); // GPUI textures use BGRA.
        }
        Ok(Self {
            image: Arc::new(RenderImage::new([Frame::new(pixels)])),
            dimensions,
            deleted,
        })
    }
}

fn render_svg(data: &[u8]) -> Result<(RgbaImage, (u32, u32))> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let options = usvg::Options {
        fontdb: FONTS
            .get_or_init(|| {
                let mut fonts = usvg::fontdb::Database::new();
                fonts.load_system_fonts();
                Arc::new(fonts)
            })
            .clone(),
        image_href_resolver: usvg::ImageHrefResolver {
            // A Git blob has no filesystem base for external references.
            resolve_string: Box::new(|_, _| None),
            ..Default::default()
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(std::str::from_utf8(data)?, &options)?;
    let size = tree.size();
    let scale = (MAX_EDGE as f32 / size.width().max(size.height())).min(1.);
    let w = (size.width() * scale).round().max(1.) as u32;
    let h = (size.height() * scale).round().max(1.) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(w, h)
        .context(tr!("Invalid SVG dimensions", "SVG のサイズが無効です"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let pixels = RgbaImage::from_fn(w, h, |x, y| {
        let pixel = pixmap.pixels()[(y * w + x) as usize].demultiply();
        image::Rgba([pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()])
    });
    let original = size.to_int_size();
    Ok((pixels, (original.width(), original.height())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raster_and_svg_previews_keep_dimensions_and_pixel_channels() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 255])))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="2"><rect width="3" height="2" fill="red"/></svg>"#;
        for (name, data) in [
            ("sample.PNG", png.get_ref().as_slice()),
            ("sample.svg", svg.as_slice()),
        ] {
            assert!(supported(name));
            let preview = ImagePreview::decode(name, data, false).unwrap();
            assert_eq!(preview.dimensions, (3, 2));
            assert_eq!(&preview.image.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
        }
        assert!(ImagePreview::decode("bad.png", b"broken", false).is_err());
        assert!(!supported("notes.md"));
    }
}
