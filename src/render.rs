//! Draws pages on a canvas.

use crate::canvas::{Area, Canvas, Links, Paint};
use crate::colors::Color;
use crate::drawing::{Body, Drawing, Line, Shape};
use crate::images;
use crate::package::Package;
use crate::pages::{Item, Laid, Page};
use crate::raster::Raster;
use crate::shapes::{self, Tone};
use crate::styles::{Edge, EdgeKind};
use std::sync::Arc;
use tiny_skia::{FillRule, LineCap, Path, PathBuilder, Pixmap, Stroke, StrokeDash, Transform};

/// Draws a page. The parts of the package are the pictures.
pub fn draw(page: &Page, package: &Package, canvas: &mut dyn Canvas, at: Transform) {
    let float = |canvas: &mut dyn Canvas, is_behind: bool| {
        for item in &page.items {
            let Item::Float { laid, index, x, y, .. } = item else { continue };
            let drawing = &laid.paragraph.floats[*index].1;
            if drawing.place.as_ref().is_some_and(|place| place.is_behind) == is_behind {
                let at = at.pre_translate(*x as f32, *y as f32);
                draw_drawing(canvas, laid, drawing, (true, *index), package, at);
            }
        }
    };
    float(canvas, true);
    for item in &page.items {
        if let Item::Fill { area, color } = item {
            fill(canvas, *area, *color, at);
        }
    }
    for item in &page.items {
        if let Item::Edge { from, to, edge } = item {
            draw_edge(canvas, *from, *to, edge, at);
        }
    }
    for line in page.lines() {
        draw_line(canvas, &line.laid, line.line, line.room, package, at.pre_translate(line.x as f32, line.y as f32));
    }
    float(canvas, false);
}

/// A page as a picture with this width, on white paper.
pub fn picture(page: &Page, package: &Package, width: u32) -> Pixmap {
    let scale = width as f32 / page.width as f32;
    let mut raster = Raster::new(width, (page.height as f32 * scale).round() as u32);
    raster.pixels.fill(tiny_skia::Color::WHITE);
    draw(page, package, &mut raster, Transform::from_scale(scale, scale));
    raster.pixels
}

/// Where the links on a page are.
pub fn links(page: &Page) -> Links {
    let mut links = Links::default();
    for line in page.lines() {
        line.laid.text.draw(&mut links, line.line, Transform::from_translate(line.x as f32, line.y as f32));
    }
    links
}

fn draw_line(canvas: &mut dyn Canvas, laid: &Laid, index: usize, room: Option<f64>, package: &Package, at: Transform) {
    laid.text.draw(canvas, index, at);
    let line = laid.text.lines[index];
    for (thing, x) in laid.text.things(index) {
        let drawing = &laid.paragraph.things[thing];
        let y = line.baseline - drawing.height;
        let end = room.filter(|room| x + drawing.width > room + 0.5);
        let inside = end.and_then(|end| {
            let (w, h) = ((end - x).max(0.1) as f32, drawing.height as f32);
            Area { x: x as f32, y: y as f32, w, h }.path()
        });
        if let Some(path) = &inside {
            canvas.clip(path, FillRule::Winding, at);
        }
        draw_drawing(canvas, laid, drawing, (false, thing), package, at.pre_translate(x as f32, y as f32));
        if inside.is_some() {
            canvas.unclip();
        }
    }
}

fn fill(canvas: &mut dyn Canvas, [x, y, w, h]: [f64; 4], color: Color, at: Transform) {
    let area = Area { x: x as f32, y: y as f32, w: w as f32, h: h as f32 };
    if let Some(path) = area.path() {
        canvas.fill(&path, &Paint::Solid(color), FillRule::Winding, at);
    }
}

fn dash(kind: EdgeKind, width: f32) -> Option<StrokeDash> {
    match kind {
        EdgeKind::Dotted => StrokeDash::new(vec![width, width * 1.5], 0.0),
        EdgeKind::Dashed => StrokeDash::new(vec![width * 4.0, width * 3.0], 0.0),
        _ => None,
    }
}

