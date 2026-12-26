//! Supplied artwork, resampled once to the exact size it is shown at.

use std::collections::HashMap;

use eframe::egui::{
    self, ColorImage, Context, CornerRadius, Id, Image, Rect, TextureHandle, TextureOptions, Ui,
};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub enum Art {
    /// The original logo: lotus and wordmark, never cropped or redrawn.
    Logo,
    /// The supplied app icon.
    Icon,
    Snowman,
}

impl Art {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Logo => include_bytes!("../../../assets/brand/deskbloom_original_1254.png"),
            Self::Icon => include_bytes!("../../../assets/brand/icons/256.png"),
            Self::Snowman => include_bytes!("../../../assets/winter/snowman.png"),
        }
    }
}

type Cache = HashMap<(Art, [u32; 2]), Option<TextureHandle>>;

pub fn paint(ui: &Ui, art: Art, r: Rect, radius: impl Into<CornerRadius>) {
    let scale = ui.ctx().pixels_per_point();
    let size = [r.width(), r.height()].map(|side| (side * scale).round().max(1.0) as u32);
    if let Some(texture) = texture(ui.ctx(), art, size) {
        Image::from_texture((texture.id(), r.size()))
            .corner_radius(radius)
            .paint_at(ui, r);
    }
}

fn texture(ctx: &Context, art: Art, size: [u32; 2]) -> Option<TextureHandle> {
    let cache = Id::unique("deskbloom-art");
    let known = ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Cache>(cache)
            .get(&(art, size))
            .cloned()
    });
    if let Some(known) = known {
        return known;
    }
    let loaded = resample(art, size)
        .map(|image| ctx.load_texture("deskbloom-art", image, TextureOptions::LINEAR));
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Cache>(cache)
            .insert((art, size), loaded.clone());
    });
    loaded
}

fn resample(art: Art, [width, height]: [u32; 2]) -> Option<ColorImage> {
    let mut source = image::load_from_memory(art.bytes()).ok()?.into_rgba8();
    // Scale with premultiplied alpha so that clear pixels do not darken edges.
    for pixel in source.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel.0 = egui::Color32::from_rgba_unmultiplied(r, g, b, a).to_array();
    }
    let filter = image::imageops::FilterType::Lanczos3;
    let scaled = image::imageops::resize(&source, width, height, filter);
    Some(ColorImage::from_rgba_premultiplied(
        [width as usize, height as usize],
        &scaled,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplied_artwork_loads_at_any_size() {
        for art in [Art::Logo, Art::Icon, Art::Snowman] {
            for size in [[27, 27], [144, 184], [600, 600]] {
                let image = resample(art, size).expect("artwork decodes");
                assert_eq!(image.resolution(), size.map(|side| side as usize));
            }
        }
    }
}
