//! Reads and writes Markdown, and writes plain text.

use crate::blank::{self, DESIGNS};
use crate::colors::Color;
use crate::doc::{Doc, Story};
use crate::flow::{self, Spot};
use crate::images;
use crate::inline::{COLUMN_END, PAGE_END, THING};
use crate::pages::{Laid, Pages, Setter};
use crate::styles::{Kind, Script, Style};
use crate::table;
use crate::typing::{self, LetterChange, PARAGRAPH_ORDER};
use crate::words::{Paragraph, Shown};
use crate::xml::{Element, Node, NS_R};
use std::collections::HashMap;
use std::path::Path;

/// The font for code, and the color behind it.
const CODE_FONT: &str = "Consolas";
const CODE_FILL: Color = Color::rgb(0xF1, 0xF3, 0xF2);

// ---- Writing ----

/// The text of the body, with a line for each paragraph and tabs between the cells of a table.
pub fn write_plain(doc: &Doc) -> String {
    let pages = Setter::default().set(doc, None);
    let mut out = String::new();
    let mut index = 0;
    flow::blocks(doc.body(), &mut |block| {
        if block.name == "w:p" {
            let laid = &pages.paragraphs[index];
            let indent = laid.paragraph.format.list.as_ref().map_or(0, |(_, level)| level * 2);
            out.push_str(&" ".repeat(indent));
            if let Some(sign) = &laid.paragraph.sign {
                out.push_str(&sign.text);
                out.push(' ');
            }
            out.push_str(&plain(&laid.paragraph));
            out.push('\n');
            index += 1;
            return;
        }
        for row in table::rows(block) {
            let cells = table::cells(row).into_iter().map(|cell| {
                let count = flow::count(cell);
                let texts = pages.paragraphs[index..index + count].iter().map(|laid| plain(&laid.paragraph));
                index += count;
                texts.collect::<Vec<_>>().join(" ")
            });
            out.push_str(&cells.collect::<Vec<_>>().join("\t"));
            out.push('\n');
        }
    });
    out
}

/// What can be read, without pictures.
fn plain(paragraph: &Paragraph) -> String {
    let shown = paragraph.runs.iter().map(|run| match &run.shown {
        Shown::Same => run.typed.as_str(),
        Shown::Text(text) => text.as_str(),
        Shown::Thing(_) | Shown::Nothing => "",
    });
    shown.collect::<String>().replace([THING, PAGE_END, COLUMN_END], "")
}

