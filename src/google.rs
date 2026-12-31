//! What documents need to look the same here and in Google Docs.
//!
//! Google Docs has rules of its own for the height of lines, but its files do not say so. It even
//! shows a file that it has made itself in another way than before, as it treats all Word files like
//! Word does. So documents that come from there get the numbers that lead to the same lines
//! everywhere. Documents that were made here say the font of Chinese letters twice, because Google
//! Docs only looks at the one for Latin letters.

use crate::doc::Doc;
use crate::drawing::Rels;
use crate::flow;
use crate::fonts;
use crate::inline::{self, Piece, What};
use crate::package::Package;
use crate::styles::{Edge, Looks, Spacing, value};
use crate::table;
use crate::text::{self, Rules, TextLayout};
use crate::typing::{LETTER_ORDER, PARAGRAPH_ORDER};
use crate::words::Reader;
use crate::xml::{Element, Node, build};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// Whether Google Docs has written a file, and no other program after it.
pub fn is_its_file(package: &Package, main: &str) -> bool {
    // Every other program says its name in here.
    if package.related("", "extended-properties").is_some() {
        return false;
    }
    let mut is_it = false;
    package.xml(main).into_iter().for_each(|root| {
        root.walk(&mut |e| is_it |= e.name == "w:p" && e.attr("w:rsidDel") == Some("00000000"));
    });
    is_it
}

/// Where a document was made, as far as it matters for the way it looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    Here,
    /// It comes from Google Docs, and got here what it needs.
    Google,
    #[default]
    Other,
}

pub fn origin(package: &Package) -> Origin {
    let about = package.related("", "extended-properties").and_then(|name| package.xml(&name));
    let is = |name: &str, text: &str| about.and_then(|e| e.child(name)).is_some_and(|e| e.text() == text);
    match is("Application", "QuickDocs") {
        true if is("Template", "Google Docs") => Origin::Google,
        true => Origin::Here,
        false => Origin::Other,
    }
}

/// Says that the document was made here, or that it got what it needs here.
pub fn mark(package: &mut Package, origin: Origin) {
    let template = if origin == Origin::Google { "<Template>Google Docs</Template>" } else { "" };
    let about = build(&format!(
        r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">{template}<Application>QuickDocs</Application></Properties>"#
    ));
    package.insert_xml("docProps/app.xml", about, &crate::blank::office("extended-properties"));
    package.relate("", "extended-properties", "docProps/app.xml");
}

/// The parts with text.
fn parts(package: &Package, main: &str) -> Vec<String> {
    let kinds = ["header", "footer", "footnotes", "endnotes"];
    let others = package.rels(main).into_iter().filter(|rel| kinds.contains(&rel.kind.as_str()) && !rel.is_outside);
    std::iter::once(main.to_owned()).chain(others.map(|rel| rel.target)).collect()
}

/// Changes every paragraph of the document.
fn change_paragraphs(doc: &mut Doc, mut change: impl FnMut(&mut Element, &Looks)) {
    let looks = Looks::new(&doc.package, doc.main());
    for part in parts(&doc.package, doc.main()) {
        let Some(root) = doc.package.xml_mut(&part) else { continue };
        root.walk_mut(&mut |e| {
            if e.name == "w:p" {
                change(e, &looks);
            }
        });
    }
}

// ---- Documents from Google Docs ----

/// The size of the pixels that Google Docs counts in, in points.
pub const PIXEL: f64 = 0.75;

/// How high Google Docs makes a line, in pixels: the same for all fonts, and rounded later.
fn line_height(size: f64, share: f64) -> f64 {
    size / PIXEL * 1.2 * share
}

/// Gives a document from there the numbers that lead to the same lines everywhere.
pub fn settle(doc: &mut Doc) {
    let main = doc.main().to_owned();
    // Google Docs leaves no space between Chinese and Latin letters, and nothing stands in the margin.
    if let Some(styles) = doc.package.related(&main, "styles").and_then(|name| doc.package.xml_mut(&name)) {
        plain_rules(styles);
    }
    let looks = Looks::new(&doc.package, doc.main());
    let package = doc.package.clone();
    let (rels, notes) = (Rels::default(), HashMap::new());
    let reader = Reader { looks: &looks, package: &package, rels: &rels, notes: &notes, numbers: None, own_note: None };
    let parts = parts(&doc.package, &main);
    for root in &parts {
        let Some(root) = doc.package.xml_mut(root) else { continue };
        root.walk_mut(&mut |e| {
            if matches!(e.name.as_str(), "wp:inline" | "wp:anchor") {
                scale_words(e);
            }
        });
        match root.name.as_str() {
            "w:hdr" | "w:ftr" => settle_blocks(root, &reader, &[]),
            // The body or the notes.
            _ => root.elements_mut().for_each(|e| settle_blocks(e, &reader, &[])),
        }
    }
    place_margins(doc);
    mark(&mut doc.package, Origin::Google);
}

