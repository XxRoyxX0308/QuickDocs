//! Reads paragraphs with everything looked up: how the letters look, which sign stands before
//! them, and what is not a letter.

use crate::drawing::{self, Drawing, Rels, Source};
use crate::inline::{self, PAGE_END, Piece, THING, What};
use crate::lists::Suffix;
use crate::package::Package;
use crate::styles::{Format, Looks, Script, Style, is_on, length, value};
use crate::xml::{Element, is_true};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    pub runs: Vec<Run>,
    pub format: Format,
    /// The style for text typed into an empty paragraph.
    pub end: Style,
    pub sign: Option<Sign>,
    /// What stands in the text like a letter.
    pub things: Vec<Drawing>,
    /// What stands at a place of its own, with the bytes before it.
    pub floats: Vec<(usize, Drawing)>,
    pub has_notes: bool,
}

impl Paragraph {
    /// What the file has, which is what places in the text count.
    pub fn text(&self) -> String {
        self.runs.iter().map(|run| run.typed.as_str()).collect()
    }

    /// The look of the first letters, which some distances depend on.
    pub fn first_style(&self) -> &Style {
        let first = self.runs.iter().find(|run| !run.typed.is_empty() && run.shown != Shown::Nothing);
        first.map_or(&self.end, |run| &run.style)
    }
}

/// Text in one style.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub typed: String,
    pub style: Style,
    pub shown: Shown,
    /// The id of a note at the foot of the page that this refers to.
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// Just what was typed.
    Same,
    /// Something else, such as the number of the page.
    Text(String),
    /// One of [`Paragraph::things`].
    Thing(usize),
    Nothing,
}

/// The number or sign of a paragraph in a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Sign {
    pub text: String,
    pub style: Style,
    pub suffix: Suffix,
    pub align: f64,
}

/// What the fields for page numbers show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PageNumbers {
    pub page: String,
    pub pages: String,
}

/// Everything around a paragraph that decides how it looks.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    pub looks: &'a Looks,
    pub package: &'a Package,
    pub rels: &'a Rels,
    /// The numbers of notes, by kind and id.
    pub notes: &'a HashMap<(char, String), String>,
    pub numbers: Option<&'a PageNumbers>,
    /// The number of the note that this paragraph belongs to.
    pub own_note: Option<&'a str>,
}

/// A field while its pieces go by.
struct Field {
    code: String,
    /// The result has begun.
    has_result: bool,
    /// What to show, if it is not the result.
    shown: Option<String>,
    link: Option<String>,
    /// It is a box in an old form, which is checked or not.
    check: Option<bool>,
}

impl Field {
    fn begin_result(&mut self, numbers: Option<&PageNumbers>) {
        self.has_result = true;
        self.shown = page_number(&self.code, numbers);
        self.link = field_link(&self.code);
    }
}

fn page_number(code: &str, numbers: Option<&PageNumbers>) -> Option<String> {
    let numbers = numbers?;
    match code.split_whitespace().next()?.to_ascii_uppercase().as_str() {
        "PAGE" => Some(numbers.page.clone()),
        "NUMPAGES" | "SECTIONPAGES" => Some(numbers.pages.clone()),
        _ => None,
    }
}

fn field_link(code: &str) -> Option<String> {
    let rest = code.trim().strip_prefix("HYPERLINK")?;
    let quoted: Vec<&str> = rest.split('"').collect();
    let first = quoted.get(1)?.to_string();
    // With this switch it is the name of a place in the document.
    let is_inside = rest.trim_start().starts_with("\\l");
    Some(if is_inside { format!("#{first}") } else { first })
}