fn draw_edge(canvas: &mut dyn Canvas, from: (f64, f64), to: (f64, f64), edge: &Edge, at: Transform) {
    let width = edge.width as f32;
    let paint = Paint::Solid(edge.color.unwrap_or(Color::BLACK));
    let is_flat = from.1 == to.1;
    let mut line = |shift: f64, width: f32| {
        let (dx, dy) = if is_flat { (0.0, shift) } else { (shift, 0.0) };
        let mut path = PathBuilder::new();
        path.move_to((from.0 + dx) as f32, (from.1 + dy) as f32);
        path.line_to((to.0 + dx) as f32, (to.1 + dy) as f32);
        // Corners are closed, unless this would make dots longer.
        let cap = if dash(edge.kind, width).is_none() { LineCap::Square } else { LineCap::Butt };
        let stroke = Stroke { width, line_cap: cap, dash: dash(edge.kind, width), ..Stroke::default() };
        if let Some(path) = path.finish() {
            canvas.stroke(&path, &paint, &stroke, at);
        }
    };
    if edge.kind == EdgeKind::Double {
        line(-edge.width, width);
        line(edge.width, width);
    } else {
        line(0.0, width);
    }
}

/// Draws a picture or shapes. The number says which of the things of the paragraph it is.
fn draw_drawing(canvas: &mut dyn Canvas, laid: &Laid, drawing: &Drawing, number: (bool, usize), package: &Package, at: Transform) {
    for (index, shape) in drawing.shapes.iter().enumerate() {
        let [x, y, w, h] = shape.area.map(|v| v as f32);
        let upright = at.pre_translate(x, y);
        let mut place = upright;
        if shape.turn != 0.0 {
            place = place.pre_rotate_at(shape.turn as f32, w / 2.0, h / 2.0);
        }
        let turned = place;
        let (flip_x, flip_y) = shape.flips;
        if flip_x || flip_y {
            let (sx, sy) = (if flip_x { -1.0 } else { 1.0 }, if flip_y { -1.0 } else { 1.0 });
            place = place.pre_translate(if flip_x { w } else { 0.0 }, if flip_y { h } else { 0.0 }).pre_scale(sx, sy);
        }
        draw_shape(canvas, shape, package, place);
        let words = laid.boxes.iter().find(|b| (b.is_float, b.drawing) == number && b.shape == index);
        for (words, y) in words.into_iter().flat_map(|b| &b.words) {
            for (index, line) in words.text.lines.iter().enumerate() {
                let (x, y) = (shape.insets[0], y + line.top);
                draw_line(canvas, words, index, None, package, turned.pre_translate(x as f32, y as f32));
            }
        }
    }
}