/// Google Docs makes the text of a drawing larger and smaller together with it. The text in its files
/// has the size from before that.
fn scale_words(drawing: &mut Element) {
    let width = |e: Option<&Element>| e.and_then(|e| e.number("cx")).filter(|width| *width > 0.0);
    let mut own = None;
    drawing.walk(&mut |e| own = own.or(width(e.child("a:ext").filter(|_| e.name == "a:xfrm"))));
    let Some(share) = width(drawing.child("wp:extent")).zip(own).map(|(new, own)| new / own) else { return };
    // Lines around the drawing count as well, so the two are hardly ever the same.
    if (share - 1.0).abs() < 0.03 {
        return;
    }
    drawing.walk_mut(&mut |e| {
        let names: &[&str] = match e.name.as_str() {
            "w:sz" | "w:szCs" => &["w:val"],
            "wps:bodyPr" => &["lIns", "tIns", "rIns", "bIns"],
            _ => return,
        };
        for name in names {
            if let Some(size) = e.number(name) {
                e.set(name, (size * share).round().max(1.0));
            }
        }
    });
}

/// What decides about the height of a paragraph, in pixels.
#[derive(Clone, Default)]
struct Room {
    before: f64,
    after: f64,
    /// What one line needs.
    line: f64,
    /// No space to neighbors with the same look.
    joins_same: Option<String>,
}

/// Settles the paragraphs right inside of an element, and those in the tables there.
fn settle_blocks(e: &mut Element, reader: &Reader, table: &[Arc<Element>]) {
    let mut rooms = Vec::new();
    let mut heights = Vec::new();
    flow::blocks(e, &mut |block| {
        let is_table = block.name == "w:tbl";
        let paragraph = (!is_table).then(|| reader.paragraph(block, table, None));
        heights.push(paragraph.as_ref().map_or(1.0, text::natural_height).max(1.0));
        rooms.push(paragraph.map(|paragraph| {
            let format = &paragraph.format;
            let share = if let Spacing::Share(share) = format.line { share } else { 1.0 };
            let joins_same = format.joins_same.then(|| format.style.clone());
            Room { before: format.before / PIXEL, after: format.after / PIXEL, line: line_height(text::largest(&paragraph), share), joins_same }
        }));
    });
    let rooms = settle_rooms(&rooms, e.name == "w:body");
    let mut all = rooms.into_iter().zip(heights);
    flow::blocks_mut(e, &mut |block| match all.next() {
        Some((Some(room), natural)) => {
            let look = block.need("w:pPr", &["w:pPr"]);
            let is_in_list = look.child("w:numPr").is_some();
            if let Some(indent) = look.child_mut("w:ind").filter(|_| !is_in_list) {
                begin_at_the_side(indent);
            }
            let spacing = look.need("w:spacing", &PARAGRAPH_ORDER);
            let twips = |pixels: f64| (pixels * PIXEL * 20.0).round() as i64;
            spacing.set("w:before", twips(room.before));
            spacing.set("w:after", twips(room.after));
            if spacing.attr("w:lineRule").is_none_or(|rule| rule == "auto") {
                // Google Docs itself writes fractions here, and many lines add up.
                spacing.set("w:line", (room.line * PIXEL / natural * 24_000.0).round() / 100.0);
                spacing.set("w:lineRule", "auto");
            }
        }
        _ => {
            let look = block.child("w:tblPr").and_then(|e| value(e, "w:tblStyle"));
            let table: Vec<Arc<Element>> = reader.looks.table_chain(look).iter().map(|look| look.element.clone()).collect();
            settle_cells(block, reader, &table);
        }
    });
}

