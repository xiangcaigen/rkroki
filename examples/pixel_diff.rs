//! Read JSON triples [baseline, candidate, reference] of local SVG paths from stdin.
//! Render each onto the same white canvas without stretching or upscaling it.
use resvg::{tiny_skia, usvg};
use std::{fs, io};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut opt = usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    for line in io::stdin().lines() {
        let paths: [String; 3] = serde_json::from_str(&line?)?;
        let mut trees = Vec::with_capacity(3);
        for path in paths {
            trees.push(usvg::Tree::from_data(&fs::read(path)?, &opt)?);
        }
        let w = trees.iter().map(|t| t.size().width()).fold(1., f32::max);
        let h = trees.iter().map(|t| t.size().height()).fold(1., f32::max);
        let scale = (1024.0 / w.max(h)).min(1.);
        let render = |tree: &usvg::Tree| {
            let mut canvas =
                tiny_skia::Pixmap::new((w * scale).ceil() as u32, (h * scale).ceil() as u32)
                    .unwrap();
            canvas.fill(tiny_skia::Color::WHITE);
            resvg::render(
                tree,
                tiny_skia::Transform::from_scale(scale, scale),
                &mut canvas.as_mut(),
            );
            canvas
        };
        let maps: Vec<_> = trees.iter().map(render).collect();
        let diff = |a: usize, b: usize| {
            let other = &maps[b];
            let pixels = maps[a].pixels();
            let count = pixels
                .iter()
                .zip(other.pixels())
                .filter(|(p, q)| p != q)
                .count();
            count as f64 / pixels.len() as f64
        };
        println!(
            "{}",
            serde_json::to_string(&[diff(0, 1), diff(0, 2), diff(1, 2)])?
        );
    }
    Ok(())
}
