//! Changes to things that are more than text: pictures, tables, notes, links, and pages with their
//! headers and footers.

use crate::blank::{self, DESIGNS, office};
use crate::colors::Color;
use crate::doc::{Doc, Story};
use crate::drawing;
use crate::flow::{self, Spot};
use crate::images::Import;
use crate::inline::{self, Piece};
use crate::lists;
use crate::styles::{Kind, Look, Looks};
use crate::table::{self, Merge};
use crate::typing::{self, Copied, PARAGRAPH_ORDER};
use crate::xml::{Element, Node, NS_R, build, escaped};
use std::sync::Arc;

/// Twips in a point.
const TWIPS: f64 = 20.0;

/// What the format allows inside `w:sectPr`, `w:tcPr` and `w:tblPr`, in this order.
const SECTION_ORDER: [&str; 21] = [
    "w:headerReference", "w:footerReference", "w:footnotePr", "w:endnotePr", "w:type", "w:pgSz", "w:pgMar",
    "w:paperSrc", "w:pgBorders", "w:lnNumType", "w:pgNumType", "w:cols", "w:formProt", "w:vAlign", "w:noEndnote",
    "w:titlePg", "w:textDirection", "w:bidi", "w:rtlGutter", "w:docGrid", "w:printerSettings",
];
const CELL_ORDER: [&str; 15] = [
    "w:cnfStyle", "w:tcW", "w:gridSpan", "w:hMerge", "w:vMerge", "w:tcBorders", "w:shd", "w:noWrap", "w:tcMar",
    "w:textDirection", "w:tcFitText", "w:vAlign", "w:hideMark", "w:headers", "w:cellIns",
];
const TABLE_ORDER: [&str; 16] = [
    "w:tblStyle", "w:tblpPr", "w:tblOverlap", "w:bidiVisual", "w:tblStyleRowBandSize", "w:tblStyleColBandSize",
    "w:tblW", "w:jc", "w:tblCellSpacing", "w:tblInd", "w:tblBorders", "w:shd", "w:tblLayout", "w:tblCellMar",
    "w:tblLook", "w:tblCaption",
];

/// How the pages of a document look, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageChange {
    /// Width and height as if it was upright.
    Paper(f64, f64),
    Turned(bool),
    /// The same on all sides.
    Margins(f64),
    Columns(usize),
}

/// A change to the table around the cursor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TableChange {
    /// `true` for below or right of the cursor.
    AddRow(bool),
    AddColumn(bool),
    RemoveRow,
    RemoveColumn,
    Remove,
}

/// Makes usual text of changes that wait for a decision, in the way it is shown.
fn accept_changes(e: &mut Element) {
    let is_change = |node: &Node| {
        let name = node.element().map_or("", |e| e.name.as_str());
        matches!(name, "w:ins" | "w:moveTo" | "w:del" | "w:moveFrom") || name.ends_with("PrChange")
    };
    while e.children.iter().any(is_change) {
        let children = std::mem::take(&mut e.children);
        e.children = children
            .into_iter()
            .flat_map(|node| match node {
                Node::Element(own) if own.name == "w:ins" || own.name == "w:moveTo" => own.children.clone(),
                node if is_change(&node) => Vec::new(),
                node => vec![node],
            })
            .collect();
    }
}

fn val(name: &str, value: impl ToString) -> Element {
    Element::new(name).with("w:val", value)
}

fn width(name: &str, twips: i64) -> Element {
    Element::new(name).with("w:w", twips).with("w:type", "dxa")
}

/// Paper, margins, header, footer and columns of a section, in case it does not say so.
fn complete(section: &mut Element) {
    if section.child("w:pgSz").is_none() {
        section.put(Element::new("w:pgSz").with("w:w", 11906).with("w:h", 16838), &SECTION_ORDER);
    }
    if section.child("w:pgMar").is_none() {
        let mut e = Element::new("w:pgMar");
        [("w:top", 1440), ("w:right", 1440), ("w:bottom", 1440), ("w:left", 1440), ("w:header", 720), ("w:footer", 720), ("w:gutter", 0)]
            .iter()
            .for_each(|(name, value)| e.set(name, value));
        section.put(e, &SECTION_ORDER);
    }
}

/// A row or cell of a table, given by the way to it.
struct Cells {
    table: Vec<usize>,
    row: usize,
    /// The column that the cell begins in, and how many it covers.
    column: usize,
    span: usize,
}

impl Doc {
    fn looks(&self) -> Looks {
        Looks::new(&self.package, self.main())
    }

    // ---- Looks and lists ----

    /// The id of the look with this name. If the document does not have it, it gets the usual one.
    pub fn need_look(&mut self, name: &str, kind: Kind) -> String {
        let find = |doc: &Doc| {
            let part = doc.package.related(doc.main(), "styles")?;
            let kind = match kind {
                Kind::Paragraph => "paragraph",
                Kind::Letters => "character",
                Kind::Table => "table",
                Kind::List => "numbering",
            };
            let is_it = |e: &&Element| {
                let own = e.child("w:name").and_then(|n| n.attr("w:val")).unwrap_or_default();
                e.attr("w:type").unwrap_or("paragraph") == kind && own.eq_ignore_ascii_case(name)
            };
            let e = doc.package.xml(&part)?.all("w:style").find(is_it)?;
            e.attr("w:styleId").map(str::to_owned)
        };
        if let Some(id) = find(self) {
            return id;
        }
        let Some(mut look) = blank::look(name, &DESIGNS[0]) else { return String::new() };
        let part = self.need_part("styles", "word/styles.xml", "w:styles", "wordprocessingml.styles");
        // In other languages, the usual look has another id.
        let looks = self.looks();
        // Its colors are those of this document. Not every program reads them from the theme.
        look.walk_mut(&mut |e| {
            for name in ["w:color", "w:fill", "w:val"] {
                let has_own = e.attr(name).is_some_and(|own| Color::from_hex(own).is_some());
                if let Some(color) = looks.theme.color(e, name).filter(|_| has_own) {
                    e.set(name, color.hex());
                }
            }
        });
        let usual = looks.usual.clone();
        for name in ["w:basedOn", "w:next"] {
            if let Some(e) = look.child_mut(name)
                && e.attr("w:val") == Some("Normal")
                && !usual.is_empty()
            {
                e.set("w:val", &usual);
            }
        }
        if looks.get("TableNormal").is_none() && look.child("w:basedOn").is_some_and(|e| e.attr("w:val") == Some("TableNormal")) {
            look.remove("w:basedOn");
        }
        let mut id = look.attr("w:styleId").unwrap_or_default().to_owned();
        while looks.get(&id).is_some() {
            id.push('1');
        }
        look.set("w:styleId", &id);
        if let Some(styles) = self.package.xml_mut(&part) {
            styles.push(look);
        }
        id
    }