/// If a file from there says nothing about the first line, it begins at the side of the page, even if
/// all others do not.
fn begin_at_the_side(indent: &mut Element) {
    let has_first = ["w:firstLine", "w:hanging"].iter().any(|name| indent.attr(name).is_some());
    if let Some(left) = indent.number("w:left").filter(|left| *left > 0.0 && !has_first) {
        indent.set("w:hanging", left.round());
    }
}

fn settle_cells(e: &mut Element, reader: &Reader, table: &[Arc<Element>]) {
    for e in e.elements_mut() {
        match e.name.as_str() {
            "w:tc" => settle_blocks(e, reader, table),
            _ => settle_cells(e, reader, table),
        }
    }
}

/// The room for paragraphs that follow each other, with tables in between. A line together with the
/// space around it is a whole number of pixels high.
fn settle_rooms(rooms: &[Option<Room>], is_body: bool) -> Vec<Option<Room>> {
    let near = |index: usize| rooms.get(index).and_then(Option::as_ref);
    let joins = |a: Option<&Room>, b: Option<&Room>| {
        a.zip(b).is_some_and(|(a, b)| a.joins_same.is_some() && a.joins_same == b.joins_same)
    };
    // The space below a paragraph, and what the next one wants above that.
    let below = |index: usize| {
        let own = near(index);
        own.filter(|_| !joins(own, near(index + 1))).map_or(0.0, |own| own.after)
    };
    let above = |index: usize| {
        let before = index.checked_sub(1);
        let has_none = joins(before.and_then(near), near(index));
        let own = near(index).filter(|_| !has_none).map_or(0.0, |own| own.before);
        let taken = match before {
            Some(before) if near(before).is_some() => below(before),
            // Without a paragraph before, Google Docs takes away the space below this one.
            None if is_body => 0.0,
            _ => below(index),
        };
        (own - taken).max(0.0)
    };
    let mut new: Vec<Option<Room>> = rooms.to_vec();
    for (index, room) in new.iter_mut().enumerate() {
        // The others get theirs below, together with what stands before them.
        if let Some(room) = room.as_mut().filter(|_| index.checked_sub(1).and_then(near).is_none()) {
            room.before = above(index);
        }
    }
    // What was too much above.
    let mut rest = 0.0;
    for index in 0..rooms.len() {
        let Some(own) = near(index) else { continue };
        let line = own.line.round().max(1.0);
        let space = (above(index) + own.line + below(index)).round() - above(index) - line + rest;
        let next = near(index + 1).map(|_| above(index + 1));
        let space = space + next.unwrap_or(0.0);
        rest = if next.is_some() { space.min(0.0) } else { 0.0 };
        let space = space.max(0.0);
        if let Some(own) = &mut new[index] {
            own.line = line;
            own.after = if next.is_some_and(|next| next > 0.0) { own.after.min(space) } else { space };
        }
        if let (Some(next), Some(Some(room))) = (next, new.get_mut(index + 1)) {
            room.before = if next > 0.0 { space } else { room.before.min(space) };
        }
    }
    new
}

/// The space between the edge of the page and headers in old documents, in twips.
const OLD_SPACE: f64 = 105.0;

/// Old documents say that headers have no space above them. They do have some, and their footers
/// begin right below the text.
fn place_margins(doc: &mut Doc) {
    let looks = Looks::new(&doc.package, doc.main());
    let (package, main) = (doc.package.clone(), doc.main().to_owned());
    let (rels, notes) = (Rels::default(), HashMap::new());
    let reader = Reader { looks: &looks, package: &package, rels: &rels, notes: &notes, numbers: None, own_note: None };
    let height = |part: &str, width: f64| Some(height_of(package.xml(part)?, width, &reader) * 20.0);
    let mut old_headers = BTreeSet::new();
    let mut footer = None;
    doc.change_sections(|section| {
        let width = |section: &Element| {
            let margins = section.child("w:pgMar")?;
            Some(section.child("w:pgSz")?.number("w:w")? - margins.number("w:left")? - margins.number("w:right")?)
        };
        let width = width(section).unwrap_or(9000.0) / 20.0;
        let footers = section.all("w:footerReference").filter(|e| e.attr("w:type") == Some("default"));
        // Sections without a footer have the one from before.
        let own = footers.filter_map(|e| package.rel(&main, e.attr("r:id")?)).find_map(|rel| height(&rel.target, width));
        footer = own.or(footer);
        let Some(margins) = section.child_mut("w:pgMar").filter(|m| m.number("w:header") == Some(0.0)) else { return };
        margins.set("w:header", OLD_SPACE);
        if let (Some(bottom), Some(footer)) = (margins.number("w:bottom"), footer) {
            margins.set("w:footer", (bottom - OLD_SPACE - footer).max(0.0).round());
        }
        old_headers.extend(section.all("w:headerReference").filter_map(|e| Some(package.rel(&main, e.attr("r:id")?)?.target)));
    });
    // They also have some space below, which only shows if they are higher than the margin.
    for part in old_headers {
        let Some(root) = doc.package.xml_mut(&part) else { continue };
        let mut left = 0;
        flow::blocks(root, &mut |_| left += 1);
        flow::blocks_mut(root, &mut |block| {
            left -= 1;
            if left == 0 && block.name == "w:p" {
                let spacing = block.need("w:pPr", &["w:pPr"]).need("w:spacing", &PARAGRAPH_ORDER);
                let own = spacing.number("w:after").unwrap_or(0.0);
                spacing.set("w:after", own + OLD_SPACE);
            }
        });
    }
}