impl Reader<'_> {
    /// Reads a `w:p`. The list sign is known already, as it depends on the paragraphs before.
    pub fn paragraph(&self, p: &Element, table: &[Arc<Element>], sign: Option<String>) -> Paragraph {
        let ppr = p.child("w:pPr");
        let (base, mut format) = self.looks.of(ppr.and_then(|ppr| value(ppr, "w:pStyle")), table);
        if let Some(ppr) = ppr {
            self.looks.paragraph(&mut format, ppr);
        }
        let mut end = base.clone();
        let end_look = ppr.and_then(|ppr| ppr.child("w:rPr"));
        if let Some(rpr) = end_look {
            self.looks.letters_with_look(&mut end, rpr);
        }
        let sign = sign.zip(format.list.as_ref()).and_then(|(text, (id, level))| {
            let level = self.looks.lists.level(id, *level)?;
            // The sign looks like the end of its paragraph, but a line below is only for the text.
            let mut style = Style { highlight: None, link: None, ..end.clone() };
            style.underline = crate::styles::Underline::None;
            style.is_hidden = false;
            if let Some(rpr) = &level.rpr {
                self.looks.letters(&mut style, rpr);
            }
            Some(Sign { text, style, suffix: level.suffix, align: level.align })
        });
        let mut paragraph =
            Paragraph { runs: Vec::new(), format, end, sign, things: Vec::new(), floats: Vec::new(), has_notes: false };
        self.runs(&mut paragraph, &base, p);
        paragraph
    }

    fn runs(&self, paragraph: &mut Paragraph, base: &Style, p: &Element) {
        let mut fields: Vec<Field> = Vec::new();
        let mut at = 0;
        // Runs that follow each other often have the same style.
        let mut last: Option<(Option<Arc<Element>>, Style)> = None;
        for piece in inline::take_apart(p) {
            if let What::Hidden(e) = &piece.what {
                self.field(paragraph, base, &mut fields, &piece, e);
                continue;
            }
            let typed = piece.text().into_owned();
            if typed.is_empty() {
                continue;
            }
            let is_same = last.as_ref().is_some_and(|(known, _)| match (known, &piece.style) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            });
            if !is_same {
                last = Some((piece.style.clone(), self.style(base, piece.style.as_deref())));
            }
            let mut style = last.as_ref().map(|(_, style)| style.clone()).unwrap_or_default();
            style.link = self.link(&piece).or_else(|| fields.iter().rev().find_map(|f| f.link.clone()));
            let mut shown = self.shown(paragraph, &piece, at);
            if style.is_hidden || fields.iter().any(|f| !f.has_result) {
                shown = Shown::Nothing;
            }
            let own_field = fields.iter_mut().rev().find(|f| f.has_result && f.shown.is_some());
            if let Some(field) = own_field {
                // The first letters stand for all of the result.
                let text = std::mem::take(field.shown.as_mut().expect("was just checked"));
                shown = if text.is_empty() { Shown::Nothing } else { Shown::Text(text) };
            } else if let Some(text) = piece.around.iter().find_map(|a| {
                let code = a.element.attr("w:instr").filter(|_| a.element.name == "w:fldSimple")?;
                page_number(code, self.numbers)
            }) {
                let is_first = paragraph.runs.last().is_none_or(|run| run.shown != Shown::Text(text.clone()));
                shown = if is_first { Shown::Text(text) } else { Shown::Nothing };
            }
            if matches!(shown, Shown::Text(_)) && matches!(&piece.what, What::Sign(e) if is_note(e)) {
                style.script = Script::Raised;
            }
            at += typed.len();
            let note = match &piece.what {
                What::Sign(e) if e.name == "w:footnoteReference" => e.attr("w:id").map(str::to_owned),
                _ => None,
            };
            paragraph.has_notes |= note.is_some();
            match paragraph.runs.last_mut() {
                Some(run) if run.shown == Shown::Same && shown == Shown::Same && run.style == style => {
                    run.typed.push_str(&typed);
                }
                _ => paragraph.runs.push(Run { typed, style, shown, note }),
            }
        }
    }

    fn style(&self, base: &Style, rpr: Option<&Element>) -> Style {
        let mut style = base.clone();
        if let Some(rpr) = rpr {
            self.looks.letters_with_look(&mut style, rpr);
        }
        style
    }

    fn field(&self, paragraph: &mut Paragraph, base: &Style, fields: &mut Vec<Field>, piece: &Piece, e: &Element) {
        match (e.name.as_str(), piece.field_mark()) {
            (_, Some("begin")) => {
                let check = e.at(&["w:ffData", "w:checkBox"]).map(|check| {
                    check.child("w:checked").or(check.child("w:default")).is_some_and(is_on)
                });
                fields.push(Field { code: String::new(), has_result: false, shown: None, link: None, check });
            }
            (_, Some("separate")) => {
                if let Some(field) = fields.last_mut() {
                    field.begin_result(self.numbers);
                }
            }
            (_, Some("end")) => {
                let Some(mut field) = fields.pop() else { return };
                if !field.has_result {
                    field.begin_result(self.numbers);
                }
                if let Some(is_checked) = field.check {
                    let style = self.style(base, piece.style.as_deref());
                    paragraph.things.push(drawing::check_box(style.size, is_checked));
                    let shown = Shown::Thing(paragraph.things.len() - 1);
                    paragraph.runs.push(Run { typed: String::new(), style, shown, note: None });
                }
                // Nobody has calculated this one yet.
                if let Some(text) = field.shown.filter(|text| !text.is_empty()) {
                    let style = self.style(base, piece.style.as_deref());
                    paragraph.runs.push(Run { typed: String::new(), style, shown: Shown::Text(text), note: None });
                }
            }
            ("w:instrText", _) => {
                if let Some(field) = fields.last_mut() {
                    field.code.push_str(&e.text());
                }
            }
            _ => {}
        }
    }

    fn link(&self, piece: &Piece) -> Option<String> {
        let link = &piece.link()?.element;
        let place = link.attr("w:anchor").map(|anchor| format!("#{anchor}"));
        match link.attr("r:id").and_then(|id| self.rels.get(id)) {
            Some(rel) => Some(format!("{}{}", rel.target, place.unwrap_or_default())),
            None => place,
        }
    }

    fn shown(&self, paragraph: &mut Paragraph, piece: &Piece, at: usize) -> Shown {
        match &piece.what {
            What::Sign(e) => match e.name.as_str() {
                "w:drawing" | "w:pict" | "w:object" | "mc:AlternateContent" => {
                    let source = Source { package: self.package, rels: self.rels, theme: &self.looks.theme };
                    let Some(drawing) = drawing::read(e, source) else { return Shown::Nothing };
                    if drawing.place.is_some() {
                        paragraph.floats.push((at, drawing));
                        return Shown::Nothing;
                    }
                    paragraph.things.push(drawing);
                    Shown::Thing(paragraph.things.len() - 1)
                }
                "w:footnoteReference" | "w:endnoteReference" => {
                    let kind = if e.name == "w:footnoteReference" { 'f' } else { 'e' };
                    let id = e.attr("w:id").unwrap_or_default().to_owned();
                    self.notes.get(&(kind, id)).map_or(Shown::Nothing, |n| Shown::Text(n.clone()))
                }
                "w:footnoteRef" | "w:endnoteRef" => {
                    self.own_note.map_or(Shown::Nothing, |n| Shown::Text(n.to_owned()))
                }
                "w:ruby" => {
                    let base = e.child("w:rubyBase").map(inline::text).unwrap_or_default();
                    Shown::Text(base)
                }
                _ => Shown::Same,
            },
            What::Thing(e) => Shown::Text(formula(e)),
            _ => Shown::Same,
        }
    }
}