    /// The name of a part next to the main one, which is added if it is not there.
    fn need_part(&mut self, kind: &str, name: &str, root: &str, content_type: &str) -> String {
        let main = self.main().to_owned();
        if let Some(name) = self.package.related(&main, kind) {
            return name;
        }
        let name = match self.package.contains(name) {
            true => self.package.free_name(name.strip_suffix(".xml").unwrap_or(name), ".xml"),
            false => name.to_owned(),
        };
        self.package.insert_xml(&name, blank::part(root, ""), &office(content_type));
        self.package.relate(&main, kind, &name);
        name
    }

    fn numbering(&mut self) -> Option<&mut Element> {
        let part = self.need_part("numbering", "word/numbering.xml", "w:numbering", "wordprocessingml.numbering");
        self.package.xml_mut(&part)
    }

    /// Adds a list, and returns its id.
    pub fn add_list(&mut self, has_numbers: bool) -> Option<String> {
        self.numbering().map(|numbering| lists::add(numbering, has_numbers))
    }

    /// Lets a level of a new list begin with this number.
    pub fn begin_list_at(&mut self, id: &str, level: usize, start: i64) {
        self.numbering().into_iter().for_each(|numbering| lists::begin_at(numbering, id, level, start));
    }

    /// Adds a list that looks like another one but counts from the start.
    pub fn restart_list(&mut self, id: &str) -> Option<String> {
        lists::restart(self.numbering()?, id)
    }

    // ---- Pictures and links ----

    /// Puts a picture into the text, and returns the place behind it.
    pub fn add_picture(&mut self, story: &Story, at: Spot, new: &Import, width: f64, height: f64) -> Spot {
        let Some(part) = self.part_of(story) else { return at };
        let file = self.package.add_bytes("word/media/image", new.ending, new.bytes.clone().into(), new.content_type);
        let rel = self.package.relate(&part, "image", &file);
        let last = self.last_drawing(&part);
        let picture = drawing::picture(&rel, last + 1, &format!("Picture {}", last + 1), width, height);
        self.story_mut(story).map_or(at, |body| typing::insert_sign(body, at, picture))
    }

    /// The largest number that a drawing in a part has.
    fn last_drawing(&self, part: &str) -> u32 {
        let mut last = 0;
        self.package.xml(part).into_iter().for_each(|root| {
            root.walk(&mut |e| {
                if e.name == "wp:docPr" {
                    last = last.max(e.number("id").unwrap_or(0.0) as u32);
                }
            });
        });
        last
    }

    /// Changes something about the picture at a place.
    pub fn change_picture(&mut self, story: &Story, at: Spot, change: impl FnOnce(&mut Element)) {
        let Some(p) = self.story_mut(story).and_then(|body| flow::paragraph_mut(body, at.paragraph)) else { return };
        let mut pieces = inline::take_apart(p);
        let mut start = 0;
        for piece in &mut pieces {
            if start == at.at
                && piece.length() > 0
                && let inline::What::Sign(e) = &mut piece.what
            {
                change(Arc::make_mut(e));
                inline::put_together(p, pieces);
                return;
            }
            start += piece.length();
        }
    }

    /// Lets text lead to an address, to a place in the document if it begins with `#`, or nowhere.
    pub fn set_link(&mut self, story: &Story, from: Spot, to: Spot, address: Option<&str>) {
        let Some(part) = self.part_of(story) else { return };
        let link = address.map(|address| match address.strip_prefix('#') {
            Some(place) => Element::new("w:hyperlink").with("w:anchor", place),
            None => {
                let rel = self.package.relate_outside(&part, "hyperlink", address);
                Element::new("w:hyperlink").with("xmlns:r", NS_R).with("r:id", rel)
            }
        });
        let look = link.is_some().then(|| self.need_look("Hyperlink", Kind::Letters));
        if let Some(body) = self.story_mut(story) {
            typing::set_link(body, from, to, link, look.as_deref());
        }
    }

    // ---- Copied text ----

    /// Puts text into a place that was copied from this or another document.
    pub fn paste(&mut self, story: &Story, at: Spot, from: &Doc, source: &Story, copied: &Copied) -> Spot {
        let (Some(old_part), Some(part)) = (from.part_of(source), self.part_of(story)) else { return at };
        let (old, new) = (from.looks(), self.looks());
        let is_same_kind = |id: &str| {
            let (Some(a), Some(b)) = (old.get(id), new.get(id)) else { return false };
            a.name.eq_ignore_ascii_case(&b.name)
        };
        let has_same_lists = from.package.related(from.main(), "numbering").and_then(|n| from.package.tree(&n).cloned())
            == self.package.related(self.main(), "numbering").and_then(|n| self.package.tree(&n).cloned());
        let mut taken = Vec::new();
        self.body().walk(&mut |e| {
            if e.name == "w:footnoteReference" || e.name == "w:endnoteReference" {
                taken.push((e.name.clone(), e.attr("w:id").map(str::to_owned)));
            }
        });
        let mut copied = copied.clone();
        let mut last = self.last_drawing(&part);
        for block in &mut copied.blocks {
            block.walk_mut(&mut |e| {
                accept_changes(e);
                if e.name == "wp:docPr" {
                    last += 1;
                    e.set("id", last);
                }
                e.children.retain(|node| {
                    let Some(e) = node.element() else { return true };
                    match e.name.as_str() {
                        "w:pStyle" | "w:rStyle" | "w:tblStyle" => is_same_kind(e.attr("w:val").unwrap_or_default()),
                        "w:numPr" => has_same_lists,
                        // Every note belongs to one place.
                        "w:footnoteReference" | "w:endnoteReference" => {
                            has_same_lists && !taken.contains(&(e.name.clone(), e.attr("w:id").map(str::to_owned)))
                        }
                        "w:commentReference" => false,
                        _ => true,
                    }
                });
                for name in ["r:embed", "r:id", "r:link", "r:pict"] {
                    let Some(rel) = e.attr(name).and_then(|id| from.package.rel(&old_part, id)) else { continue };
                    let id = match rel.is_outside {
                        true => self.package.relate_outside(&part, &rel.kind, &rel.target),
                        false if from.package.contains(&rel.target) && rel.kind == "image" => {
                            let Some(file) = self.package.adopt(&from.package, &rel.target) else { continue };
                            self.package.relate(&part, &rel.kind, &file)
                        }
                        false => continue,
                    };
                    e.set(name, id);
                }
            });
        }
        self.story_mut(story).map_or(at, |body| typing::paste(body, at, &copied))
    }

    // ---- Notes ----