fn draw_shape(canvas: &mut dyn Canvas, shape: &Shape, package: &Package, at: Transform) {
    let [_, _, w, h] = shape.area;
    let whole = Area { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
    match &shape.body {
        Body::Picture(part, cut) => {
            if let (Some(color), Some(path)) = (shape.fill, whole.path()) {
                canvas.fill(&path, &Paint::Solid(color), FillRule::Winding, at);
            }
            let image = package.bytes(part).and_then(|file| images::open(&file));
            let Some(image) = image else { return draw_missing(canvas, whole, at) };
            let [left, top, right, bottom] = cut.map(|v| v as f32);
            let is_cut = [left, top, right, bottom].iter().any(|v| *v != 0.0);
            let seen = ((1.0 - left - right).max(0.01), (1.0 - top - bottom).max(0.01));
            let (width, height) = (whole.w / seen.0, whole.h / seen.1);
            let area = Area { x: -left * width, y: -top * height, w: width, h: height };
            let clip = whole.path().filter(|_| is_cut);
            if let Some(clip) = &clip {
                canvas.clip(clip, FillRule::Winding, at);
            }
            if area.w > 0.0 && area.h > 0.0 {
                canvas.image(&image, area, at);
            }
            if clip.is_some() {
                canvas.unclip();
            }
            if let (Some(line), Some(path)) = (&shape.line, whole.path()) {
                stroke(canvas, &path, line, at);
            }
        }
        Body::Preset(..) | Body::Custom(_) => {
            let geometry = match &shape.body {
                Body::Custom(custom) => shapes::custom(custom, w, h),
                Body::Preset(name, values) => shapes::preset(name, values, w, h),
                _ => return,
            };
            for outline in &geometry.outlines {
                let color = shape.fill.and_then(|color| match outline.tone {
                    Tone::Empty => None,
                    Tone::Normal => Some(color),
                    Tone::Lighter => Some(color.mix(Color::WHITE, 0.4)),
                    Tone::LessLight => Some(color.mix(Color::WHITE, 0.2)),
                    Tone::Darker => Some(color.mix(Color::BLACK, 0.4)),
                    Tone::LessDark => Some(color.mix(Color::BLACK, 0.2)),
                });
                if let Some(color) = color {
                    canvas.fill(&outline.path, &Paint::Solid(color), FillRule::EvenOdd, at);
                }
                if let Some(line) = shape.line.as_ref().filter(|_| outline.has_line) {
                    stroke(canvas, &outline.path, line, at);
                    draw_tips(canvas, &outline.path, line, at);
                }
            }
        }
        Body::Unknown => draw_missing(canvas, whole, at),
    }
}

fn stroke(canvas: &mut dyn Canvas, path: &Path, line: &Line, at: Transform) {
    let width = line.width as f32;
    let stroke = Stroke { width, dash: dash(line.kind, width), ..Stroke::default() };
    canvas.stroke(path, &Paint::Solid(line.color), &stroke, at);
}

/// Arrows at the ends of a line.
fn draw_tips(canvas: &mut dyn Canvas, path: &Path, line: &Line, at: Transform) {
    let points = path.points();
    let [first, second, .., before, last] = match points {
        [a, b] => [*a, *b, *a, *b],
        [a, b, .., c, d] => [*a, *b, *c, *d],
        _ => return,
    };
    for (is_on, tip, from) in [(line.tips.0, first, second), (line.tips.1, last, before)] {
        let (dx, dy) = (tip.x - from.x, tip.y - from.y);
        let length = (dx * dx + dy * dy).sqrt();
        if !is_on || length < 0.01 {
            continue;
        }
        let size = (line.width as f32 * 3.0).max(4.0);
        let (ux, uy) = (dx / length * size, dy / length * size);
        let mut arrow = PathBuilder::new();
        arrow.move_to(tip.x, tip.y);
        arrow.line_to(tip.x - ux - uy / 2.0, tip.y - uy + ux / 2.0);
        arrow.line_to(tip.x - ux + uy / 2.0, tip.y - uy - ux / 2.0);
        arrow.close();
        if let Some(arrow) = arrow.finish() {
            canvas.fill(&arrow, &Paint::Solid(line.color), FillRule::Winding, at);
        }
    }
}

/// Something that cannot be shown: a gray box with a cross in it.
fn draw_missing(canvas: &mut dyn Canvas, area: Area, at: Transform) {
    let Some(path) = area.path() else { return };
    canvas.fill(&path, &Paint::Solid(Color::rgb(0xF1, 0xF2, 0xF3)), FillRule::Winding, at);
    let mut cross = PathBuilder::new();
    cross.move_to(0.0, 0.0);
    cross.line_to(area.w, area.h);
    cross.move_to(area.w, 0.0);
    cross.line_to(0.0, area.h);
    let stroke = Stroke { width: 0.75, ..Stroke::default() };
    let paint = Paint::Solid(Color::rgb(0xC4, 0xC9, 0xCD));
    canvas.stroke(&path, &paint, &stroke, at);
    if let Some(cross) = cross.finish() {
        canvas.stroke(&cross, &paint, &stroke, at);
    }
}

/// Fonts that a document asks for and that are not on this computer.
pub fn missing_fonts(paragraphs: &[Arc<Laid>]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for run in paragraphs.iter().flat_map(|laid| &laid.paragraph.runs) {
        if run.typed.trim().is_empty() {
            continue;
        }
        let has_asian = run.typed.contains(crate::fonts::is_asian);
        let has_latin = run.typed.contains(|c: char| c.is_ascii_alphanumeric());
        let own = [(&run.style.latin, has_latin), (&run.style.asian, has_asian)];
        for name in own.into_iter().filter(|(_, is_used)| *is_used).filter_map(|(name, _)| name.as_ref()) {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    names.retain(|name| !crate::fonts::exists(name));
    names.sort();
    names
}