fn is_note(e: &Element) -> bool {
    matches!(e.name.as_str(), "w:footnoteReference" | "w:endnoteReference" | "w:footnoteRef" | "w:endnoteRef")
}

/// A formula in one line, such as `x=(a+b)/2`.
fn formula(e: &Element) -> String {
    let inside = |name: &str| e.child(name).map(formula).unwrap_or_default();
    let grouped = |text: String| match text.chars().count() {
        0 | 1 => text,
        _ if text.chars().all(char::is_alphanumeric) => text,
        _ => format!("({text})"),
    };
    let sign = |path: &[&str], usual: &str| {
        e.at(path).and_then(|c| c.attr("m:val")).unwrap_or(usual).to_owned()
    };
    match e.name.as_str() {
        "m:t" => e.text(),
        "m:f" => format!("{}/{}", grouped(inside("m:num")), grouped(inside("m:den"))),
        "m:sSup" => format!("{}{}", inside("m:e"), script(&inside("m:sup"), '^')),
        "m:sSub" => format!("{}{}", inside("m:e"), script(&inside("m:sub"), '_')),
        "m:sSubSup" => {
            format!("{}{}{}", inside("m:e"), script(&inside("m:sub"), '_'), script(&inside("m:sup"), '^'))
        }
        "m:rad" => format!("{}\u{221A}{}", script(&inside("m:deg"), '^'), grouped(inside("m:e"))),
        "m:nary" => {
            let sign = sign(&["m:naryPr", "m:chr"], "\u{222B}");
            format!("{sign}{}{} {}", script(&inside("m:sub"), '_'), script(&inside("m:sup"), '^'), inside("m:e"))
        }
        "m:d" => {
            let (open, close) = (sign(&["m:dPr", "m:begChr"], "("), sign(&["m:dPr", "m:endChr"], ")"));
            let parts: Vec<String> = e.all("m:e").map(formula).collect();
            format!("{open}{}{close}", parts.join(","))
        }
        name if name.ends_with("Pr") => String::new(),
        _ => e.elements().map(formula).collect(),
    }
}