    /// Adds a note at the foot of the page, and returns the text of the note.
    pub fn add_note(&mut self, at: Spot) -> Option<Story> {
        let part = self.need_part("footnotes", "word/footnotes.xml", "w:footnotes", "wordprocessingml.footnotes");
        let text = self.need_look("footnote text", Kind::Paragraph);
        let sign = self.need_look("footnote reference", Kind::Letters);
        let notes = self.package.xml_mut(&part)?;
        for (id, kind) in [("-1", "separator"), ("0", "continuationSeparator")] {
            if !notes.all("w:footnote").any(|e| e.attr("w:type") == Some(kind)) {
                let near = build(r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>"#);
                let line = Element::new("w:p").add(near).add(Element::new("w:r").add(Element::new(&format!("w:{kind}"))));
                notes.push(Element::new("w:footnote").with("w:type", kind).with("w:id", id).add(line));
            }
        }
        let last = notes.all("w:footnote").filter_map(|e| e.number("w:id")).fold(0.0, f64::max);
        let id = (last as i64 + 1).to_string();
        let raised = || Element::new("w:rPr").add(val("w:rStyle", &sign));
        let space = build(r#"<w:r><w:t xml:space="preserve"> </w:t></w:r>"#);
        let p = Element::new("w:p")
            .add(Element::new("w:pPr").add(val("w:pStyle", &text)))
            .add(Element::new("w:r").add(raised()).add(Element::new("w:footnoteRef")))
            .add(space);
        notes.push(Element::new("w:footnote").with("w:id", &id).add(p));

        let p = flow::paragraph_mut(self.body_mut()?, at.paragraph)?;
        let mut pieces = inline::take_apart(p);
        let reference = Element::new("w:footnoteReference").with("w:id", &id);
        let new = Piece::sign(reference, Some(Arc::new(raised())), Vec::new());
        let index = typing::place_of(&mut pieces, at.at);
        pieces.insert(index, new);
        inline::put_together(p, pieces);
        Some(Story::Note('f', id))
    }

    // ---- Tables ----

    /// Adds a table with empty cells, and returns the first paragraph in it.
    pub fn add_table(&mut self, story: &Story, at: Spot, rows: usize, columns: usize, room: f64) -> Spot {
        let look = self.need_look(blank::TABLE_LOOKS[0], Kind::Table);
        let own = (room * TWIPS / columns.max(1) as f64).round() as i64;
        let about = Element::new("w:tblPr")
            .add(val("w:tblStyle", look))
            .add(Element::new("w:tblW").with("w:w", 5000).with("w:type", "pct"))
            .add(table_parts());
        let mut grid = Element::new("w:tblGrid");
        (0..columns).for_each(|_| grid.push(Element::new("w:gridCol").with("w:w", own)));
        let mut table = Element::new("w:tbl").add(about).add(grid);
        for _ in 0..rows {
            let mut row = Element::new("w:tr");
            for _ in 0..columns {
                let about = Element::new("w:tcPr").add(width("w:tcW", own));
                row.push(Element::new("w:tc").add(about).add(Element::new("w:p")));
            }
            table.push(row);
        }
        let Some(body) = self.story_mut(story) else { return at };
        let mut at = at;
        if at.at > 0 {
            at = typing::insert(body, at, "\n");
        }
        let Some(way) = flow::path(body, at.paragraph) else { return at };
        let Some((last, before)) = way.split_last() else { return at };
        let Some(parent) = (if before.is_empty() { Some(body) } else { flow::at_mut(body, before) }) else { return at };
        // Tables that touch each other become one.
        let is_after_table = *last > 0 && parent.children[*last - 1].is("w:tbl");
        let mut new: Vec<Node> = vec![table.into()];
        if is_after_table {
            new.insert(0, Element::new("w:p").into());
        }
        parent.children.splice(*last..*last, new);
        Spot::new(at.paragraph + is_after_table as usize, 0)
    }

    /// The table and the cell that a paragraph is in.
    fn cell(&self, story: &Story, paragraph: usize) -> Option<Cells> {
        let body = self.story(story)?;
        let table = flow::around(body, paragraph, "w:tbl")?;
        let cell = flow::at(body, &flow::around(body, paragraph, "w:tc")?)?;
        let rows = table::rows(flow::at(body, &table)?);
        for (row, e) in rows.into_iter().enumerate() {
            let mut column = table::skipped(e);
            for own in table::cells(e) {
                let span = table::span(own);
                if Arc::ptr_eq(own, cell) {
                    return Some(Cells { table, row, column, span });
                }
                column += span;
            }
        }
        None
    }

    /// The number of the first paragraph in a cell, or in the closest one that is there.
    fn paragraph_in(&self, story: &Story, table: &[usize], row: usize, column: usize) -> Option<usize> {
        let body = self.story(story)?;
        let e = flow::at(body, table)?;
        let rows = table::rows(e);
        let row = rows.get(row.min(rows.len().max(1) - 1))?;
        let mut start = table::skipped(row);
        let mut found = None;
        for cell in table::cells(row) {
            if found.is_none() || start <= column {
                found = Some(cell);
            }
            start += table::span(cell);
        }
        let first = found?;
        let mut number = flow::first_in(body, table);
        let mut result = None;
        for own in rows.iter().flat_map(|row| table::cells(row)) {
            let is_it = Arc::ptr_eq(own, first);
            if is_it {
                result = Some(number);
            }
            number += flow::count(own);
        }
        result
    }

    /// Changes the table around a paragraph, and returns where the cursor goes.
    pub fn change_table(&mut self, story: &Story, paragraph: usize, change: TableChange) -> Option<Spot> {
        let at = self.cell(story, paragraph)?;
        let rows = table::rows(flow::at(self.story(story)?, &at.table)?).len();
        let first = flow::first_in(self.story(story)?, &at.table);
        let table = flow::at_mut(self.story_mut(story)?, &at.table)?;
        let (row, column) = match change {
            TableChange::AddRow(is_below) => {
                add_row(table, at.row, is_below);
                (at.row + is_below as usize, at.column)
            }
            TableChange::AddColumn(is_right) => {
                let edge = if is_right { at.column + at.span } else { at.column };
                add_column(table, edge, is_right);
                (at.row, edge)
            }
            TableChange::RemoveRow if rows > 1 => {
                remove_row(table, at.row);
                (at.row.min(rows - 2), at.column)
            }
            TableChange::RemoveColumn if remove_column(table, at.column) => (at.row, at.column.max(1) - 1),
            TableChange::RemoveRow | TableChange::RemoveColumn | TableChange::Remove => {
                self.remove_block(story, &at.table);
                return Some(Spot::new(first.min(flow::count(self.story(story)?).max(1) - 1), 0));
            }
        };
        self.paragraph_in(story, &at.table, row, column).map(|paragraph| Spot::new(paragraph, 0))
    }

    /// Takes a block out. There is always a paragraph left.
    fn remove_block(&mut self, story: &Story, way: &[usize]) {
        let (Some(body), Some((last, before))) = (self.story_mut(story), way.split_last()) else { return };
        let Some(parent) = (if before.is_empty() { Some(body) } else { flow::at_mut(body, before) }) else { return };
        parent.children.remove(*last);
        let next = parent.children.get(*last);
        if !next.is_some_and(|n| n.is("w:p")) && !(*last > 0 && next.is_none() && parent.children[*last - 1].is("w:p")) {
            parent.children.insert(*last, Element::new("w:p").into());
        }
    }

    /// The name of the look that the table around a paragraph has.
    pub fn table_look(&self, story: &Story, paragraph: usize) -> Option<String> {
        let at = self.cell(story, paragraph)?;
        let table = flow::at(self.story(story)?, &at.table)?;
        let id = table.at(&["w:tblPr", "w:tblStyle"]).and_then(|e| e.attr("w:val"));
        self.looks().table_chain(id).last().map(|look: &&Look| look.name.clone())
    }

    /// Gives a table one of [`blank::TABLE_LOOKS`]. Lines and colors of its own go away.
    pub fn set_table_look(&mut self, story: &Story, paragraph: usize, name: &str) {
        let Some(at) = self.cell(story, paragraph) else { return };
        let id = self.need_look(name, Kind::Table);
        let Some(table) = self.story_mut(story).and_then(|body| flow::at_mut(body, &at.table)) else { return };
        let about = table.need("w:tblPr", &["w:tblPr", "w:tblGrid"]);
        about.remove_any(&["w:tblBorders", "w:shd"]);
        about.put(val("w:tblStyle", id), &TABLE_ORDER);
        let look = table_parts();
        about.put(look, &TABLE_ORDER);
        each_cell(table, &mut |_, _, cell| {
            if let Some(about) = cell.child_mut("w:tcPr") {
                about.remove_any(&["w:tcBorders", "w:shd"]);
            }
        });
    }

    /// The color behind the cells from one paragraph to another.
    pub fn set_cell_fill(&mut self, story: &Story, from: usize, to: usize, color: Option<Color>) {
        for paragraph in from..=to {
            let Some(body) = self.story_mut(story) else { return };
            let Some(way) = flow::around(body, paragraph, "w:tc") else { continue };
            let Some(cell) = flow::at_mut(body, &way) else { continue };
            let about = cell.need("w:tcPr", &["w:tcPr"]);
            about.put(match color {
                Some(color) => val("w:shd", "clear").with("w:color", "auto").with("w:fill", color.hex()),
                None => val("w:shd", "clear").with("w:color", "auto").with("w:fill", "auto"),
            }, &CELL_ORDER);
        }
    }

    /// Moves the line between two columns of the table around a paragraph, in points.
    pub fn move_column_edge(&mut self, story: &Story, paragraph: usize, widths: &[f64], edge: usize, by: f64) {
        const LEAST: f64 = 12.0;
        let Some(at) = self.cell(story, paragraph) else { return };
        if edge == 0 || edge > widths.len() {
            return;
        }
        let mut widths = widths.to_vec();
        let right = widths.get(edge).map_or(f64::MAX, |width| width - LEAST);
        let by = by.clamp(LEAST - widths[edge - 1], right.max(0.0));
        widths[edge - 1] += by;
        if let Some(next) = widths.get_mut(edge) {
            *next -= by;
        }
        if let Some(table) = self.story_mut(story).and_then(|body| flow::at_mut(body, &at.table)) {
            let twips: Vec<i64> = widths.iter().map(|w| (w * TWIPS).round() as i64).collect();
            set_widths(table, &twips);
        }
    }

    // ---- Pages ----

    pub fn change_pages(&mut self, change: PageChange) {
        self.change_sections(|section| {
            complete(section);
            let get = |e: &Element, name: &str| e.number(name).unwrap_or(0.0);
            match change {
                PageChange::Paper(width, height) => {
                    let Some(size) = section.child_mut("w:pgSz") else { return };
                    let is_turned = get(size, "w:w") > get(size, "w:h");
                    let (w, h) = if is_turned { (height, width) } else { (width, height) };
                    size.set("w:w", (w * TWIPS).round() as i64);
                    size.set("w:h", (h * TWIPS).round() as i64);
                    size.unset("w:code");
                }
                PageChange::Turned(is_turned) => {
                    let Some(size) = section.child_mut("w:pgSz") else { return };
                    let (w, h) = (get(size, "w:w"), get(size, "w:h"));
                    let (short, long) = (w.min(h) as i64, w.max(h) as i64);
                    size.set("w:w", if is_turned { long } else { short });
                    size.set("w:h", if is_turned { short } else { long });
                    match is_turned {
                        true => size.set("w:orient", "landscape"),
                        false => size.unset("w:orient"),
                    }
                }
                PageChange::Margins(side) => {
                    let Some(margins) = section.child_mut("w:pgMar") else { return };
                    let side = (side * TWIPS).round() as i64;
                    ["w:top", "w:right", "w:bottom", "w:left"].iter().for_each(|name| margins.set(name, side));
                    // Headers have to fit in there.
                    for name in ["w:header", "w:footer"] {
                        let own = get(margins, name).min(side as f64 / 2.0) as i64;
                        margins.set(name, own);
                    }
                }
                PageChange::Columns(count) => {
                    let mut columns = Element::new("w:cols").with("w:space", if count > 1 { 480 } else { 720 });
                    if count > 1 {
                        columns.set("w:num", count);
                    }
                    section.put(columns, &SECTION_ORDER);
                }
            }
        });
    }

    /// The header or footer that a section shows on pages of a kind, which is added if there is none.
    pub fn need_margin(&mut self, section: usize, kind: usize, is_footer: bool) -> Option<String> {
        let name = if is_footer { "w:footerReference" } else { "w:headerReference" };
        let kind_name = ["default", "first", "even"][kind.min(2)];
        let main = self.main().to_owned();
        let has_kind = |e: &&Element| e.name == name && e.attr("w:type").unwrap_or("default") == kind_name;
        let sections = self.sections();
        for section in sections.iter().take(section + 1).rev() {
            let id = section.elements().find(has_kind).and_then(|e| e.attr("r:id"));
            if let Some(rel) = id.and_then(|id| self.package.rel(&main, id)) {
                return Some(rel.target);
            }
        }
        // All sections share it, unless an earlier one has something else.
        self.add_margin(0, kind, is_footer)
    }

    /// Adds a header or footer to a section, and to the ones after it that do not have their own.
    pub fn add_margin(&mut self, section: usize, kind: usize, is_footer: bool) -> Option<String> {
        let (word, name) = if is_footer { ("footer", "w:footerReference") } else { ("header", "w:headerReference") };
        let kind_name = ["default", "first", "even"][kind.min(2)];
        let main = self.main().to_owned();
        let look = self.need_look(word, Kind::Paragraph);
        let part = self.package.free_name(&format!("word/{word}"), ".xml");
        let root = if is_footer { "w:ftr" } else { "w:hdr" };
        let tree = blank::part(root, &format!(r#"<w:p><w:pPr><w:pStyle w:val="{}"/></w:pPr></w:p>"#, escaped(&look)));
        self.package.insert_xml(&part, tree, &office(&format!("wordprocessingml.{word}")));
        let rel = self.package.relate(&main, word, &part);
        let mut index = 0;
        self.change_sections(|own| {
            if index == section {
                complete(own);
                let e = Element::new(name).with("xmlns:r", NS_R).with("w:type", kind_name).with("r:id", &rel);
                own.children.insert(0, e.into());
            }
            index += 1;
        });
        Some(part)
    }

    /// Whether the pages have numbers at their foot.
    pub fn has_page_numbers(&self) -> bool {
        self.margins("footer").iter().any(|part| {
            let mut has = false;
            self.package.xml(part).into_iter().for_each(|root| flow::each(root, &mut |p| has |= is_page_number(p)));
            has
        })
    }

    /// The parts with the headers or footers that are in use.
    fn margins(&self, word: &str) -> Vec<String> {
        let name = format!("w:{word}Reference");
        let ids: Vec<String> = self
            .sections()
            .iter()
            .flat_map(|section| section.all(&name).filter_map(|e| e.attr("r:id").map(str::to_owned)))
            .collect();
        ids.iter().filter_map(|id| self.package.rel(self.main(), id)).map(|rel| rel.target).collect()
    }

    pub fn set_page_numbers(&mut self, is_on: bool) {
        if !is_on {
            for part in self.margins("footer") {
                let Some(root) = self.package.xml(&part) else { continue };
                let mut numbers = Vec::new();
                let mut index = 0;
                flow::each(root, &mut |p| {
                    numbers.extend(is_page_number(p).then_some(index));
                    index += 1;
                });
                let Some(root) = self.package.xml_mut(&part) else { continue };
                for paragraph in numbers.into_iter().rev() {
                    let end = typing::length_of(root, paragraph);
                    typing::remove(root, Spot::new(paragraph, 0), Spot::new(paragraph, end));
                }
            }
            return;
        }
        let mut parts = self.margins("footer");
        if parts.is_empty() {
            parts.extend(self.need_margin(0, 0, true));
        }
        let look = self.need_look("footer", Kind::Paragraph);
        for part in parts {
            let Some(root) = self.package.xml_mut(&part) else { continue };
            let number = build(&format!(
                r#"<w:p><w:pPr><w:pStyle w:val="{}"/><w:jc w:val="center"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
                escaped(&look)
            ));
            let last = flow::count(root).max(1) - 1;
            let is_empty = flow::paragraph(root, last).is_some_and(|p| inline::text(p).is_empty());
            match flow::path(root, last).filter(|way| is_empty && way.len() == 1) {
                Some(way) => root.children[way[0]] = number.into(),
                None => root.push(number),
            }
        }
    }

    // ---- The list of contents ----

    /// The paragraphs with the list of contents, from the first to the last one.
    pub fn contents(&self) -> Option<(usize, usize)> {
        let (mut index, mut found, mut depth) = (0, None, 0i32);
        flow::each(self.body(), &mut |p| {
            for piece in inline::take_apart(p) {
                match (&found, piece.field_mark(), &piece.what) {
                    (None, _, inline::What::Hidden(e)) if e.name == "w:instrText" && e.text().trim_start().starts_with("TOC") => {
                        found = Some((index, usize::MAX));
                        depth = 1;
                    }
                    (Some((start, usize::MAX)), Some(mark), _) => {
                        depth += match mark {
                            "begin" => 1,
                            "end" => -1,
                            _ => 0,
                        };
                        if depth == 0 {
                            found = Some((*start, index));
                        }
                    }
                    _ => {}
                }
            }
            index += 1;
        });
        found.filter(|(_, end)| *end != usize::MAX)
    }

    /// Writes the list of contents, or writes it again. The headings come with their level, their
    /// text and the number of their page. Returns the first paragraph behind it.
    pub fn write_contents(&mut self, at: usize, headings: &[(usize, String, usize, String)], room: f64) -> Option<Spot> {
        // Each heading needs a place that the list can lead to.
        let mut places = Vec::new();
        for (_, _, paragraph, _) in headings {
            let p = flow::paragraph_mut(self.body_mut()?, *paragraph)?;
            let known = p.all("w:bookmarkStart").filter_map(|e| e.attr("w:name")).find(|name| name.starts_with("_Toc"));
            if let Some(name) = known {
                places.push(name.to_owned());
                continue;
            }
            let name = format!("_Toc{}", 700_000_000 + paragraph);
            let id = 700_000 + *paragraph as i64;
            let start = p.children.iter().position(|n| !n.is("w:pPr")).unwrap_or(p.children.len());
            p.children.insert(start, Element::new("w:bookmarkStart").with("w:id", id).with("w:name", &name).into());
            p.push(Element::new("w:bookmarkEnd").with("w:id", id));
            places.push(name);
        }
        let looks = ["toc 1", "toc 2", "toc 3"].map(|name| self.need_look(name, Kind::Paragraph));
        let field = |kind: &str| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
        let code = |code: &str| format!(r#"<w:r><w:instrText xml:space="preserve"> {code} </w:instrText></w:r>"#);
        let start = format!("{}{}{}", field("begin"), code(r#"TOC \o "1-3" \h \z \u"#), field("separate"));
        let right = (room * TWIPS).round() as i64;
        let mut lines = Vec::new();
        for (index, ((level, text, _, page), place)) in headings.iter().zip(&places).enumerate() {
            let look = escaped(&looks[(*level).min(2)]);
            let first = if index == 0 { start.as_str() } else { "" };
            let text = escaped(&text.replace(['\n', '\t', inline::THING], " "));
            let number = format!(
                "{}{}{}<w:r><w:t>{}</w:t></w:r>{}",
                field("begin"), code(&format!(r"PAGEREF {place} \h")), field("separate"), escaped(page), field("end"),
            );
            lines.push(build(&format!(
                r#"<w:p><w:pPr><w:pStyle w:val="{look}"/><w:tabs><w:tab w:val="right" w:leader="dot" w:pos="{right}"/></w:tabs></w:pPr>{first}<w:hyperlink w:anchor="{place}" w:history="1"><w:r><w:t xml:space="preserve">{text}</w:t></w:r><w:r><w:tab/></w:r>{number}</w:hyperlink></w:p>"#
            )));
        }
        if lines.is_empty() {
            lines.push(build(&format!("<w:p>{start}</w:p>")));
        }
        let end = build(&field("end"));
        let count = lines.len();
        if let Some(last) = lines.last_mut() {
            last.push(end);
        }
        let old = self.contents();
        let body = self.body_mut()?;
        let from = old.map_or(at, |(start, _)| start);
        let way = flow::path(body, from)?;
        let last_way = old.and_then(|(_, end)| flow::path(body, end)).unwrap_or(way.clone());
        let (index, before) = way.split_last()?;
        let last = if last_way.len() == way.len() { *last_way.last()? } else { *index };
        let parent = if before.is_empty() { body } else { flow::at_mut(body, before)? };
        // The first time, the list goes in front of the paragraph with the cursor.
        let range = if old.is_some() { *index..last + 1 } else { *index..*index };
        parent.children.splice(range, lines.into_iter().map(Node::from));
        Some(Spot::new(from + count, 0))
    }
}

/// Whether a paragraph has nothing but the number of the page.
fn is_page_number(p: &Element) -> bool {
    let pieces = inline::take_apart(p);
    let mut code = String::new();
    for piece in &pieces {
        if let inline::What::Hidden(e) = &piece.what
            && e.name == "w:instrText"
        {
            code.push_str(&e.text());
        }
        for around in &piece.around {
            code.push_str(around.element.attr("w:instr").unwrap_or_default());
        }
    }
    let text = inline::text(p);
    let is_number = |c: char| c.is_ascii_digit() || c.is_whitespace() || "-/ivxlcIVXLC".contains(c);
    code.contains("PAGE") && !code.contains("PAGEREF") && text.chars().all(is_number)
}

// ---- Inside of tables ----

/// Calls `change` for every cell, with its row and the column that it begins in.
fn each_cell(table: &mut Element, change: &mut impl FnMut(usize, usize, &mut Element)) {
    fn rows(e: &mut Element, number: &mut usize, change: &mut impl FnMut(usize, usize, &mut Element)) {
        for e in e.elements_mut() {
            match e.name.as_str() {
                "w:tr" => {
                    let mut column = table::skipped(e);
                    cells(e, *number, &mut column, change);
                    *number += 1;
                }
                "w:sdt" | "w:sdtContent" | "w:customXml" => rows(e, number, change),
                _ => {}
            }
        }
    }
    fn cells(e: &mut Element, row: usize, column: &mut usize, change: &mut impl FnMut(usize, usize, &mut Element)) {
        for e in e.elements_mut() {
            match e.name.as_str() {
                "w:tc" => {
                    let span = table::span(e);
                    change(row, *column, e);
                    *column += span;
                }
                "w:sdt" | "w:sdtContent" | "w:customXml" => cells(e, row, column, change),
                _ => {}
            }
        }
    }
    rows(table, &mut 0, change);
}

/// Changes the parent of all rows, or of all cells of a row.
fn holder_of<'a>(e: &'a mut Element, name: &str, index: usize) -> Option<(&'a mut Element, usize)> {
    fn find(e: &Element, name: &str, left: &mut usize, way: &mut Vec<usize>) -> bool {
        for (index, child) in e.children.iter().enumerate() {
            let Some(child) = child.element() else { continue };
            way.push(index);
            if child.name == name {
                if *left == 0 {
                    return true;
                }
                *left -= 1;
            } else if matches!(child.name.as_str(), "w:sdt" | "w:sdtContent" | "w:customXml") && find(child, name, left, way) {
                return true;
            }
            way.pop();
        }
        false
    }
    let mut way = Vec::new();
    if !find(e, name, &mut index.clone(), &mut way) {
        return None;
    }
    let last = way.pop()?;
    Some((if way.is_empty() { e } else { flow::at_mut(e, &way)? }, last))
}

/// A cell without its text. The next text in it looks the same.
fn emptied(cell: &Element) -> Element {
    let mut new = Element::new("w:tc");
    new.children.extend(cell.child("w:tcPr").cloned().map(Node::from));
    let mut p = Element::new("w:p");
    if let Some(old) = cell.child("w:p") {
        let mut properties = old.child("w:pPr").cloned().unwrap_or_else(|| Element::new("w:pPr"));
        properties.remove_any(&["w:numPr", "w:sectPr"]);
        let style = old.elements().find(|e| e.name == "w:r").and_then(|r| r.child("w:rPr")).cloned();
        if let Some(style) = style {
            properties.put(style, &PARAGRAPH_ORDER);
        }
        if !properties.children.is_empty() {
            p.push(properties);
        }
    }
    new.push(p);
    new
}

fn add_row(table: &mut Element, row: usize, is_below: bool) {
    let rows = table::rows(table);
    let Some(source) = rows.get(row).map(|e| (***e).clone()) else { return };
    // Cells that go on below the new row include it.
    let next = rows.get(if is_below { row + 1 } else { row });
    let goes_on: Vec<usize> = next.map_or(Vec::new(), |next| {
        let mut column = table::skipped(next);
        let mut found = Vec::new();
        for cell in table::cells(next) {
            if table::merge(cell) == Merge::GoesOn {
                found.push(column);
            }
            column += table::span(cell);
        }
        found
    });
    let mut new = Element::new("w:tr");
    if let Some(about) = source.child("w:trPr") {
        let mut about = about.clone();
        about.remove_any(&["w:tblHeader", "w:ins", "w:del"]);
        new.push(about);
    }
    let mut column = table::skipped(&source);
    for cell in table::cells(&source) {
        let mut own = emptied(cell);
        if let Some(about) = own.child_mut("w:tcPr") {
            match goes_on.contains(&column) {
                true => about.put(Element::new("w:vMerge"), &CELL_ORDER),
                false => about.remove("w:vMerge"),
            }
        }
        column += table::span(cell);
        new.push(own);
    }
    if let Some((parent, index)) = holder_of(table, "w:tr", row) {
        parent.children.insert(index + is_below as usize, new.into());
    }
}

fn remove_row(table: &mut Element, row: usize) {
    // Cells that begin in this row begin in the next one from now on.
    let mut starts = Vec::new();
    each_cell(table, &mut |number, column, cell| {
        if number == row && table::merge(cell) == Merge::Start {
            starts.push(column);
        }
        if number == row + 1 && starts.contains(&column) && table::merge(cell) == Merge::GoesOn {
            cell.need("w:tcPr", &["w:tcPr"]).put(val("w:vMerge", "restart"), &CELL_ORDER);
        }
    });
    if let Some((parent, index)) = holder_of(table, "w:tr", row) {
        parent.children.remove(index);
    }
}

/// The width of every column in twips.
fn grid(table: &Element) -> Vec<i64> {
    let columns = table.child("w:tblGrid").into_iter().flat_map(|g| g.all("w:gridCol"));
    let mut widths: Vec<i64> = columns.map(|e| e.number("w:w").unwrap_or(0.0) as i64).collect();
    let count = table::rows(table).into_iter().map(|row| {
        table::skipped(row) + table::cells(row).iter().map(|cell| table::span(cell)).sum::<usize>()
    });
    let count = count.max().unwrap_or(0);
    let usual = widths.iter().copied().max().filter(|w| *w > 0).unwrap_or(1440);
    widths.resize(count.max(1), usual);
    widths.iter_mut().filter(|w| **w <= 0).for_each(|w| *w = usual);
    widths
}

/// Sets the widths of all columns, and of the cells in them.
fn set_widths(table: &mut Element, widths: &[i64]) {
    let mut grid = Element::new("w:tblGrid");
    widths.iter().for_each(|width| grid.push(Element::new("w:gridCol").with("w:w", width)));
    table.put(grid, &["w:tblPr", "w:tblGrid", "w:tr"]);
    let whole: i64 = widths.iter().sum();
    let about = table.need("w:tblPr", &["w:tblPr", "w:tblGrid"]);
    let is_share = about.child("w:tblW").is_some_and(|e| e.attr("w:type") == Some("pct"));
    if !is_share {
        about.put(width("w:tblW", whole), &TABLE_ORDER);
    }
    each_cell(table, &mut |_, column, cell| {
        let span = table::span(cell);
        let own: i64 = widths.iter().skip(column).take(span).sum();
        cell.need("w:tcPr", &["w:tcPr"]).put(width("w:tcW", own), &CELL_ORDER);
    });
}

/// Makes room for the columns, so that the table is as wide as before.
fn scale(widths: &mut [i64], whole: i64) {
    let now: i64 = widths.iter().sum();
    if now > 0 {
        widths.iter_mut().for_each(|w| *w = (*w as f64 * whole as f64 / now as f64).round() as i64);
    }
}

fn add_column(table: &mut Element, edge: usize, is_right: bool) {
    let mut widths = grid(table);
    let whole = widths.iter().sum();
    let source = if is_right { edge.max(1) - 1 } else { edge };
    widths.insert(edge.min(widths.len()), widths.get(source).copied().unwrap_or(1440));
    scale(&mut widths, whole);
    for row in 0..table::rows(table).len() {
        let Some((parent, index)) = holder_of(table, "w:tr", row) else { continue };
        let Some(e) = parent.nth_mut(index) else { continue };
        let mut column = table::skipped(e);
        let spans: Vec<(usize, usize)> = table::cells(e)
            .iter()
            .map(|cell| {
                let span = table::span(cell);
                column += span;
                (column - span, span)
            })
            .collect();
        // Either a cell reaches over the new column and gets wider, or there is a new cell.
        if let Some(number) = spans.iter().position(|(start, span)| *start < edge && edge < start + span) {
            if let Some((parent, index)) = holder_of(e, "w:tc", number)
                && let Some(cell) = parent.nth_mut(index)
            {
                let about = cell.need("w:tcPr", &["w:tcPr"]);
                about.put(val("w:gridSpan", spans[number].1 + 1), &CELL_ORDER);
            }
            continue;
        }
        let number = spans.iter().position(|(start, _)| *start >= edge).unwrap_or(spans.len());
        let source = if is_right { number.max(1) - 1 } else { number.min(spans.len().max(1) - 1) };
        let Some((parent, index)) = holder_of(e, "w:tc", source) else { continue };
        let Some(mut new) = parent.children[index].element().map(|cell| emptied(cell)) else { continue };
        if let Some(about) = new.child_mut("w:tcPr") {
            // Next to cells that are one, the new ones are one as well.
            about.remove("w:gridSpan");
        }
        let at = if number > source { index + 1 } else { index };
        parent.children.insert(at, new.into());
    }
    set_widths(table, &widths);
}

/// Returns false if there is no column left.
fn remove_column(table: &mut Element, column: usize) -> bool {
    let mut widths = grid(table);
    if widths.len() < 2 || column >= widths.len() {
        return false;
    }
    let whole = widths.iter().sum();
    widths.remove(column);
    scale(&mut widths, whole);
    for row in (0..table::rows(table).len()).rev() {
        let Some((parent, index)) = holder_of(table, "w:tr", row) else { continue };
        let Some(e) = parent.nth_mut(index) else { continue };
        let mut start = table::skipped(e);
        let mut found = None;
        for (number, cell) in table::cells(e).iter().enumerate() {
            let span = table::span(cell);
            if (start..start + span).contains(&column) {
                found = Some((number, span));
            }
            start += span;
        }
        let Some((number, span)) = found else { continue };
        let Some((parent, index)) = holder_of(e, "w:tc", number) else { continue };
        if span > 1 {
            if let Some(cell) = parent.nth_mut(index) {
                cell.need("w:tcPr", &["w:tcPr"]).put(val("w:gridSpan", span - 1), &CELL_ORDER);
            }
        } else {
            parent.children.remove(index);
        }
        if table::cells(e).is_empty() {
            remove_row(table, row);
        }
    }
    set_widths(table, &widths);
    !table::rows(table).is_empty()
}

/// Says that the first row of a table looks different, and every other one. Word wants to read about
/// all parts.
fn table_parts() -> Element {
    let parts = [("firstRow", 1), ("lastRow", 0), ("firstColumn", 0), ("lastColumn", 0), ("noHBand", 0), ("noVBand", 1)];
    parts.iter().fold(val("w:tblLook", "0420"), |look, (name, is_on)| look.with(&format!("w:{name}"), is_on))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inline::text;

    fn doc() -> Doc {
        blank::new(&DESIGNS[0])
    }

    /// The text of the cells, with their spans.
    fn cells(doc: &Doc) -> Vec<Vec<(String, usize)>> {
        let table = doc.body().child("w:tbl").unwrap();
        let cell = |cell: &&Arc<Element>| (text(cell.child("w:p").unwrap()), table::span(cell));
        table::rows(table).iter().map(|row| table::cells(row).iter().map(cell).collect()).collect()
    }

    fn with_table() -> Doc {
        let mut doc = doc();
        let at = doc.add_table(&Story::Body, Spot::default(), 2, 3, 300.0);
        assert_eq!(at, Spot::default());
        for (index, letter) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
            typing::insert(doc.body_mut().unwrap(), Spot::new(index, 0), letter);
        }
        doc
    }

    #[test]
    fn rows_and_columns_come_and_go() {
        let mut doc = with_table();
        assert_eq!(doc.change_table(&Story::Body, 1, TableChange::AddRow(true)), Some(Spot::new(4, 0)));
        assert_eq!(cells(&doc)[1], [("".to_owned(), 1), ("".to_owned(), 1), ("".to_owned(), 1)]);
        assert_eq!(doc.change_table(&Story::Body, 1, TableChange::RemoveRow), Some(Spot::new(1, 0)));
        assert_eq!(doc.change_table(&Story::Body, 4, TableChange::AddColumn(false)), Some(Spot::new(5, 0)));
        let texts: Vec<String> = cells(&doc)[1].iter().map(|c| c.0.clone()).collect();
        assert_eq!(texts, ["d", "", "e", "f"]);
        let table = doc.body().child("w:tbl").unwrap();
        assert!((grid(table).iter().sum::<i64>() - 6000).abs() < 4);
        doc.change_table(&Story::Body, 5, TableChange::RemoveColumn);
        doc.change_table(&Story::Body, 3, TableChange::RemoveColumn);
        assert_eq!(cells(&doc), [[("".to_owned(), 1), ("".to_owned(), 1)], [("e".to_owned(), 1), ("f".to_owned(), 1)]]);
        assert_eq!(doc.change_table(&Story::Body, 0, TableChange::Remove), Some(Spot::new(0, 0)));
        assert_eq!(flow::count(doc.body()), 1);
    }

    #[test]
    fn looks_of_tables_have_the_colors_of_the_document() {
        let mut doc = blank::new(&DESIGNS[1]);
        doc.add_table(&Story::Body, Spot::default(), 3, 1, 300.0);
        doc.set_table_look(&Story::Body, 0, "QuickDocs Colors");
        let styles = doc.package.xml(&doc.package.related(doc.main(), "styles").unwrap()).unwrap();
        let is_own = |e: &&Element| e.attr("w:styleId") == Some("QuickDocsColors");
        let own = format!("{:?}", styles.elements().find(is_own).unwrap());
        assert_eq!((own.matches("1F3864").count(), own.matches("2563A8").count()), (3, 0));
        // Every other row has a color. Word only shows it if all six parts are named.
        let table = doc.body().child("w:tbl").unwrap();
        assert_eq!(table.at(&["w:tblPr", "w:tblLook"]).unwrap().attrs.len(), 7);
        let rows = table::read(table, &doc.looks(), 300.0).rows;
        let fills: Vec<Option<String>> = rows.iter().map(|row| row.cells[0].fill.map(|c| c.hex())).collect();
        assert_eq!(fills, [Some("1F3864".to_owned()), None, Some("EDF1F0".to_owned())]);
    }

    #[test]
    fn cells_that_cover_more_get_wider() {
        let mut doc = with_table();
        let wide = build(r#"<w:tr><w:tc><w:tcPr><w:gridSpan w:val="3"/></w:tcPr><w:p/></w:tc></w:tr>"#);
        doc.body_mut().unwrap().child_mut("w:tbl").unwrap().push(wide);
        doc.change_table(&Story::Body, 0, TableChange::AddColumn(true));
        assert_eq!(cells(&doc)[2], [("".to_owned(), 4)]);
        doc.change_table(&Story::Body, 0, TableChange::RemoveColumn);
        assert_eq!(cells(&doc)[2], [("".to_owned(), 3)]);
    }

    #[test]
    fn page_numbers_are_switched() {
        let mut doc = doc();
        assert!(!doc.has_page_numbers());
        doc.set_page_numbers(true);
        assert!(doc.has_page_numbers());
        let bytes = doc.write().unwrap();
        let mut again = Doc::new(crate::package::Package::read(&bytes).unwrap()).unwrap();
        assert!(again.has_page_numbers());
        again.set_page_numbers(false);
        assert!(!again.has_page_numbers());
        assert_eq!(again.need_margin(0, 0, true), doc.need_margin(0, 0, true));
    }

    #[test]
    fn pages_can_be_turned() {
        let mut doc = doc();
        doc.change_pages(PageChange::Turned(true));
        doc.change_pages(PageChange::Paper(612.0, 792.0));
        doc.change_pages(PageChange::Margins(36.0));
        let section = doc.sections()[0];
        let size = section.child("w:pgSz").unwrap();
        assert_eq!((size.attr("w:w"), size.attr("w:h")), (Some("15840"), Some("12240")));
        assert_eq!(section.child("w:pgMar").unwrap().attr("w:header"), Some("360"));
    }

    #[test]
    fn notes_and_contents() {
        let mut doc = doc();
        typing::insert(doc.body_mut().unwrap(), Spot::default(), "One\nTwo");
        let note = doc.add_note(Spot::new(1, 3)).unwrap();
        assert_eq!(note, Story::Note('f', "1".to_owned()));
        assert_eq!(doc.text(&note).trim_start_matches(inline::THING), " ");
        assert_eq!(doc.text(&Story::Body), format!("One\nTwo{}", inline::THING));
        let headings = [(0, "One".to_owned(), 0, "1".to_owned())];
        assert_eq!(doc.write_contents(0, &headings, 400.0), Some(Spot::new(1, 0)));
        assert_eq!(doc.contents(), Some((0, 0)));
        let headings = [(0, "One".to_owned(), 1, "2".to_owned()), (1, "Two".to_owned(), 2, "2".to_owned())];
        assert_eq!(doc.write_contents(0, &headings, 400.0), Some(Spot::new(2, 0)));
        assert_eq!(doc.contents(), Some((0, 1)));
        assert!(doc.text(&Story::Body).starts_with("One\t2\nTwo\t2\nOne\nTwo"));
        doc.write().unwrap();
    }

    #[test]
    fn text_from_other_documents_brings_its_pictures() {
        let mut from = doc();
        let import = Import { bytes: vec![1, 2, 3], ending: "png", content_type: "image/png", width: 4, height: 4 };
        from.add_picture(&Story::Body, Spot::default(), &import, 40.0, 40.0);
        from.set_link(&Story::Body, Spot::default(), Spot::new(0, 3), Some("https://a.b/"));
        let copied = typing::copy(from.body(), Spot::default(), Spot::new(0, 3));
        let mut to = doc();
        assert_eq!(to.paste(&Story::Body, Spot::default(), &from, &Story::Body, &copied), Spot::new(0, 3));
        let rels = to.package.rels(to.main());
        assert!(rels.iter().any(|rel| rel.kind == "image" && to.package.contains(&rel.target)));
        assert!(rels.iter().any(|rel| rel.target == "https://a.b/"));
    }
}