/// How high all paragraphs and tables in something with this width are.
fn height_of(e: &Element, width: f64, reader: &Reader) -> f64 {
    let rules = Rules { tab: reader.looks.tab, origin: Origin::Google, ..Rules::default() };
    let mut height = 0.0;
    flow::blocks(e, &mut |block| {
        if block.name == "w:p" {
            let paragraph = reader.paragraph(block, &[], None);
            let lines = TextLayout::new(&paragraph, width, &rules, None).height();
            height += paragraph.format.before + lines + paragraph.format.after;
            return;
        }
        // The lines of a table take some room as well.
        let table = table::read(block, reader.looks, width);
        let thick = |edge: Option<Edge>| edge.map_or(0.0, |edge| edge.width.max(PIXEL));
        for row in &table.rows {
            let cells = row.cells.iter().map(|cell| {
                let [left, top, right, bottom] = cell.margins;
                let width: f64 = table.widths.iter().skip(cell.column).take(cell.span).sum();
                top + height_of(&cell.element, (width - left - right).max(4.0), reader) + bottom + thick(cell.edges.top)
            });
            height += cells.fold(row.height, f64::max);
        }
        height += PIXEL;
    });
    height
}

/// Switches off what only Word does with Chinese text, and on what Google Docs does with letters.
pub fn plain_rules(styles: &mut Element) {
    let defaults = styles.need("w:docDefaults", &["w:docDefaults"]);
    let order = ["w:rPrDefault", "w:pPrDefault"];
    let letters = defaults.need("w:rPrDefault", &order).need("w:rPr", &["w:rPr"]);
    letters.put(Element::new("w:kern").with("w:val", 2), &LETTER_ORDER);
    let paragraph = defaults.need("w:pPrDefault", &order).need("w:pPr", &["w:pPr"]);
    for name in ["w:overflowPunct", "w:autoSpaceDE", "w:autoSpaceDN"] {
        paragraph.put(Element::new(name).with("w:val", 0), &PARAGRAPH_ORDER);
    }
}

// ---- Fonts of Chinese letters ----

/// Says the font of Chinese letters in the place for Latin ones as well, where there are only Chinese
/// letters. Word does not care, but Google Docs goes by it for the font and the height of lines. It
/// also does not know distances that are given as a number of letters.
pub fn pack(doc: &mut Doc) {
    change_paragraphs(doc, |p, looks| {
        let pieces = inline::take_apart(p);
        let (base, _) = looks.of(p.child("w:pPr").and_then(|ppr| value(ppr, "w:pStyle")), &[]);
        if let Some(indent) = p.at_mut(&["w:pPr", "w:ind"])
            && let Some(letters) = indent.number("w:firstLineChars").filter(|letters| *letters > 0.0)
        {
            let mut first = base.clone();
            let own = pieces.iter().find(|piece| matches!(piece.what, What::Letters(_))).and_then(|piece| piece.style.clone());
            own.iter().for_each(|own| looks.letters_with_look(&mut first, own));
            indent.set("w:firstLine", (letters / 100.0 * first.size * 20.0).round());
        }
        let is_asian = |piece: &Piece| matches!(&piece.what, What::Letters(text) if text.contains(fonts::is_asian));
        if !pieces.iter().any(is_asian) {
            return;
        }
        let mut new = Vec::new();
        for piece in pieces {
            let What::Letters(text) = &piece.what else {
                new.push(piece);
                continue;
            };
            let mut style = base.clone();
            if let Some(own) = &piece.style {
                looks.letters_with_look(&mut style, own);
            }
            let name = style.asian.filter(|name| !name.is_empty() && Some(name) != style.latin.as_ref());
            let packed = name.map(|name| with_name(piece.style.as_deref(), &name));
            for (part, is_asian) in split(text) {
                let style = if is_asian && packed.is_some() { packed.clone() } else { piece.style.clone() };
                new.push(Piece::letters(part, style, piece.around.clone()));
            }
        }
        inline::put_together(p, new);
    });
}

