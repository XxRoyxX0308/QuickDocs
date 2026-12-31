//! Reads OpenDocument texts, which LibreOffice and others write, and makes a new document of them.

use crate::blank::{self, DESIGNS};
use crate::doc::{Doc, Story};
use crate::drawing::{self, At, Origin, Place, Position, Wrap};
use crate::flow::Spot;
use crate::package::{Problem, damaged};
use crate::styles::{Kind, length};
use crate::{embedded, fonts, google};
use crate::typing::{self, LETTER_ORDER, PARAGRAPH_ORDER};
use crate::xml::{self, Element, NS_R, Node};
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::Arc;

/// No part of a file may be larger than this.
const MAX_PART: u64 = 512 << 20;

/// The least height of a header, in twips. LibreOffice writes this one if there is no room at all.
const NO_ROOM: i64 = 58;

/// The list that counts the headings has no name in the file.
const OUTLINE: &str = "\u{0}outline";

/// These files begin with a name for what they are.
pub fn is_it(bytes: &[u8]) -> bool {
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(bytes)) else { return false };
    let mut kind = String::new();
    let is_read = archive.by_name("mimetype").is_ok_and(|file| file.take(200).read_to_string(&mut kind).is_ok());
    is_read && kind.starts_with("application/vnd.oasis.opendocument.text")
}

pub fn read(bytes: &[u8]) -> Result<Doc, Problem> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(damaged)?;
    let mut part = |name: &str| -> Option<Vec<u8>> {
        let mut data = Vec::new();
        archive.by_name(name).ok()?.take(MAX_PART).read_to_end(&mut data).ok()?;
        Some(data)
    };
    if let Some(manifest) = part("META-INF/manifest.xml")
        && String::from_utf8_lossy(&manifest).contains("encryption-data")
    {
        return Err(Problem::Locked);
    }
    // Tables in shapes have names of their own, but are the same otherwise.
    let content = String::from_utf8_lossy(&part("content.xml").ok_or(Problem::Unknown)?)
        .replace("loext:table", "table:table")
        .replace("loext:covered", "table:covered");
    let content = xml::parse(content.as_bytes()).map_err(damaged)?;
    let looks = part("styles.xml").and_then(|bytes| xml::parse(&bytes).ok()).unwrap_or_default();
    let mut pictures = HashMap::new();
    content.walk(&mut |e| collect_picture(e, &mut pictures));
    looks.walk(&mut |e| collect_picture(e, &mut pictures));
    for (name, data) in &mut pictures {
        *data = part(name).unwrap_or_default();
    }
    let mut reader = Reader {
        doc: blank::new(&DESIGNS[0]),
        is_from_google: part("meta.xml").and_then(|bytes| xml::parse(&bytes).ok()).is_some_and(|about| is_from_google(&about)),
        part: String::new(),
        styles: HashMap::new(),
        lists: HashMap::new(),
        numbers: HashMap::new(),
        pictures,
        ids: HashMap::new(),
        drawings: 0,
    };
    reader.part = reader.doc.main().to_owned();
    reader.read(&content, &looks);
    let mut package = reader.doc.package;
    let main = package.related("", "officeDocument").ok_or(Problem::Unknown)?;
    for font in content.child("office:font-face-decls").into_iter().flat_map(|e| e.all("style:font-face")) {
        let name = font.attr("svg:font-family").unwrap_or_default().trim_matches(['\'', '"']);
        let mut files = Vec::new();
        font.walk(&mut |e| files.extend(e.attr("xlink:href").filter(|_| e.name == "svg:font-face-uri")));
        if files.is_empty() || OWN_FONTS.contains(&name) || fonts::exists(name) {
            continue;
        }
        let mut files = files.into_iter().map(|file| part(file.trim_start_matches("./")).map(Arc::from));
        embedded::add(&mut package, &main, name, std::array::from_fn(|_| files.next().flatten()));
    }
    // Everything goes through the same door as other files.
    let mut doc = Doc::new(package)?;
    if reader.is_from_google {
        google::settle(&mut doc);
    }
    Ok(doc)
}

/// Fonts that LibreOffice puts into its files, even if no text has them.
const OWN_FONTS: [&str; 3] = ["Liberation Sans", "Linux Libertine G", "OpenSymbol"];

/// Google Docs lets its own version of LibreOffice write these files. All others say at the end which
/// state of the program they are.
fn is_from_google(about: &Element) -> bool {
    let mut is_it = false;
    about.walk(&mut |e| {
        let name = if e.name == "meta:generator" { e.text() } else { String::new() };
        is_it |= name.starts_with("LibreOfficeDev/") && name.ends_with(" LibreOffice_project/");
    });
    is_it
}

fn collect_picture(e: &Element, pictures: &mut HashMap<String, Vec<u8>>) {
    if e.name == "draw:image"
        && let Some(address) = e.attr("xlink:href").filter(|address| !address.contains("://"))
    {
        pictures.insert(address.trim_start_matches("./").to_owned(), Vec::new());
    }
}

struct Reader {
    doc: Doc,
    is_from_google: bool,
    /// The part that is written right now, as pictures and links belong to it.
    part: String,
    /// The looks of the file by family and name. The ones with `true` have no name for people.
    styles: HashMap<(String, String), (Element, bool)>,
    /// The `text:list-style` elements.
    lists: HashMap<String, Element>,
    /// The ids of the lists that were made of them.
    numbers: HashMap<String, String>,
    pictures: HashMap<String, Vec<u8>>,
    /// The ids of looks that people can see, by their names in the file.
    ids: HashMap<String, String>,
    drawings: u32,
}

/// What a paragraph is inside of.
#[derive(Clone, Default)]
struct Around {
    /// The id of the list and the level, until the first paragraph has taken the sign.
    list: Option<(String, usize)>,
    /// The left side of text in a list that has no sign of its own, in twips.
    indent: Option<i64>,
}

fn val(name: &str, value: impl ToString) -> Element {
    Element::new(name).with("w:val", value)
}

fn twips(value: &str) -> Option<i64> {
    // Without a unit, a number is not a length here.
    value.ends_with(|c: char| c.is_alphabetic()).then(|| length(value)).flatten().map(|points| (points * 20.0).round() as i64)
}

/// The names of looks that all programs have, as they are called in Word.
fn usual_name(name: &str) -> String {
    match name {
        "Standard" | "Default Paragraph Style" => "Normal".to_owned(),
        "Quotations" => "Quote".to_owned(),
        "Header" | "Footer" => name.to_lowercase(),
        "Preformatted Text" => "HTML Preformatted".to_owned(),
        name if name.starts_with("Heading ") => name.to_lowercase(),
        name => name.to_owned(),
    }
}

/// Reads `0.5pt solid #000000`.
fn border(name: &str, value: &str) -> Option<Element> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.is_empty() || value == "none" {
        return None;
    }
    let width = parts.iter().find_map(|part| twips(part)).unwrap_or(10) as f64 / 20.0;
    let kind = match () {
        _ if parts.contains(&"double") => "double",
        _ if parts.contains(&"dotted") => "dotted",
        _ if parts.contains(&"dashed") => "dashed",
        _ => "single",
    };
    let color = parts.iter().find_map(|part| part.strip_prefix('#')).unwrap_or("auto");
    let size = (width * 8.0).round().clamp(2.0, 96.0) as i64;
    Some(val(&format!("w:{name}"), kind).with("w:sz", size).with("w:space", 0).with("w:color", color.to_uppercase()))
}

const SIDES: [&str; 4] = ["top", "left", "bottom", "right"];

fn borders(properties: &Element, parent: &str) -> Option<Element> {
    let mut all = Element::new(parent);
    for side in SIDES {
        let own = properties.attr(&format!("fo:border-{side}")).or(properties.attr("fo:border"));
        all.children.extend(own.and_then(|value| border(side, value)).map(Node::from));
    }
    (!all.children.is_empty()).then_some(all)
}

impl Reader {
    fn read(&mut self, content: &Element, looks: &Element) {
        for (root, part) in
            [(looks, "office:styles"), (looks, "office:automatic-styles"), (content, "office:automatic-styles")]
        {
            // Names in the two files have nothing to do with each other, but the text counts more.
            for e in root.child(part).into_iter().flat_map(Element::elements) {
                let name = e.attr("style:name").unwrap_or_default().to_owned();
                match e.name.as_str() {
                    "style:style" | "style:default-style" => {
                        let family = e.attr("style:family").unwrap_or_default().to_owned();
                        self.styles.insert((family, name), (e.clone(), part != "office:styles"));
                    }
                    "text:list-style" => {
                        self.lists.insert(name, e.clone());
                    }
                    // The numbers of headings are a list as well.
                    "text:outline-style" => {
                        self.lists.insert(OUTLINE.to_owned(), e.clone());
                    }
                    "style:page-layout" => {
                        self.styles.insert(("page".to_owned(), name), (e.clone(), true));
                    }
                    _ => {}
                }
            }
        }
        self.named_looks(looks);
        let masters = looks.child("office:master-styles").into_iter().flat_map(|e| e.all("style:master-page"));
        let masters: Vec<Element> = masters.cloned().collect();
        let mut blocks = Vec::new();
        if let Some(text) = content.child("office:body").and_then(|body| body.child("office:text")) {
            self.blocks(text, &Around::default(), &mut blocks);
        }
        if blocks.last().is_none_or(|last| last.name == "w:tbl") {
            blocks.push(Element::new("w:p"));
        }
        let sections = self.sections(&masters, &mut blocks);
        if let Some(body) = self.doc.body_mut() {
            body.children = blocks.into_iter().map(Node::from).collect();
        }
        self.margins(&masters, &sections);
    }

