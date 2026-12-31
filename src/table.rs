//! Reads tables: how wide the columns are, and which colors and lines each cell has.

use crate::colors::Color;
use crate::drawing::{At, Origin, Place, Position, Wrap};
use crate::google::{self, PIXEL};
use crate::styles::{Edge, Edges, Looks, is_on, length, length_of, value};
use crate::xml::{Element, Node, is_true};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub widths: Vec<f64>,
    /// The left side, seen from the column that the table is in.
    pub left: f64,
    pub rows: Vec<Row>,
    /// Where it is, if the text flows around it.
    pub place: Option<Place>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// At least this high.
    pub height: f64,
    pub is_exact: bool,
    /// Comes again on every page.
    pub is_head: bool,
    pub stays_whole: bool,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub column: usize,
    pub span: usize,
    pub merge: Merge,
    /// Left, top, right and bottom.
    pub margins: [f64; 4],
    pub fill: Option<Color>,
    pub edges: Edges,
    /// Where the text is: 0 for the top, 1 for the bottom.
    pub anchor: f64,
    /// What the table says about the text in it, the most important part last.
    pub parts: Vec<Arc<Element>>,
    pub element: Arc<Element>,
}

/// Cells below each other can be one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merge {
    None,
    Start,
    GoesOn,
}

/// Rows or cells right inside of an element, also if there is a content control around them.
fn inside<'a>(e: &'a Element, name: &str, found: &mut Vec<&'a Arc<Element>>) {
    for e in e.children.iter().filter_map(Node::element) {
        match e.name.as_str() {
            own if own == name => found.push(e),
            "w:sdt" | "w:sdtContent" | "w:customXml" => inside(e, name, found),
            _ => {}
        }
    }
}

pub fn rows(table: &Element) -> Vec<&Arc<Element>> {
    let mut rows = Vec::new();
    inside(table, "w:tr", &mut rows);
    rows
}

pub fn cells(row: &Element) -> Vec<&Arc<Element>> {
    let mut cells = Vec::new();
    inside(row, "w:tc", &mut cells);
    cells
}

pub fn span(cell: &Element) -> usize {
    let span = cell.child("w:tcPr").and_then(|p| value(p, "w:gridSpan")).and_then(|v| v.parse().ok());
    span.unwrap_or(1).clamp(1, 63)
}

/// How many columns a row leaves free at its start.
pub fn skipped(row: &Element) -> usize {
    let skipped = row.child("w:trPr").and_then(|p| value(p, "w:gridBefore")).and_then(|v| v.parse().ok());
    skipped.unwrap_or(0).min(63)
}

pub fn merge(cell: &Element) -> Merge {
    match cell.child("w:tcPr").and_then(|p| p.child("w:vMerge")) {
        None => Merge::None,
        Some(e) if e.attr("w:val") == Some("restart") => Merge::Start,
        Some(_) => Merge::GoesOn,
    }
}

/// Which rows and columns of the table look different.
struct Special {
    first_row: bool,
    last_row: bool,
    first_column: bool,
    last_column: bool,
    row_bands: bool,
    column_bands: bool,
}

impl Special {
    fn new(properties: Option<&Element>) -> Special {
        let look = properties.and_then(|p| p.child("w:tblLook"));
        let bits = look.and_then(|l| l.attr("w:val")).and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0x04A0);
        // If there are some names, those that are missing count as if they were on.
        let names = ["w:firstRow", "w:lastRow", "w:firstColumn", "w:lastColumn", "w:noHBand", "w:noVBand"];
        let has_names = look.is_some_and(|l| names.iter().any(|name| l.attr(name).is_some()));
        let is = |name: &str, bit: u32| look.and_then(|l| l.attr(name)).map_or(has_names || bits & bit != 0, is_true);
        Special {
            first_row: is("w:firstRow", 0x20),
            last_row: is("w:lastRow", 0x40),
            first_column: is("w:firstColumn", 0x80),
            last_column: is("w:lastColumn", 0x100),
            row_bands: !is("w:noHBand", 0x200),
            column_bands: !is("w:noVBand", 0x400),
        }
    }
}

/// Which cell of the table it is.
#[derive(Clone, Copy)]
struct Spot {
    row: usize,
    rows: usize,
    is_left: bool,
    is_right: bool,
}

