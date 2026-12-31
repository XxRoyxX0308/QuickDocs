//! Pictures and shapes inside of documents: what they are, how large, and where they go.

use crate::colors::Color;
use crate::package::{Package, Rel};
use crate::shapes::{self, ANGLE, EMU, values};
use crate::styles::{EdgeKind, Theme};
use crate::xml::{Element, Node};
use std::collections::HashMap;
use std::sync::Arc;

/// What a part refers to, by id.
pub type Rels = HashMap<String, Rel>;

/// Something that is drawn, in a line of text or at a place of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    /// In points.
    pub width: f64,
    pub height: f64,
    /// A line as wide as the text.
    pub is_rule: bool,
    pub shapes: Vec<Shape>,
    pub description: String,
    /// `None` for one that stands in the text like a letter.
    pub place: Option<Place>,
}

/// Where something is that text can flow around.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub across: Position,
    pub down: Position,
    pub wrap: Wrap,
    pub is_behind: bool,
    /// The space to the text at the left, top, right and bottom.
    pub room: [f64; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub from: Origin,
    pub at: At,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Page,
    Margin,
    /// The column, or the paragraph if this is about the height.
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    Distance(f64),
    /// 0 for the left or top side, 1 for the right or bottom side.
    Share(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// The text does not care.
    None,
    Around,
    /// Nothing stands next to it.
    AboveAndBelow,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    /// Left, top, width and height, seen from the drawing.
    pub area: [f64; 4],
    /// In degrees.
    pub turn: f64,
    pub flips: (bool, bool),
    pub body: Body,
    pub fill: Option<Color>,
    pub line: Option<Line>,
    /// The `w:txbxContent` with the text inside.
    pub words: Option<Arc<Element>>,
    pub insets: [f64; 4],
    /// Where the text is: 0 for the top, 1 for the bottom.
    pub anchor: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    /// The name of a part, and how much is cut off at the left, top, right and bottom.
    Picture(String, [f64; 4]),
    /// The name of a shape, and the values that make its form.
    Preset(String, Vec<(String, f64)>),
    /// The outline is in the file.
    Custom(Arc<Element>),
    /// Something that cannot be shown, such as a chart.
    Unknown,
}

/// The box of an old form, about as large as the letters next to it.
pub fn check_box(size: f64, is_checked: bool) -> Drawing {
    let side = size * 0.8;
    let shape = |name: &str, flips: (bool, bool)| Shape {
        area: [size * 0.15, 0.0, side, side],
        turn: 0.0,
        flips,
        body: Body::Preset(name.to_owned(), Vec::new()),
        fill: None,
        line: Some(Line { color: Color::BLACK, width: 0.75, kind: EdgeKind::Solid, tips: (false, false) }),
        words: None,
        insets: [0.0; 4],
        anchor: 0.0,
    };
    let mut shapes = vec![shape("rect", (false, false))];
    if is_checked {
        shapes.extend([shape("line", (false, false)), shape("line", (true, false))]);
    }
    let description = if is_checked { "\u{2612}" } else { "\u{2610}" }.to_owned();
    Drawing { width: size * 1.12, height: side, is_rule: false, shapes, description, place: None }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub color: Color,
    pub width: f64,
    pub kind: EdgeKind,
    /// Arrows at the start and at the end.
    pub tips: (bool, bool),
}

/// What is needed to read drawings.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub package: &'a Package,
    pub rels: &'a Rels,
    pub theme: &'a Theme,
}

/// Reads whatever a run can have: `w:drawing`, `w:pict`, `w:object`, or a choice between them.
pub fn read(e: &Element, source: Source) -> Option<Drawing> {
    match e.name.as_str() {
        "w:drawing" => read_drawing(e, source),
        "w:pict" | "w:object" => read_old(e, source),
        "mc:AlternateContent" => {
            let choice = e.child("mc:Choice").and_then(|c| c.elements().next());
            let fallback = || e.child("mc:Fallback")?.elements().find_map(|f| read(f, source));
            choice.and_then(|c| read(c, source)).or_else(fallback)
        }
        _ => None,
    }
}