/// Small letters above or below others, if there are signs for them.
fn script(text: &str, mark: char) -> String {
    const ABOVE: &str = "\u{2070}\u{B9}\u{B2}\u{B3}\u{2074}\u{2075}\u{2076}\u{2077}\u{2078}\u{2079}";
    const BELOW: &str = "\u{2080}\u{2081}\u{2082}\u{2083}\u{2084}\u{2085}\u{2086}\u{2087}\u{2088}\u{2089}";
    let signs = if mark == '^' { ABOVE } else { BELOW };
    let small: Option<String> = text.chars().map(|c| signs.chars().nth(c.to_digit(10)? as usize)).collect();
    match (small, text.chars().count()) {
        (Some(small), _) => small,
        (None, 1) => format!("{mark}{text}"),
        (None, _) => format!("{mark}({text})"),
    }
}

/// What a paragraph means for the rest of the document. This does not depend on anything else.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// Notes that it refers to: `f` at the foot of the page or `e` at the end, and the id.
    pub notes: Vec<(char, String)>,
    /// Names of places in it.
    pub places: Vec<String>,
    /// It has the number of its page, or of all pages.
    pub counts_pages: bool,
}

impl Facts {
    pub fn new(p: &Element) -> Facts {
        let mut facts = Facts::default();
        for piece in inline::take_apart(p) {
            facts.counts_pages |= match &piece.what {
                What::Hidden(e) if e.name == "w:instrText" => e.text().contains("PAGE"),
                _ => piece.around.iter().any(|a| a.element.attr("w:instr").is_some_and(|code| code.contains("PAGE"))),
            };
            match &piece.what {
                What::Sign(e) if e.name == "w:footnoteReference" || e.name == "w:endnoteReference" => {
                    // Notes with a sign of their own do not count.
                    if e.attr("w:customMarkFollows").is_some_and(is_true) {
                        continue;
                    }
                    let kind = if e.name == "w:footnoteReference" { 'f' } else { 'e' };
                    facts.notes.push((kind, e.attr("w:id").unwrap_or_default().to_owned()));
                }
                What::Mark(e) if e.name == "w:bookmarkStart" => {
                    facts.places.extend(e.attr("w:name").map(str::to_owned));
                }
                _ => {}
            }
        }
        facts
    }
}

/// The page that a part of the document is printed on.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub width: f64,
    pub height: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
    pub header: f64,
    pub footer: f64,
    /// Where each column begins, and its width.
    pub columns: Vec<(f64, f64)>,
    pub has_line_between: bool,
    pub start: Start,
    /// The distance between lines, if they follow a grid, and extra space between letters.
    pub grid: Option<f64>,
    pub letter_grid: f64,
    /// The first page has a header and footer of its own.
    pub has_first: bool,
    /// The parts with the headers and footers: usual, first page, even pages.
    pub headers: [Option<String>; 3],
    pub footers: [Option<String>; 3],
    pub first_number: Option<i64>,
    pub number_format: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Page,
    EvenPage,
    OddPage,
    /// Goes on right below the section before.
    Here,
}