/// Which sides of a part of the table are the outer ones.
#[derive(Clone, Copy, PartialEq)]
enum Region {
    Whole,
    Row,
    Column,
    Cell,
}

/// Where a table is that the text flows around. It stands this much further to the left.
fn place_of(e: &Element, out: f64) -> Place {
    let from = |name: &str, other: Origin| match e.attr(name) {
        Some("page") => Origin::Page,
        Some("margin") => Origin::Margin,
        Some("text") => Origin::Text,
        _ => other,
    };
    let at = |side: &str, distance: &str| match e.attr(side) {
        Some("center") => At::Share(0.5),
        Some("right" | "bottom" | "outside") => At::Share(1.0),
        Some("left" | "top" | "inside") => At::Share(0.0),
        _ => At::Distance(length_of(e, distance).unwrap_or(0.0)),
    };
    let room = ["w:leftFromText", "w:topFromText", "w:rightFromText", "w:bottomFromText"];
    let across = match at("w:tblpXSpec", "w:tblpX") {
        At::Distance(distance) => At::Distance(distance - out),
        side => side,
    };
    Place {
        across: Position { from: from("w:horzAnchor", Origin::Text), at: across },
        down: Position { from: from("w:vertAnchor", Origin::Margin), at: at("w:tblpYSpec", "w:tblpY") },
        wrap: Wrap::Around,
        is_behind: false,
        room: room.map(|name| length_of(e, name).unwrap_or(0.0)),
    }
}