fn read_drawing(e: &Element, source: Source) -> Option<Drawing> {
    let own = e.elements().find(|e| matches!(e.name.as_str(), "wp:inline" | "wp:anchor"))?;
    let size = own.child("wp:extent")?;
    let side = |name: &str| (size.number(name).unwrap_or(0.0) / EMU).clamp(0.0, 10_000.0);
    let (width, height) = (side("cx"), side("cy"));
    let mut shapes = Vec::new();
    let data = own.at(&["a:graphic", "a:graphicData"]);
    for inside in data.into_iter().flat_map(Element::elements) {
        let whole = Inside { x: 0.0, y: 0.0, sx: 1.0, sy: 1.0 };
        read_shape(inside, whole, Some((width, height)), source, &mut shapes);
    }
    if shapes.is_empty() {
        shapes.push(Shape::new([0.0, 0.0, width, height], Body::Unknown));
    }
    let about = own.child("wp:docPr");
    let description = about.and_then(|a| a.attr("descr")).unwrap_or_default().to_owned();
    let place = (own.name == "wp:anchor").then(|| read_place(own));
    Some(Drawing { width, height, is_rule: false, shapes, description, place })
}

fn read_place(anchor: &Element) -> Place {
    let position = |name: &str| {
        let e = anchor.child(name);
        let from = match e.and_then(|e| e.attr("relativeFrom")).unwrap_or_default() {
            "page" | "leftMargin" | "topMargin" => Origin::Page,
            "margin" | "rightMargin" | "bottomMargin" | "insideMargin" | "outsideMargin" => Origin::Margin,
            _ => Origin::Text,
        };
        let at = match e.and_then(|e| e.child("wp:align")).map(Element::text).as_deref().map(str::trim) {
            Some("center") => At::Share(0.5),
            Some("right" | "bottom" | "outside") => At::Share(1.0),
            Some(_) => At::Share(0.0),
            None => {
                let offset = e.and_then(|e| e.child("wp:posOffset")).and_then(|o| o.text().trim().parse::<f64>().ok());
                At::Distance(offset.unwrap_or(0.0) / EMU)
            }
        };
        Position { from, at }
    };
    let is_there = |name: &str| anchor.child(name).is_some();
    let wrap = if is_there("wp:wrapTopAndBottom") {
        Wrap::AboveAndBelow
    } else if ["wp:wrapSquare", "wp:wrapTight", "wp:wrapThrough"].into_iter().any(is_there) {
        Wrap::Around
    } else {
        Wrap::None
    };
    let room = |name: &str| anchor.number(name).unwrap_or(0.0) / EMU;
    Place {
        across: position("wp:positionH"),
        down: position("wp:positionV"),
        wrap,
        is_behind: anchor.flag("behindDoc") == Some(true),
        room: [room("distL"), room("distT"), room("distR"), room("distB")],
    }
}

/// Where the things in a group are, seen from the drawing.
#[derive(Clone, Copy)]
struct Inside {
    x: f64,
    y: f64,
    sx: f64,
    sy: f64,
}

impl Shape {
    fn new(area: [f64; 4], body: Body) -> Shape {
        Shape {
            area,
            turn: 0.0,
            flips: (false, false),
            body,
            fill: None,
            line: None,
            words: None,
            insets: [7.2, 3.6, 7.2, 3.6],
            anchor: 0.0,
        }
    }
}