impl Section {
    /// Headers that a section does not have come from the one before.
    pub fn new(e: &Element, rels: &Rels, before: Option<&Section>) -> Section {
        let size = e.child("w:pgSz");
        let margins = e.child("w:pgMar");
        let get = |from: Option<&Element>, name: &str, usual: f64| {
            from.and_then(|e| e.attr(name)).and_then(length).unwrap_or(usual)
        };
        let (width, height) =
            (get(size, "w:w", 595.3).clamp(36.0, 5000.0), get(size, "w:h", 841.9).clamp(36.0, 5000.0));
        let gutter = get(margins, "w:gutter", 0.0);
        let left = (get(margins, "w:left", 72.0) + gutter).max(0.0);
        let right = get(margins, "w:right", 72.0).max(0.0);
        let room = (width - left - right).max(20.0);
        let kind = |name: &str| match name {
            "first" => 1,
            "even" => 2,
            _ => 0,
        };
        let mut headers = before.map(|b| b.headers.clone()).unwrap_or_default();
        let mut footers = before.map(|b| b.footers.clone()).unwrap_or_default();
        for reference in e.elements() {
            let part = reference.attr("r:id").and_then(|id| rels.get(id)).map(|rel| rel.target.clone());
            let index = kind(reference.attr("w:type").unwrap_or("default"));
            match reference.name.as_str() {
                "w:headerReference" => headers[index] = part,
                "w:footerReference" => footers[index] = part,
                _ => {}
            }
        }
        let grid = e.child("w:docGrid");
        let kind = grid.and_then(|g| g.attr("w:type")).unwrap_or("default");
        let has_grid = matches!(kind, "lines" | "linesAndChars" | "snapToChars");
        let numbers = e.child("w:pgNumType");
        Section {
            width,
            height,
            // A negative margin means that the header may reach into the text.
            top: get(margins, "w:top", 72.0).abs(),
            right,
            bottom: get(margins, "w:bottom", 72.0).abs(),
            left,
            header: get(margins, "w:header", 36.0),
            footer: get(margins, "w:footer", 36.0),
            columns: columns(e.child("w:cols"), left, room),
            has_line_between: e.child("w:cols").and_then(|c| c.flag("w:sep")).unwrap_or(false),
            start: match value(e, "w:type") {
                Some("continuous") => Start::Here,
                Some("evenPage") => Start::EvenPage,
                Some("oddPage") => Start::OddPage,
                _ => Start::Page,
            },
            grid: grid.and_then(|g| g.attr("w:linePitch")).and_then(length).filter(|p| has_grid && *p > 1.0),
            letter_grid: grid
                .and_then(|g| g.number("w:charSpace"))
                .filter(|_| kind == "linesAndChars")
                .map_or(0.0, |space| space / 4096.0),
            has_first: e.child("w:titlePg").is_some_and(crate::styles::is_on),
            headers,
            footers,
            first_number: numbers.and_then(|n| n.number("w:start")).map(|n| n as i64),
            number_format: numbers.and_then(|n| n.attr("w:fmt")).unwrap_or("decimal").to_owned(),
        }
    }
}

fn columns(e: Option<&Element>, left: f64, room: f64) -> Vec<(f64, f64)> {
    let Some(e) = e else { return vec![(left, room)] };
    let own: Vec<&Element> = e.all("w:col").collect();
    let space = |e: &Element, usual: f64| e.attr("w:space").and_then(length).unwrap_or(usual);
    if e.flag("w:equalWidth") == Some(false) && !own.is_empty() {
        let mut x = left;
        let column = |c: &&Element| {
            let width = c.attr("w:w").and_then(length).unwrap_or(room).clamp(10.0, room);
            let start = x;
            x += width + space(c, 0.0);
            (start, width)
        };
        return own.iter().map(column).collect();
    }
    let count = e.number("w:num").unwrap_or(1.0).clamp(1.0, 12.0);
    let space = space(e, 36.0);
    let width = ((room - space * (count - 1.0)) / count).max(10.0);
    (0..count as usize).map(|index| (left + (width + space) * index as f64, width)).collect()
}