/// Reads a table that stands in a column with this width.
pub fn read(e: &Element, looks: &Looks, room: f64) -> Table {
    let properties = e.child("w:tblPr");
    let chain = looks.table_chain(properties.and_then(|p| value(p, "w:tblStyle")));
    let special = Special::new(properties);
    let styles: Vec<&Arc<Element>> = chain.iter().map(|look| &look.element).collect();
    let band = |name: &str| {
        let own = styles.iter().rev().find_map(|s| value(s.child("w:tblPr")?, name));
        own.and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1)
    };
    let (row_band, column_band) = (band("w:tblStyleRowBandSize"), band("w:tblStyleColBandSize"));

    let from_table = |name: &str| {
        let styles = styles.iter().filter_map(|s| s.child("w:tblPr"));
        styles.chain(properties).filter_map(|p| p.child(name)).collect::<Vec<_>>()
    };
    // Usually there is some space at the left and at the right.
    let mut margins = [5.4, 0.0, 5.4, 0.0];
    from_table("w:tblCellMar").into_iter().for_each(|e| read_margins(&mut margins, e));

    let rows = rows(e);
    let widths = widths(e, properties, &rows, room);
    let whole: f64 = widths.iter().sum();
    let align = from_table("w:jc").last().and_then(|e| e.attr("w:val")).unwrap_or("left");
    let place = properties.and_then(|p| p.child("w:tblpPr")).filter(|_| looks.origin != google::Origin::Google);
    // Older files count from the text in the first cell, and not from its left side.
    let out = if looks.is_modern { 0.0 } else { margins[0] };
    let place = place.map(|e| place_of(e, out));
    let left = match align {
        _ if place.is_some() => match place.as_ref().map(|place| place.across.at) {
            Some(At::Share(share)) => (room - whole) * share,
            Some(At::Distance(distance)) => distance,
            None => 0.0,
        },
        "center" => (room - whole) / 2.0,
        "right" | "end" => room - whole,
        _ => {
            let indent = from_table("w:tblInd").last().and_then(|e| length_of(e, "w:w")).unwrap_or(0.0);
            indent - out
        }
    };

    let count = rows.len();
    let mut table = Table { widths, left, rows: Vec::new(), place };
    for (index, row) in rows.into_iter().enumerate() {
        let about = row.child("w:trPr");
        let has = |name: &str| about.and_then(|a| a.child(name)).is_some_and(is_on);
        let height = about.and_then(|a| a.child("w:trHeight"));
        let cells = cells(row);
        let last = cells.len().max(1) - 1;
        let mut column = skipped(row);
        let mut own = Vec::new();
        for (number, cell) in cells.into_iter().enumerate() {
            let span = span(cell);
            let place = Spot { row: index, rows: count, is_left: number == 0, is_right: number == last };
            // Which special parts of the look this cell belongs to.
            let mut names: Vec<(&str, Region)> = Vec::new();
            let (is_top, is_bottom) = (index == 0, index + 1 == count);
            let row_number = index.wrapping_sub(special.first_row as usize);
            let column_number = column.wrapping_sub(special.first_column as usize);
            let is_plain_row = !(is_top && special.first_row || is_bottom && special.last_row);
            let is_plain_column =
                !(place.is_left && special.first_column || place.is_right && special.last_column);
            if special.column_bands && is_plain_column {
                let is_first = (column_number / column_band).is_multiple_of(2);
                names.push((if is_first { "band1Vert" } else { "band2Vert" }, Region::Column));
            }
            if special.row_bands && is_plain_row {
                let is_first = (row_number / row_band).is_multiple_of(2);
                names.push((if is_first { "band1Horz" } else { "band2Horz" }, Region::Row));
            }
            if place.is_left && special.first_column {
                names.push(("firstCol", Region::Column));
            }
            if place.is_right && special.last_column {
                names.push(("lastCol", Region::Column));
            }
            if is_top && special.first_row {
                names.push(("firstRow", Region::Row));
            }
            if is_bottom && special.last_row {
                names.push(("lastRow", Region::Row));
            }
            for (name, row, side) in [
                ("nwCell", is_top && special.first_row, place.is_left && special.first_column),
                ("neCell", is_top && special.first_row, place.is_right && special.last_column),
                ("swCell", is_bottom && special.last_row, place.is_left && special.first_column),
                ("seCell", is_bottom && special.last_row, place.is_right && special.last_column),
            ] {
                if row && side {
                    names.push((name, Region::Cell));
                }
            }
            let mut parts: Vec<(Arc<Element>, Region)> =
                styles.iter().map(|s| ((*s).clone(), Region::Whole)).collect();
            for (name, region) in names {
                for style in &styles {
                    let own = style.children.iter().filter_map(Node::element);
                    let own = own.filter(|e| e.name == "w:tblStylePr" && e.attr("w:type") == Some(name));
                    parts.extend(own.map(|e| (e.clone(), region)));
                }
            }
            let tables = [properties, row.child("w:tblPrEx")];
            own.push(read_cell(cell, looks, &parts, tables, margins, place, (column, span)));
            column += span;
        }
        table.rows.push(Row {
            height: height.and_then(|h| h.attr("w:val")).and_then(length).unwrap_or(0.0).clamp(0.0, 3000.0),
            is_exact: height.and_then(|h| h.attr("w:hRule")) == Some("exact"),
            is_head: has("w:tblHeader"),
            stays_whole: has("w:cantSplit"),
            cells: own,
        });
    }
    // Only rows at the very top can come again.
    let heads = table.rows.iter().take_while(|row| row.is_head).count();
    let has_other = heads < table.rows.len();
    table.rows.iter_mut().skip(if has_other { heads } else { 0 }).for_each(|row| row.is_head = false);
    if looks.is_ours() {
        follow_google(&mut table, !from_table("w:tblBorders").is_empty());
    }
    table
}

/// Margins in Google Docs are whole pixels, and in tables with lines they come on top of the height
/// that rows are said to have.
fn follow_google(table: &mut Table, has_lines: bool) {
    let pixels = |points: f64| (points / PIXEL).round() * PIXEL;
    for row in table.rows.iter_mut() {
        let rest = |cell: &Cell| cell.margins[1] + if row.is_exact { 0.0 } else { cell.margins[3] };
        if has_lines && row.height > 0.0 {
            row.height += row.cells.iter().map(rest).fold(0.0, f64::max);
        }
        for cell in &mut row.cells {
            cell.margins = cell.margins.map(pixels);
            // The text at least does not begin on the line.
            if cell.edges.left.is_some() {
                cell.margins[0] = cell.margins[0].max(PIXEL);
            }
        }
    }
}

fn read_margins(margins: &mut [f64; 4], e: &Element) {
    for (names, margin) in
        [["w:left", "w:start"], ["w:top", "w:top"], ["w:right", "w:end"], ["w:bottom", "w:bottom"]].iter().zip(margins)
    {
        let own = names.iter().find_map(|name| length_of(e.child(name)?, "w:w"));
        *margin = own.unwrap_or(*margin).clamp(0.0, 500.0);
    }
}