    // ---- Looks ----

    /// Makes looks of those that people can see in the file.
    fn named_looks(&mut self, looks: &Element) {
        let mut styles = Vec::new();
        let default = self.styles.get(&("paragraph".to_owned(), String::new())).map(|(e, _)| e.clone());
        let mut defaults = Element::new("w:docDefaults");
        let default = default.unwrap_or_default();
        let mut letters = Element::new("w:rPr");
        self.letters(&default, None, &mut letters);
        if letters.child("w:sz").is_none() {
            letters.put(val("w:sz", 24), &LETTER_ORDER);
        }
        let mut paragraph = Element::new("w:pPr");
        paragraph_properties(&default, &mut paragraph);
        // In files of Google Docs, this look has what counts for all others, even if they do not say so.
        let standard = self.styles.get(&("paragraph".to_owned(), "Standard".to_owned())).filter(|_| self.is_from_google);
        if let Some((standard, _)) = standard {
            self.letters(standard, None, &mut letters);
            paragraph_properties(standard, &mut paragraph);
        }
        let has_lines = paragraph.child("w:spacing").is_some_and(|spacing| spacing.attr("w:line").is_some());
        defaults.push(Element::new("w:rPrDefault").add(letters));
        defaults.push(Element::new("w:pPrDefault").add(paragraph));
        let own = looks.child("office:styles").into_iter().flat_map(|e| e.all("style:style"));
        let own: Vec<Element> = own.filter(|e| e.attr("style:family") == Some("paragraph")).cloned().collect();
        for e in &own {
            let name = e.attr("style:name").unwrap_or_default();
            let shown = usual_name(&e.attr("style:display-name").unwrap_or(name).replace("_20_", " "));
            let id: String = shown.chars().filter(|c| c.is_alphanumeric()).collect();
            let taken = self.ids.values().any(|known| *known == id) || id.is_empty();
            let id = if taken { format!("{id}{}", self.ids.len()) } else { id };
            self.ids.insert(name.to_owned(), id);
        }
        for e in &own {
            let name = e.attr("style:name").unwrap_or_default();
            let shown = usual_name(&e.attr("style:display-name").unwrap_or(name).replace("_20_", " "));
            let id = self.ids[name].clone();
            let mut look = Element::new("w:style").with("w:type", "paragraph").with("w:styleId", &id);
            if shown == "Normal" {
                look.set("w:default", 1);
            }
            look.push(val("w:name", &shown));
            let parent = e.attr("style:parent-style-name").and_then(|parent| self.ids.get(parent));
            look.children.extend(parent.map(|parent| val("w:basedOn", parent).into()));
            let next = e.attr("style:next-style-name").and_then(|next| self.ids.get(next));
            look.children.extend(next.map(|next| val("w:next", next).into()));
            look.push(Element::new("w:qFormat"));
            let mut paragraph = Element::new("w:pPr");
            paragraph_properties(e, &mut paragraph);
            // This is what gets out of headings there that do not say how high their lines are.
            let says_nothing = |e: &Element| shown.starts_with("heading") || e.attr("w:after") != Some("0");
            if let Some(spacing) = paragraph.child_mut("w:spacing").filter(|e| self.is_from_google && has_lines && says_nothing(e))
                && spacing.attr("w:line") == Some("240")
            {
                spacing.unset("w:line");
            }
            if let Some(level) = e.number("style:default-outline-level").filter(|level| *level >= 1.0) {
                paragraph.put(val("w:outlineLvl", level as i64 - 1), &PARAGRAPH_ORDER);
            }
            let mut letters = Element::new("w:rPr");
            self.letters(e, None, &mut letters);
            look.push(paragraph);
            look.push(letters);
            styles.push(look);
        }
        let part = self.doc.package.related(self.doc.main(), "styles");
        let Some(root) = part.and_then(|part| self.doc.package.xml_mut(&part)) else { return };
        let has_usual = styles.iter().any(|look| look.attr("w:default").is_some());
        // What only new documents have goes away.
        root.children.retain(|node| {
            let Some(e) = node.element() else { return false };
            let is_paragraph = e.attr("w:type") == Some("paragraph");
            e.name == "w:style" && (!is_paragraph || !has_usual && e.attr("w:default").is_some())
        });
        root.children.insert(0, defaults.into());
        root.children.extend(styles.into_iter().map(Node::from));
    }

    /// The size of the letters in a look, in points, as others can be a share of it.
    fn size(&self, family: &str, name: Option<&str>) -> f64 {
        let mut next = name.map(str::to_owned);
        let mut share = 1.0;
        for _ in 0..20 {
            let Some(name) = next else { break };
            let Some((e, _)) = self.styles.get(&(family.to_owned(), name)) else { break };
            if let Some(size) = e.child("style:text-properties").and_then(|p| p.attr("fo:font-size")) {
                match size.strip_suffix('%').and_then(|percent| percent.parse::<f64>().ok()) {
                    Some(percent) => share *= percent / 100.0,
                    None => return share * length(size).unwrap_or(12.0),
                }
            }
            next = e.attr("style:parent-style-name").map(str::to_owned);
        }
        let default = self.styles.get(&("paragraph".to_owned(), String::new()));
        let size = default.and_then(|(e, _)| length(e.child("style:text-properties")?.attr("fo:font-size")?));
        share * size.unwrap_or(12.0)
    }

    /// Adds what a look says about letters. Sizes in percent are those of the text around.
    fn letters(&self, style: &Element, around: Option<f64>, letters: &mut Element) {
        let Some(e) = style.child("style:text-properties") else { return };
        let mut fonts = letters.child("w:rFonts").cloned().unwrap_or_else(|| Element::new("w:rFonts"));
        let font = |own: &str, name: &str| {
            let name = e.attr(own).or(e.attr(name))?.trim_matches(['\'', '"']);
            // Some names have a number for the kind of font behind them.
            let clean = name.trim_end_matches(|c: char| c.is_ascii_digit());
            Some(if clean.len() + 1 == name.len() && !clean.ends_with(' ') { clean } else { name }.to_owned())
        };
        if let Some(name) = font("fo:font-family", "style:font-name") {
            ["w:ascii", "w:hAnsi"].iter().for_each(|kind| fonts.set(kind, &name));
        }
        if let Some(name) = font("style:font-family-asian", "style:font-name-asian") {
            fonts.set("w:eastAsia", &name);
        }
        if !fonts.attrs.is_empty() {
            letters.put(fonts, &LETTER_ORDER);
        }
        let mut put = |e: Element| letters.put(e, &LETTER_ORDER);
        let switch = |name: &str, is_on: bool| if is_on { Element::new(name) } else { val(name, 0) };
        if let Some(weight) = e.attr("fo:font-weight") {
            put(switch("w:b", weight == "bold" || weight.parse::<u32>().is_ok_and(|weight| weight >= 600)));
        }
        if let Some(slant) = e.attr("fo:font-style") {
            put(switch("w:i", slant != "normal"));
        }
        if let Some(size) = e.attr("fo:font-size") {
            let points = match size.strip_suffix('%').and_then(|percent| percent.parse::<f64>().ok()) {
                Some(percent) => {
                    let parent = style.attr("style:parent-style-name");
                    around.unwrap_or_else(|| self.size("paragraph", parent)) * percent / 100.0
                }
                None => length(size).unwrap_or(12.0),
            };
            put(val("w:sz", (points * 2.0).round() as i64));
        }
        if let Some(color) = e.attr("fo:color").and_then(|color| color.strip_prefix('#')) {
            put(val("w:color", if color == "000000" { "auto".to_owned() } else { color.to_uppercase() }));
        }
        if let Some(kind) = e.attr("style:text-underline-style") {
            let is_double = e.attr("style:text-underline-type") == Some("double");
            put(val("w:u", match kind {
                "none" => "none",
                "dotted" => "dotted",
                "dash" | "long-dash" => "dash",
                "wave" => "wave",
                _ if is_double => "double",
                _ => "single",
            }));
        }
        if let Some(kind) = e.attr("style:text-line-through-style") {
            put(switch("w:strike", kind != "none"));
        }
        if let Some(color) = e.attr("fo:background-color") {
            let fill = color.strip_prefix('#').map_or("auto".to_owned(), str::to_uppercase);
            put(val("w:shd", "clear").with("w:color", "auto").with("w:fill", fill));
        }
        if let Some(position) = e.attr("style:text-position") {
            let kind = match position {
                p if p.starts_with("super") => "superscript",
                p if p.starts_with("sub") => "subscript",
                p if p.starts_with('-') => "subscript",
                p if p.starts_with('0') => "baseline",
                _ => "superscript",
            };
            put(val("w:vertAlign", kind));
        }
        if let Some(space) = e.attr("fo:letter-spacing").and_then(twips) {
            put(val("w:spacing", space));
        }
        if e.attr("fo:text-transform") == Some("uppercase") {
            put(Element::new("w:caps"));
        }
        if e.attr("fo:font-variant") == Some("small-caps") {
            put(Element::new("w:smallCaps"));
        }
        if e.attr("text:display") == Some("none") {
            put(Element::new("w:vanish"));
        }
    }