pub fn write(doc: &Doc) -> String {
    let pages = Setter::default().set(doc, None);
    let mut out = String::new();
    let mut index = 0;
    // Lines of the same list or code belong together, and all others need an empty line between them.
    let mut last = Block::Text;
    flow::blocks(doc.body(), &mut |block| {
        let (kind, text) = if block.name == "w:p" {
            index += 1;
            write_paragraph(&pages, &pages.paragraphs[index - 1])
        } else {
            (Block::Text, write_table(&pages, block, &mut index))
        };
        if last == Block::Code && kind != Block::Code {
            out.push_str("```\n");
        }
        if text.is_empty() && kind != Block::Code {
            last = Block::Text;
            return;
        }
        if !out.is_empty() && (kind != last || kind == Block::Text) {
            out.push('\n');
        }
        if kind == Block::Code && last != Block::Code {
            out.push_str("```\n");
        }
        out.push_str(&text);
        out.push('\n');
        last = kind;
    });
    if last == Block::Code {
        out.push_str("```\n");
    }
    write_notes(doc, &pages, &mut out);
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Block {
    Text,
    List,
    Code,
}

fn write_notes(doc: &Doc, pages: &Pages, out: &mut String) {
    let notes = pages.stories.iter().filter(|story| matches!(story, Story::Note(..)));
    for (index, note) in notes.enumerate() {
        let text = doc.text(note).replace(THING, "").replace('\n', " ");
        out.push_str(&format!("\n[^{}]: {}\n", index + 1, text.trim()));
    }
}

fn write_paragraph(pages: &Pages, laid: &Laid) -> (Block, String) {
    let paragraph = &laid.paragraph;
    let base = pages.looks.of(Some(&paragraph.format.style), &[]).0;
    let name = pages.looks.get(&paragraph.format.style).map_or("", |look| look.name.as_str()).to_lowercase();
    if name == "quickdocs code" {
        return (Block::Code, plain(paragraph));
    }
    let heading = match name.as_str() {
        "title" => Some(0),
        _ => paragraph.format.level.map(|level| level.min(5)),
    };
    if let Some(level) = heading {
        let text = write_runs(paragraph, &base).replace('\n', " ");
        let text = text.trim();
        return (Block::Text, if text.is_empty() { String::new() } else { format!("{} {text}", "#".repeat(level + 1)) });
    }
    let text = write_runs(paragraph, &base);
    if let Some((id, level)) = &paragraph.format.list {
        let sign = if pages.looks.lists.has_numbers(id, *level) { "1." } else { "-" };
        let indent = " ".repeat(level * 4);
        return (Block::List, format!("{indent}{sign} {}", text.replace('\n', &format!("  \n{indent}  "))));
    }
    if text.trim().is_empty() {
        let is_rule = paragraph.format.edges.bottom.is_some() || paragraph.format.edges.top.is_some();
        return (Block::Text, if is_rule { "---".to_owned() } else { String::new() });
    }
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let text = match () {
        _ if text.starts_with(['#', '>', '-', '+']) => format!("\\{text}"),
        _ if digits > 0 && text[digits..].starts_with(". ") => format!("{}\\{}", &text[..digits], &text[digits..]),
        _ => text,
    };
    let text = text.replace('\n', "  \n");
    let is_quote = matches!(name.as_str(), "quote" | "intense quote");
    (Block::Text, if is_quote { format!("> {}", text.replace('\n', "\n> ")) } else { text })
}

fn write_table(pages: &Pages, table: &Element, index: &mut usize) -> String {
    let mut lines = Vec::new();
    let mut width = 0;
    for (number, row) in table::rows(table).into_iter().enumerate() {
        let mut cells = Vec::new();
        for cell in table::cells(row) {
            let count = flow::count(cell);
            // The first row is always bold.
            let base = Style { bold: number == 0, ..Style::default() };
            let texts = pages.paragraphs[*index..*index + count].iter().map(|laid| write_runs(&laid.paragraph, &base));
            let texts: Vec<String> = texts.filter(|text| !text.trim().is_empty()).collect();
            *index += count;
            cells.push(texts.join("<br>").replace('\n', "<br>").replace('|', "\\|"));
            cells.extend(std::iter::repeat_n(String::new(), table::span(cell) - 1));
        }
        width = width.max(cells.len());
        lines.push(cells);
    }
    let line = |cells: &[String]| {
        let all = (0..width).map(|index| cells.get(index).map_or("", String::as_str));
        format!("| {} |", all.collect::<Vec<_>>().join(" | "))
    };
    let mut out: Vec<String> = lines.iter().map(|cells| line(cells)).collect();
    out.insert(1.min(out.len()), format!("|{}", " --- |".repeat(width.max(1))));
    out.join("\n")
}

/// The letters of a paragraph, with signs for what looks different from the rest of it.
fn write_runs(paragraph: &Paragraph, base: &Style) -> String {
    // Neighbors that differ only in something that Markdown does not know are one part.
    let mut parts: Vec<(String, Marks)> = Vec::new();
    for run in &paragraph.runs {
        let style = &run.style;
        let is_code = style.latin.as_deref().is_some_and(|name| {
            ["consolas", "courier", "mono"].iter().any(|part| name.to_lowercase().contains(part))
        });
        let marks = Marks {
            bold: style.bold && !base.bold,
            italic: style.italic && !base.italic,
            strike: style.strike,
            code: is_code,
            link: style.link.clone().filter(|link| !link.starts_with('#')),
        };
        let text = match &run.shown {
            Shown::Text(number) if run.note.is_some() => format!("[^{number}]"),
            Shown::Same if is_code => run.typed.replace([THING, PAGE_END, COLUMN_END], ""),
            Shown::Same => escaped(&run.typed.replace([THING, PAGE_END, COLUMN_END], "")),
            Shown::Text(text) => escaped(text),
            Shown::Thing(index) => {
                let words = paragraph.things[*index].description.replace(['[', ']', '\n'], " ");
                format!("![{}]()", words.trim())
            }
            Shown::Nothing => String::new(),
        };
        let is_raised = style.script == Script::Raised && run.note.is_none() && !text.trim().is_empty();
        let text = if is_raised { format!("<sup>{text}</sup>") } else { text };
        match parts.last_mut() {
            Some((known, last)) if *last == marks => known.push_str(&text),
            _ => parts.push((text, marks)),
        }
    }
    let mut out = String::new();
    for group in parts.chunk_by(|a, b| a.1.link == b.1.link) {
        let text: String = group.iter().map(|(text, marks)| marked(text, marks)).collect();
        match &group[0].1.link {
            Some(link) if !text.trim().is_empty() => {
                out.push_str(&format!("[{text}]({})", link.replace(' ', "%20").replace(')', "%29")));
            }
            _ => out.push_str(&text),
        }
    }
    out
}

/// Puts signs around a text. They must touch the words, so spaces go outside.
fn marked(text: &str, marks: &Marks) -> String {
    let inner = text.trim();
    if inner.is_empty() {
        return text.to_owned();
    }
    let start = &text[..text.len() - text.trim_start().len()];
    let end = &text[text.trim_end().len()..];
    let mut inner = if marks.code { format!("`{inner}`") } else { inner.to_owned() };
    for (is_on, sign) in [(marks.strike, "~~"), (marks.italic, "*"), (marks.bold, "**")] {
        if is_on {
            inner = format!("{sign}{inner}{sign}");
        }
    }
    format!("{start}{inner}{end}")
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Marks {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: Option<String>,
}

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let letters: Vec<char> = text.chars().collect();
    for (index, &c) in letters.iter().enumerate() {
        let is_word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric());
        let needs_it = match c {
            '\\' | '*' | '`' | '[' | ']' => true,
            // Inside of a word it is just a letter.
            '_' => !(index > 0 && is_word(letters.get(index - 1)) && is_word(letters.get(index + 1))),
            '<' => letters.get(index + 1).is_some_and(|c| c.is_alphabetic() || *c == '/'),
            '~' => letters.get(index + 1) == Some(&'~'),
            _ => false,
        };
        if needs_it {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// ---- Reading ----

/// Text with one look.
#[derive(Clone, Debug, Default, PartialEq)]
struct Part {
    text: String,
    marks: Marks,
    /// The address of a picture, which has the text as its description.
    picture: Option<String>,
    /// The text is the name of a note.
    is_note: bool,
}

/// A document with the paragraphs of a plain text.
pub fn read_plain(text: &str) -> Doc {
    let mut doc = blank::new(&DESIGNS[0]);
    if let Some(body) = doc.body_mut() {
        typing::insert(body, Spot::default(), text.trim_end_matches(['\n', '\r']));
    }
    doc
}

/// Reads Markdown. Pictures are looked for in the folder of the file.
pub fn read(text: &str, folder: Option<&Path>) -> Doc {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text).replace("\r\n", "\n").replace('\t', "    ");
    let mut lines: Vec<&str> = text.split('\n').collect();
    let names = take_names(&mut lines);
    let mut reader = Reader {
        doc: blank::new(&DESIGNS[0]),
        blocks: Vec::new(),
        folder,
        names,
        lists: Vec::new(),
        list_end: 0,
        places: 0,
        notes: Vec::new(),
    };
    reader.doc.need_look("QuickDocs Code", Kind::Paragraph);
    reader.lines(&lines);
    let blocks = std::mem::take(&mut reader.blocks);
    let Reader { mut doc, notes, .. } = reader;
    if let Some(body) = doc.body_mut()
        && !blocks.is_empty()
    {
        let ends_with_table = blocks.last().is_some_and(|block| block.name == "w:tbl");
        let last = ends_with_table.then(|| Element::new("w:p"));
        body.children.splice(0..1, blocks.into_iter().chain(last).map(Node::from));
    }
    notes.iter().for_each(|note| add_note(&mut doc, note));
    doc
}

/// Stands where a note has to be added.
const NOTE: char = '\u{F8FF}';

fn add_note(doc: &mut Doc, note: &str) {
    let text = doc.text(&Story::Body);
    let Some((paragraph, at)) = text.split('\n').enumerate().find_map(|(index, line)| Some((index, line.find(NOTE)?))) else {
        return;
    };
    let spot = Spot::new(paragraph, at);
    if let Some(body) = doc.body_mut() {
        typing::remove(body, spot, Spot::new(paragraph, at + NOTE.len_utf8()));
    }
    let Some(story) = doc.add_note(spot) else { return };
    let end = doc.text(&story).len();
    let plain: String = parts_of(note, &Marks::default(), &HashMap::new()).into_iter().map(|part| part.text).collect();
    if let Some(own) = doc.story_mut(&story) {
        typing::insert(own, Spot::new(0, end), &plain);
    }
}

/// Addresses and notes that have a name, by that name. They stand in lines of their own, such as
/// `[name]: address`, and those of notes begin with `^`.
fn take_names(lines: &mut Vec<&str>) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut is_code = false;
    lines.retain(|line| {
        let text = line.trim_start();
        is_code ^= text.starts_with("```") || text.starts_with("~~~");
        let named = text.strip_prefix('[').and_then(|text| text.split_once("]:"));
        let named = named.filter(|(name, _)| !is_code && line.len() - text.len() < 4 && !name.is_empty() && !name.contains(']'));
        let Some((name, value)) = named else { return true };
        let address = || value.split_whitespace().next().unwrap_or_default().trim_matches(['<', '>']);
        let value = if name.starts_with('^') { value.trim() } else { address() };
        names.entry(name.to_lowercase()).or_insert_with(|| value.to_owned());
        false
    });
    names
}

/// Takes a text apart in which every four letters stand for three bytes.
fn from_base64(text: &str) -> Option<Vec<u8>> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut bytes, mut bits, mut count) = (Vec::with_capacity(text.len() * 3 / 4), 0u32, 0);
    for letter in text.bytes().take_while(|b| *b != b'=') {
        bits = bits << 6 | LETTERS.iter().position(|own| *own == letter)? as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    Some(bytes)
}

