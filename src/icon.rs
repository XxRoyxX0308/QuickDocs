//! The icon of the program: a sheet of writing paper with its squares, on the green of their lines.

use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, Transform};

/// Draws the icon and returns its pixels as red, green, blue and alpha.
pub fn draw(size: u32) -> Vec<u8> {
    let mut pixels = Pixmap::new(size.max(1), size.max(1)).expect("the size is not zero");
    let scale = Transform::from_scale(size as f32 / 64.0, size as f32 / 64.0);
    let mut fill = |path: Path, [r, g, b]: [u8; 3], at: Transform| {
        let mut paint = Paint { anti_alias: true, ..Paint::default() };
        paint.set_color_rgba8(r, g, b, 255);
        pixels.fill_path(&path, &paint, FillRule::Winding, at, None);
    };
    fill(rounded(0.0, 0.0, 64.0, 64.0, 13.0), [0x1F, 0x7A, 0x56], scale);
    fill(rounded(14.0, 8.0, 36.0, 48.0, 3.5), [0xFC, 0xFD, 0xFB], scale);
    // Three columns of squares, and what is written into some of them.
    for (row, cells) in [[true, true, true], [true, true, false], [true, false, false]].iter().enumerate() {
        for (column, is_written) in cells.iter().enumerate() {
            let (x, y) = (19.0 + column as f32 * 9.2, 16.0 + row as f32 * 11.6);
            let color = if *is_written { [0x1D, 0x2B, 0x25] } else { [0xBF, 0xDD, 0xCE] };
            fill(rounded(x, y, 7.6, 8.4, 1.4), color, scale);
        }
    }
    pixels.pixels().iter().flat_map(|p| {
        let p = p.demultiply();
        [p.red(), p.green(), p.blue(), p.alpha()]
    }).collect()
}

fn rounded(x: f32, y: f32, w: f32, h: f32, corner: f32) -> Path {
    // How far the handles of a curve reach to make a quarter of a circle.
    let c = corner * 0.448;
    let (right, bottom) = (x + w, y + h);
    let mut path = PathBuilder::new();
    path.move_to(x + corner, y);
    path.line_to(right - corner, y);
    path.cubic_to(right - c, y, right, y + c, right, y + corner);
    path.line_to(right, bottom - corner);
    path.cubic_to(right, bottom - c, right - c, bottom, right - corner, bottom);
    path.line_to(x + corner, bottom);
    path.cubic_to(x + c, bottom, x, bottom - c, x, bottom - corner);
    path.line_to(x, y + corner);
    path.cubic_to(x, y + c, x + c, y, x + corner, y);
    path.close();
    path.finish().expect("the outline is not empty")
}