    // ---- Pages ----

    /// Puts what the blocks say about pages into the last paragraph of each section. Returns the
    /// names of the pages in all sections.
    fn sections(&mut self, masters: &[Element], blocks: &mut Vec<Element>) -> Vec<String> {
        let mut names = Vec::new();
        let first = named(masters, "Standard").or(masters.first());
        let mut name = first.and_then(|e| e.attr("style:name")).unwrap_or_default().to_owned();
        let mut columns = None;
        let mut goes_on = false;
        let mut starts_page = true;
        for mut block in std::mem::take(blocks) {
            if block.name == MARK {
                let next = block.attr("page").unwrap_or(&name).to_owned();
                let is_new = next != name && named(masters, &next).is_some();
                let next_columns = if is_new { None } else { block.child("w:cols").cloned() };
                let changes_columns = block.attr("page").is_none() && next_columns != columns;
                if is_new || changes_columns {
                    if !blocks.is_empty() {
                        let section = self.section(masters, &name, columns.as_ref(), goes_on);
                        end_section(blocks, section);
                        names.push(std::mem::take(&mut name));
                        goes_on = !is_new;
                    }
                    (name, columns) = (next, next_columns);
                }
                starts_page = is_new || blocks.is_empty();
                continue;
            }
            // This paragraph only names the kind of its page.
            if let Some(look) = block.child_mut("w:pPr").filter(|_| starts_page) {
                look.remove("w:pageBreakBefore");
            }
            starts_page = false;
            blocks.push(block);
        }
        if blocks.last().is_none_or(|last| last.name == "w:tbl") {
            blocks.push(Element::new("w:p"));
        }
        blocks.push(self.section(masters, &name, columns.as_ref(), goes_on));
        names.push(name);
        names
    }

    /// The size of pages and what else is known about them.
    fn section(&self, masters: &[Element], name: &str, columns: Option<&Element>, goes_on: bool) -> Element {
        let mut section = Element::new("w:sectPr");
        if goes_on {
            section.push(val("w:type", "continuous"));
        }
        let Some(master) = named(masters, name) else { return section };
        let next = next_of(master, masters);
        let usual = next.unwrap_or(master);
        let layout = usual.attr("style:page-layout-name").unwrap_or_default().to_owned();
        let Some((layout, _)) = self.styles.get(&("page".to_owned(), layout)) else { return section };
        self.page(usual, layout, &mut section);
        let own = layout.child("style:page-layout-properties").and_then(columns_of);
        section.children.extend(columns.cloned().or(own).map(Node::from));
        let has_first = ["style:header-first", "style:footer-first"].iter().any(|name| margin_of(usual, name).is_some());
        if next.is_some() || has_first {
            section.push(Element::new("w:titlePg"));
        }
        section
    }

    fn page(&self, master: &Element, layout: &Element, section: &mut Element) {
        let Some(own) = layout.child("style:page-layout-properties") else { return };
        let get = |name: &str, usual: i64| own.attr(name).and_then(twips).unwrap_or(usual);
        let all = get("fo:margin", 1134);
        let (width, height) = (get("fo:page-width", 11906), get("fo:page-height", 16838));
        let (top, bottom) = (get("fo:margin-top", all), get("fo:margin-bottom", all));
        // A header stands inside of the page here, and the text begins below it.
        let room = |name: &str| {
            let own = layout.child(name).and_then(|e| e.child("style:header-footer-properties"))?;
            let get = |name: &str| own.attr(name).and_then(twips);
            let gap = get("fo:margin-bottom").or(get("fo:margin-top")).unwrap_or(280);
            let least = get("svg:height").or(get("fo:min-height")).unwrap_or(280);
            if self.is_from_google && least <= NO_ROOM {
                return Some(0);
            }
            // Text that needs more room takes it from the gap first, if this is on.
            let shares_gap = own.attr("style:dynamic-spacing") == Some("true");
            Some(if shares_gap { least.max(gap) } else { least.max(280 + gap) })
        };
        let header = margin_of(master, "style:header").and_then(|_| room("style:header-style"));
        let footer = margin_of(master, "style:footer").and_then(|_| room("style:footer-style"));
        // Old documents in Google Docs have headers and footers without a place of their own.
        let is_old = self.is_from_google && (header == Some(0) || footer == Some(0));
        let (header, footer) = (header.unwrap_or(0), footer.unwrap_or(0));
        let mut size = Element::new("w:pgSz").with("w:w", width).with("w:h", height);
        if width > height {
            size.set("w:orient", "landscape");
        }
        section.push(size);
        let margins = Element::new("w:pgMar")
            .with("w:top", top + header)
            .with("w:right", get("fo:margin-right", all))
            .with("w:bottom", bottom + footer)
            .with("w:left", get("fo:margin-left", all))
            .with("w:header", if is_old { 0 } else { top })
            .with("w:footer", if is_old { 0 } else { bottom })
            .with("w:gutter", 0);
        section.push(margins);
    }

    /// Reads the headers and footers of the sections, which are given by the names of their pages.
    fn margins(&mut self, masters: &[Element], sections: &[String]) {
        let has_left = masters.iter().any(|e| margin_of(e, "style:header-left").or(margin_of(e, "style:footer-left")).is_some());
        let mut before: Option<&String> = None;
        let mut had = [[false; 3]; 2];
        for (index, name) in sections.iter().enumerate() {
            if before.replace(name) == Some(name) {
                continue;
            }
            let Some(master) = named(masters, name) else { continue };
            let next = next_of(master, masters);
            let usual = next.unwrap_or(master);
            for (is_footer, word) in [(false, "style:header"), (true, "style:footer")] {
                let first = margin_of(usual, &format!("{word}-first"));
                let first = if next.is_some() { margin_of(master, word) } else { first };
                let left = margin_of(usual, &format!("{word}-left")).or(margin_of(usual, word)).filter(|_| has_left);
                for (kind, e) in [margin_of(usual, word), first, left].into_iter().enumerate() {
                    // Without one of its own, a section would show the one before.
                    let had = &mut had[usize::from(is_footer)][kind];
                    if e.is_some() || std::mem::take(had) {
                        *had |= e.is_some();
                        self.margin(index, kind, is_footer, e);
                    }
                }
            }
        }
        let settings = self.doc.package.related(self.doc.main(), "settings").filter(|_| has_left);
        if let Some(root) = settings.and_then(|part| self.doc.package.xml_mut(&part)) {
            let index = root.children.iter().position(|node| node.is("w:characterSpacingControl")).unwrap_or(0);
            root.children.insert(index, Element::new("w:evenAndOddHeaders").into());
        }
    }

    fn margin(&mut self, section: usize, kind: usize, is_footer: bool, e: Option<&Element>) {
        let Some(part) = self.doc.add_margin(section, kind, is_footer) else { return };
        let main = std::mem::replace(&mut self.part, part.clone());
        let mut blocks = Vec::new();
        e.into_iter().for_each(|e| self.blocks(e, &Around::default(), &mut blocks));
        blocks.retain(|block| block.name != MARK);
        self.part = main;
        if let Some(root) = self.doc.package.xml_mut(&part).filter(|_| !blocks.is_empty()) {
            root.children = blocks.into_iter().map(Node::from).collect();
        }
    }

    /// The kind of pages that a paragraph or table wants to begin on, if it says so.
    fn mark_page(&self, family: &str, e: &Element, out: &mut Vec<Element>) {
        let name = e.attr("text:style-name").or(e.attr("table:style-name")).unwrap_or_default();
        let look = self.styles.get(&(family.to_owned(), name.to_owned()));
        let page = look.and_then(|(e, _)| e.attr("style:master-page-name")).filter(|page| !page.is_empty());
        out.extend(page.map(|page| Element::new(MARK).with("page", page)));
    }

    // ---- Text ----