/// The name of a place in the document that a link leads to. Word only knows letters and numbers.
fn place_name(name: &str) -> String {
    let letters = name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' });
    std::iter::once('_').chain(letters).take(40).collect()
}

struct Reader<'a> {
    doc: Doc,
    blocks: Vec<Element>,
    folder: Option<&'a Path>,
    /// Addresses and notes, by their name.
    names: HashMap<String, String>,
    /// How many headings have a name for links.
    places: usize,
    /// The notes, in the order of the text.
    notes: Vec<String>,
    /// The lists that are open: how far their text is to the right, whether they have numbers, and
    /// their ids.
    lists: Vec<(usize, bool, String)>,
    /// The number of blocks when the last line of a list was added.
    list_end: usize,
}

/// The number of `#` at the start, the text, and the name for links, which can stand behind it.
fn heading(line: &str) -> Option<(usize, &str, Option<&str>)> {
    let level = line.bytes().take_while(|b| *b == b'#').count();
    let rest = &line[level..];
    let is_heading = (1..=6).contains(&level) && (rest.is_empty() || rest.starts_with(' '));
    let rest = rest.trim();
    let (text, name) = match rest.strip_suffix('}').and_then(|text| text.rsplit_once("{#")) {
        Some((text, name)) => (text.trim_end(), Some(name)),
        None => (rest, None),
    };
    is_heading.then(|| (level, text.trim_end_matches('#').trim_end(), name))
}

