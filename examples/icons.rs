//! Draws assets/icon.png and assets/icon.ico from assets/icon.svg: `cargo run --example icons`
use resvg::{tiny_skia, usvg};

fn png(tree: &usvg::Tree, side: u32) -> Vec<u8> {
    let mut pixmap = tiny_skia::Pixmap::new(side, side).unwrap();
    let scale = side as f32 / tree.size().width();
    resvg::render(tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap.encode_png().unwrap()
}

fn main() {
    let svg = std::fs::read("assets/icon.svg").unwrap();
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default(), &usvg::Resolvers::default()).unwrap();
    std::fs::write("assets/icon.png", png(&tree, 256)).unwrap();

    // an .ico is a small table of PNG files
    let images: Vec<(u32, Vec<u8>)> = [16, 20, 24, 32, 40, 48, 64, 256].map(|side| (side, png(&tree, side))).into();
    let mut ico = [0u16, 1, images.len() as u16].map(u16::to_le_bytes).concat();
    let mut offset = 6 + 16 * images.len();
    for (side, data) in &images {
        ico.extend([*side as u8, *side as u8, 0, 0, 1, 0, 32, 0]); // 256 is written as 0
        ico.extend((data.len() as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        offset += data.len();
    }
    images.iter().for_each(|(_, data)| ico.extend(data));
    std::fs::write("assets/icon.ico", ico).unwrap();
}