    fn blocks(&mut self, parent: &Element, around: &Around, out: &mut Vec<Element>) {
        for e in parent.elements() {
            match e.name.as_str() {
                "text:p" | "text:h" => {
                    self.mark_page("paragraph", e, out);
                    self.paragraph(e, around, out);
                }
                "text:list" => self.list(e, None, 0, out),
                "table:table" => {
                    // Tables that touch each other become one.
                    if out.last().is_some_and(|last| last.name == "w:tbl") {
                        out.push(Element::new("w:p"));
                    }
                    self.mark_page("table", e, out);
                    let table = self.table(e);
                    out.push(table);
                }
                "text:section" => {
                    let name = e.attr("text:style-name").unwrap_or_default().to_owned();
                    let look = self.styles.get(&("section".to_owned(), name));
                    let columns = look.and_then(|(e, _)| e.child("style:section-properties")).and_then(columns_of);
                    match columns {
                        Some(columns) => {
                            out.push(Element::new(MARK).add(columns));
                            self.blocks(e, around, out);
                            out.push(Element::new(MARK));
                        }
                        None => self.blocks(e, around, out),
                    }
                }
                "text:index-body" | "text:index-title" => self.blocks(e, around, out),
                name if name.starts_with("text:") && e.child("text:index-body").is_some() => self.blocks(e, around, out),
                "draw:frame" => {
                    let p = Element::new("text:p").add(e.clone());
                    self.paragraph(&p, around, out);
                }
                _ => {}
            }
        }
    }

    fn list(&mut self, e: &Element, outer: Option<(String, String)>, level: usize, out: &mut Vec<Element>) {
        let own = e.attr("text:style-name").map(str::to_owned);
        let (style, id) = match (&outer, own) {
            (Some((style, id)), None) => (style.clone(), id.clone()),
            (Some((style, id)), Some(own)) if own == *style => (style.clone(), id.clone()),
            (_, own) => {
                let style = own.unwrap_or_default();
                let goes_on = e.attr("text:continue-numbering") == Some("true") || e.attr("text:continue-list").is_some();
                let id = self.numbering(&style, goes_on);
                (style, id)
            }
        };
        for item in e.elements().filter(|e| matches!(e.name.as_str(), "text:list-item" | "text:list-header")) {
            let mut is_first = item.name == "text:list-item";
            for child in item.elements() {
                if child.name == "text:list" {
                    self.list(child, Some((style.clone(), id.clone())), (level + 1).min(8), out);
                    continue;
                }
                // Only the first paragraph has a sign, and the others stand below its text.
                let around = match std::mem::take(&mut is_first) {
                    true => Around { list: Some((id.clone(), level)), indent: None },
                    false => Around { list: None, indent: Some(self.indent(&style, level)) },
                };
                let holder = Element { children: vec![child.clone().into()], ..Element::default() };
                self.blocks(&holder, &around, out);
            }
        }
    }

    fn level_of(&self, style: &str, level: usize) -> Option<Element> {
        let number = (level + 1).to_string();
        self.lists.get(style)?.elements().find(|e| e.attr("text:level") == Some(&number)).cloned()
    }

    /// Where the text at a level of a list begins, in twips.
    fn indent(&self, style: &str, level: usize) -> i64 {
        distances(self.level_of(style, level).as_ref(), level).0
    }

    /// The id of a list with this look, which counts from the start or goes on.
    fn numbering(&mut self, style: &str, goes_on: bool) -> String {
        if let Some(id) = self.numbers.get(style).cloned() {
            if goes_on {
                return id;
            }
            let new = self.doc.restart_list(&id).unwrap_or(id);
            self.numbers.insert(style.to_owned(), new.clone());
            return new;
        }
        let id = self.doc.add_list(false).unwrap_or_default();
        let levels: Vec<Element> = (0..9)
            .map(|level| {
                let e = self.level_of(style, level);
                let (left, hanging) = distances(e.as_ref(), level);
                let (format, text) = e.as_ref().map_or(("bullet", "\u{2022}".to_owned()), |e| sign(e, level));
                let start = e.as_ref().and_then(|e| e.number("text:start-value")).unwrap_or(1.0) as i64;
                let place = Element::new("w:ind").with("w:left", left);
                let place = match hanging < 0 {
                    true => place.with("w:firstLine", -hanging),
                    false => place.with("w:hanging", hanging),
                };
                let mut own = Element::new("w:lvl").with("w:ilvl", level);
                own.push(val("w:start", start));
                own.push(val("w:numFmt", format));
                own.children.extend(after_sign(e.as_ref()).map(|kind| val("w:suff", kind).into()));
                own.push(val("w:lvlText", text));
                own.push(val("w:lvlJc", "left"));
                own.add(Element::new("w:pPr").add(place))
            })
            .collect();
        let part = self.doc.package.related(self.doc.main(), "numbering");
        if let Some(root) = part.and_then(|part| self.doc.package.xml_mut(&part)) {
            let num = root.all("w:num").find(|e| e.attr("w:numId") == Some(&id));
            let kind = num.and_then(|e| e.child("w:abstractNumId")).and_then(|e| e.attr("w:val")).map(str::to_owned);
            let is_it = |e: &Element| e.name == "w:abstractNum" && e.attr("w:abstractNumId") == kind.as_deref();
            if let Some(list) = root.find_mut(is_it) {
                list.remove("w:lvl");
                list.children.extend(levels.into_iter().map(Node::from));
            }
        }
        self.numbers.insert(style.to_owned(), id.clone());
        id
    }

    /// The list that counts the headings, and the level of this one, if they have numbers.
    fn heading_number(&mut self, e: &Element) -> Option<(String, usize)> {
        let level = e.number("text:outline-level").filter(|_| e.name == "text:h")? as usize;
        let level = level.clamp(1, 9) - 1;
        let format = self.level_of(OUTLINE, level)?.attr("style:num-format").map(str::to_owned);
        if format.is_none_or(|format| format.is_empty()) || e.attr("text:is-list-header") == Some("true") {
            return None;
        }
        Some((self.numbering(OUTLINE, true), level))
    }

    fn paragraph(&mut self, e: &Element, around: &Around, out: &mut Vec<Element>) {
        let name = e.attr("text:style-name").unwrap_or("Standard").to_owned();
        let mut properties = Element::new("w:pPr");
        let mut letters = Element::new("w:rPr");
        let found = self.styles.get(&("paragraph".to_owned(), name.clone())).cloned();
        let look = match found {
            Some((style, true)) => {
                paragraph_properties(&style, &mut properties);
                self.letters(&style, None, &mut letters);
                style.attr("style:parent-style-name").and_then(|parent| self.ids.get(parent)).cloned()
            }
            _ => self.ids.get(&name).cloned(),
        };
        if let Some(look) = look {
            properties.put(val("w:pStyle", look), &PARAGRAPH_ORDER);
        }
        let list = around.list.clone().or_else(|| self.heading_number(e));
        // The list says where its text stands, but not if the paragraph says it by itself.
        let has_place = properties.child("w:ind").is_some_and(|place| place.attr("w:left").is_some());
        if let Some((id, level)) = &list {
            let own = Element::new("w:numPr").add(val("w:ilvl", level)).add(val("w:numId", id));
            properties.put(own, &PARAGRAPH_ORDER);
            if !has_place {
                properties.remove("w:ind");
            }
        } else if let Some(indent) = around.indent.filter(|_| !has_place) {
            properties.put(Element::new("w:ind").with("w:left", indent), &PARAGRAPH_ORDER);
        }
        if e.name == "text:h"
            && let Some(level) = e.number("text:outline-level").filter(|level| *level >= 1.0)
        {
            properties.put(val("w:outlineLvl", (level as i64 - 1).min(8)), &PARAGRAPH_ORDER);
        }
        let size = self.size("paragraph", Some(&name));
        let mut line = Line { runs: Vec::new(), after: Vec::new(), ends_with_space: true };
        self.runs(e, &letters, size, &mut line);
        // A line with nothing but spaces is as high as they are.
        let is_blank = |run: &Element| run.name == "w:r" && run.child("w:t").is_some_and(|text| text.text().trim().is_empty());
        if let Some(space) = line.runs.first().filter(|_| line.runs.iter().all(is_blank)) {
            letters = space.child("w:rPr").cloned().unwrap_or(letters);
        }
        if !letters.children.is_empty() {
            properties.put(letters, &PARAGRAPH_ORDER);
        }
        let mut p = Element::new("w:p");
        if !properties.children.is_empty() {
            p.push(properties);
        }
        p.children.extend(line.runs.into_iter().map(Node::from));
        out.push(p);
        out.append(&mut line.after);
    }