/// Whether a text ends its page.
pub fn ends_page(text: &str) -> bool {
    text.contains(PAGE_END)
}

/// Whether there is nothing to see in a text.
pub fn is_blank(text: &str) -> bool {
    !text.contains(|c: char| !c.is_whitespace() || c == THING)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::build;

    fn read(xml: &str, numbers: Option<&PageNumbers>) -> Paragraph {
        let (looks, package, rels) = (Looks::default(), Package::default(), Rels::new());
        let notes = HashMap::from([(('f', "2".to_owned()), "1".to_owned())]);
        let reader =
            Reader { looks: &looks, package: &package, rels: &rels, notes: &notes, numbers, own_note: None };
        reader.paragraph(&build(xml), &[], None)
    }

    #[test]
    fn page_numbers_replace_old_results() {
        let numbers = PageNumbers { page: "7".to_owned(), pages: "12".to_owned() };
        let field = |code: &str, result: &str| {
            format!(
                r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> {code} </w:instrText></w:r>{result}<w:r><w:fldChar w:fldCharType="end"/></w:r>"#
            )
        };
        let old = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>0</w:t></w:r>"#;
        let xml = format!("<w:p>{}{}</w:p>", field("PAGE", old), field("NUMPAGES", ""));
        let p = read(&xml, Some(&numbers));
        let shown: Vec<&Shown> = p.runs.iter().map(|run| &run.shown).collect();
        assert_eq!(shown, [&Shown::Text("7".to_owned()), &Shown::Nothing, &Shown::Text("12".to_owned())]);
        assert_eq!(p.text(), "10");
        // Without a page, the old result has to do.
        assert_eq!(read(&xml, None).runs[0].shown, Shown::Same);
    }

    #[test]
    fn forms_have_boxes() {
        let field = |state: &str| {
            format!(
                r#"<w:p><w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:checkBox><w:size w:val="24"/>{state}</w:checkBox></w:ffData></w:fldChar></w:r><w:r><w:instrText> FORMCHECKBOX </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#
            )
        };
        let shapes = |state: &str| read(&field(state), None).things.iter().map(|thing| (thing.width, thing.shapes.len())).collect::<Vec<_>>();
        let (empty, checked) = (shapes(r#"<w:default w:val="0"/>"#), shapes(r#"<w:default w:val="0"/><w:checked/>"#));
        assert_eq!((empty.len(), checked.len()), (1, 1));
        assert!(empty[0].0 > 11.0 && checked[0].1 > empty[0].1);
    }

    #[test]
    fn links_and_notes() {
        let p = read(
            r#"<w:p><w:hyperlink w:anchor="top"><w:r><w:t>up</w:t></w:r></w:hyperlink><w:r><w:footnoteReference w:id="2"/></w:r></w:p>"#,
            None,
        );
        assert_eq!(p.runs[0].style.link.as_deref(), Some("#top"));
        assert_eq!((&p.runs[1].shown, p.runs[1].style.script), (&Shown::Text("1".to_owned()), Script::Raised));
        assert_eq!(field_link(r#" HYPERLINK "https://a.b/" \o "c" "#).as_deref(), Some("https://a.b/"));
        assert_eq!(field_link(r#" HYPERLINK \l "here" "#).as_deref(), Some("#here"));
    }

    #[test]
    fn formulas_become_one_line() {
        let run = |text: &str| format!("<m:r><m:t>{text}</m:t></m:r>");
        let xml = format!(
            "<m:oMath>{}<m:f><m:num>{}</m:num><m:den>{}</m:den></m:f><m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup></m:oMath>",
            run("y="), run("a+b"), run("2"), run("x"), run("2"),
        );
        assert_eq!(formula(&build(&xml)), "y=(a+b)/2x\u{B2}");
    }

    #[test]
    fn columns_share_the_page() {
        let e = build(r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:cols w:num="2" w:space="720"/></w:sectPr>"#);
        let section = Section::new(&e, &Rels::new(), None);
        assert_eq!(section.columns, [(72.0, 216.0), (324.0, 216.0)]);
        assert_eq!((section.width, section.height, section.grid), (612.0, 792.0, None));
    }
}
