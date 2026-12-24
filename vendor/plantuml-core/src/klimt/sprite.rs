//! Pixel sprites (`sprite $name [WxH/depth] { ... }`) and how a label draws them.
//!
//! Only the grey-level form is decoded, which is what PlantUML's stdlib (and C4-PlantUML in
//! particular) uses. A sprite is drawn as one PNG image, as Java does.

use super::color::HColor;
use super::drawing::ugraphic::{UGraphic, UShape};
use super::font::Dimension;
use std::{cell::RefCell, collections::VecDeque, rc::Rc, sync::Arc};

/// One pixel of a sprite: a grey level, 0 being transparent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pixel(u8);

#[cfg(test)]
impl Pixel {
    fn is_transparent(self) -> bool {
        self.0 == 0
    }
}

/// A sprite definition (`Sprite`), as a grid of grey levels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sprite {
    name: String,
    width: usize,
    height: usize,
    pixels: Arc<[Pixel]>,
}

struct Bitmap {
    width: usize,
    pixels: Arc<[Pixel]>,
    rgb: [u8; 3],
    png: Rc<Vec<u8>>,
}

thread_local! {
    static BITMAPS: RefCell<VecDeque<Bitmap>> = const { RefCell::new(VecDeque::new()) };
}

impl Sprite {
    /// Decodes `sprite $name [WxH/depth] { ... }`: one hex digit per pixel when the depth is 16.
    pub fn new(
        name: &str,
        rows: &[String],
        width: usize,
        height: usize,
        depth: usize,
    ) -> Option<Self> {
        Self::from_rows(name, rows.iter().map(String::as_str), width, height, depth)
    }

    pub(crate) fn from_rows<'a>(
        name: &str,
        rows: impl Iterator<Item = &'a str>,
        width: usize,
        height: usize,
        depth: usize,
    ) -> Option<Self> {
        let count = width.checked_mul(height)?;
        if count == 0 || depth != 16 {
            return None;
        }
        let mut pixels = Vec::with_capacity(count.min(16384));
        for row in rows {
            let row = row.trim();
            if row.is_empty() {
                continue;
            }
            for c in row.chars() {
                let level = c.to_digit(16)? as u8;
                if pixels.len() < count {
                    pixels.push(Pixel(level * 17));
                }
            }
        }
        if pixels.len() < count {
            return None;
        }
        Some(Self {
            name: name.to_string(),
            width,
            height,
            pixels: pixels.into(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Size of the sprite in points: one pixel is one point.
    pub fn dimension(&self) -> Dimension {
        Dimension::new(self.width as f64, self.height as f64)
    }

    #[cfg(test)]
    fn level(&self, x: usize, y: usize) -> Pixel {
        self.pixels[y * self.width + x]
    }

    fn bitmap(&self, rgb: [u8; 3]) -> Rc<Vec<u8>> {
        // Names are scoped to each diagram. Width and the complete pixel slice
        // also imply the height. Never keep large, user-defined images here.
        let cacheable = self.pixels.len() <= 16384;
        if cacheable {
            let hit = BITMAPS.with(|cache| {
                cache
                    .borrow()
                    .iter()
                    .rev()
                    .find(|b| {
                        b.width == self.width
                            && b.rgb == rgb
                            && (Arc::ptr_eq(&b.pixels, &self.pixels) || b.pixels == self.pixels)
                    })
                    .map(|b| b.png.clone())
            });
            if let Some(png) = hit {
                return png;
            }
        }
        let mut rgba = Vec::with_capacity(self.pixels.len() * 4);
        for pixel in self.pixels.iter() {
            rgba.extend([rgb[0], rgb[1], rgb[2], pixel.0]);
        }
        let png = Rc::new(super::png::encode_rgba(
            self.width as u32,
            self.height as u32,
            &rgba,
        ));
        if cacheable {
            BITMAPS.with(|cache| {
                let mut cache = cache.borrow_mut();
                if cache.len() == 32 {
                    cache.pop_front();
                }
                cache.push_back(Bitmap {
                    width: self.width,
                    pixels: self.pixels.clone(),
                    rgb,
                    png: png.clone(),
                });
            });
        }
        png
    }

    /// Draws the sprite as one PNG bitmap in the current colour, grey levels being the opacity
    /// (`SpriteMonochrome.toUImage`).
    pub fn draw(&self, ug: &UGraphic) {
        // Measurement needs just the bounds, not a full PNG per pass.
        if ug.is_finding_limits() {
            ug.draw(UShape::Image(
                self.width as f64,
                self.height as f64,
                Default::default(),
            ));
            return;
        }
        let color = ug.color().rgba();
        ug.draw(UShape::Image(
            self.width as f64,
            self.height as f64,
            self.bitmap([color.r, color.g, color.b]),
        ));
    }
}

/// Registry of sprites defined by the diagram, looked up by `<$name>` in a label.
pub type SpriteRegistry = std::collections::HashMap<String, std::rc::Rc<Sprite>>;

/// Colour used for a sprite pixel; kept as a helper so the grey level can be honoured later.
pub fn pixel_color(base: &HColor, _level: Pixel) -> HColor {
    base.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<String> {
        vec![
            "0F00".to_string(),
            "FF00".to_string(),
            "0F00".to_string(),
            "0000".to_string(),
        ]
    }

    #[test]
    fn decodes_hex_rows() {
        let sprite = Sprite::new("s", &rows(), 4, 4, 16).expect("sprite");
        assert_eq!(sprite.name(), "s");
        assert_eq!(sprite.dimension(), Dimension::new(4.0, 4.0));
        assert!(sprite.level(0, 0).is_transparent());
        assert!(!sprite.level(1, 0).is_transparent());
        assert!(!sprite.level(0, 1).is_transparent());
    }

    #[test]
    fn bitmap_cache_uses_shape_content_and_color_not_name() {
        let s = Sprite::new("s", &rows(), 4, 4, 16).unwrap();
        let png = s.bitmap([0; 3]);
        let copy = Sprite::new("other", &rows(), 4, 4, 16).unwrap();
        assert!(Rc::ptr_eq(&png, &copy.bitmap([0; 3])));
        assert_ne!(png, s.bitmap([255; 3]));
        assert_ne!(
            png,
            Sprite::new("s", &rows(), 8, 2, 16).unwrap().bitmap([0; 3])
        );
        let mut changed = rows();
        changed[0] = "FFFF".into();
        assert_ne!(
            png,
            Sprite::new("s", &changed, 4, 4, 16).unwrap().bitmap([0; 3])
        );
        assert!(Sprite::new("s", &rows(), usize::MAX, 4, 16).is_none());
    }

    #[test]
    fn rejects_what_it_cannot_decode() {
        assert!(Sprite::new("s", &rows(), 4, 4, 8).is_none());
        assert!(Sprite::new("s", &rows(), 0, 4, 16).is_none());
        assert!(Sprite::new("s", &["0Z".to_string()], 2, 1, 16).is_none());
        assert!(Sprite::new("s", &["00".to_string()], 4, 1, 16).is_none());
    }
}