    fn runs(&mut self, parent: &Element, letters: &Element, size: f64, line: &mut Line) {
        let run = |inside: Element| {
            let mut run = Element::new("w:r");
            if !letters.children.is_empty() {
                run.push(letters.clone());
            }
            run.add(inside)
        };
        for node in &parent.children {
            let e = match node {
                Node::Text(text) => {
                    // Several spaces are one, and more of them have an element of their own.
                    let mut clean = String::new();
                    for c in text.chars() {
                        let is_space = matches!(c, ' ' | '\n' | '\t' | '\r');
                        if !(is_space && line.ends_with_space) {
                            clean.push(if is_space { ' ' } else { c });
                        }
                        line.ends_with_space = is_space;
                    }
                    if !clean.is_empty() {
                        line.runs.push(run(Element::new("w:t").with("xml:space", "preserve").with_text(&clean)));
                    }
                    continue;
                }
                Node::Element(e) => e,
            };
            match e.name.as_str() {
                "text:s" => {
                    let count = e.number("text:c").unwrap_or(1.0).clamp(1.0, 1000.0) as usize;
                    line.runs.push(run(Element::new("w:t").with("xml:space", "preserve").with_text(&" ".repeat(count))));
                }
                "text:tab" => line.runs.push(run(Element::new("w:tab"))),
                "text:line-break" => {
                    line.runs.push(run(Element::new("w:br")));
                    line.ends_with_space = true;
                    continue;
                }
                "text:span" => {
                    let mut own = letters.clone();
                    let mut chain = Vec::new();
                    let mut next = e.attr("text:style-name").map(str::to_owned);
                    while let Some((style, _)) = next.and_then(|name| self.styles.get(&("text".to_owned(), name))) {
                        next = style.attr("style:parent-style-name").map(str::to_owned);
                        chain.push(style.clone());
                        if chain.len() > 9 {
                            break;
                        }
                    }
                    chain.iter().rev().for_each(|style| self.letters(style, Some(size), &mut own));
                    self.runs(e, &own, size, line);
                    continue;
                }
                "text:a" => {
                    let address = e.attr("xlink:href").unwrap_or_default().to_owned();
                    let mut inside = Line { runs: Vec::new(), after: Vec::new(), ends_with_space: line.ends_with_space };
                    let mut own = letters.clone();
                    let look = self.doc.need_look("Hyperlink", Kind::Letters);
                    own.put(val("w:rStyle", look), &LETTER_ORDER);
                    self.runs(e, &own, size, &mut inside);
                    let part = self.part.clone();
                    let mut link = Element::new("w:hyperlink");
                    match address.strip_prefix('#') {
                        Some(place) => link.set("w:anchor", place.split('|').next().unwrap_or(place)),
                        None => {
                            link.set("xmlns:r", NS_R);
                            link.set("r:id", self.doc.package.relate_outside(&part, "hyperlink", &address));
                        }
                    }
                    link.children = inside.runs.into_iter().map(Node::from).collect();
                    line.ends_with_space = inside.ends_with_space;
                    line.runs.push(link);
                    line.after.append(&mut inside.after);
                    continue;
                }
                "text:page-number" | "text:page-count" => {
                    let code = if e.name == "text:page-number" { " PAGE " } else { " NUMPAGES " };
                    let mark = |kind: &str| Element::new("w:fldChar").with("w:fldCharType", kind);
                    line.runs.push(run(mark("begin")));
                    line.runs.push(run(Element::new("w:instrText").with("xml:space", "preserve").with_text(code)));
                    line.runs.push(run(mark("separate")));
                    let old = if e.text().is_empty() { "1".to_owned() } else { e.text() };
                    line.runs.push(run(Element::new("w:t").with_text(&old)));
                    line.runs.push(run(mark("end")));
                }
                "text:note" => {
                    let text = e.child("text:note-body").map(|body| {
                        let lines = body.elements().map(plain).collect::<Vec<_>>();
                        lines.join("\n")
                    });
                    // The place of the note is only known later, so this one is for the paragraph itself.
                    let Some(story) = self.doc.add_note(Spot::default()) else { continue };
                    let Story::Note(_, id) = &story else { continue };
                    let look = self.doc.need_look("footnote reference", Kind::Letters);
                    let sign = Element::new("w:footnoteReference").with("w:id", id);
                    line.runs.push(Element::new("w:r").add(Element::new("w:rPr").add(val("w:rStyle", look))).add(sign));
                    if let Some(note) = self.doc.story_mut(&story) {
                        let end = typing::length_of(note, 0);
                        typing::insert(note, Spot::new(0, end), &text.unwrap_or_default());
                    }
                }
                "text:bookmark" | "text:bookmark-start" => {
                    let name = e.attr("text:name").unwrap_or_default();
                    let id = 1000 + self.drawings as i64;
                    self.drawings += 1;
                    line.runs.push(Element::new("w:bookmarkStart").with("w:id", id).with("w:name", name));
                    line.runs.push(Element::new("w:bookmarkEnd").with("w:id", id));
                    continue;
                }
                "draw:frame" => {
                    if let Some(picture) = self.picture(e) {
                        line.runs.push(run(picture));
                    } else if let Some(words) = e.child("draw:text-box") {
                        // The text of a box comes after the paragraph that it belongs to.
                        self.blocks(words, &Around::default(), &mut line.after);
                        continue;
                    }
                }
                "draw:rect" | "draw:custom-shape" if e.attr("style:rel-width") == Some("100%") => {
                    line.runs.push(run(self.rule(e)));
                }
                // Shapes get lost, and their text comes after the paragraph.
                name if name.starts_with("draw:") => {
                    self.blocks(e, &Around::default(), &mut line.after);
                    continue;
                }
                "office:annotation" | "office:annotation-end" | "text:bookmark-end" | "text:soft-page-break"
                | "text:tracked-changes" | "text:change" | "text:change-start" | "text:change-end" => continue,
                // Dates, names and other fields show their last text.
                _ => {
                    self.runs(e, letters, size, line);
                    continue;
                }
            }
            line.ends_with_space = false;
        }
    }

    /// A line as wide as the text.
    fn rule(&self, e: &Element) -> Element {
        let look = e.attr("draw:style-name").and_then(|name| self.styles.get(&("graphic".to_owned(), name.to_owned())));
        let color = look.and_then(|(look, _)| look.child("style:graphic-properties")?.attr("draw:fill-color")).unwrap_or("#a0a0a0");
        let height = e.attr("svg:height").and_then(length).unwrap_or(1.5);
        let mut rule = Element::new("v:rect").with("style", format!("width:0;height:{height}pt")).with("o:hr", "t");
        for (name, value) in [("o:hrstd", "t"), ("o:hralign", "center"), ("fillcolor", color), ("stroked", "f")] {
            rule.set(name, value);
        }
        let names = [("xmlns:v", "urn:schemas-microsoft-com:vml"), ("xmlns:o", "urn:schemas-microsoft-com:office:office")];
        names.into_iter().fold(Element::new("w:pict"), |e, (name, value)| e.with(name, value)).add(rule)
    }

    fn picture(&mut self, frame: &Element) -> Option<Element> {
        let address = frame.elements().filter(|e| e.name == "draw:image").find_map(|e| e.attr("xlink:href"))?;
        let bytes: Arc<[u8]> = self.pictures.get(address.trim_start_matches("./"))?.as_slice().into();
        let (ending, content_type) = crate::images::kind(&bytes).or_else(|| {
            let ending = address.rsplit('.').next()?.to_lowercase();
            [("emf", "image/x-emf"), ("wmf", "image/x-wmf")].into_iter().find(|(own, _)| *own == ending)
        })?;
        let natural = crate::images::natural_size(&bytes).unwrap_or((200.0, 150.0));
        let side = |name: &str, usual: f64| frame.attr(name).and_then(length).filter(|side| *side > 0.5).unwrap_or(usual);
        let (width, height) = (side("svg:width", natural.0), side("svg:height", natural.1));
        let file = self.doc.package.add_bytes("word/media/image", ending, bytes, content_type);
        let part = self.part.clone();
        let rel = self.doc.package.relate(&part, "image", &file);
        self.drawings += 1;
        let mut picture = drawing::picture(&rel, self.drawings, frame.attr("draw:name").unwrap_or("Picture"), width, height);
        if let Some(place) = self.place(frame) {
            drawing::set_free(&mut picture, &place);
        }
        Some(picture)
    }

    /// Where something is that does not stand in the text like a letter.
    fn place(&self, e: &Element) -> Option<Place> {
        let anchor = e.attr("text:anchor-type").filter(|anchor| *anchor != "as-char")?;
        // What a look does not say is in the one that it is based on.
        let get = |name: &str| {
            let mut next = e.attr("draw:style-name").map(str::to_owned);
            for _ in 0..9 {
                let (look, _) = self.styles.get(&("graphic".to_owned(), next?))?;
                let own = look.child("style:graphic-properties").and_then(|e| e.attr(name));
                if own.is_some() {
                    return own;
                }
                next = look.attr("style:parent-style-name").map(str::to_owned);
            }
            None
        };
        let position = |side: &str, place: &str, from: &str| {
            let from = match get(from).unwrap_or_default() {
                "page" => Origin::Page,
                from if from.starts_with("page-") => Origin::Margin,
                _ if anchor == "page" => Origin::Page,
                _ => Origin::Text,
            };
            let at = match get(place).unwrap_or_default() {
                "center" | "middle" => At::Share(0.5),
                "right" | "outside" | "bottom" | "below" => At::Share(1.0),
                "left" | "inside" | "top" => At::Share(0.0),
                _ => At::Distance(e.attr(side).and_then(length).unwrap_or(0.0)),
            };
            Position { from, at }
        };
        let wrap = match get("style:wrap").unwrap_or("none") {
            "none" => Wrap::AboveAndBelow,
            "run-through" => Wrap::None,
            _ => Wrap::Around,
        };
        let room = |side: &str| get(&format!("fo:margin-{side}")).or(get("fo:margin")).and_then(length).unwrap_or(0.0);
        Some(Place {
            across: position("svg:x", "style:horizontal-pos", "style:horizontal-rel"),
            down: position("svg:y", "style:vertical-pos", "style:vertical-rel"),
            wrap,
            is_behind: wrap == Wrap::None && get("style:run-through") == Some("background"),
            room: ["left", "top", "right", "bottom"].map(room),
        })
    }