fn with_name(style: Option<&Element>, name: &str) -> Arc<Element> {
    let mut style = style.cloned().unwrap_or_else(|| Element::new("w:rPr"));
    let fonts = style.need("w:rFonts", &LETTER_ORDER);
    // The other place for Latin letters stays, so that this can be undone.
    fonts.unset("w:asciiTheme");
    fonts.set("w:ascii", name);
    style.into()
}

/// Parts with only Chinese letters, and without any. Spaces go with what is before them, like in Word.
fn split(text: &str) -> Vec<(&str, bool)> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut last = None;
    for (at, c) in text.char_indices() {
        let is_asian = fonts::is_asian(c) || c == ' ' && last == Some(true);
        if last.is_some_and(|last| last != is_asian) {
            parts.push((&text[start..at], !is_asian));
            start = at;
        }
        last = Some(is_asian);
    }
    parts.extend(last.map(|is_asian| (&text[start..], is_asian)));
    parts
}

/// Undoes [`pack`], as text that somebody adds would get the wrong font otherwise.
pub fn unpack(doc: &mut Doc) {
    change_paragraphs(doc, |p, looks| {
        let has_name = |style: &Element| style.child("w:rFonts").is_some_and(|fonts| fonts.attr("w:ascii").is_some());
        let mut pieces = inline::take_apart(p);
        if !pieces.iter().any(|piece| piece.style.as_deref().is_some_and(has_name)) {
            return;
        }
        let (base, _) = looks.of(p.child("w:pPr").and_then(|ppr| value(ppr, "w:pStyle")), &[]);
        for piece in &mut pieces {
            let (What::Letters(text), Some(own)) = (&piece.what, &piece.style) else { continue };
            if !has_name(own) || !text.starts_with(fonts::is_asian) || !text.chars().all(|c| c == ' ' || fonts::is_asian(c)) {
                continue;
            }
            let mut style = base.clone();
            looks.letters_with_look(&mut style, own);
            if style.asian.is_some() && style.asian == style.latin {
                piece.style = without_name(own);
            }
        }
        inline::put_together(p, pieces);
    });
}