fn is_rule(line: &str) -> bool {
    let signs: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    signs.len() >= 3 && ['-', '*', '_'].iter().any(|sign| signs.iter().all(|c| c == sign))
}

/// A line of a list: its number if it has one, how many letters its sign takes, and its text.
fn list_item(line: &str) -> Option<(Option<i64>, usize, &str)> {
    let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = line.len() - rest.len();
    if (1..=9).contains(&digits)
        && let Some(text) = rest.strip_prefix(". ").or(rest.strip_prefix(") "))
    {
        return Some((line[..digits].parse().ok(), digits + 2, text));
    }
    let text = ["- ", "* ", "+ "].iter().find_map(|sign| line.strip_prefix(sign))?;
    (!is_rule(line)).then_some((None, 2, text))
}

fn cells_of(line: &str) -> Vec<String> {
    let line = line.trim().trim_start_matches('|');
    let mut cells = vec![String::new()];
    let mut letters = line.chars().peekable();
    while let Some(c) = letters.next() {
        match c {
            '\\' if letters.peek() == Some(&'|') => {
                letters.next();
                cells.last_mut().expect("there is always one").push('|');
            }
            '|' => cells.push(String::new()),
            c => cells.last_mut().expect("there is always one").push(c),
        }
    }
    if line.ends_with('|') && !line.ends_with("\\|") {
        cells.pop();
    }
    cells.into_iter().map(|cell| cell.trim().to_owned()).collect()
}

/// The line below the head of a table, such as `| --- | :-: |`, with where the text of each column goes.
fn table_rule(line: &str) -> Option<Vec<Option<&'static str>>> {
    if !line.contains('-') || !line.contains('|') {
        return None;
    }
    let cells = cells_of(line);
    let align = |cell: &String| {
        let is_rule = cell.trim_matches(':').chars().all(|c| c == '-') && cell.contains('-');
        is_rule.then(|| match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Some("center"),
            (false, true) => Some("right"),
            _ => None,
        })
    };
    cells.iter().map(align).collect()
}

fn val(name: &str, value: impl ToString) -> Element {
    Element::new(name).with("w:val", value)
}