    // ---- Tables ----

    fn style_of(&self, family: &str, e: &Element) -> Option<Element> {
        let name = e.attr("table:style-name")?.to_owned();
        self.styles.get(&(family.to_owned(), name)).map(|(style, _)| style.clone())
    }

    fn table(&mut self, e: &Element) -> Element {
        let mut widths = Vec::new();
        self.columns(e, &mut widths);
        let about = self.style_of("table", e).and_then(|s| s.child("style:table-properties").cloned()).unwrap_or_default();
        let whole = about.attr("style:width").and_then(twips);
        // Columns without a width share the page.
        let known: i64 = widths.iter().flatten().sum();
        let open = widths.iter().filter(|w| w.is_none()).count() as i64;
        let rest = (whole.unwrap_or(9000).max(known) - known) / open.max(1);
        let widths: Vec<i64> = widths.into_iter().map(|w| w.unwrap_or(rest.max(400))).collect();
        let mut properties = Element::new("w:tblPr")
            .add(Element::new("w:tblW").with("w:w", widths.iter().sum::<i64>()).with("w:type", "dxa"));
        match about.attr("table:align") {
            Some(align @ ("center" | "right")) => properties.push(val("w:jc", align)),
            _ => {
                let left = about.attr("fo:margin-left").and_then(twips).unwrap_or(0);
                properties.push(Element::new("w:tblInd").with("w:w", left).with("w:type", "dxa"));
            }
        }
        properties.push(Element::new("w:tblLayout").with("w:type", "fixed"));
        let mut grid = Element::new("w:tblGrid");
        widths.iter().for_each(|width| grid.push(Element::new("w:gridCol").with("w:w", width)));
        let mut table = Element::new("w:tbl").add(properties).add(grid);
        // For each column, how many rows a cell from above still covers, and how wide it is.
        let mut covered = vec![(0usize, 1usize); widths.len()];
        self.rows(e, false, &widths, &mut covered, &mut table);
        if table.child("w:tr").is_none() {
            let cell = Element::new("w:tc").add(Element::new("w:p"));
            table.push(Element::new("w:tr").add(cell));
        }
        // Rows in Google Docs are a bit higher in tables with lines.
        let mut has_lines = false;
        table.walk(&mut |e| has_lines |= e.name == "w:tcBorders");
        if let Some(properties) = table.child_mut("w:tblPr").filter(|_| has_lines && self.is_from_google) {
            let sides = ["top", "left", "bottom", "right", "insideH", "insideV"];
            let lines = sides.map(|side| val(&format!("w:{side}"), "nil").into()).to_vec();
            properties.children.insert(properties.children.len() - 1, Element { children: lines, ..Element::new("w:tblBorders") }.into());
        }
        table
    }

    fn columns(&self, e: &Element, widths: &mut Vec<Option<i64>>) {
        for e in e.elements() {
            match e.name.as_str() {
                "table:table-column" => {
                    let style = self.style_of("table-column", e);
                    let own = style.as_ref().and_then(|s| s.child("style:table-column-properties"));
                    let width = own.and_then(|p| p.attr("style:column-width")).and_then(twips);
                    let count = e.number("table:number-columns-repeated").unwrap_or(1.0).clamp(1.0, 63.0) as usize;
                    widths.extend(std::iter::repeat_n(width, count));
                }
                "table:table-columns" | "table:table-column-group" | "table:table-header-columns" => self.columns(e, widths),
                _ => {}
            }
        }
    }

    fn rows(&mut self, e: &Element, is_head: bool, widths: &[i64], covered: &mut [(usize, usize)], table: &mut Element) {
        for e in e.elements() {
            match e.name.as_str() {
                "table:table-row" => {
                    let row = self.row(e, is_head, widths, covered);
                    table.push(row);
                }
                "table:table-header-rows" => self.rows(e, true, widths, covered, table),
                "table:table-rows" | "table:table-row-group" => self.rows(e, is_head, widths, covered, table),
                _ => {}
            }
        }
    }

    fn row(&mut self, e: &Element, is_head: bool, widths: &[i64], covered: &mut [(usize, usize)]) -> Element {
        let mut row = Element::new("w:tr");
        let mut about = Element::new("w:trPr");
        let own = self.style_of("table-row", e).and_then(|s| s.child("style:table-row-properties").cloned());
        if let Some(height) = own.as_ref().and_then(|p| p.attr("style:min-row-height").or(p.attr("style:row-height"))).and_then(twips) {
            about.push(val("w:trHeight", height));
        }
        if is_head {
            about.push(Element::new("w:tblHeader"));
        }
        if !about.children.is_empty() {
            row.push(about);
        }
        let mut column = 0;
        for cell in e.elements() {
            let is_covered = cell.name == "table:covered-table-cell";
            if !is_covered && cell.name != "table:table-cell" {
                continue;
            }
            let count = cell.number("table:number-columns-repeated").unwrap_or(1.0).clamp(1.0, 63.0) as usize;
            for _ in 0..count {
                let Some((rows_left, span)) = covered.get(column).copied() else { break };
                if is_covered {
                    // Covered from above, or from the left, where the cell itself says how wide it is.
                    if rows_left > 0 {
                        let inside = Element::new("w:tcPr")
                            .add(width_of(widths, column, span))
                            .add(val("w:gridSpan", span))
                            .add(Element::new("w:vMerge"));
                        row.push(Element::new("w:tc").add(inside).add(Element::new("w:p")));
                        covered[column].0 -= 1;
                    }
                    column += 1;
                    continue;
                }
                let span = |name: &str| cell.number(name).unwrap_or(1.0).clamp(1.0, 63.0) as usize;
                let wide = span("table:number-columns-spanned").min(widths.len() - column);
                let high = cell.number("table:number-rows-spanned").unwrap_or(1.0).clamp(1.0, 10_000.0) as usize;
                covered[column] = (high - 1, wide);
                let new = self.cell(cell, width_of(widths, column, wide), wide, high);
                row.push(new);
                column += 1;
            }
        }
        if row.child("w:tc").is_none() {
            row.push(Element::new("w:tc").add(Element::new("w:p")));
        }
        row
    }

    fn cell(&mut self, e: &Element, width: Element, wide: usize, high: usize) -> Element {
        let mut about = Element::new("w:tcPr").add(width);
        if wide > 1 {
            about.push(val("w:gridSpan", wide));
        }
        if high > 1 {
            about.push(val("w:vMerge", "restart"));
        }
        let own = self.style_of("table-cell", e).and_then(|s| s.child("style:table-cell-properties").cloned());
        if let Some(own) = &own {
            about.children.extend(borders(own, "w:tcBorders").map(Node::from));
            if let Some(fill) = own.attr("fo:background-color").and_then(|color| color.strip_prefix('#')) {
                about.push(val("w:shd", "clear").with("w:color", "auto").with("w:fill", fill.to_uppercase()));
            }
            let mut margins = Element::new("w:tcMar");
            for side in SIDES {
                let space = own.attr(&format!("fo:padding-{side}")).or(own.attr("fo:padding")).and_then(twips);
                if let Some(space) = space {
                    margins.push(Element::new(&format!("w:{side}")).with("w:w", space).with("w:type", "dxa"));
                }
            }
            if !margins.children.is_empty() {
                about.push(margins);
            }
            match own.attr("style:vertical-align") {
                Some("middle") => about.push(val("w:vAlign", "center")),
                Some("bottom") => about.push(val("w:vAlign", "bottom")),
                _ => {}
            }
        }
        let mut blocks = Vec::new();
        self.blocks(e, &Around::default(), &mut blocks);
        blocks.retain(|block| block.name != MARK);
        if blocks.last().is_none_or(|last| last.name == "w:tbl") {
            blocks.push(Element::new("w:p"));
        }
        let mut cell = Element::new("w:tc").add(about);
        cell.children.extend(blocks.into_iter().map(Node::from));
        cell
    }
}

/// Something in between of blocks that begins a new section, but only in the text itself.
const MARK: &str = "section";