/// The size is given for the outermost shape, as the drawing says it better than the shape itself.
fn read_shape(e: &Element, inside: Inside, size: Option<(f64, f64)>, source: Source, shapes: &mut Vec<Shape>) {
    let properties = e.elements().find(|c| matches!(c.local(), "spPr" | "grpSpPr"));
    let frame = properties.and_then(|p| p.child("a:xfrm")).or_else(|| e.elements().find(|c| c.local() == "xfrm"));
    let pair = |name: &str, x: &str, y: &str| {
        let e = frame?.child(name)?;
        Some((e.number(x)? / EMU, e.number(y)? / EMU))
    };
    let own_size = pair("a:ext", "cx", "cy").unwrap_or_default();
    let area = match size {
        Some((width, height)) => [0.0, 0.0, width, height],
        None => {
            let (x, y) = pair("a:off", "x", "y").unwrap_or_default();
            [inside.x + x * inside.sx, inside.y + y * inside.sy, own_size.0 * inside.sx, own_size.1 * inside.sy]
        }
    };
    if matches!(e.local(), "wgp" | "grpSp") {
        let (from, extent) = (pair("a:chOff", "x", "y").unwrap_or_default(), pair("a:chExt", "cx", "cy").unwrap_or(own_size));
        let (sx, sy) = (area[2] / extent.0.max(0.01), area[3] / extent.1.max(0.01));
        let inner = Inside { x: area[0] - from.0 * sx, y: area[1] - from.1 * sy, sx, sy };
        for child in e.elements().filter(|c| matches!(c.local(), "wsp" | "pic" | "grpSp" | "graphicFrame")) {
            read_shape(child, inner, None, source, shapes);
        }
        return;
    }
    let flag = |name: &str| frame.and_then(|f| f.flag(name)).unwrap_or(false);
    let mut shape = Shape::new(area, Body::Unknown);
    shape.turn = frame.and_then(|f| f.number("rot")).unwrap_or(0.0) / ANGLE;
    shape.flips = (flag("flipH"), flag("flipV"));
    match e.local() {
        "pic" => {
            let fill = e.child("pic:blipFill").or_else(|| e.elements().find(|c| c.local() == "blipFill"));
            let link = fill.and_then(|f| f.child("a:blip")).and_then(|b| b.attr("r:embed").or(b.attr("r:link")));
            if let Some(rel) = link.and_then(|id| source.rels.get(id)).filter(|rel| !rel.is_outside) {
                let cut = fill.and_then(|f| f.child("a:srcRect"));
                let share = |name: &str| cut.and_then(|c| c.attr(name)).and_then(crate::colors::share).unwrap_or(0.0);
                shape.body = Body::Picture(rel.target.clone(), ["l", "t", "r", "b"].map(share));
            }
        }
        "wsp" => {
            let preset = properties.and_then(|p| p.child("a:prstGeom"));
            let custom = properties.and_then(|p| p.children.iter().find(|n| n.is("a:custGeom"))).and_then(Node::element);
            shape.body = match (preset, custom) {
                (_, Some(custom)) => Body::Custom(custom.clone()),
                (Some(preset), _) => Body::Preset(
                    preset.attr("prst").unwrap_or("rect").to_owned(),
                    preset.child("a:avLst").map(values).unwrap_or_default().into_iter().collect(),
                ),
                _ => Body::Preset("rect".to_owned(), Vec::new()),
            };
            let words = e.children.iter().filter_map(Node::element).find(|c| c.local() == "txbx");
            let words = words.and_then(|w| w.children.iter().find(|n| n.is("w:txbxContent")));
            shape.words = words.and_then(Node::element).cloned();
            if let Some(body) = e.elements().find(|c| c.local() == "bodyPr") {
                let inset = |name: &str, usual: f64| body.number(name).map_or(usual, |v| v / EMU);
                shape.insets = [inset("lIns", 7.2), inset("tIns", 3.6), inset("rIns", 7.2), inset("bIns", 3.6)];
                // Text has less room in a circle than in a box.
                let [_, _, width, height] = shape.area;
                let geometry = match &shape.body {
                    Body::Preset(name, values) => shapes::preset(name, values, width, height),
                    Body::Custom(custom) => shapes::custom(custom, width, height),
                    _ => shapes::Geometry { text: [0.0, 0.0, width, height], ..shapes::Geometry::default() },
                };
                let [left, top, right, bottom] = geometry.text;
                for (inset, more) in shape.insets.iter_mut().zip([left, top, width - right, height - bottom]) {
                    *inset += more.max(0.0);
                }
                shape.anchor = match body.attr("anchor") {
                    Some("ctr") => 0.5,
                    Some("b") => 1.0,
                    _ => 0.0,
                };
            }
        }
        _ => {}
    }
    if matches!(e.local(), "wsp" | "pic") {
        let style = e.elements().find(|c| c.local() == "style");
        let by_style = |name: &str| {
            let reference = style?.child(name).filter(|r| r.attr("idx").is_some_and(|i| i != "0"))?;
            source.theme.palette.color_in(reference)
        };
        let fill = properties.and_then(|p| p.elements().find(|f| f.local().ends_with("Fill")));
        shape.fill = match fill.map(Element::local) {
            Some("solidFill") => fill.and_then(|f| source.theme.palette.color_in(f)),
            Some("gradFill") => {
                let first = fill.and_then(|f| f.at(&["a:gsLst", "a:gs"]));
                first.and_then(|f| source.theme.palette.color_in(f))
            }
            Some(_) => None,
            None => by_style("a:fillRef").filter(|_| e.local() == "wsp"),
        };
        let line = properties.and_then(|p| p.child("a:ln"));
        let is_hidden = line.is_some_and(|l| l.child("a:noFill").is_some());
        let own = line.and_then(|l| l.child("a:solidFill")).and_then(|f| source.theme.palette.color_in(f));
        let color = own.or_else(|| by_style("a:lnRef")).filter(|_| !is_hidden);
        shape.line = color.map(|color| {
            let tip = |name: &str| {
                let kind = line.and_then(|l| l.child(name)).and_then(|t| t.attr("type"));
                kind.is_some_and(|kind| kind != "none")
            };
            Line {
                color,
                width: line.and_then(|l| l.number("w")).map_or(0.75, |w| w / EMU).max(0.25),
                kind: match line.and_then(|l| l.child("a:prstDash")).and_then(|d| d.attr("val")) {
                    Some("dot" | "sysDot") => EdgeKind::Dotted,
                    Some("solid") | None => EdgeKind::Solid,
                    Some(_) => EdgeKind::Dashed,
                },
                tips: (tip("a:headEnd"), tip("a:tailEnd")),
            }
        });
    }
    shapes.push(shape);
}