impl Reader<'_> {
    fn lines(&mut self, lines: &[&str]) {
        let mut at = 0;
        // Something at the very start between two lines describes the file.
        if lines.first() == Some(&"---")
            && let Some(end) = lines.iter().skip(1).position(|line| *line == "---")
        {
            at = end + 2;
        }
        while at < lines.len() {
            let line = lines[at];
            let trimmed = line.trim_start();
            let indent = line.len() - trimmed.len();
            if trimmed.is_empty() {
                at += 1;
                continue;
            }
            if let Some(fence) = ["```", "~~~"].iter().find(|fence| trimmed.starts_with(**fence)) {
                let end = lines[at + 1..].iter().position(|line| line.trim_start().starts_with(fence));
                let end = end.map_or(lines.len(), |end| at + 1 + end);
                for line in &lines[at + 1..end] {
                    let cut = line.len() - line.trim_start().len();
                    self.code(&line[cut.min(indent)..]);
                }
                at = end + 1;
                continue;
            }
            if let Some((number, width, text)) = list_item(trimmed) {
                let level = self.lists.iter().filter(|(own, ..)| *own <= indent).count().min(8);
                let id = self.list(level, number, indent + width);
                let mut text = text.trim_start().to_owned();
                at += 1;
                // Lines that go on without a sign.
                while let Some(next) = lines.get(at).filter(|next| goes_on(next)) {
                    join(&mut text, next);
                    at += 1;
                }
                let text = match text.get(..4) {
                    Some("[ ] ") => format!("\u{2610} {}", &text[4..]),
                    Some("[x] " | "[X] ") => format!("\u{2611} {}", &text[4..]),
                    _ => text,
                };
                // Headings can have numbers as well.
                let mut p = match heading(&text) {
                    Some((level, text, name)) => self.heading(level, text, name),
                    None => self.paragraph(None, &text),
                };
                let own = Element::new("w:numPr").add(val("w:ilvl", level)).add(val("w:numId", id));
                p.need("w:pPr", &["w:pPr"]).put(own, &PARAGRAPH_ORDER);
                self.blocks.push(p);
                self.list_end = self.blocks.len();
                continue;
            }
            if let Some((level, text, name)) = heading(trimmed) {
                let p = self.heading(level, text, name);
                self.blocks.push(p);
                at += 1;
                continue;
            }
            if is_rule(trimmed) {
                let edge = val("w:bottom", "single").with("w:sz", 6).with("w:space", 1).with("w:color", "A5ADB3");
                let about = Element::new("w:pPr").add(Element::new("w:pBdr").add(edge));
                self.blocks.push(Element::new("w:p").add(about));
                at += 1;
                continue;
            }
            if trimmed.starts_with('>') {
                let quote = lines[at..].iter().take_while(|line| line.trim_start().starts_with('>'));
                let quote: Vec<&str> = quote.map(|line| line.trim_start()[1..].trim_start()).collect();
                at += quote.len();
                let look = self.doc.need_look("Quote", Kind::Paragraph);
                for part in quote.split(|line| line.is_empty()).filter(|part| !part.is_empty()) {
                    let mut text = part[0].to_owned();
                    part[1..].iter().for_each(|line| join(&mut text, line));
                    let p = self.paragraph(Some(&look), &text);
                    self.blocks.push(p);
                }
                continue;
            }
            if let Some(columns) = lines.get(at + 1).and_then(|next| table_rule(next)).filter(|_| line.contains('|')) {
                let rows = lines[at + 2..].iter().take_while(|line| line.contains('|') && !line.trim().is_empty());
                let rows: Vec<&str> = std::iter::once(line).chain(rows.copied()).collect();
                at += rows.len() + 1;
                self.table(&rows, &columns);
                continue;
            }
            let mut text = trimmed.to_owned();
            at += 1;
            let mut look = None;
            while let Some(next) = lines.get(at) {
                let under = next.trim();
                // A line below the text makes it a heading.
                if !under.is_empty() && (under.chars().all(|c| c == '=') || under.len() > 1 && under.chars().all(|c| c == '-')) {
                    look = Some(self.doc.need_look(if under.starts_with('=') { "heading 1" } else { "heading 2" }, Kind::Paragraph));
                    at += 1;
                    break;
                }
                if !goes_on(next) {
                    break;
                }
                join(&mut text, next);
                at += 1;
            }
            let p = self.paragraph(look.as_deref(), &text);
            self.blocks.push(p);
        }
    }

    fn heading(&mut self, level: usize, text: &str, name: Option<&str>) -> Element {
        let look = self.doc.need_look(&format!("heading {}", level.min(3)), Kind::Paragraph);
        let mut p = self.paragraph(Some(&look), text);
        if let Some(name) = name {
            self.places += 1;
            let start = Element::new("w:bookmarkStart").with("w:id", self.places).with("w:name", place_name(name));
            p.children.insert(1, start.into());
            p.push(Element::new("w:bookmarkEnd").with("w:id", self.places));
        }
        p
    }

    /// The id of the list for a line at this level.
    fn list(&mut self, level: usize, number: Option<i64>, indent: usize) -> String {
        let has_numbers = number.is_some();
        if self.list_end != self.blocks.len() {
            self.lists.clear();
        }
        // The same list goes on, and one of the same kind inside of it is a part of it.
        let same = |list: &&(usize, bool, String)| list.1 == has_numbers;
        let known = self.lists.get(level).filter(same).or(level.checked_sub(1).and_then(|above| self.lists.get(above)).filter(same));
        let known = known.map(|(_, _, id)| id.clone());
        let is_new = known.is_none();
        let id = known.or_else(|| self.doc.add_list(has_numbers)).unwrap_or_default();
        if let Some(number) = number.filter(|number| is_new && *number != 1) {
            self.doc.begin_list_at(&id, level, number);
        }
        self.lists.truncate(level);
        self.lists.push((indent, has_numbers, id.clone()));
        id
    }

    fn code(&mut self, line: &str) {
        let look = self.doc.need_look("QuickDocs Code", Kind::Paragraph);
        let mut p = Element::new("w:p").add(Element::new("w:pPr").add(val("w:pStyle", look)));
        if !line.is_empty() {
            p.push(run(line, None));
        }
        self.blocks.push(p);
    }

    fn table(&mut self, rows: &[&str], columns: &[Option<&str>]) {
        let mut holder = blank::new(&DESIGNS[0]);
        holder.add_table(&Story::Body, Spot::default(), rows.len(), columns.len(), 451.0);
        let look = self.doc.need_look("Table Grid", Kind::Table);
        let Some(mut table) = holder.body().child("w:tbl").cloned() else { return };
        if let Some(style) = table.at_mut(&["w:tblPr", "w:tblStyle"]) {
            style.set("w:val", look);
        }
        for (index, (row, line)) in table.elements_mut().filter(|e| e.name == "w:tr").zip(rows).enumerate() {
            let cells = cells_of(line);
            for (number, cell) in row.elements_mut().filter(|e| e.name == "w:tc").enumerate() {
                let text = cells.get(number).map_or("", String::as_str).replace("<br>", "  \n").replace("<br/>", "  \n");
                let mut p = self.paragraph(None, &text);
                if let Some(align) = columns[number] {
                    p.need("w:pPr", &["w:pPr"]).put(val("w:jc", align), &PARAGRAPH_ORDER);
                }
                if index == 0 {
                    p.elements_mut().filter(|e| e.name == "w:r").for_each(|run| {
                        typing::apply(run.need("w:rPr", &["w:rPr"]), &LetterChange::Bold(true));
                    });
                }
                cell.remove("w:p");
                cell.push(p);
            }
        }
        if self.blocks.last().is_some_and(|block| block.name == "w:tbl") {
            self.blocks.push(Element::new("w:p"));
        }
        self.blocks.push(table);
    }

    fn paragraph(&mut self, look: Option<&str>, text: &str) -> Element {
        let mut p = Element::new("w:p");
        if let Some(look) = look {
            p.push(Element::new("w:pPr").add(val("w:pStyle", look)));
        }
        for part in parts_of(text, &Marks::default(), &self.names) {
            if part.is_note {
                self.notes.push(part.text);
                p.push(run(&NOTE.to_string(), None));
                continue;
            }
            if let Some(address) = &part.picture {
                match self.picture(address) {
                    Some(picture) => p.push(Element::new("w:r").add(picture)),
                    None => p.push(run(&part.text, None)),
                }
                continue;
            }
            let mut style = Element::new("w:rPr");
            for (is_on, change) in [
                (part.marks.code, LetterChange::Font { name: CODE_FONT.to_owned(), is_asian: false }),
                (part.marks.code, LetterChange::Highlight(Some(CODE_FILL))),
                (part.marks.bold, LetterChange::Bold(true)),
                (part.marks.italic, LetterChange::Italic(true)),
                (part.marks.strike, LetterChange::Strike(true)),
            ] {
                if is_on {
                    typing::apply(&mut style, &change);
                }
            }
            let Some(link) = &part.marks.link else {
                p.push(run(&part.text, Some(style)));
                continue;
            };
            style.children.insert(0, val("w:rStyle", self.doc.need_look("Hyperlink", Kind::Letters)).into());
            let around = Element::new("w:hyperlink");
            let around = if let Some(place) = link.strip_prefix('#') {
                around.with("w:anchor", place_name(place))
            } else {
                let main = self.doc.main().to_owned();
                around.with("xmlns:r", NS_R).with("r:id", self.doc.package.relate_outside(&main, "hyperlink", link))
            };
            p.push(around.add(run(&part.text, Some(style))));
        }
        p
    }

    fn picture(&mut self, address: &str) -> Option<Element> {
        let bytes = match address.strip_prefix("data:") {
            // The whole picture stands in the text.
            Some(data) => from_base64(data.split_once(";base64,")?.1)?,
            None if address.contains("://") => return None,
            None => std::fs::read(self.folder?.join(address.replace("%20", " "))).ok()?,
        };
        let import = images::import(bytes)?;
        let (width, height) = (import.width as f64 * 0.75, import.height as f64 * 0.75);
        let scale = (451.0 / width).min(480.0 / height).min(1.0);
        // The document knows how to add it to a paragraph, from where it is taken out again.
        let old = self.doc.body().clone();
        let end = self.doc.add_picture(&Story::Body, Spot::default(), &import, width * scale, height * scale);
        let picture = flow::paragraph(self.doc.body(), end.paragraph)?.find("drawing").cloned();
        *self.doc.body_mut()? = old;
        picture
    }
}