/// Puts the end of a section into the last paragraph.
fn end_section(blocks: &mut Vec<Element>, section: Element) {
    if blocks.last().is_none_or(|last| last.name != "w:p" || last.at(&["w:pPr", "w:sectPr"]).is_some()) {
        blocks.push(Element::new("w:p"));
    }
    if let Some(last) = blocks.last_mut() {
        last.need("w:pPr", &["w:pPr"]).put(section, &PARAGRAPH_ORDER);
    }
}

fn named<'a>(masters: &'a [Element], name: &str) -> Option<&'a Element> {
    masters.iter().find(|e| e.attr("style:name") == Some(name))
}

/// The first page of a letter or book can have a kind of its own, which says what comes after it.
fn next_of<'a>(master: &Element, masters: &'a [Element]) -> Option<&'a Element> {
    let next = master.attr("style:next-style-name").filter(|next| Some(*next) != master.attr("style:name"));
    next.and_then(|next| named(masters, next))
}

/// A header or footer of a kind of page, if it is on.
fn margin_of<'a>(master: &'a Element, name: &str) -> Option<&'a Element> {
    master.child(name).filter(|e| e.attr("style:display") != Some("false"))
}

/// Several columns of text.
fn columns_of(e: &Element) -> Option<Element> {
    let e = e.child("style:columns")?;
    let count = e.number("fo:column-count").filter(|count| *count > 1.0)?;
    let side = |e: Option<&Element>, name: &str| e.and_then(|e| e.attr(name)).and_then(twips);
    let mut all = e.all("style:column");
    let between = side(all.next(), "fo:end-indent").zip(side(all.next(), "fo:start-indent")).map(|(a, b)| a + b);
    let space = side(Some(e), "fo:column-gap").or(between).unwrap_or(480);
    let mut columns = Element::new("w:cols").with("w:num", count.min(12.0) as i64).with("w:space", space);
    if e.child("style:column-sep").is_some_and(|line| line.attr("style:style") != Some("none")) {
        columns.set("w:sep", 1);
    }
    Some(columns)
}

fn width_of(widths: &[i64], column: usize, span: usize) -> Element {
    let own: i64 = widths.iter().skip(column).take(span).sum();
    Element::new("w:tcW").with("w:w", own).with("w:type", "dxa")
}

/// Runs of a paragraph, and blocks that come after it.
struct Line {
    runs: Vec<Element>,
    after: Vec<Element>,
    ends_with_space: bool,
}

/// The words of an element, without how they look.
fn plain(e: &Element) -> String {
    let mut text = String::new();
    for node in &e.children {
        match node {
            Node::Text(own) => text.push_str(&own.split_whitespace().collect::<Vec<_>>().join(" ")),
            Node::Element(e) => match e.name.as_str() {
                "text:s" => text.push(' '),
                "text:tab" => text.push('\t'),
                "text:line-break" => text.push('\u{b}'),
                _ => text.push_str(&plain(e)),
            },
        }
        // Words at the border of two elements stay apart.
        if matches!(node, Node::Text(own) if own.ends_with(' ')) {
            text.push(' ');
        }
    }
    text
}

/// What stands between the sign of a level and its text, if it is not a tab.
fn after_sign(e: Option<&Element>) -> Option<&'static str> {
    let place = e?.child("style:list-level-properties")?.child("style:list-level-label-alignment")?;
    match place.attr("text:label-followed-by")? {
        "space" => Some("space"),
        "nothing" => Some("nothing"),
        _ => None,
    }
}

/// Where the text of a level begins, and how far to the left its sign stands, in twips.
fn distances(e: Option<&Element>, level: usize) -> (i64, i64) {
    let usual = (360 * (level as i64 + 1), 360);
    let Some(own) = e.and_then(|e| e.child("style:list-level-properties")) else { return usual };
    let get = |e: &Element, name: &str| e.attr(name).and_then(twips);
    if let Some(new) = own.child("style:list-level-label-alignment") {
        return (get(new, "fo:margin-left").unwrap_or(0), -get(new, "fo:text-indent").unwrap_or(0));
    }
    let width = get(own, "text:min-label-width").unwrap_or(360).max(0);
    (get(own, "text:space-before").unwrap_or(0) + width, width)
}

/// The kind of numbers of a level, and the text of its sign.
fn sign(e: &Element, level: usize) -> (&'static str, String) {
    if e.name == "text:list-level-style-bullet" {
        let sign = e.attr("text:bullet-char").and_then(|sign| sign.chars().next()).unwrap_or('\u{2022}');
        return ("bullet", crate::lists::usual_sign(sign, "").to_string());
    }
    let format = match e.attr("style:num-format").unwrap_or_default() {
        "" => "none",
        "a" => "lowerLetter",
        "A" => "upperLetter",
        "i" => "lowerRoman",
        "I" => "upperRoman",
        "\u{4E00}, \u{4E8C}, \u{4E09}, ..." => "taiwaneseCountingThousand",
        "\u{58F9}, \u{8CB3}, \u{53C3}, ..." => "ideographLegalTraditional",
        "\u{7532}, \u{4E59}, \u{4E19}, ..." => "ideographTraditional",
        _ => "decimal",
    };
    let shown = e.number("text:display-levels").unwrap_or(1.0).max(1.0) as usize;
    let first = (level + 1).saturating_sub(shown);
    let numbers: Vec<String> = (first..=level).map(|level| format!("%{}", level + 1)).collect();
    let (before, after) = (e.attr("style:num-prefix").unwrap_or_default(), e.attr("style:num-suffix").unwrap_or_default());
    (format, if format == "none" { String::new() } else { format!("{before}{}{after}", numbers.join(".")) })
}