fn without_name(style: &Element) -> Option<Arc<Element>> {
    let mut style = style.clone();
    if let Some(fonts) = style.child_mut("w:rFonts") {
        let [name, theme] = ["w:hAnsi", "w:hAnsiTheme"].map(|from| fonts.attr(from).map(str::to_owned));
        match name {
            Some(name) => fonts.set("w:ascii", name),
            None => fonts.unset("w:ascii"),
        }
        if let Some(theme) = theme {
            fonts.set("w:asciiTheme", theme);
        }
        if fonts.attrs.is_empty() {
            style.remove("w:rFonts");
        }
    }
    let is_empty = style.children.iter().all(|node| matches!(node, Node::Text(text) if text.trim().is_empty()));
    (!is_empty).then(|| style.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blank::{self, DESIGNS};
    use crate::doc::Story;

    #[test]
    fn lines_are_whole_pixels() {
        // Measured in PDF files and on pages of Google Docs.
        for (size, share, height) in [(11.0, 1.15, 15.0), (12.0, 1.0, 14.25), (12.0, 1.15, 16.5), (14.0, 1.15, 19.5), (16.0, 1.0, 19.5)] {
            assert_eq!(line_height(size, share).round() * PIXEL, height, "{size} {share}");
        }
    }

    /// A document as Google Docs writes it.
    fn from_google(blocks: &str) -> Doc {
        let mut doc = blank::new(&DESIGNS[0]);
        doc.package.insert_xml("docProps/app.xml", Element::new("Properties"), &blank::office("extended-properties"));
        let styles = doc.package.related(doc.main(), "styles").unwrap();
        *doc.package.xml_mut(&styles).unwrap() = build(
            r#"<w:styles><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#,
        );
        doc.body_mut().unwrap().children = build(&format!("<w:body>{blocks}</w:body>")).children;
        doc
    }

    #[test]
    fn documents_get_the_lines_of_google_docs() {
        let own = |before: i64, after: i64| {
            let look = format!(r#"<w:spacing w:before="{before}" w:after="{after}" w:line="276" w:lineRule="auto"/>"#);
            format!("<w:p><w:pPr>{look}</w:pPr><w:r><w:t>a</w:t></w:r></w:p>")
        };
        let mut doc = from_google(&(own(0, 200) + &own(300, 0) + &own(0, 0)));
        settle(&mut doc);
        assert_eq!(origin(&doc.package), Origin::Google);
        let pages = crate::pages::Setter::default().set(&doc, None);
        assert!(pages.paragraphs.iter().all(|laid| laid.text.lines[0].height == 15.0));
        // Only the larger one of two spaces counts, and each line is whole pixels high with its space.
        let tops: Vec<f64> = pages.pages[0].lines().map(|line| line.y).collect();
        let steps: Vec<f64> = tops.windows(2).map(|pair| ((pair[1] - pair[0]) * 100.0).round() / 100.0).collect();
        assert_eq!(steps, [30.5, 15.25]);
    }

    #[test]
    fn a_table_in_a_footer_is_as_high_as_its_highest_cell() {
        let cell = |text: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{text}</w:tc>"#);
        let one = "<w:p><w:r><w:t>one</w:t></w:r></w:p>";
        let table = |cells: &[String]| {
            build(&format!(r#"<w:ftr><w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid><w:tr>{}</w:tr></w:tbl></w:ftr>"#, cells.concat()))
        };
        let doc = from_google("<w:p/>");
        let looks = Looks::new(&doc.package, doc.main());
        let (rels, notes) = (Rels::default(), HashMap::new());
        let reader = Reader { looks: &looks, package: &doc.package, rels: &rels, notes: &notes, numbers: None, own_note: None };
        let high = height_of(&table(&[cell(&one.repeat(3)), cell(one)]), 400.0, &reader);
        assert_eq!(high, height_of(&table(&[cell(&one.repeat(3))]), 400.0, &reader));
        assert!(high > 35.0 && high < 50.0, "{high}");
    }

    #[test]
    fn a_first_line_without_a_place_begins_at_the_side() {
        let settled = |xml: &str| {
            let mut e = build(xml);
            begin_at_the_side(&mut e);
            e.number("w:hanging")
        };
        assert_eq!(settled(r#"<w:ind w:left="720"/>"#), Some(720.0));
        assert_eq!((settled(r#"<w:ind w:left="720" w:firstLine="0"/>"#), settled(r#"<w:ind w:left="0"/>"#)), (None, None));
    }

    #[test]
    fn chinese_fonts_are_said_twice_and_back() {
        let mut doc = blank::new(&DESIGNS[1]);
        let text = "a \u{4E2D}\u{6587} \u{3002}b";
        let run = format!(r#"<w:p><w:r><w:rPr><w:b/><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr><w:t>{text}</w:t></w:r><w:r><w:t>{text}</w:t></w:r></w:p>"#);
        doc.body_mut().unwrap().children[0] = build(&run).into();
        let before = doc.clone();
        pack(&mut doc);
        let names = |doc: &Doc| -> Vec<Option<String>> {
            let p = doc.body().child("w:p").unwrap();
            let name = |r: &Element| r.at(&["w:rPr", "w:rFonts"]).and_then(|f| f.attr("w:ascii")).map(str::to_owned);
            p.all("w:r").map(name).collect()
        };
        let [arial, kai] = ["Arial", "DFKai-SB"].map(|name| Some(name.to_owned()));
        assert_eq!(names(&doc), [arial.clone(), kai.clone(), arial, None, kai, None]);
        assert_eq!(doc.text(&Story::Body), before.text(&Story::Body));
        unpack(&mut doc);
        assert_eq!(names(&doc), names(&before));
    }
}