/// Drawings of older files. Only pictures, boxes and lines are common there.
fn read_old(e: &Element, source: Source) -> Option<Drawing> {
    let own = e.elements().find(|c| c.name.starts_with("v:") && c.name != "v:shapetype")?;
    let css: HashMap<&str, &str> = own
        .attr("style")
        .unwrap_or_default()
        .split(';')
        .filter_map(|part| part.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
        .collect();
    let length = |name: &str| {
        let value = css.get(name)?;
        // Without a unit these are pixels.
        let has_unit = value.ends_with(|c: char| c.is_ascii_alphabetic());
        if has_unit { crate::styles::length(value) } else { value.parse::<f64>().ok().map(|v| v * 0.75) }
    };
    // Lines say where they begin and where they end.
    let end = |name: &str| {
        let (x, y) = own.attr(name).filter(|_| own.name == "v:line")?.split_once(',')?;
        Some((crate::styles::length(x)?, crate::styles::length(y)?))
    };
    let (from, to) = end("from").zip(end("to")).unwrap_or_default();
    let (left, top) = (from.0.min(to.0), from.1.min(to.1));
    let size = |name: &str, own: f64| length(name).or((own > 0.0 || from != to).then_some(own));
    let (width, height) = (size("width", (to.0 - from.0).abs())?, size("height", (to.1 - from.1).abs())?);
    let (width, height) = (width.clamp(0.0, 10_000.0), height.clamp(0.0, 10_000.0));
    let mut shape = Shape::new([0.0, 0.0, width, height], Body::Unknown);
    shape.flips = (to.0 < from.0, to.1 < from.1);
    if let Some(data) = own.child("v:imagedata") {
        let rel = data.attr("r:id").or(data.attr("r:pict")).and_then(|id| source.rels.get(id));
        if let Some(rel) = rel.filter(|rel| !rel.is_outside) {
            shape.body = Body::Picture(rel.target.clone(), [0.0; 4]);
        }
    } else {
        let name = match own.name.as_str() {
            "v:oval" => "ellipse",
            "v:roundrect" => "roundRect",
            "v:line" => "line",
            _ => "rect",
        };
        shape.body = Body::Preset(name.to_owned(), Vec::new());
        let color = |name: &str| {
            let value = own.attr(name)?.split_whitespace().next()?;
            Color::from_hex(value).or_else(|| crate::colors::preset(value))
        };
        let is_on = |name: &str| own.attr(name).is_none_or(|v| !matches!(v, "f" | "false"));
        shape.fill = is_on("filled").then(|| color("fillcolor").unwrap_or(Color::WHITE));
        shape.line = is_on("stroked").then(|| Line {
            color: color("strokecolor").unwrap_or(Color::BLACK),
            width: own.attr("strokeweight").and_then(crate::styles::length).unwrap_or(0.75),
            kind: EdgeKind::Solid,
            tips: (false, false),
        });
        let words = own.child("v:textbox").and_then(|t| t.children.iter().find(|n| n.is("w:txbxContent")));
        shape.words = words.and_then(Node::element).cloned();
    }
    let place = (css.get("position") == Some(&"absolute")).then(|| {
        let position = |side: &str, start: f64, from: &str, align: &str| Position {
            from: match css.get(from).copied() {
                Some("page") => Origin::Page,
                Some("margin") => Origin::Margin,
                _ => Origin::Text,
            },
            at: match css.get(align).copied() {
                Some("center") => At::Share(0.5),
                Some("right" | "bottom") => At::Share(1.0),
                Some("left" | "top") => At::Share(0.0),
                _ => At::Distance(length(side).unwrap_or(0.0) + start),
            },
        };
        let wrap = own.elements().find(|c| c.name == "w10:wrap").and_then(|w| w.attr("type"));
        Place {
            across: position("margin-left", left, "mso-position-horizontal-relative", "mso-position-horizontal"),
            down: position("margin-top", top, "mso-position-vertical-relative", "mso-position-vertical"),
            wrap: match wrap {
                Some("topAndBottom") => Wrap::AboveAndBelow,
                Some("square" | "tight" | "through") => Wrap::Around,
                _ => Wrap::None,
            },
            is_behind: css.get("z-index").is_some_and(|z| z.starts_with('-')),
            room: [9.0, 0.0, 9.0, 0.0],
        }
    });
    let description = own.attr("alt").unwrap_or_default().to_owned();
    let is_rule = width == 0.0 && place.is_none() && matches!(own.attr("o:hr"), Some("t" | "true"));
    Some(Drawing { width, height, is_rule, shapes: vec![shape], description, place })
}

/// A picture that stands in the text like a letter, ready to be put into a run.
pub fn picture(rel: &str, id: u32, name: &str, width: f64, height: f64) -> Element {
    let (cx, cy) = ((width * EMU).round() as i64, (height * EMU).round() as i64);
    let name = crate::xml::escaped(name);
    crate::xml::build(&format!(
        r#"<w:drawing><wp:inline xmlns:wp="{wp}" distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{id}" name="{name}"/><wp:cNvGraphicFramePr><a:graphicFrameLocks xmlns:a="{a}" noChangeAspect="1"/></wp:cNvGraphicFramePr><a:graphic xmlns:a="{a}"><a:graphicData uri="{pic}"><pic:pic xmlns:pic="{pic}"><pic:nvPicPr><pic:cNvPr id="{id}" name="{name}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip xmlns:r="{r}" r:embed="{rel}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#,
        wp = crate::xml::NS_WP,
        a = crate::xml::NS_A,
        pic = crate::xml::NS_PIC,
        r = crate::xml::NS_R,
    ))
}

/// Lets a drawing that stands in the text like a letter have a place of its own.
pub fn set_free(drawing: &mut Element, place: &Place) {
    let Some(e) = drawing.child_mut("wp:inline") else { return };
    let units = |points: f64| (points * EMU).round() as i64;
    let position = |name: &str, position: &Position, shares: [&str; 3]| {
        let from = match (position.from, shares[0]) {
            (Origin::Page, _) => "page",
            (Origin::Margin, _) => "margin",
            (Origin::Text, "left") => "column",
            (Origin::Text, _) => "paragraph",
        };
        let inside = match position.at {
            At::Distance(distance) => Element::new("wp:posOffset").with_text(&units(distance).to_string()),
            At::Share(share) => Element::new("wp:align").with_text(shares[(share * 2.0).round() as usize % 3]),
        };
        Element::new(name).with("relativeFrom", from).add(inside)
    };
    let wrap = match place.wrap {
        Wrap::None => Element::new("wp:wrapNone"),
        Wrap::Around => Element::new("wp:wrapSquare").with("wrapText", "bothSides"),
        Wrap::AboveAndBelow => Element::new("wp:wrapTopAndBottom"),
    };
    e.name = "wp:anchor".to_owned();
    for (name, room) in ["distL", "distT", "distR", "distB"].iter().zip(place.room) {
        e.set(name, units(room.max(0.0)));
    }
    let behind = i32::from(place.is_behind);
    for (name, value) in [("simplePos", 0), ("relativeHeight", 1), ("behindDoc", behind), ("locked", 0), ("layoutInCell", 1), ("allowOverlap", 1)] {
        e.set(name, value);
    }
    let start = [
        Element::new("wp:simplePos").with("x", 0).with("y", 0),
        position("wp:positionH", &place.across, ["left", "center", "right"]),
        position("wp:positionV", &place.down, ["top", "center", "bottom"]),
    ];
    e.children.splice(0..0, start.map(Node::from));
    let size = e.children.iter().position(|node| node.is("wp:extent")).unwrap_or(0);
    e.children.insert(size + 1, wrap.into());
}

/// Changes the size of a drawing, in points.
pub fn resize(drawing: &mut Element, width: f64, height: f64) {
    let sides = [("cx", width), ("cy", height)].map(|(name, side)| (name, (side.max(1.0) * EMU).round() as i64));
    let mut is_first = true;
    drawing.walk_mut(&mut |e| {
        let is_frame = e.name == "wp:extent" || e.name == "a:xfrm" && std::mem::take(&mut is_first);
        let target = if e.name == "a:xfrm" { e.child_mut("a:ext") } else { Some(e) };
        if let Some(target) = target.filter(|_| is_frame) {
            sides.iter().for_each(|(name, side)| target.set(name, side));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::build;

    fn read_xml(xml: &str) -> Drawing {
        let (package, theme) = (Package::default(), Theme::default());
        let rel = Rel {
            id: "rId7".to_owned(),
            kind: "image".to_owned(),
            address: String::new(),
            target: "word/media/a.png".to_owned(),
            is_outside: false,
        };
        let rels = Rels::from([("rId7".to_owned(), rel)]);
        read(&build(xml), Source { package: &package, rels: &rels, theme: &theme }).unwrap()
    }

    #[test]
    fn a_new_picture_can_be_read_and_resized() {
        let mut e = picture("rId7", 3, "A & B", 100.0, 50.0);
        resize(&mut e, 200.0, 100.0);
        let drawing = read_xml(std::str::from_utf8(&e.to_bytes()).unwrap());
        assert_eq!((drawing.width, drawing.height), (200.0, 100.0));
        assert_eq!(drawing.shapes[0].body, Body::Picture("word/media/a.png".to_owned(), [0.0; 4]));
        assert!(drawing.place.is_none());
    }

    #[test]
    fn drawings_can_leave_the_text() {
        let place = Place {
            across: Position { from: Origin::Text, at: At::Distance(-10.0) },
            down: Position { from: Origin::Page, at: At::Share(1.0) },
            wrap: Wrap::Around,
            is_behind: false,
            room: [9.0, 0.0, 9.0, 3.0],
        };
        let mut e = picture("rId7", 1, "a", 50.0, 25.0);
        set_free(&mut e, &place);
        let drawing = read_xml(&String::from_utf8(e.to_bytes()).unwrap());
        assert_eq!((drawing.width, drawing.place), (50.0, Some(place)));
    }

    #[test]
    fn older_pictures_have_their_size_in_a_style() {
        let drawing = read_xml(
            r#"<w:pict><v:shapetype/><v:shape style="position:absolute;margin-left:10pt;margin-top:-5pt;width:96;height:1in;z-index:-1"><v:imagedata r:id="rId7"/></v:shape></w:pict>"#,
        );
        assert_eq!((drawing.width, drawing.height), (72.0, 72.0));
        let place = drawing.place.unwrap();
        assert_eq!((place.across.at, place.is_behind), (At::Distance(10.0), true));
    }

    #[test]
    fn older_lines_go_from_one_point_to_another() {
        let drawing = read_xml(
            r#"<w:pict><v:line style="position:absolute;z-index:1" from="90pt,20pt" to="30pt,60pt" strokecolor="red"/></w:pict>"#,
        );
        assert_eq!((drawing.width, drawing.height), (60.0, 40.0));
        let place = drawing.place.unwrap();
        assert_eq!((place.across.at, place.down.at), (At::Distance(30.0), At::Distance(20.0)));
        assert!(drawing.shapes[0].line.is_some());
    }

    #[test]
    fn things_in_a_group_are_scaled_with_it() {
        let drawing = read_xml(
            r#"<w:drawing><wp:anchor behindDoc="0"><wp:extent cx="2540000" cy="1270000"/><wp:wrapSquare/><a:graphic><a:graphicData>
            <wpg:wgp><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2540000" cy="1270000"/><a:chOff x="0" y="0"/><a:chExt cx="1270000" cy="1270000"/></a:xfrm></wpg:grpSpPr>
            <wps:wsp><wps:spPr><a:xfrm><a:off x="127000" y="127000"/><a:ext cx="254000" cy="254000"/></a:xfrm><a:prstGeom prst="ellipse"/>
            <a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></wps:spPr></wps:wsp></wpg:wgp></a:graphicData></a:graphic></wp:anchor></w:drawing>"#,
        );
        assert_eq!(drawing.shapes[0].area, [20.0, 10.0, 40.0, 20.0]);
        assert_eq!(drawing.shapes[0].fill, Some(Color::rgb(255, 0, 0)));
        assert_eq!(drawing.place.unwrap().wrap, Wrap::Around);
    }
}