/// Adds what a look says about paragraphs.
fn paragraph_properties(style: &Element, out: &mut Element) {
    if style.attr("style:master-page-name").is_some_and(|name| !name.is_empty()) {
        // Pages of the same kind need no new section.
        out.put(Element::new("w:pageBreakBefore"), &PARAGRAPH_ORDER);
    }
    let Some(e) = style.child("style:paragraph-properties") else { return };
    let mut put = |e: Element| out.put(e, &PARAGRAPH_ORDER);
    let get = |name: &str| e.attr(name).and_then(twips);
    if let Some(align) = e.attr("fo:text-align") {
        put(val("w:jc", match align {
            "center" => "center",
            "end" | "right" => "right",
            "justify" => "both",
            _ => "left",
        }));
    }
    let mut spacing = Element::new("w:spacing");
    for (own, name) in [("fo:margin-top", "w:before"), ("fo:margin-bottom", "w:after")] {
        if let Some(space) = get(own).or(get("fo:margin")) {
            spacing.set(name, space.max(0));
        }
    }
    let share = e.attr("fo:line-height").and_then(|h| h.strip_suffix('%')).and_then(|h| h.parse::<f64>().ok());
    let height = [("fo:line-height", "exact"), ("style:line-height-at-least", "atLeast")];
    if let Some(share) = share {
        spacing.set("w:line", (share * 2.4).round() as i64);
        spacing.set("w:lineRule", "auto");
    } else if let Some((height, rule)) = height.into_iter().find_map(|(name, rule)| Some((get(name)?, rule))) {
        spacing.set("w:line", height);
        spacing.set("w:lineRule", rule);
    }
    if !spacing.attrs.is_empty() {
        put(spacing);
    }
    let mut indent = Element::new("w:ind");
    for (own, name) in [("fo:margin-left", "w:left"), ("fo:margin-right", "w:right")] {
        if let Some(space) = get(own).or(get("fo:margin")) {
            indent.set(name, space);
        }
    }
    match get("fo:text-indent") {
        Some(first) if first < 0 => indent.set("w:hanging", -first),
        Some(first) => indent.set("w:firstLine", first),
        None => {}
    }
    if !indent.attrs.is_empty() {
        put(indent);
    }
    if e.attr("fo:break-before") == Some("page") {
        put(Element::new("w:pageBreakBefore"));
    }
    for (own, name) in [("fo:keep-with-next", "w:keepNext"), ("fo:keep-together", "w:keepLines")] {
        if let Some(keeps) = e.attr(own) {
            put(if keeps == "always" { Element::new(name) } else { val(name, 0) });
        }
    }
    if let Some(lines) = e.number("fo:orphans") {
        put(if lines >= 2.0 { Element::new("w:widowControl") } else { val("w:widowControl", 0) });
    }
    if let Some(fill) = e.attr("fo:background-color").and_then(|color| color.strip_prefix('#')) {
        put(val("w:shd", "clear").with("w:color", "auto").with("w:fill", fill.to_uppercase()));
    }
    borders(e, "w:pBdr").into_iter().for_each(&mut put);
    let stops = e.child("style:tab-stops").into_iter().flat_map(|stops| stops.all("style:tab-stop"));
    let stops: Vec<Node> = stops
        .filter_map(|stop| {
            let kind = match stop.attr("style:type") {
                Some("center") => "center",
                Some("right") => "right",
                Some("char") => "decimal",
                _ => "left",
            };
            let mut tab = val("w:tab", kind).with("w:pos", stop.attr("style:position").and_then(twips)?);
            match stop.attr("style:leader-text").or(stop.attr("style:leader-style").filter(|s| *s != "none").map(|_| ".")) {
                Some("_") => tab.set("w:leader", "underscore"),
                Some(text) if !text.trim().is_empty() => tab.set("w:leader", "dot"),
                _ => {}
            }
            Some(tab.into())
        })
        .collect();
    if !stops.is_empty() {
        put(Element { children: stops, ..Element::new("w:tabs") });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Setter;
    use std::io::Write;

    fn texts(doc: &Doc) -> Vec<String> {
        doc.text(&Story::Body).split('\n').map(str::to_owned).collect()
    }

    fn file(content: &str, styles: &str) -> Vec<u8> {
        file_from("LibreOffice/24.2$Linux", content, styles)
    }

    fn file_from(program: &str, content: &str, styles: &str) -> Vec<u8> {
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for (name, text) in [
            ("mimetype", "application/vnd.oasis.opendocument.text".to_owned()),
            ("content.xml", format!("<office:document-content>{content}</office:document-content>")),
            ("styles.xml", format!("<office:document-styles>{styles}</office:document-styles>")),
            ("meta.xml", format!("<office:document-meta><office:meta><meta:generator>{program}</meta:generator></office:meta></office:document-meta>")),
        ] {
            out.start_file(name, options).unwrap();
            out.write_all(text.as_bytes()).unwrap();
        }
        out.finish().unwrap().into_inner()
    }

    #[test]
    fn text_keeps_its_looks() {
        let styles = r##"<office:styles><style:default-style style:family="paragraph"><style:text-properties fo:font-size="12pt"/></style:default-style>
            <style:style style:name="Standard" style:family="paragraph"/>
            <style:style style:name="Heading_20_1" style:display-name="Heading 1" style:family="paragraph" style:parent-style-name="Standard" style:default-outline-level="1"><style:text-properties fo:font-size="150%" fo:font-weight="bold"/></style:style></office:styles>"##;
        let content = r##"<office:automatic-styles><style:style style:name="P1" style:family="paragraph" style:parent-style-name="Standard"><style:paragraph-properties fo:text-align="center"/></style:style>
            <style:style style:name="T1" style:family="text"><style:text-properties fo:color="#ff0000"/></style:style></office:automatic-styles>
            <office:body><office:text><text:h text:style-name="Heading_20_1" text:outline-level="1">Title</text:h>
            <text:p text:style-name="P1">One <text:s text:c="2"/><text:span text:style-name="T1">red</text:span><text:tab/>
              two</text:p>
            <text:list><text:list-item><text:p>first</text:p><text:p>more</text:p><text:list><text:list-item><text:p>deep</text:p></text:list-item></text:list></text:list-item></text:list>
            <text:p>Note<text:note><text:note-citation>1</text:note-citation><text:note-body><text:p>Below</text:p></text:note-body></text:note></text:p></office:text></office:body>"##;
        let bytes = file(content, styles);
        assert!(is_it(&bytes));
        let doc = read(&bytes).unwrap();
        assert_eq!(texts(&doc)[..5], ["Title", "One   red\t two", "first", "more", "deep"]);
        let pages = Setter::default().set(&doc, None);
        let all: Vec<_> = pages.paragraphs.iter().map(|laid| &laid.paragraph).collect();
        assert_eq!((pages.headings.len(), all[0].runs[0].style.size, all[0].runs[0].style.bold), (1, 18.0, true));
        assert_eq!(all[1].format.align, crate::styles::Align::Center);
        assert!(all[1].runs.iter().any(|run| run.typed == "red" && run.style.color.is_some()));
        assert!(all[2].sign.is_some() && all[3].sign.is_none());
        assert_eq!(all[4].format.list.as_ref().unwrap().1, 1);
        assert_eq!(doc.text(&Story::Note('f', "1".to_owned())).trim_start_matches('\u{FFFC}'), " Below");
        doc.write().unwrap();
    }

    #[test]
    fn text_in_shapes_is_not_lost() {
        let content = r##"<office:body><office:text><text:p>one<draw:custom-shape><text:p>two</text:p><loext:table><loext:table-column/><loext:table-row><loext:table-cell><text:p>three</text:p></loext:table-cell></loext:table-row></loext:table></draw:custom-shape></text:p></office:text></office:body>"##;
        assert_eq!(texts(&read(&file(content, "")).unwrap()), ["one", "two", "three", ""]);
    }

    #[test]
    fn pages_can_change_in_the_text() {
        let layout = |name: &str, width: &str| {
            format!(
                r#"<style:page-layout style:name="{name}"><style:page-layout-properties fo:page-width="{width}" fo:page-height="10in" fo:margin="1in"/>
                <style:header-style><style:header-footer-properties fo:min-height="0.5in" fo:margin-bottom="0.25in" style:dynamic-spacing="true"/></style:header-style></style:page-layout>"#
            )
        };
        let styles = format!(
            r#"<office:automatic-styles>{}{}</office:automatic-styles><office:master-styles>
            <style:master-page style:name="First" style:page-layout-name="tall" style:next-style-name="Standard"/>
            <style:master-page style:name="Standard" style:page-layout-name="tall"><style:header><text:p>top</text:p></style:header></style:master-page>
            <style:master-page style:name="Wide" style:page-layout-name="wide"/></office:master-styles>"#,
            layout("tall", "8in"),
            layout("wide", "14in")
        );
        let page = |name: &str, master: &str| {
            format!(r#"<style:style style:name="{name}" style:family="paragraph" style:master-page-name="{master}"/>"#)
        };
        let content = format!(
            r#"<office:automatic-styles>{}{}<style:style style:name="S" style:family="section"><style:section-properties><style:columns fo:column-count="2" fo:column-gap="0.5in"/></style:section-properties></style:style></office:automatic-styles>
            <office:body><office:text><text:p text:style-name="A">one</text:p><text:section text:style-name="S"><text:p>two</text:p></text:section>
            <text:p>three</text:p><text:p text:style-name="B">four</text:p></office:text></office:body>"#,
            page("A", "First"),
            page("B", "Wide")
        );
        let doc = read(&file(&content, &styles)).unwrap();
        assert_eq!(texts(&doc), ["one", "two", "three", "four"]);
        let about = |section: &&Element| {
            let width = section.child("w:pgSz").and_then(|e| e.number("w:w")).unwrap_or(0.0);
            let columns = section.child("w:cols").and_then(|e| e.number("w:num")).unwrap_or(1.0);
            (width, columns, section.child("w:type").is_some(), section.child("w:titlePg").is_some())
        };
        let all: Vec<_> = doc.sections().iter().map(about).collect();
        assert_eq!(all, [(11520.0, 1.0, false, true), (11520.0, 2.0, true, true), (11520.0, 1.0, true, true), (20160.0, 1.0, false, false)]);
        assert_eq!(doc.sections()[0].child("w:pgMar").and_then(|e| e.number("w:top")), Some(2160.0));
        let pages = Setter::default().set(&doc, None);
        assert_eq!(pages.pages.len(), 2);
    }

    #[test]
    fn files_of_google_docs_are_known() {
        let origin = |program: &str| {
            let content = "<office:body><office:text><text:p>one</text:p></office:text></office:body>";
            google::origin(&read(&file_from(program, content, "")).unwrap().package)
        };
        let google = "LibreOfficeDev/6.0.5.2$Linux_X86_64 LibreOffice_project/";
        assert_eq!((origin(google), origin("LibreOffice/24.2$Linux")), (google::Origin::Google, google::Origin::Here));
    }

    #[test]
    fn cells_can_cover_others() {
        let content = r##"<office:body><office:text><table:table><table:table-column table:number-columns-repeated="3"/>
            <table:table-row><table:table-cell table:number-rows-spanned="2" table:number-columns-spanned="2"><text:p>a</text:p></table:table-cell><table:covered-table-cell/><table:table-cell><text:p>b</text:p></table:table-cell></table:table-row>
            <table:table-row><table:covered-table-cell table:number-columns-repeated="2"/><table:table-cell><text:p>c</text:p></table:table-cell></table:table-row></table:table></office:text></office:body>"##;
        let doc = read(&file(content, "")).unwrap();
        let table = doc.body().child("w:tbl").unwrap();
        let looks = crate::styles::Looks::default();
        let read = crate::table::read(table, &looks, 450.0);
        let cells: Vec<Vec<(usize, usize)>> =
            read.rows.iter().map(|row| row.cells.iter().map(|cell| (cell.column, cell.span)).collect()).collect();
        assert_eq!(cells, [[(0, 2), (2, 1)], [(0, 2), (2, 1)]]);
        assert_eq!(texts(&doc), ["a", "b", "", "c", ""]);
    }
}