/// Whether a line belongs to the paragraph before it.
fn goes_on(line: &str) -> bool {
    let line = line.trim_start();
    let starts_something = heading(line).is_some() || list_item(line).is_some() || is_rule(line);
    !line.is_empty() && !starts_something && !line.starts_with('>') && !line.starts_with("```")
}

/// Adds a line to a text. Two spaces at the end of a line keep them apart, and so does a backslash.
fn join(text: &mut String, line: &str) {
    if text.ends_with("  ") || text.ends_with('\\') {
        let end = text.trim_end_matches([' ', '\\']).len();
        text.truncate(end);
        text.push('\n');
    } else {
        text.truncate(text.trim_end().len());
        // There are no spaces between Chinese letters.
        let is_asian = |c: Option<char>| c.is_some_and(crate::fonts::is_asian);
        if !(is_asian(text.chars().last()) && is_asian(line.trim_start().chars().next())) {
            text.push(' ');
        }
    }
    text.push_str(line.trim_start());
}

fn run(text: &str, style: Option<Element>) -> Element {
    let mut run = Element::new("w:r");
    run.children.extend(style.filter(|style| !style.children.is_empty()).map(Node::from));
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            run.push(Element::new("w:br"));
        }
        if !line.is_empty() {
            run.push(Element::new("w:t").with("xml:space", "preserve").with_text(line));
        }
    }
    run
}

