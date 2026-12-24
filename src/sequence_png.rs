//! Incremental previews for small, flat sequence diagrams. The renderer emits
//! participants and lifelines before messages. Only the leading title may
//! change independently, and only when its painted rows are disjoint.
use super::{Error, encode_pixmap, parse_svg, tiny_skia, usvg};
use std::cell::{Cell, RefCell};

struct Frame {
    wrapper: String,
    body: String,
    title: String,
    title_rows: usize,
    pixels: tiny_skia::Pixmap,
}

thread_local! {
    static SEEN: Cell<bool> = const { Cell::new(false) };
    static FRAME: RefCell<Option<Frame>> = const { RefCell::new(None) };
}

impl Frame {
    fn new(wrapper: &str, body: &str, size: usvg::Size) -> Option<Self> {
        let base = parse_svg(&format!("{wrapper}{body}</g></svg>")).ok()?;
        if base.size() != size || base.root().children().is_empty() {
            return None;
        }
        let dims = size.to_int_size();
        // Use actual absolute stroke bounds, not a guessed label height.
        // Reserve two extra rows on either side for antialiasing.
        let top = base.root().abs_layer_bounding_box().top().floor() as usize;
        let title_rows = top.saturating_sub(2).min(dims.height() as usize);
        let mut pixels = tiny_skia::Pixmap::new(dims.width(), dims.height())?;
        pixels.fill(tiny_skia::Color::WHITE);
        resvg::render(
            &base,
            tiny_skia::Transform::identity(),
            &mut pixels.as_mut(),
        );
        Some(Self {
            wrapper: wrapper.into(),
            body: body.into(),
            title: String::new(),
            title_rows,
            pixels,
        })
    }

    fn update_title(&mut self, title: &str) -> Option<()> {
        if self.title == title {
            return Some(());
        }
        let layer = if title.is_empty() {
            None
        } else {
            let tree = parse_svg(&format!("{}{title}</g></svg>", self.wrapper)).ok()?;
            let dims = tree.size().to_int_size();
            if dims.width() != self.pixels.width()
                || dims.height() != self.pixels.height()
                || tree.root().abs_layer_bounding_box().bottom().ceil() + 2.0
                    > self.title_rows as f32
            {
                // Keep the previous frame intact; the full renderer preserves
                // paint order when the title may overlap the body.
                return None;
            }
            Some(tree)
        };
        let end = self.title_rows * self.pixels.width() as usize * 4;
        self.pixels.data_mut()[..end].fill(255);
        if let Some(tree) = layer {
            resvg::render(
                &tree,
                tiny_skia::Transform::identity(),
                &mut self.pixels.as_mut(),
            );
        }
        self.title = title.to_owned();
        Some(())
    }
}

// Only split at a direct child of the single, non-compositing wrapper.
// Reject global styles, images, references, effects and nonempty definitions:
// a later element must not be able to change an earlier element's appearance.
fn split_prefix(svg: &str, boundary: usize) -> Option<(&str, &str, &str)> {
    let doc = usvg::roxmltree::Document::parse(svg).ok()?;
    let root = doc.root_element();
    let mut children = root.children().filter(|n| n.is_element());
    let defs = children.next()?;
    let group = children.next()?;
    if !root.has_tag_name("svg")
        || root.attribute("data-diagram-type") != Some("SEQUENCE")
        || !defs.has_tag_name("defs")
        || defs.has_children()
        || !group.has_tag_name("g")
        || children.next().is_some()
        || group
            .attributes()
            .any(|a| !matches!(a.name(), "font-family" | "lengthAdjust"))
        || root.attributes().any(|a| {
            !matches!(
                a.name(),
                "contentStyleType"
                    | "data-diagram-type"
                    | "height"
                    | "width"
                    | "preserveAspectRatio"
                    | "style"
                    | "version"
                    | "viewBox"
                    | "zoomAndPan"
            )
        })
        || root.attribute("style")?.split(';').any(|s| {
            !s.is_empty()
                && !s.starts_with("width:")
                && !s.starts_with("height:")
                && s != "background:#FFFFFF"
        })
    {
        return None;
    }
    for node in group.descendants().filter(|n| n.is_element()) {
        if !matches!(
            node.tag_name().name(),
            "g" | "title"
                | "text"
                | "path"
                | "rect"
                | "polygon"
                | "ellipse"
                | "line"
                | "circle"
                | "polyline"
        ) || node.attributes().any(|a| {
            a.value().contains("url(")
                || matches!(a.name(), "href" | "mask" | "clip-path" | "filter")
        }) {
            return None;
        }
    }
    let child = group.first_element_child()?;
    let first = child.range().start;
    let title_end = if child.has_tag_name("g") && child.attribute("class") == Some("title") {
        child.range().end
    } else {
        first
    };
    group
        .children()
        .any(|n| {
            n.is_element()
                && n.range().start == boundary
                && n.has_tag_name("g")
                && n.attribute("class") == Some("message")
                && title_end < boundary
        })
        .then(|| {
            (
                &svg[..first],
                &svg[first..title_end],
                &svg[title_end..boundary],
            )
        })
}