fn read_cell(
    cell: &Arc<Element>,
    looks: &Looks,
    parts: &[(Arc<Element>, Region)],
    // What the table says, and what is different in this row.
    tables: [Option<&Element>; 2],
    mut margins: [f64; 4],
    place: Spot,
    (column, span): (usize, usize),
) -> Cell {
    let own = cell.child("w:tcPr");
    let mut fill = None;
    let mut edges = Edges::default();
    let mut anchor = 0.0;
    let mut read_edges = |borders: &Element, region: Region| {
        let is_row_region = matches!(region, Region::Row | Region::Cell);
        let is_column_region = matches!(region, Region::Column | Region::Cell);
        let is_top = is_row_region || place.row == 0;
        let is_bottom = is_row_region || place.row + 1 == place.rows;
        let is_left = is_column_region || place.is_left;
        let is_right = is_column_region || place.is_right;
        let side = |edge: &mut Option<Edge>, is_outer: bool, outer: [&str; 2], inner: &str| {
            let names = if is_outer { outer } else { [inner, inner] };
            if let Some(e) = names.iter().find_map(|name| borders.child(name)) {
                *edge = looks.theme.edge(e);
            }
        };
        side(&mut edges.top, is_top, ["w:top"; 2], "w:insideH");
        side(&mut edges.bottom, is_bottom, ["w:bottom"; 2], "w:insideH");
        side(&mut edges.left, is_left, ["w:left", "w:start"], "w:insideV");
        side(&mut edges.right, is_right, ["w:right", "w:end"], "w:insideV");
    };
    // First what the look says about whole tables, then what this table says, and then its parts.
    for (part, region) in parts {
        if let Some(borders) = part.at(&["w:tblPr", "w:tblBorders"]) {
            read_edges(borders, *region);
        }
    }
    for borders in tables.iter().flatten().filter_map(|t| t.child("w:tblBorders")) {
        read_edges(borders, Region::Whole);
    }
    for (part, region) in parts {
        let Some(about) = part.child("w:tcPr") else { continue };
        if let Some(borders) = about.child("w:tcBorders") {
            read_edges(borders, *region);
        }
        if let Some(shade) = about.child("w:shd") {
            fill = looks.theme.fill(shade);
        }
    }
    for shade in tables.iter().flatten().filter_map(|t| t.child("w:shd")) {
        fill = looks.theme.fill(shade).or(fill);
    }
    if let Some(e) = tables[1].and_then(|t| t.child("w:tblCellMar")) {
        read_margins(&mut margins, e);
    }
    for about in parts.iter().filter_map(|(part, _)| part.child("w:tcPr")).chain(own) {
        if let Some(e) = about.child("w:tcMar") {
            read_margins(&mut margins, e);
        }
        anchor = match value(about, "w:vAlign") {
            Some("center") => 0.5,
            Some("bottom") => 1.0,
            Some(_) => 0.0,
            None => anchor,
        };
    }
    if let Some(borders) = own.and_then(|o| o.child("w:tcBorders")) {
        read_edges(borders, Region::Cell);
    }
    if let Some(shade) = own.and_then(|o| o.child("w:shd")) {
        fill = looks.theme.fill(shade);
    }
    let has_words = |e: &Element| e.child("w:rPr").is_some() || e.child("w:pPr").is_some();
    Cell {
        column,
        span,
        merge: merge(cell),
        margins,
        fill,
        edges,
        anchor,
        parts: parts.iter().map(|(part, _)| part).filter(|part| has_words(part)).cloned().collect(),
        element: cell.clone(),
    }
}