/// Takes the signs for bold letters, links and so on out of a text. Some addresses and all notes have
/// names.
fn parts_of(text: &str, marks: &Marks, names: &HashMap<String, String>) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut plain = String::new();
    let mut at = 0;
    let flush = |plain: &mut String, parts: &mut Vec<Part>| {
        if !plain.is_empty() {
            parts.push(Part { text: std::mem::take(plain), marks: marks.clone(), ..Part::default() });
        }
    };
    while at < text.len() {
        let rest = &text[at..];
        let c = rest.chars().next().expect("there is one more letter");
        let before = text[..at].chars().next_back();
        match c {
            '\\' if rest[1..].starts_with(|c: char| c.is_ascii_punctuation()) => {
                plain.push(rest.as_bytes()[1] as char);
                at += 2;
                continue;
            }
            '`' => {
                let count = rest.bytes().take_while(|b| *b == b'`').count();
                let fence = &rest[..count];
                if let Some(end) = rest[count..].find(fence) {
                    flush(&mut plain, &mut parts);
                    let code = rest[count..count + end].trim().to_owned();
                    parts.push(Part { text: code, marks: Marks { code: true, ..marks.clone() }, ..Part::default() });
                    at += count * 2 + end;
                    continue;
                }
            }
            '!' | '[' => {
                let start = if c == '!' { 1 } else { 0 };
                if let Some((words, address, length)) = link_at(&rest[start..], names) {
                    flush(&mut plain, &mut parts);
                    if c == '!' {
                        parts.push(Part { text: words.to_owned(), marks: marks.clone(), picture: Some(address), is_note: false });
                    } else if words.starts_with('^') {
                        parts.push(Part { text: address, is_note: true, ..Part::default() });
                    } else {
                        parts.extend(parts_of(words, &Marks { link: Some(address), ..marks.clone() }, names));
                    }
                    at += start + length;
                    continue;
                }
            }
            '<' => {
                let end = rest.find('>').filter(|end| !rest[..*end].contains(char::is_whitespace));
                let address = end.map(|end| &rest[1..end]);
                if let Some(address) = address.filter(|a| a.contains("://") || a.contains('@')) {
                    flush(&mut plain, &mut parts);
                    let link = if address.contains("://") { address.to_owned() } else { format!("mailto:{address}") };
                    parts.push(Part { text: address.to_owned(), marks: Marks { link: Some(link), ..marks.clone() }, ..Part::default() });
                    at += address.len() + 2;
                    continue;
                }
            }
            '*' | '_' | '~' => {
                let count = rest.chars().take_while(|own| *own == c).count();
                // `_` inside of a word is just a letter.
                let can_open = c != '_' || !before.is_some_and(char::is_alphanumeric);
                // Three signs can also be two pairs of which one ends sooner.
                let widths: &[usize] = match count {
                    _ if c == '~' => &[2],
                    1 => &[1],
                    2 => &[2],
                    _ => &[3, 1, 2],
                };
                let widths = widths.iter().filter(|width| can_open && count >= **width);
                let found = widths.filter_map(|width| Some((*width, end_of(&rest[*width..], c, *width)?))).next();
                if let Some((width, end)) = found {
                    flush(&mut plain, &mut parts);
                    let mut inner = marks.clone();
                    match (c, width) {
                        ('~', _) => inner.strike = true,
                        (_, 1) => inner.italic = true,
                        (_, 2) => inner.bold = true,
                        _ => (inner.bold, inner.italic) = (true, true),
                    }
                    parts.extend(parts_of(&rest[width..width + end], &inner, names));
                    at += width * 2 + end;
                    continue;
                }
                plain.push_str(&rest[..count]);
                at += count;
                continue;
            }
            _ => {}
        }
        plain.push(c);
        at += c.len_utf8();
    }
    flush(&mut plain, &mut parts);
    parts
}