pub(super) fn render(svg: &str) -> Option<Result<Vec<u8>, Error>> {
    if svg.len() > 64 * 1024
        || !svg.split('>').next().is_some_and(|s| {
            s.contains("data-diagram-type=\"SEQUENCE\"") && s.contains("background:#FFFFFF;")
        })
    {
        return None;
    }
    let boundary = svg.find("<g class=\"message\"")?;
    // One-off CLI renders and the first probe do not retain a bitmap. Once
    // warm, build the first business frame without requiring two equal edits.
    if !SEEN.replace(true) {
        return None;
    }
    let (wrapper, title, body) = split_prefix(svg, boundary)?;
    let messages = parse_svg(&format!("{wrapper}{}", &svg[boundary..])).ok()?;
    let size = messages.size().to_int_size();
    let (w, h) = (size.width(), size.height());
    if w.max(h) > 65535 || u64::from(w) * u64::from(h) > 256 * 1024 {
        return None;
    }
    let identity = tiny_skia::Transform::identity();
    let mut pixels = FRAME.with(|slot| {
        let mut frame = slot.borrow_mut();
        if let Some(saved) = &mut *frame
            && saved.wrapper == wrapper
            && saved.body == body
        {
            saved.update_title(title)?;
            return Some(saved.pixels.clone());
        }
        let mut next = Frame::new(wrapper, body, messages.size())?;
        next.update_title(title)?;
        let pixels = next.pixels.clone();
        *frame = Some(next);
        Some(pixels)
    })?;
    // Draw onto an exact copy, not a separate transparent overlay: source-over
    // rounding and antialiasing at intersecting lines must match the full pass.
    resvg::render(&messages, identity, &mut pixels.as_mut());
    Some(encode_pixmap(&pixels, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Format, rasterize};

    fn svg(source: &str) -> String {
        String::from_utf8(crate::render(source, Format::Svg).unwrap()).unwrap()
    }

    #[test]
    fn incremental_frames_match_full_raster_with_changed_messages_and_fonts() {
        let input = include_str!("../examples/sequence.puml");
        assert!(render(&svg(input)).is_none());
        for source in [
            input.to_owned(),
            input.replace("@startuml", "@startuml\nskinparam defaultFontName Courier"),
            input.replace("订单查询", "用户登录"),
            input.to_owned(),
        ] {
            let first = svg(&source);
            assert_eq!(render(&first).unwrap().unwrap(), rasterize(&first).unwrap());
            let changed = svg(&source.replace("#1024", "#2048"));
            let png = render(&changed).unwrap().unwrap();
            assert_eq!(png, rasterize(&changed).unwrap());
            assert_ne!(png, rasterize(&first).unwrap());
        }
    }

    #[test]
    fn edited_title_reuses_body_but_overlaps_fall_back_without_corruption() {
        SEEN.set(true);
        let src = include_str!("../examples/sequence.puml");
        let first = svg(src);
        let original = render(&first).unwrap().unwrap();
        let ptr = || FRAME.with(|c| c.borrow().as_ref().unwrap().pixels.data().as_ptr());
        let body = ptr();
        for label in ["用户登录", "A", "订单查询 #1098", "订单查询"] {
            let s = svg(&src.replace("订单查询", label));
            let png = render(&s).unwrap().unwrap();
            assert_eq!(body, ptr());
            assert_eq!(png, rasterize(&s).unwrap());
        }
        let doc = usvg::roxmltree::Document::parse(&first).unwrap();
        let y = doc
            .descendants()
            .find(|n| n.has_tag_name("text"))
            .unwrap()
            .attribute("y")
            .unwrap();
        let overlap = first.replacen(&format!(" y=\"{y}\""), " y=\"100\"", 1);
        assert!(render(&overlap).is_none());
        assert_eq!(render(&first).unwrap().unwrap(), original);
    }

    #[test]
    fn composite_and_unbounded_frames_use_full_renderer() {
        let s = svg(include_str!("../examples/sequence.puml"));
        let doc = usvg::roxmltree::Document::parse(&s).unwrap();
        let height = doc.root_element().attribute("height").unwrap();
        for other in [
            s.replace("#FFFFFF;", "transparent;"),
            s.replace("<defs/>", "<defs><style>text{fill:red}</style></defs>"),
            s.replacen("<g ", "<g opacity=\"0.5\" ", 1),
            s.replace("</svg>", "<g/></svg>"),
            s.replace(height, "9000px"),
        ] {
            assert!(render(&other).is_none());
            assert!(render(&other).is_none());
        }
    }
}