/// The widths of the columns, in points.
fn widths(e: &Element, properties: Option<&Element>, rows: &[&Arc<Element>], room: f64) -> Vec<f64> {
    let columns = rows.iter().map(|row| skipped(row) + cells(row).iter().map(|c| span(c)).sum::<usize>());
    let columns = columns.max().unwrap_or(1).clamp(1, 200);
    let grid = e.child("w:tblGrid").into_iter().flat_map(|g| g.all("w:gridCol"));
    let mut widths: Vec<f64> = grid.map(|c| length_of(c, "w:w").unwrap_or(0.0).max(0.0)).collect();
    widths.resize(columns.max(widths.len()), 0.0);
    if widths.iter().any(|w| *w < 1.0) {
        // The cells may know it better.
        for row in rows {
            let mut column = skipped(row);
            for cell in cells(row) {
                let own = cell.child("w:tcPr").and_then(|p| p.child("w:tcW"));
                let width = own.filter(|w| w.attr("w:type") != Some("pct")).and_then(|w| length_of(w, "w:w"));
                let span = span(cell);
                if let Some(width) = width.filter(|_| span == 1).filter(|w| *w >= 1.0)
                    && widths[column] < 1.0
                {
                    widths[column] = width;
                }
                column += span;
            }
        }
    }
    let known: f64 = widths.iter().sum();
    let empty = widths.iter().filter(|w| **w < 1.0).count();
    if empty > 0 {
        let share = if known < room { (room - known) / empty as f64 } else { room / columns as f64 };
        widths.iter_mut().filter(|w| **w < 1.0).for_each(|w| *w = share.max(5.0));
    }
    // Some tables take a share of the room.
    let whole = properties.and_then(|p| p.child("w:tblW")).filter(|w| w.attr("w:type") == Some("pct"));
    let share = whole.and_then(|w| w.attr("w:w")).and_then(|w| match w.strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().ok().map(|p| p / 100.0),
        None => w.parse::<f64>().ok().map(|n| n / 5000.0),
    });
    if let Some(share) = share.filter(|share| *share > 0.01) {
        let factor = room * share / widths.iter().sum::<f64>().max(1.0);
        widths.iter_mut().for_each(|w| *w *= factor);
    }
    widths
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::build;

    #[test]
    fn columns_without_a_width_share_the_rest() {
        let table = |grid: &str, properties: &str| {
            let cell = "<w:tc><w:p/></w:tc>";
            let e = build(&format!(
                "<w:tbl><w:tblPr>{properties}</w:tblPr><w:tblGrid>{grid}</w:tblGrid><w:tr>{cell}{cell}</w:tr></w:tbl>"
            ));
            read(&e, &Looks::default(), 300.0).widths
        };
        assert_eq!(table("", ""), [150.0, 150.0]);
        assert_eq!(table(r#"<w:gridCol w:w="2000"/>"#, ""), [100.0, 200.0]);
        let half = r#"<w:tblW w:w="2500" w:type="pct"/>"#;
        assert_eq!(table(r#"<w:gridCol w:w="2000"/><w:gridCol w:w="4000"/>"#, half), [50.0, 100.0]);
    }

    #[test]
    fn parts_of_a_table_that_are_not_named_are_special() {
        // Measured in Word: the last row is special here, and there are no colors for every other row.
        let special = |about: &str| {
            let own = Special::new(Some(&build(&format!("<w:tblPr><w:tblLook {about}/></w:tblPr>"))));
            [own.first_row, own.last_row, own.row_bands, own.column_bands]
        };
        assert_eq!(special(r#"w:val="0420" w:firstRow="1" w:noVBand="1""#), [true, true, false, false]);
        assert_eq!(special(r#"w:val="0420" w:firstRow="0" w:lastRow="0" w:noHBand="0" w:noVBand="1""#), [false, false, true, false]);
        assert_eq!(special(r#"w:val="0420""#), [true, false, true, false]);
    }

    #[test]
    fn cells_get_lines_and_colors_from_the_table() {
        let e = build(
            r#"<w:tbl><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="16"/><w:insideH w:val="single" w:sz="4"/></w:tblBorders></w:tblPr>
            <w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:p/></w:tc></w:tr>
            <w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:fill="FFCC00"/><w:tcBorders><w:bottom w:val="nil"/></w:tcBorders></w:tcPr><w:p/></w:tc></w:tr></w:tbl>"#,
        );
        let table = read(&e, &Looks::default(), 300.0);
        let [first, second] = &table.rows[..] else { panic!("two rows") };
        assert_eq!(first.cells[0].edges.top.unwrap().width, 2.0);
        assert_eq!(first.cells[0].edges.bottom.unwrap().width, 0.5);
        assert!(second.cells[0].edges.bottom.is_none() && second.cells[0].edges.left.is_none());
        assert_eq!(second.cells[0].fill, Some(Color::rgb(255, 204, 0)));
        assert!(first.is_head && !second.is_head);
    }
}