/// Where the sign comes again that ends bold or slanted letters.
fn end_of(text: &str, sign: char, width: usize) -> Option<usize> {
    if text.starts_with(char::is_whitespace) || text.is_empty() {
        return None;
    }
    let mut at = 0;
    while at < text.len() {
        let c = text[at..].chars().next()?;
        if c == '\\' {
            at += 1 + text[at + 1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        if c == '`'
            && let Some(end) = text[at + 1..].find('`')
        {
            at += end + 2;
            continue;
        }
        if c == sign {
            let count = text[at..].chars().take_while(|own| *own == sign).count();
            let touches = at > 0 && !text[..at].ends_with(char::is_whitespace);
            let next = text[at + count..].chars().next();
            let can_close = sign != '_' || !next.is_some_and(char::is_alphanumeric);
            if touches && can_close && (count == width || count > width && count >= 3) {
                return Some(at + count - width);
            }
            at += count;
            continue;
        }
        at += c.len_utf8();
    }
    None
}

/// Reads `[words](address "title")`, `[words][name]` or `[name]`: the words, the address, and the length
/// of all of it.
fn link_at<'a>(text: &'a str, names: &HashMap<String, String>) -> Option<(&'a str, String, usize)> {
    let mut depth = 0;
    let mut end = None;
    let mut skips = false;
    for (index, c) in text.char_indices() {
        match c {
            _ if skips => skips = false,
            '\\' => skips = true,
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(index);
                    break;
                }
            }
            _ if index == 0 => return None,
            _ => {}
        }
    }
    let end = end?;
    let words = &text[1..end];
    let rest = &text[end + 1..];
    let Some(rest) = rest.strip_prefix('(') else {
        let name = rest.strip_prefix('[').and_then(|rest| rest.split_once(']')).map(|(name, _)| name);
        let length = end + 1 + name.map_or(0, |name| name.len() + 2);
        let name = name.filter(|name| !name.is_empty()).unwrap_or(words);
        return Some((words, names.get(&name.to_lowercase())?.clone(), length));
    };
    let mut depth = 1;
    let close = rest.char_indices().find(|(_, c)| {
        depth += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        depth == 0
    })?;
    let inside = rest[..close.0].trim();
    let address = inside.split([' ', '\n']).next().unwrap_or_default().trim_matches(['<', '>']);
    Some((words, address.to_owned(), end + 2 + close.0 + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn paragraphs(doc: &Doc) -> Vec<Arc<Laid>> {
        Setter::default().set(doc, None).paragraphs
    }

    const TEXT: &str = "# Title\n\nSome **bold** and *slanted* text, `code_1` and [a **link**](https://a.b/).\n\n- one\n- two\n    1. deep\n\n> A quote\n\n```\nlet x = *p;\n\n  y\n```\n\n| A | B |\n| --- | --- |\n| 1 | 2\\|3 |\n\n---\n\nEnd\n";

    #[test]
    fn what_is_read_can_be_written_again() {
        let doc = read(TEXT, None);
        assert_eq!(write(&doc), TEXT);
        assert_eq!(write(&read(&write(&doc), None)), TEXT);
        doc.write().unwrap();
    }

    #[test]
    fn letters_get_their_look() {
        let doc = read("a ***b*** snake_case __c__ \\*d\\* 2 * 3 * 4 ~~e~~ <x@y.z>  \nnew\nline", None);
        let all = paragraphs(&doc);
        let runs = &all[0].paragraph.runs;
        let find = |text: &str| &runs.iter().find(|run| run.typed == text).unwrap_or_else(|| panic!("{text}")).style;
        assert!(find("b").bold && find("b").italic && find("c").bold && find("e").strike);
        assert_eq!(find("x@y.z").link.as_deref(), Some("mailto:x@y.z"));
        let text = all[0].paragraph.text();
        assert_eq!(text, "a b snake_case c *d* 2 * 3 * 4 e x@y.z\nnew line");
    }

    #[test]
    fn lists_can_be_inside_of_each_other() {
        let doc = read("1. one\n   goes on\n2. two\n   - deep\n   - deep too\n3. three\n\ntext\n\n1. new\n- [x] done", None);
        let all = paragraphs(&doc);
        let signs: Vec<String> = all.iter().map(|laid| laid.paragraph.sign.as_ref().map_or("-".to_owned(), |s| s.text.clone())).collect();
        assert_eq!(signs[0], "1.");
        assert_eq!((signs[1].as_str(), signs[4].as_str(), signs[6].as_str()), ("2.", "3.", "1."));
        assert_eq!(all[2].paragraph.format.list.as_ref().unwrap().1, 1);
        assert_eq!(all[0].paragraph.text(), "one goes on");
        assert_eq!(all[7].paragraph.text(), "\u{2611} done");
    }

    #[test]
    fn google_docs_writes_names_and_numbers() {
        // A picture with one pixel.
        let picture = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
        let text = format!(
            "[Second](#second)\n\n3. ## ***One** more* {{#one}}\n\ntext[^1]\n\n4. # Second {{#second}}\n\n![][image1] [here][Place]\n\n[^1]: A \\*note\n\n[image1]: <data:image/png;base64,{picture}>\n[place]: https://a.b/"
        );
        let doc = read(&text, None);
        let all = paragraphs(&doc);
        let texts: Vec<String> = all.iter().map(|laid| laid.paragraph.text()).collect();
        assert_eq!(texts, ["Second", "One more", "text\u{FFFC}", "Second", "\u{FFFC} here"]);
        let signs: Vec<&str> = all.iter().filter_map(|laid| Some(laid.paragraph.sign.as_ref()?.text.as_str())).collect();
        assert_eq!(signs, ["3.", "4."]);
        assert_eq!((all[1].paragraph.format.level, all[3].paragraph.format.level), (Some(1), Some(0)));
        assert!(all[1].paragraph.runs.iter().all(|run| run.style.italic));
        assert_eq!(all[0].paragraph.runs[0].style.link.as_deref(), Some("#_second"));
        assert_eq!(all[4].paragraph.things.len(), 1);
        assert_eq!(all[4].paragraph.runs.last().unwrap().style.link.as_deref(), Some("https://a.b/"));
        assert!(doc.text(&Story::Note('f', "1".to_owned())).ends_with(" A *note"));
        assert!(crate::pages::Setter::default().set(&doc, None).places.contains_key("_second"));
    }

    #[test]
    fn plain_text_has_a_line_for_each_paragraph() {
        let doc = read_plain("One\r\n\r\nTwo\tthree\r\n");
        assert_eq!(write_plain(&doc), "One\n\nTwo\tthree\n");
        assert_eq!(write_plain(&read("- a\n\n| x | y |\n| - | - |\n| 1 | 2 |", None)), "\u{2022} a\nx\ty\n1\t2\n\n");
    }

    #[test]
    fn signs_in_the_text_stay_letters() {
        let doc = read_plain("1. *not* a list_ [x]\n# no heading");
        let text = write(&doc);
        assert_eq!(text, "1\\. \\*not\\* a list\\_ \\[x\\]\n\n\\# no heading\n");
        assert_eq!(read(&text, None).text(&Story::Body), "1. *not* a list_ [x]\n# no heading");
    }
}
