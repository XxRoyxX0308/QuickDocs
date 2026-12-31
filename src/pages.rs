//! Puts a document onto pages: lines, tables, things that text flows around, notes, headers and
//! footers.

use crate::colors::Color;
use crate::doc::{Doc, Story};
use crate::drawing::{At, Origin, Rels, Wrap};
use crate::flow;
use crate::fonts;
use crate::inline::THING;
use crate::lists::{self, Counter};
use crate::styles::{Edge, EdgeKind, Format, Looks};
use crate::table::{self, Merge, Table};
use crate::text::{Rules, TextLayout};
use crate::words::{Facts, PageNumbers, Paragraph, Reader, Section, Start};
use crate::xml::Element;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// A paragraph in lines.
pub struct Laid {
    pub paragraph: Paragraph,
    pub text: TextLayout,
    /// The width of the area it was made for.
    pub width: f64,
    pub boxes: Vec<TextBox>,
    /// How many words it has.
    pub words: usize,
}

/// The text inside of a shape.
pub struct TextBox {
    /// The shape is in one of [`Paragraph::floats`], and not in [`Paragraph::things`].
    pub is_float: bool,
    pub drawing: usize,
    pub shape: usize,
    /// Paragraphs, and how far down they are in the shape.
    pub words: Vec<(Arc<Laid>, f64)>,
}

/// Something on a page. All places are in points.
#[derive(Clone)]
pub enum Item {
    /// Left, top, width and height.
    Fill { area: [f64; 4], color: Color },
    Edge { from: (f64, f64), to: (f64, f64), edge: Edge },
    Line(LineItem),
    /// One of [`Paragraph::floats`]. The story and paragraph are the same as those of a line.
    Float { story: Option<usize>, paragraph: usize, laid: Arc<Laid>, index: usize, x: f64, y: f64 },
    /// A cell of a table, for the mouse.
    Cell { area: [f64; 4], paragraph: usize, column: usize },
}

/// A line of text on a page.
#[derive(Clone)]
pub struct LineItem {
    /// The number of its text in [`Pages::stories`]. `None` if nobody can type there.
    pub story: Option<usize>,
    pub paragraph: usize,
    pub laid: Arc<Laid>,
    pub line: usize,
    /// The top left corner of the line.
    pub x: f64,
    pub y: f64,
}

impl PartialEq for Item {
    fn eq(&self, other: &Item) -> bool {
        match (self, other) {
            (Item::Fill { area: a, color: c }, Item::Fill { area: b, color: d }) => a == b && c == d,
            (Item::Edge { from: a, to: b, edge: c }, Item::Edge { from: d, to: e, edge: f }) => a == d && b == e && c == f,
            (Item::Line(a), Item::Line(b)) => {
                Arc::ptr_eq(&a.laid, &b.laid)
                    && (a.story, a.paragraph, a.line, a.x, a.y) == (b.story, b.paragraph, b.line, b.x, b.y)
            }
            (
                Item::Float { story: s, paragraph: p, laid: a, index: i, x, y },
                Item::Float { story: t, paragraph: q, laid: b, index: j, x: x1, y: y1 },
            ) => Arc::ptr_eq(a, b) && (s, p, i, x, y) == (t, q, j, x1, y1),
            (Item::Cell { area: a, paragraph: p, .. }, Item::Cell { area: b, paragraph: q, .. }) => a == b && p == q,
            _ => false,
        }
    }
}

impl Item {
    fn moved(mut self, dx: f64, dy: f64) -> Item {
        match &mut self {
            Item::Fill { area, .. } | Item::Cell { area, .. } => {
                area[0] += dx;
                area[1] += dy;
            }
            Item::Edge { from, to, .. } => {
                (from.0, from.1) = (from.0 + dx, from.1 + dy);
                (to.0, to.1) = (to.0 + dx, to.1 + dy);
            }
            Item::Line(line) => (line.x, line.y) = (line.x + dx, line.y + dy),
            Item::Float { x, y, .. } => (*x, *y) = (*x + dx, *y + dy),
        }
        self
    }
}

#[derive(Clone, PartialEq)]
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub items: Vec<Item>,
    /// The number of its [`Section`].
    pub section: usize,
    pub number: i64,
    /// Which header and footer it has: the usual one, the one of the first page, or of even pages.
    pub kind: usize,
    /// Where the text begins and ends.
    pub top: f64,
    pub bottom: f64,
}

impl Page {
    pub fn lines(&self) -> impl Iterator<Item = &LineItem> {
        self.items.iter().filter_map(|item| match item {
            Item::Line(line) => Some(line),
            _ => None,
        })
    }
}

/// A heading for the list at the left.
#[derive(Clone, Debug, PartialEq)]
pub struct Heading {
    pub level: usize,
    pub text: String,
    pub paragraph: usize,
}

/// A document on its pages.
#[derive(Default)]
pub struct Pages {
    pub pages: Vec<Arc<Page>>,
    pub stories: Vec<Story>,
    pub sections: Vec<Section>,
    pub headings: Vec<Heading>,
    /// The paragraphs that links inside of the document lead to.
    pub places: HashMap<String, usize>,
    /// The page with the first line of each paragraph in the body.
    first_pages: Vec<u32>,
    /// All paragraphs in the body.
    pub paragraphs: Vec<Arc<Laid>>,
    pub looks: Arc<Looks>,
}

impl Pages {
    pub fn page_of(&self, paragraph: usize) -> usize {
        self.first_pages.get(paragraph).map_or(0, |page| *page as usize)
    }

    /// The lines of a paragraph, with the pages that they are on. Headers are on many pages, so a
    /// page has to be given for them.
    pub fn lines_of(&self, story: usize, paragraph: usize, page: usize) -> Vec<(usize, &LineItem)> {
        let is_body = self.stories.get(story) == Some(&Story::Body);
        let first = if is_body { self.page_of(paragraph) } else { page };
        let mut lines: Vec<(usize, &LineItem)> = Vec::new();
        for (index, page) in self.pages.iter().enumerate().skip(first) {
            let own = page.lines().filter(|l| l.story == Some(story) && l.paragraph == paragraph);
            lines.extend(own.map(|line| (index, line)));
            let is_done = lines.last().is_none_or(|(_, l)| l.line + 1 >= l.laid.text.lines.len());
            if !is_body || is_done {
                break;
            }
        }
        lines
    }

    pub fn story(&self, story: &Story) -> Option<usize> {
        self.stories.iter().position(|known| known == story)
    }
}

/// The reasons for a paragraph to look the way it does. If they are the same, so are its lines.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    paragraph: usize,
    parts: Vec<usize>,
    width: u64,
    grid: u64,
    letter_grid: u64,
    paper: String,
    sign: Option<String>,
    notes: Vec<String>,
    numbers: Option<PageNumbers>,
}

/// A paragraph that has to be put into lines.
struct Work {
    element: Arc<Element>,
    parts: Vec<Arc<Element>>,
    part: String,
    width: f64,
    rules: Rules,
    sign: Option<String>,
    numbers: Option<PageNumbers>,
    own_note: Option<String>,
    key: Key,
}

/// Blocks with everything known but their lines.
enum Plan {
    Paragraph { index: usize, work: usize },
    Table { table: Table, cells: Vec<Vec<Vec<Plan>>>, first: usize },
}

/// Makes pages, and remembers what does not change from one time to the next.
#[derive(Default)]
pub struct Setter {
    looks: Arc<Looks>,
    /// The parts that the looks were made from.
    sources: Vec<Option<Arc<Element>>>,
    /// Holding on to the elements means that their addresses stay their own.
    facts: HashMap<usize, (Arc<Element>, Arc<Facts>)>,
    laid: HashMap<Key, (Arc<Element>, Arc<Laid>)>,
}

fn address(e: &Arc<Element>) -> usize {
    Arc::as_ptr(e) as usize
}

/// The numbers of notes, by kind and id.
type Notes = HashMap<(char, String), String>;

/// What is the same for all paragraphs of a text.
#[derive(Clone)]
struct Place<'a> {
    part: String,
    notes: &'a Notes,
    numbers: Option<PageNumbers>,
    own_note: Option<String>,
}

impl Setter {
    fn look_at(&mut self, doc: &Doc) {
        let part = |kind: &str| {
            let name = doc.package.related(doc.main(), kind)?;
            doc.package.tree(&name).cloned()
        };
        let sources: Vec<_> = ["styles", "numbering", "theme", "settings"].map(part).into();
        let is_same = sources.len() == self.sources.len()
            && sources.iter().zip(&self.sources).all(|(a, b)| match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            });
        if !is_same {
            self.looks = Arc::new(Looks::new(&doc.package, doc.main()));
            self.sources = sources;
            self.laid.clear();
        }
    }

    fn facts(&mut self, paragraphs: &[&Arc<Element>]) -> Vec<Arc<Facts>> {
        let known = &self.facts;
        let new: Vec<_> = paragraphs
            .par_iter()
            .filter(|p| !known.contains_key(&address(p)))
            .map(|p| (address(p), ((*p).clone(), Arc::new(Facts::new(p)))))
            .collect();
        self.facts.extend(new);
        paragraphs.iter().map(|p| self.facts[&address(p)].1.clone()).collect()
    }

    /// Puts a document onto pages. What is the same as before is not made again.
    pub fn set(&mut self, doc: &Doc, before: Option<&Pages>) -> Pages {
        self.look_at(doc);
        let looks = self.looks.clone();
        let body = doc.body();
        let mut all = Vec::new();
        flow::each(body, &mut |p| all.push(p));
        let facts = self.facts(&all);
        let notes = count_notes(&facts);
        let rels = rels_of(doc, doc.main());

        // Sections end with a paragraph that says so, and the last one with the document.
        let mut blocks = Vec::new();
        flow::blocks(body, &mut |e| blocks.push(e));
        let mut sections: Vec<Section> = Vec::new();
        let mut ends = Vec::new();
        for (index, block) in blocks.iter().enumerate() {
            let own = block.at(&["w:pPr", "w:sectPr"]).filter(|_| block.name == "w:p");
            if let Some(own) = own {
                sections.push(Section::new(own, &rels, sections.last()));
                ends.push(index + 1);
            }
        }
        let empty = Element::new("w:sectPr");
        sections.push(Section::new(body.child("w:sectPr").unwrap_or(&empty), &rels, sections.last()));
        ends.push(blocks.len());

        let mut planner = Planner { setter: self, doc, looks: &looks, works: Vec::new(), counter: Counter::default(), rels: HashMap::new() };
        let place = Place { part: doc.main().to_owned(), notes: &notes, numbers: None, own_note: None };
        let mut index = 0;
        let mut plans = Vec::new();
        let mut number = 0;
        for (at, block) in blocks.iter().enumerate() {
            while at >= ends[number] {
                number += 1;
            }
            let section = &sections[number];
            let rules = rules(section, &looks);
            plans.push(planner.block(block, &place, &mut index, section.columns[0].1, &rules, &[]));
        }
        // Notes are as wide as the column of the text that they belong to.
        let mut note_plans = Vec::new();
        let mut order: Vec<&(char, String)> = Vec::new();
        for note in facts.iter().flat_map(|f| &f.notes) {
            if !order.contains(&note) {
                order.push(note);
            }
        }
        for note in order {
            let story = Story::Note(note.0, note.1.clone());
            let Some(plan) = planner.story(&story, &notes, None, notes.get(note).cloned(), &sections[0], sections[0].columns[0].1)
            else {
                continue;
            };
            note_plans.push((note.clone(), plan));
        }
        let results = planner.finish();

        let mut stories = vec![Story::Body];
        let mut ready: Vec<Block> = plans.into_iter().map(|plan| Block::new(plan, &results)).collect();
        let mut note_slabs: HashMap<String, Vec<Slab>> = HashMap::new();
        let mut end_notes = Vec::new();
        for ((kind, id), plan) in note_plans {
            let blocks: Vec<Block> = plan.into_iter().map(|plan| Block::new(plan, &results)).collect();
            stories.push(Story::Note(kind, id.clone()));
            let slabs = stack(&blocks, Some(stories.len() - 1), &looks).0;
            if kind == 'f' {
                note_slabs.insert(id, slabs);
            } else {
                end_notes.push(Block::Fixed(slabs));
            }
        }
        if !end_notes.is_empty() {
            ready.push(Block::Fixed(vec![separator()]));
            ready.extend(end_notes);
            *ends.last_mut().expect("there is always one") = ready.len();
        }

        let mut paragraphs: Vec<Option<Arc<Laid>>> = vec![None; all.len()];
        ready.iter().for_each(|block| block.collect(&mut paragraphs));
        let paragraphs: Vec<Arc<Laid>> = paragraphs.into_iter().flatten().collect();
        let margins = self.margins(doc, &sections, &notes);
        let slabs: Vec<Vec<Slab>> = (0..ready.len()).map(|index| slabs_of(&ready, index, Some(0), &looks)).collect();
        let builder = Builder::new(&sections, &margins, &ready, &slabs, &note_slabs, &looks);
        let pages = builder.run(&ends);
        let pages = self.add_margins(doc, pages, &sections, &notes, &mut stories);

        let pages: Vec<Arc<Page>> = pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| {
                let old = before.and_then(|b| b.pages.get(index)).filter(|old| ***old == page);
                old.cloned().unwrap_or_else(|| Arc::new(page))
            })
            .collect();
        let mut first_pages = vec![u32::MAX; all.len()];
        for (index, page) in pages.iter().enumerate() {
            for line in page.lines().filter(|line| line.story == Some(0)) {
                if let Some(first) = first_pages.get_mut(line.paragraph) {
                    *first = (*first).min(index as u32);
                }
            }
        }
        let headings = paragraphs.iter().enumerate().filter_map(|(paragraph, laid)| {
            let level = laid.paragraph.format.level?;
            let sign = laid.paragraph.sign.as_ref().map(|sign| format!("{} ", sign.text)).unwrap_or_default();
            let text = laid.paragraph.text().replace(['\n', '\t', '\u{C}', '\u{FFFC}'], " ");
            (!text.trim().is_empty()).then(|| Heading { level, text: sign + text.trim(), paragraph })
        });
        let headings = headings.collect();
        let places = facts.iter().enumerate();
        let places = places.flat_map(|(index, f)| f.places.iter().map(move |name| (name.clone(), index))).collect();
        self.forget();
        Pages { pages, stories, sections, headings, places, first_pages, paragraphs, looks }
    }

    /// Drops what only older versions of the document had, once there is a lot of it.
    fn forget(&mut self) {
        let is_used = |e: &Arc<Element>| Arc::strong_count(e) > 1;
        if self.laid.len() > 2000 {
            self.laid.retain(|_, (e, laid)| is_used(e) && Arc::strong_count(laid) > 1);
        }
        if self.facts.len() > 4000 {
            self.facts.retain(|_, (e, _)| is_used(e));
        }
    }

    /// How much room headers and footers need, by section and kind.
    fn margins(&mut self, doc: &Doc, sections: &[Section], notes: &Notes) -> Vec<[(f64, f64); 3]> {
        let looks = self.looks.clone();
        let mut heights: HashMap<(String, u64), f64> = HashMap::new();
        let mut height = |setter: &mut Setter, section: &Section, part: &Option<String>| {
            let Some(part) = part else { return 0.0 };
            let width = section.width - section.left - section.right;
            let key = (part.clone(), width.to_bits());
            *heights.entry(key).or_insert_with(|| {
                let numbers = PageNumbers { page: "1".to_owned(), pages: "1".to_owned() };
                let story = Story::Margin(part.clone());
                setter.margin(doc, &story, section, notes, numbers, &looks).1
            })
        };
        let kinds = sections.iter().map(|section| {
            std::array::from_fn(|kind| {
                (height(self, section, &section.headers[kind]), height(self, section, &section.footers[kind]))
            })
        });
        kinds.collect()
    }

    /// The slabs of a header or footer, and how high they are together.
    fn margin(&mut self, doc: &Doc, story: &Story, section: &Section, notes: &Notes, numbers: PageNumbers, looks: &Looks) -> (Vec<Slab>, f64) {
        let width = section.width - section.left - section.right;
        let mut planner = Planner { setter: self, doc, looks, works: Vec::new(), counter: Counter::default(), rels: HashMap::new() };
        let Some(plan) = planner.story(story, notes, Some(numbers), None, section, width) else {
            return (Vec::new(), 0.0);
        };
        let results = planner.finish();
        let blocks: Vec<Block> = plan.into_iter().map(|plan| Block::new(plan, &results)).collect();
        // The number of the story is put in later.
        let (slabs, after) = stack(&blocks, Some(usize::MAX), looks);
        let height = slabs.iter().map(|slab| slab.gap + slab.height).sum::<f64>() + after;
        (slabs, height)
    }

    /// Adds the headers and footers, now that all page numbers are known.
    fn add_margins(&mut self, doc: &Doc, mut pages: Vec<Page>, sections: &[Section], notes: &Notes, stories: &mut Vec<Story>) -> Vec<Page> {
        let looks = self.looks.clone();
        let count = pages.len().to_string();
        for page in &mut pages {
            let section = &sections[page.section];
            for (part, is_header) in [(&section.headers[page.kind], true), (&section.footers[page.kind], false)] {
                let Some(part) = part else { continue };
                let story = Story::Margin(part.clone());
                let index = stories.iter().position(|s| *s == story).unwrap_or_else(|| {
                    stories.push(story.clone());
                    stories.len() - 1
                });
                let numbers =
                    PageNumbers { page: lists::number(page.number, &section.number_format), pages: count.clone() };
                let (slabs, height) = self.margin(doc, &story, section, notes, numbers, &looks);
                let mut y = if is_header { section.header } else { section.height - section.footer - height };
                let area = Area { section, left: section.left, width: section.width - section.left - section.right };
                for slab in slabs {
                    y += slab.gap;
                    for (laid, paragraph) in slab.floats {
                        for number in 0..laid.paragraph.floats.len() {
                            let (x, y) = area.float(&laid, number, y);
                            let laid = laid.clone();
                            page.items.push(Item::Float { story: Some(index), paragraph, laid, index: number, x, y });
                        }
                    }
                    for item in slab.items {
                        let mut item = item.moved(section.left, y);
                        if let Item::Line(LineItem { story, .. }) | Item::Float { story, .. } = &mut item {
                            *story = story.map(|_| index);
                        }
                        page.items.push(item);
                    }
                    y += slab.height;
                }
            }
        }
        pages
    }
}

fn rules(section: &Section, looks: &Looks) -> Rules {
    Rules { grid: section.grid, letter_grid: section.letter_grid, tab: looks.tab, paper: Color::WHITE }
}

fn rels_of(doc: &Doc, part: &str) -> Rels {
    doc.package.rels(part).into_iter().map(|rel| (rel.id.clone(), rel)).collect()
}

fn count_notes(facts: &[Arc<Facts>]) -> Notes {
    let mut notes = HashMap::new();
    let (mut foot, mut end) = (0, 0);
    for (kind, id) in facts.iter().flat_map(|f| &f.notes) {
        let count = if *kind == 'f' { &mut foot } else { &mut end };
        notes.entry((*kind, id.clone())).or_insert_with(|| {
            *count += 1;
            lists::number(*count, if *kind == 'f' { "decimal" } else { "lowerRoman" })
        });
    }
    notes
}

/// The numbers of notes by their kind and id.
type Numbers = HashMap<(char, String), String>;

/// Goes through a text and collects the paragraphs that need lines.
struct Planner<'a> {
    setter: &'a mut Setter,
    doc: &'a Doc,
    looks: &'a Looks,
    works: Vec<(Work, Numbers)>,
    counter: Counter,
    rels: HashMap<String, Rels>,
}

impl Planner<'_> {
    fn story(&mut self, story: &Story, notes: &Notes, numbers: Option<PageNumbers>, own_note: Option<String>, section: &Section, width: f64) -> Option<Vec<Plan>> {
        let part = self.doc.part_of(story)?;
        let root = self.doc.story(story)?;
        let place = Place { part, notes, numbers, own_note };
        let rules = rules(section, self.looks);
        let mut blocks = Vec::new();
        flow::blocks(root, &mut |e| blocks.push(e));
        let mut index = 0;
        Some(blocks.into_iter().map(|e| self.block(e, &place, &mut index, width, &rules, &[])).collect())
    }

    fn block(&mut self, e: &Arc<Element>, place: &Place, index: &mut usize, width: f64, rules: &Rules, parts: &[Arc<Element>]) -> Plan {
        if e.name == "w:p" {
            *index += 1;
            return Plan::Paragraph { index: *index - 1, work: self.paragraph(e, place, width, rules, parts) };
        }
        let table = table::read(e, self.looks, width);
        let first = *index;
        let mut cells = Vec::new();
        for row in &table.rows {
            let mut own_cells = Vec::new();
            for cell in &row.cells {
                let columns = table.widths.iter().skip(cell.column).take(cell.span);
                let inner = (columns.sum::<f64>() - cell.margins[0] - cell.margins[2]).max(4.0);
                let paper = cell.fill.unwrap_or(rules.paper);
                let rules = Rules { paper, ..rules.clone() };
                let mut blocks = Vec::new();
                flow::blocks(&cell.element, &mut |e| blocks.push(e));
                own_cells.push(blocks.into_iter().map(|e| self.block(e, place, index, inner, &rules, &cell.parts)).collect());
            }
            cells.push(own_cells);
        }
        Plan::Table { table, cells, first }
    }

    fn paragraph(&mut self, e: &Arc<Element>, place: &Place, width: f64, rules: &Rules, parts: &[Arc<Element>]) -> usize {
        let facts = self.setter.facts(&[e]).remove(0);
        let sign = self.looks.list(e.child("w:pPr")).and_then(|(id, level)| self.counter.next(&self.looks.lists, &id, level));
        let numbers = place.numbers.clone().filter(|_| facts.counts_pages);
        let notes: Vec<String> = facts.notes.iter().filter_map(|note| place.notes.get(note).cloned()).collect();
        let own_note = place.own_note.clone();
        let key = Key {
            paragraph: address(e),
            parts: parts.iter().map(address).collect(),
            width: width.to_bits(),
            grid: rules.grid.unwrap_or(0.0).to_bits(),
            letter_grid: rules.letter_grid.to_bits(),
            paper: if rules.paper == Color::WHITE { String::new() } else { rules.paper.hex() },
            sign: sign.clone(),
            notes: notes.into_iter().chain(own_note.clone()).collect(),
            numbers: numbers.clone(),
        };
        let own_notes = facts.notes.iter().filter_map(|note| Some((note.clone(), place.notes.get(note)?.clone())));
        let work = Work {
            element: e.clone(),
            parts: parts.to_vec(),
            part: place.part.clone(),
            width,
            rules: rules.clone(),
            sign,
            numbers,
            own_note,
            key,
        };
        self.rels.entry(place.part.clone()).or_insert_with(|| rels_of(self.doc, &place.part));
        self.works.push((work, own_notes.collect()));
        self.works.len() - 1
    }

    /// Puts all collected paragraphs into lines, several at a time.
    fn finish(self) -> Vec<Arc<Laid>> {
        let Planner { setter, doc, looks, works, rels, .. } = self;
        let known = &setter.laid;
        let lay = |(work, notes): &(Work, Notes)| {
            if let Some((_, laid)) = known.get(&work.key) {
                return (laid.clone(), false);
            }
            let reader = Reader {
                looks,
                package: &doc.package,
                rels: &rels[&work.part],
                notes,
                numbers: work.numbers.as_ref(),
                own_note: work.own_note.as_deref(),
            };
            let paragraph = reader.paragraph(&work.element, &work.parts, work.sign.clone());
            (Arc::new(lay(paragraph, work.width, &work.rules, &reader, 0)), true)
        };
        let results: Vec<(Arc<Laid>, bool)> = match works.len() {
            // A few are done sooner than other threads wake up.
            0..=8 => works.iter().map(lay).collect(),
            _ => works.par_iter().map(lay).collect(),
        };
        for ((work, _), (laid, is_new)) in works.into_iter().zip(&results) {
            if *is_new {
                setter.laid.insert(work.key, (work.element, laid.clone()));
            }
        }
        results.into_iter().map(|(laid, _)| laid).collect()
    }
}

fn lay(paragraph: Paragraph, width: f64, rules: &Rules, reader: &Reader, depth: usize) -> Laid {
    let text = TextLayout::new(&paragraph, width, rules, None);
    let mut boxes = Vec::new();
    let things = paragraph.things.iter().enumerate().map(|(index, d)| (false, index, d));
    let floats = paragraph.floats.iter().enumerate().map(|(index, (_, d))| (true, index, d));
    for (is_float, drawing, own) in things.chain(floats).filter(|_| depth < 4) {
        for (index, shape) in own.shapes.iter().enumerate() {
            let Some(words) = &shape.words else { continue };
            let [left, top, right, bottom] = shape.insets;
            let inner = (shape.area[2] - left - right).max(4.0);
            let rules = Rules { grid: None, paper: shape.fill.unwrap_or(Color::WHITE), ..rules.clone() };
            let mut all: Vec<(Arc<Laid>, f64)> = Vec::new();
            let mut counter = Counter::default();
            let mut y = 0.0;
            flow::each(words, &mut |p| {
                let list = reader.looks.list(p.child("w:pPr"));
                let sign = list.and_then(|(id, level)| counter.next(&reader.looks.lists, &id, level));
                let laid = lay(reader.paragraph(p, &[], sign), inner, &rules, reader, depth + 1);
                let before = all.last().map(|(laid, _)| &laid.paragraph.format);
                y += gap(before, &laid.paragraph.format, reader.looks.adds_space);
                all.push((Arc::new(laid), y));
                y += all.last().map_or(0.0, |(laid, _)| laid.text.height());
            });
            let free = shape.area[3] - top - bottom - y;
            let down = top + free * shape.anchor;
            all.iter_mut().for_each(|(_, y)| *y += down);
            boxes.push(TextBox { is_float, drawing, shape: index, words: all });
        }
    }
    let words = count_words(&paragraph.text());
    Laid { paragraph, text, width, boxes, words }
}

/// Every Chinese letter counts as a word, as there are no spaces between words.
fn count_words(text: &str) -> usize {
    let mut count = 0;
    let mut is_inside = false;
    for c in text.chars() {
        let is_ideograph = fonts::is_ideograph(c);
        let is_letter = !is_ideograph && !c.is_whitespace() && c != THING;
        count += (is_ideograph || is_letter && !is_inside) as usize;
        is_inside = is_letter;
    }
    count
}

// ---- Slabs ----

/// A piece of a text that stays in one piece, such as a line or a row of a table. The places of its
/// items are seen from its top left corner.
#[derive(Clone, Default)]
struct Slab {
    /// The space above it, which is left out at the top of a page.
    gap: f64,
    /// The part of the gap that belongs to itself. This stays after a page break that somebody made.
    own_gap: f64,
    height: f64,
    items: Vec<Item>,
    /// Stands on the same page as the next one.
    keeps_next: bool,
    starts_page: bool,
    ends_page: bool,
    /// The ids of notes at the foot of the page.
    notes: Vec<String>,
    /// A paragraph with things that go to a place of their own, and its number.
    floats: Vec<(Arc<Laid>, usize)>,
    row: Option<Arc<RowParts>>,
    /// Rows that come again at the top of a new page.
    heads: Option<Arc<Vec<Slab>>>,
}

/// The cells of a row, so that it can go on on the next page.
#[derive(Clone)]
struct RowParts {
    cells: Vec<RowCell>,
    height: f64,
    is_exact: bool,
    stays_whole: bool,
}

#[derive(Clone)]
struct RowCell {
    x: f64,
    width: f64,
    margins: [f64; 4],
    fill: Option<Color>,
    edges: crate::styles::Edges,
    anchor: f64,
    slabs: Vec<Slab>,
    /// The space below the last paragraph.
    after: f64,
    paragraph: usize,
    column: usize,
}

impl RowCell {
    fn content(&self) -> f64 {
        self.slabs.iter().map(|slab| slab.gap + slab.height).sum::<f64>() + self.after
    }

    fn needed(&self) -> f64 {
        self.margins[1] + self.content() + self.margins[3]
    }
}

/// A paragraph or a table with its lines.
enum Block {
    Paragraph { index: usize, laid: Arc<Laid> },
    Table { table: Table, cells: Vec<Vec<Vec<Block>>>, first: usize },
    Fixed(Vec<Slab>),
}

impl Block {
    fn new(plan: Plan, results: &[Arc<Laid>]) -> Block {
        match plan {
            Plan::Paragraph { index, work } => Block::Paragraph { index, laid: results[work].clone() },
            Plan::Table { table, cells, first } => {
                let cell = |plans: Vec<Plan>| plans.into_iter().map(|plan| Block::new(plan, results)).collect();
                let row = |cells: Vec<Vec<Plan>>| cells.into_iter().map(cell).collect();
                Block::Table { table, cells: cells.into_iter().map(row).collect(), first }
            }
        }
    }

    fn collect(&self, all: &mut [Option<Arc<Laid>>]) {
        match self {
            Block::Paragraph { index, laid } => all[*index] = Some(laid.clone()),
            Block::Table { cells, .. } => cells.iter().flatten().flatten().for_each(|block| block.collect(all)),
            Block::Fixed(_) => {}
        }
    }

    fn format(&self) -> Option<&Format> {
        match self {
            Block::Paragraph { laid, .. } => Some(&laid.paragraph.format),
            _ => None,
        }
    }
}

/// The space between two paragraphs.
fn gap(before: Option<&Format>, own: &Format, adds_up: bool) -> f64 {
    let is_same = before.is_some_and(|before| before.style == own.style);
    let after = before.filter(|before| !(before.joins_same && is_same)).map_or(0.0, |before| before.after);
    let own = if own.joins_same && is_same { 0.0 } else { own.before };
    if adds_up { after + own } else { after.max(own) }
}

/// Whether two paragraphs share one box.
fn is_one_box(a: &Format, b: &Format) -> bool {
    a.fill == b.fill && a.edges == b.edges && (a.left, a.right) == (b.left, b.right)
}

fn slabs_of(blocks: &[Block], index: usize, story: Option<usize>, looks: &Looks) -> Vec<Slab> {
    match &blocks[index] {
        Block::Paragraph { index: number, laid } => {
            let before = index.checked_sub(1).and_then(|i| blocks[i].format());
            let next = blocks.get(index + 1);
            paragraph_slabs(*number, laid, before, next.and_then(Block::format), next.is_some(), story, looks)
        }
        Block::Table { table, cells, first } => table_slabs(table, cells, *first, story, looks),
        Block::Fixed(slabs) => slabs.clone(),
    }
}

fn paragraph_slabs(number: usize, laid: &Arc<Laid>, before: Option<&Format>, next: Option<&Format>, has_next: bool, story: Option<usize>, looks: &Looks) -> Vec<Slab> {
    let format = &laid.paragraph.format;
    let lines = &laid.text.lines;
    let count = lines.len();
    let has_box = format.fill.is_some() || !format.edges.is_empty();
    let joins = |other: Option<&Format>| has_box && other.is_some_and(|other| is_one_box(other, format));
    let (joins_before, joins_next) = (joins(before), joins(next));
    let mut slabs: Vec<Slab> = Vec::with_capacity(count);
    let mut notes = laid.paragraph.runs.iter().scan(0, |at, run| {
        let start = *at;
        *at += run.typed.len();
        Some((start, run))
    });
    let mut notes: Vec<(usize, String)> = match laid.paragraph.has_notes {
        true => notes.by_ref().filter_map(|(at, run)| Some((at, run.note.clone()?))).collect(),
        false => Vec::new(),
    };
    let mut bottom = 0.0;
    for (index, line) in lines.iter().enumerate() {
        let mut slab = Slab { gap: line.top - bottom, height: line.height, ..Slab::default() };
        bottom = line.top + line.height;
        let (is_first, is_last) = (index == 0, index + 1 == count);
        let mut down = 0.0;
        if is_first {
            slab.own_gap = gap(None, format, looks.adds_space);
            slab.gap += gap(before, format, looks.adds_space);
            slab.starts_page = format.starts_page;
            if !laid.paragraph.floats.is_empty() {
                slab.floats.push((laid.clone(), number));
            }
        }
        if has_box {
            let left = format.left.min(format.left + format.first);
            let space = |edge: Option<Edge>| edge.map_or(0.0, |edge| edge.space);
            let (x0, x1) = (left - space(format.edges.left), laid.width - format.right + space(format.edges.right));
            let top = if joins_before { format.edges.between } else { format.edges.top };
            if let Some(edge) = top.filter(|_| is_first) {
                down = edge.space + edge.width;
                slab.items.push(Item::Edge { from: (x0, 0.0), to: (x1, 0.0), edge });
            }
            let last = format.edges.bottom.filter(|_| is_last && !joins_next);
            let more = last.map_or(0.0, |edge| edge.space + edge.width);
            slab.height += down + more;
            // The space to a neighbor in the same box belongs to the box.
            let above = if is_first && joins_before { slab.gap } else { 0.0 };
            let area = [x0, -above, x1 - x0, slab.height + above];
            if let Some(color) = format.fill {
                slab.items.push(Item::Fill { area, color });
            }
            for (edge, x) in [(format.edges.left, x0), (format.edges.right, x1)] {
                if let Some(edge) = edge {
                    slab.items.push(Item::Edge { from: (x, -above), to: (x, slab.height), edge });
                }
            }
            if let Some(edge) = last {
                slab.items.push(Item::Edge { from: (x0, slab.height), to: (x1, slab.height), edge });
            }
        }
        slab.items.push(Item::Line(LineItem { story, paragraph: number, laid: laid.clone(), line: index, x: 0.0, y: down }));
        slab.ends_page = line.ends_page;
        if !notes.is_empty() {
            let range = laid.text.line_range(index);
            let is_here = |at: usize| range.contains(&at) || is_last;
            slab.notes = notes.iter().filter(|(at, _)| is_here(*at)).map(|(_, id)| id.clone()).collect();
            notes.retain(|(at, _)| !is_here(*at));
        }
        slab.keeps_next = if is_last {
            format.keeps_next && has_next
        } else {
            format.keeps_lines || format.avoids_single && (is_first || index + 2 == count)
        } && !line.ends_page;
        slabs.push(slab);
    }
    slabs
}

/// Everything in a cell or a note, and the space below the last paragraph.
fn stack(blocks: &[Block], story: Option<usize>, looks: &Looks) -> (Vec<Slab>, f64) {
    let slabs = (0..blocks.len()).flat_map(|index| slabs_of(blocks, index, story, looks)).collect();
    let after = blocks.last().and_then(Block::format).map_or(0.0, |format| format.after);
    (slabs, after)
}

fn table_slabs(table: &Table, cells: &[Vec<Vec<Block>>], first: usize, story: Option<usize>, looks: &Looks) -> Vec<Slab> {
    let place = |column: usize| table.left + table.widths.iter().take(column).sum::<f64>();
    let mut number = first;
    let mut rows: Vec<RowParts> = Vec::new();
    for (row, own) in table.rows.iter().zip(cells) {
        let mut parts = RowParts { cells: Vec::new(), height: row.height, is_exact: row.is_exact, stays_whole: row.stays_whole };
        for (cell, blocks) in row.cells.iter().zip(own) {
            let (slabs, after) = stack(blocks, story, looks);
            let x = place(cell.column);
            parts.cells.push(RowCell {
                x,
                width: place(cell.column + cell.span) - x,
                margins: cell.margins,
                fill: cell.fill,
                edges: cell.edges.clone(),
                anchor: cell.anchor,
                slabs,
                after,
                paragraph: number,
                column: cell.column,
            });
            number += flow::count(&cell.element);
        }
        rows.push(parts);
    }
    // Rows are as high as the cells that are only in them.
    for (row, parts) in table.rows.iter().zip(&mut rows) {
        if !parts.is_exact {
            let own = row.cells.iter().zip(&parts.cells).filter(|(cell, _)| cell.merge == Merge::None);
            let needed = own.map(|(_, cell)| cell.needed()).fold(0.0, f64::max);
            parts.height = parts.height.max(needed).max(1.0);
        }
    }
    merge_cells(table, &mut rows);

    let head: Vec<Slab> = table
        .rows
        .iter()
        .zip(&rows)
        .take_while(|(row, _)| row.is_head)
        .map(|(_, parts)| {
            let mut slab = row_slab(parts);
            // Nobody types into the copies.
            slab.items.retain(|item| !matches!(item, Item::Cell { .. }));
            slab.items.iter_mut().for_each(|item| {
                if let Item::Line(LineItem { story, .. }) | Item::Float { story, .. } = item {
                    *story = None;
                }
            });
            (slab.notes, slab.floats) = (Vec::new(), Vec::new());
            slab
        })
        .collect();
    let count = head.len();
    let head = (count > 0).then(|| Arc::new(head));
    let mut slabs: Vec<Slab> = rows.iter().map(row_slab).collect();
    let last = slabs.len().max(1) - 1;
    for (index, slab) in slabs.iter_mut().enumerate() {
        if index < count {
            slab.keeps_next = true;
        } else {
            slab.heads = head.clone();
        }
        // Rows keep together if their paragraphs ask for it.
        let first = rows[index].cells.first().and_then(|cell| cell.slabs.last());
        slab.keeps_next |= first.is_some_and(|slab| slab.keeps_next) && index < last;
    }
    slabs
}

/// Gives the text of cells that go over several rows to the rows that it is next to.
fn merge_cells(table: &Table, rows: &mut [RowParts]) {
    for start in 0..rows.len() {
        for index in 0..rows[start].cells.len() {
            let own = &table.rows[start].cells[index];
            if own.merge != Merge::Start {
                continue;
            }
            // The cells below that belong to it.
            let below: Vec<usize> = table.rows[start + 1..]
                .iter()
                .map_while(|row| row.cells.iter().position(|c| c.column == own.column && c.merge == Merge::GoesOn))
                .collect();
            let heights: Vec<f64> = rows[start..=start + below.len()].iter().map(|row| row.height).collect();
            let whole: f64 = heights.iter().sum();
            let needed = rows[start].cells[index].needed();
            let end = start + below.len();
            if needed > whole && !rows[end].is_exact {
                rows[end].height += needed - whole;
            }
            let whole = whole.max(needed);
            let cell = &mut rows[start].cells[index];
            let (fill, margins) = (cell.fill, cell.margins);
            let mut y = margins[1] + (whole - needed) * cell.anchor;
            cell.anchor = 0.0;
            if !below.is_empty() {
                cell.edges.bottom = None;
            }
            let slabs = std::mem::take(&mut cell.slabs);
            cell.after = 0.0;
            // Lines go to the row in which they begin.
            let mut slabs = slabs.into_iter().peekable();
            let mut top = 0.0;
            for (row, index) in std::iter::once(index).chain(below.iter().copied()).enumerate() {
                let is_last = row == below.len();
                let height = rows[start + row].height;
                let cell = &mut rows[start + row].cells[index];
                (cell.fill, cell.anchor) = (fill, 0.0);
                (cell.slabs, cell.after) = (Vec::new(), 0.0);
                if row > 0 {
                    cell.edges.top = None;
                }
                if !is_last {
                    cell.edges.bottom = None;
                }
                let mut from = top + cell.margins[1];
                while let Some(slab) = slabs.next_if(|slab| is_last || y + slab.gap < top + height) {
                    let place = y + slab.gap;
                    y = place + slab.height;
                    cell.slabs.push(Slab { gap: place - from, ..slab });
                    from = y;
                }
                top += height;
            }
        }
    }
}

fn row_slab(parts: &RowParts) -> Slab {
    let mut slab = Slab { height: parts.height, row: Some(Arc::new(parts.clone())), ..Slab::default() };
    let mut lines = Vec::new();
    for cell in &parts.cells {
        let area = [cell.x, 0.0, cell.width, parts.height];
        if let Some(color) = cell.fill {
            slab.items.push(Item::Fill { area, color });
        }
        slab.items.push(Item::Cell { area, paragraph: cell.paragraph, column: cell.column });
        let (right, bottom) = (cell.x + cell.width, parts.height);
        for (edge, from, to) in [
            (cell.edges.top, (cell.x, 0.0), (right, 0.0)),
            (cell.edges.left, (cell.x, 0.0), (cell.x, bottom)),
            (cell.edges.bottom, (cell.x, bottom), (right, bottom)),
            (cell.edges.right, (right, 0.0), (right, bottom)),
        ] {
            slab.items.extend(edge.map(|edge| Item::Edge { from, to, edge }));
        }
        let mut y = cell.margins[1] + (parts.height - cell.needed()).max(0.0) * cell.anchor;
        for own in &cell.slabs {
            y += own.gap;
            lines.extend(own.items.iter().map(|item| item.clone().moved(cell.x + cell.margins[0], y)));
            slab.notes.extend(own.notes.iter().cloned());
            for (laid, paragraph) in &own.floats {
                for (index, (_, drawing)) in laid.paragraph.floats.iter().enumerate() {
                    // Things in a table stay in their cell.
                    let place = drawing.place.as_ref();
                    let inner = cell.width - cell.margins[0] - cell.margins[2];
                    let x = place.map_or(0.0, |p| spot(p.across.at, inner, drawing.width));
                    let down = place.map_or(0.0, |p| spot(p.down.at, own.height, drawing.height));
                    let (x, y) = (cell.x + cell.margins[0] + x, y + down);
                    let (story, paragraph, laid) = (Some(0), *paragraph, laid.clone());
                    lines.push(Item::Float { story, paragraph, laid, index, x, y });
                }
            }
            y += own.height;
        }
    }
    slab.items.extend(lines);
    slab
}

/// Cuts a row so that its first part is no higher than this.
fn split_row(parts: &RowParts, height: f64) -> Option<(RowParts, RowParts)> {
    if parts.stays_whole || parts.is_exact {
        return None;
    }
    let (mut first, mut rest) = (parts.clone(), parts.clone());
    let mut has_rest = false;
    for (cell, more) in first.cells.iter_mut().zip(&mut rest.cells) {
        let mut y = cell.margins[1];
        let fits = cell.slabs.iter().take_while(|slab| {
            y += slab.gap + slab.height;
            y + cell.margins[3] <= height + 0.01
        });
        let count = fits.count();
        if count == 0 && !cell.slabs.is_empty() {
            return None;
        }
        more.slabs = cell.slabs.split_off(count);
        if let Some(slab) = more.slabs.first_mut() {
            slab.gap = 0.0;
            cell.after = 0.0;
            has_rest = true;
        }
        (cell.anchor, more.anchor) = (0.0, 0.0);
    }
    if !has_rest {
        return None;
    }
    let needed = |parts: &RowParts| parts.cells.iter().map(RowCell::needed).fold(1.0, f64::max);
    (first.height, rest.height) = (needed(&first), needed(&rest));
    Some((first, rest))
}

/// The line above notes.
fn separator() -> Slab {
    let edge = Edge { width: 0.5, color: None, kind: EdgeKind::Solid, space: 0.0 };
    Slab { height: 9.0, items: vec![Item::Edge { from: (0.0, 4.0), to: (144.0, 4.0), edge }], keeps_next: true, ..Slab::default() }
}

fn spot(at: At, room: f64, size: f64) -> f64 {
    match at {
        At::Distance(distance) => distance,
        At::Share(share) => (room - size) * share,
    }
}

/// The page and the column that something is placed in.
struct Area<'a> {
    section: &'a Section,
    left: f64,
    width: f64,
}

impl Area<'_> {
    /// The place of a thing whose paragraph begins at this height.
    fn float(&self, laid: &Laid, index: usize, top: f64) -> (f64, f64) {
        let (_, drawing) = &laid.paragraph.floats[index];
        let Some(place) = &drawing.place else { return (self.left, top) };
        let s = self.section;
        let (from, room) = match place.across.from {
            Origin::Page => (0.0, s.width),
            Origin::Margin => (s.left, s.width - s.left - s.right),
            Origin::Text => (self.left, self.width),
        };
        let x = from + spot(place.across.at, room, drawing.width);
        let (from, room) = match place.down.from {
            Origin::Page => (0.0, s.height),
            Origin::Margin => (s.top, s.height - s.top - s.bottom),
            Origin::Text => (top, 0.0),
        };
        (x, from + spot(place.down.at, room, drawing.height))
    }
}

// ---- Pages ----

/// Something that text flows around.
#[derive(Clone, Debug, PartialEq)]
struct Blocker {
    /// The paragraph that it belongs to, and its number there.
    id: (usize, usize),
    /// Left, top, right and bottom, with the space to the text.
    area: [f64; 4],
    wrap: Wrap,
}

/// Where the work can start again, after something was found that changes the lines before it.
#[derive(Clone)]
struct Mark {
    block: usize,
    slab: usize,
    items: usize,
    notes: usize,
    notes_height: f64,
    region: usize,
    y: f64,
    column: usize,
    is_fresh: bool,
}

/// A slab on the current page, to move it when columns are made equally long.
struct Placed {
    items: std::ops::Range<usize>,
    gap: f64,
    height: f64,
    keeps_next: bool,
    x: f64,
    y: f64,
}

struct Builder<'a> {
    sections: &'a [Section],
    margins: &'a [[(f64, f64); 3]],
    blocks: &'a [Block],
    slabs: &'a [Vec<Slab>],
    note_slabs: &'a HashMap<String, Vec<Slab>>,
    looks: &'a Looks,
    pages: Vec<Page>,
    section: usize,
    /// The first page of the section.
    first_page: usize,
    column: usize,
    /// The top of the columns, which is not that of the page if a section begins in the middle.
    top: f64,
    y: f64,
    /// Nothing is in the column yet.
    is_fresh: bool,
    /// The page was begun by a break that somebody made, so the space above the text stays.
    keeps_gap: bool,
    notes: Vec<Slab>,
    notes_height: f64,
    blockers: Vec<Blocker>,
    placed: Vec<Placed>,
    mark: Option<Mark>,
    restarts: usize,
}

impl<'a> Builder<'a> {
    fn new(
        sections: &'a [Section],
        margins: &'a [[(f64, f64); 3]],
        blocks: &'a [Block],
        slabs: &'a [Vec<Slab>],
        note_slabs: &'a HashMap<String, Vec<Slab>>,
        looks: &'a Looks,
    ) -> Builder<'a> {
        Builder {
            sections,
            margins,
            blocks,
            slabs,
            note_slabs,
            looks,
            pages: Vec::new(),
            section: 0,
            first_page: 0,
            column: 0,
            top: 0.0,
            y: 0.0,
            is_fresh: true,
            keeps_gap: true,
            notes: Vec::new(),
            notes_height: 0.0,
            blockers: Vec::new(),
            placed: Vec::new(),
            mark: None,
            restarts: 0,
        }
    }

    fn own(&self) -> &'a Section {
        &self.sections[self.section]
    }

    fn page(&mut self) -> &mut Page {
        self.pages.last_mut().expect("a section begins with a page")
    }

    fn bottom(&self) -> f64 {
        self.pages.last().map_or(0.0, |page| page.bottom) - self.notes_height
    }

    fn new_page(&mut self) {
        self.finish_page();
        let section = self.own();
        let is_first = self.pages.len() == self.first_page;
        let number = match (self.pages.last(), section.first_number.filter(|_| is_first)) {
            (_, Some(number)) => number,
            (Some(last), _) => last.number + 1,
            (None, _) => 1,
        };
        let kind = if is_first && section.has_first {
            1
        } else if self.looks.has_even_pages && number % 2 == 0 {
            2
        } else {
            0
        };
        let (header, footer) = self.margins[self.section][kind];
        let mut top = section.top;
        let mut bottom = section.height - section.bottom;
        if header > 0.0 {
            top = top.max(section.header + header);
        }
        if footer > 0.0 {
            bottom = bottom.min(section.height - section.footer - footer);
        }
        // Something has to fit, however large the margins are.
        let bottom = bottom.max(top + 30.0);
        self.pages.push(Page {
            width: section.width,
            height: section.height,
            items: Vec::new(),
            section: self.section,
            number,
            kind,
            top,
            bottom,
        });
        (self.top, self.y, self.column, self.is_fresh) = (top, top, 0, true);
        self.blockers.clear();
        self.placed.clear();
        self.mark = None;
        self.restarts = 0;
    }

    fn finish_page(&mut self) {
        if self.notes.is_empty() {
            return;
        }
        let left = self.own().columns[0].0;
        let mut y = self.page().bottom - self.notes_height;
        for slab in std::iter::once(separator()).chain(std::mem::take(&mut self.notes)) {
            y += slab.gap;
            let items = slab.items.into_iter().map(|item| item.moved(left, y));
            self.page().items.extend(items);
            y += slab.height;
        }
        self.notes_height = 0.0;
    }

    /// Goes on in the next column, or on the next page.
    fn next_column(&mut self, is_wanted: bool) {
        self.keeps_gap = is_wanted;
        if self.column + 1 < self.own().columns.len() {
            self.column += 1;
            (self.y, self.is_fresh) = (self.top, true);
        } else {
            self.new_page();
        }
    }

    fn begin_section(&mut self, index: usize) {
        let new = &self.sections[index];
        let old = self.pages.last().map(|_| self.own());
        let is_same_paper = old.is_some_and(|old| (old.width, old.height) == (new.width, new.height));
        if new.start == Start::Here && is_same_paper {
            if old.is_some_and(|old| old.columns.len() > 1) {
                self.balance();
            }
            self.section = index;
            // The page keeps its header, so the first one of this section is the next.
            self.first_page = self.pages.len();
            let lowest = self.placed.iter().map(|p| p.y + p.height).fold(self.y, f64::max);
            (self.top, self.y, self.column, self.is_fresh) = (lowest, lowest, 0, lowest <= self.page().top);
            self.placed.clear();
            self.mark = None;
            return;
        }
        // The notes of the page before belong to the section before.
        self.finish_page();
        self.section = index;
        self.first_page = self.pages.len();
        self.keeps_gap = true;
        self.new_page();
        let is_even = self.page().number % 2 == 0;
        if new.start == Start::OddPage && is_even || new.start == Start::EvenPage && !is_even {
            self.new_page();
        }
    }

    fn run(mut self, ends: &[usize]) -> Vec<Page> {
        let mut start = 0;
        for (index, &end) in ends.iter().enumerate() {
            self.begin_section(index);
            self.blocks(start, end);
            start = end;
        }
        self.finish_page();
        self.pages
    }

    fn blocks(&mut self, start: usize, end: usize) {
        let mut block = start;
        let mut at = 0;
        let all = self.slabs;
        // The slabs of this block, if they are not the usual ones any more.
        let mut own: Option<Vec<Slab>> = None;
        while block < end {
            let Some(slab) = own.as_deref().unwrap_or(&all[block]).get(at).cloned() else {
                (block, at, own) = (block + 1, 0, None);
                continue;
            };
            if self.mark.is_none() {
                if own.is_some() {
                    // Only the usual slabs can be found again by their numbers.
                    self.restarts = usize::MAX;
                }
                self.mark = Some(Mark {
                    block,
                    slab: at,
                    items: self.page().items.len(),
                    notes: self.notes.len(),
                    notes_height: self.notes_height,
                    region: self.placed.len(),
                    y: self.y,
                    column: self.column,
                    is_fresh: self.is_fresh,
                });
            }
            if slab.starts_page && at == 0 && !(self.is_fresh && self.column == 0) {
                self.keeps_gap = true;
                self.new_page();
                continue;
            }
            // Things that stand at places of their own come first, as the text flows around them.
            if at == 0 && own.is_none() && slab.row.is_none() {
                let gap = self.gap(&slab);
                if !self.fits_group(block, at, &own) && !self.is_fresh {
                    self.next_column(false);
                    continue;
                }
                let top = self.y + gap;
                if !slab.floats.is_empty() && self.place_floats(&slab, top) {
                    // Something reaches into the text above, which has to be set again.
                    let mark = self.mark.clone().expect("was set above");
                    self.restarts += 1;
                    self.page().items.truncate(mark.items);
                    self.notes.truncate(mark.notes);
                    self.notes_height = mark.notes_height;
                    self.placed.truncate(mark.region);
                    (self.y, self.column, self.is_fresh) = (mark.y, mark.column, mark.is_fresh);
                    (block, at, own) = (mark.block, mark.slab, None);
                    continue;
                }
                own = self.flow_around(block, top);
                if own.is_some() {
                    continue;
                }
            }
            if self.fits_group(block, at, &own) || self.is_fresh && self.fits(&slab) {
                self.place(&slab);
                at += 1;
                if slab.ends_page {
                    let is_last = at >= own.as_ref().unwrap_or(&all[block]).len() && block + 1 >= end;
                    if !is_last {
                        self.next_column(true);
                    }
                }
                continue;
            }
            // A row that is too high goes on on the next page.
            let free = self.bottom() - self.y - self.gap(&slab);
            let parts = slab.row.as_ref().and_then(|row| split_row(row, free));
            if let Some((first, rest)) = parts {
                let part = |parts: &RowParts| Slab { heads: slab.heads.clone(), gap: 0.0, ..row_slab(parts) };
                let mut first = part(&first);
                first.gap = slab.gap;
                self.place(&first);
                let mut slabs = own.take().unwrap_or_else(|| all[block].clone());
                slabs[at] = Slab { keeps_next: slab.keeps_next, ..part(&rest) };
                own = Some(slabs);
                self.next_column(false);
                self.repeat_heads(&slab);
                continue;
            }
            if self.is_fresh {
                // It never fits, so it has to reach over the end.
                self.place(&slab);
                at += 1;
                if at < own.as_ref().unwrap_or(&all[block]).len() || block + 1 < end {
                    self.next_column(false);
                }
                continue;
            }
            self.next_column(false);
            self.repeat_heads(&slab);
        }
    }

    /// The space above a slab, which depends on where it is.
    fn gap(&self, slab: &Slab) -> f64 {
        match (self.is_fresh, self.keeps_gap) {
            (false, _) => slab.gap,
            (true, true) => slab.own_gap,
            (true, false) => 0.0,
        }
    }

    fn notes_of(&self, slab: &Slab) -> f64 {
        let notes = slab.notes.iter().filter_map(|id| self.note_slabs.get(id)).flatten();
        let height: f64 = notes.map(|slab| slab.gap + slab.height).sum();
        // The line above the notes takes some room as well.
        if height > 0.0 && self.notes.is_empty() { height + separator().height } else { height }
    }

    fn fits(&self, slab: &Slab) -> bool {
        self.y + self.gap(slab) + slab.height + self.notes_of(slab) <= self.bottom() + 0.01
    }

    /// Whether a slab fits together with those that must stay with it.
    fn fits_group(&self, mut block: usize, mut at: usize, own: &Option<Vec<Slab>>) -> bool {
        let start = block;
        let mut height = 0.0;
        let mut notes = 0.0;
        let mut is_first = true;
        let most = self.bottom() - self.y;
        loop {
            let slabs = if block == start { own.as_ref().unwrap_or(&self.slabs[block]) } else { &self.slabs[block] };
            let Some(slab) = slabs.get(at) else {
                (block, at) = (block + 1, 0);
                if block >= self.blocks.len() {
                    return true;
                }
                continue;
            };
            if slab.starts_page && !is_first {
                return true;
            }
            height += if is_first { self.gap(slab) } else { slab.gap } + slab.height;
            notes += self.notes_of(slab);
            is_first = false;
            if height + notes > most + 0.01 {
                return false;
            }
            if !slab.keeps_next {
                return true;
            }
            at += 1;
        }
    }

    fn place(&mut self, slab: &Slab) {
        let gap = self.gap(slab);
        let y = self.y + gap;
        let x = self.own().columns[self.column].0;
        let start = self.page().items.len();
        let is_fresh = self.is_fresh;
        let items = slab.items.iter().cloned().map(|item| match item {
            // Boxes do not reach over the top of the page.
            Item::Fill { area: [ax, ay, w, h], color } if is_fresh && ay < 0.0 => {
                Item::Fill { area: [ax + x, y, w, h + ay], color }
            }
            Item::Edge { from, to, edge } if is_fresh && from.1 < 0.0 => {
                Item::Edge { from: (from.0 + x, y), to: (to.0 + x, to.1 + y), edge }
            }
            item => item.moved(x, y),
        });
        let items: Vec<Item> = items.collect();
        self.page().items.extend(items);
        let end = self.page().items.len();
        self.placed.push(Placed { items: start..end, gap, height: slab.height, keeps_next: slab.keeps_next, x, y });
        for id in &slab.notes {
            let more = self.notes_height;
            if let Some(slabs) = self.note_slabs.get(id) {
                self.notes_height += slabs.iter().map(|slab| slab.gap + slab.height).sum::<f64>();
                if more == 0.0 {
                    self.notes_height += separator().height;
                }
                self.notes.extend(slabs.iter().cloned());
            }
        }
        self.y = y + slab.height;
        self.is_fresh = false;
    }

    fn repeat_heads(&mut self, slab: &Slab) {
        let Some(heads) = &slab.heads else { return };
        let height: f64 = heads.iter().map(|head| head.height).sum();
        // They must leave some room for the rest.
        if self.is_fresh && height < (self.bottom() - self.y) * 0.6 {
            heads.iter().for_each(|head| self.place(head));
            // What comes next has to stay here, even if it does not fit, as every page begins like this.
            self.is_fresh = true;
        }
    }

    /// Places the things of a paragraph. Returns whether one of them reaches into the text above.
    fn place_floats(&mut self, slab: &Slab, top: f64) -> bool {
        let section = self.own();
        let (left, width) = section.columns[self.column];
        let mut reaches_up = false;
        for (laid, number) in &slab.floats {
            for index in 0..laid.paragraph.floats.len() {
                let drawing = &laid.paragraph.floats[index].1;
                let (x, y) = Area { section, left, width }.float(laid, index, top);
                let (story, paragraph) = (Some(0), *number);
                self.page().items.push(Item::Float { story, paragraph, laid: laid.clone(), index, x, y });
                let Some(place) = drawing.place.as_ref().filter(|place| place.wrap != Wrap::None) else { continue };
                let id = (*number, index);
                let [l, t, r, b] = place.room;
                let area = [x - l, y - t, x + drawing.width + r, y + drawing.height + b];
                if let Some(known) = self.blockers.iter_mut().find(|known| known.id == id) {
                    known.area = area;
                    continue;
                }
                self.blockers.push(Blocker { id, area, wrap: place.wrap });
                let from = self.mark.as_ref().map_or(top, |mark| mark.y);
                let is_above = area[1] < top - 1.0 && area[3] > from && !self.placed.is_empty();
                reaches_up |= is_above && self.restarts < 4;
            }
        }
        reaches_up
    }

    /// Sets a paragraph again if there is something in its way.
    fn flow_around(&mut self, block: usize, top: f64) -> Option<Vec<Slab>> {
        if self.blockers.is_empty() {
            return None;
        }
        let (left, width) = self.own().columns[self.column];
        let blockers: Vec<Blocker> =
            self.blockers.iter().filter(|b| b.area[2] > left && b.area[0] < left + width && b.area[3] > top).cloned().collect();
        let index = match &self.blocks[block] {
            Block::Paragraph { laid, index } => {
                let height = laid.text.height();
                if !blockers.iter().any(|b| b.area[1] < top + height && b.area[3] > top) {
                    return None;
                }
                let free = |line: f64, height: f64| free_part(&blockers, top + line, height, left, width);
                let rules = Rules {
                    paper: laid.paragraph.format.fill.unwrap_or(Color::WHITE),
                    ..rules(self.own(), self.looks)
                };
                let text = TextLayout::new(&laid.paragraph, width, &rules, Some(&free));
                let boxes = laid.boxes.iter().map(|own| TextBox { words: own.words.clone(), ..*own }).collect();
                let new = Laid { paragraph: laid.paragraph.clone(), text, width, boxes, words: laid.words };
                (*index, Arc::new(new))
            }
            _ => {
                // Tables begin below.
                let lowest = blockers.iter().filter(|b| b.area[1] < top + 20.0).map(|b| b.area[3]).fold(top, f64::max);
                if lowest > self.y {
                    self.y = lowest;
                }
                return None;
            }
        };
        let (number, laid) = index;
        let before = block.checked_sub(1).and_then(|i| self.blocks[i].format());
        let next = self.blocks.get(block + 1);
        Some(paragraph_slabs(number, &laid, before, next.and_then(Block::format), next.is_some(), Some(0), self.looks))
    }

    /// Makes the columns of a section equally long.
    fn balance(&mut self) {
        let columns = &self.own().columns;
        let whole: f64 = self.placed.iter().map(|p| p.gap + p.height).sum();
        let mut limit = whole / columns.len() as f64;
        let arrange = |limit: f64| -> Option<Vec<(usize, f64)>> {
            let (mut column, mut y) = (0, 0.0);
            let mut places = Vec::new();
            for (index, own) in self.placed.iter().enumerate() {
                let mut needed = own.height;
                for next in self.placed[index..].windows(2).take_while(|pair| pair[0].keeps_next) {
                    needed += next[1].gap + next[1].height;
                }
                let mut gap = if y == 0.0 { 0.0 } else { own.gap };
                if y > 0.0 && y + gap + needed > limit {
                    (column, y, gap) = (column + 1, 0.0, 0.0);
                    if column >= columns.len() {
                        return None;
                    }
                }
                places.push((column, y + gap));
                y += gap + own.height;
            }
            Some(places)
        };
        let places = loop {
            match arrange(limit) {
                Some(places) => break places,
                None if limit > whole => return,
                None => limit += 2.0,
            }
        };
        let moves: Vec<(std::ops::Range<usize>, f64, f64)> = self
            .placed
            .iter()
            .zip(&places)
            .map(|(own, (column, y))| (own.items.clone(), columns[*column].0 - own.x, self.top + y - own.y))
            .collect();
        for (own, (column, y)) in self.placed.iter_mut().zip(&places) {
            (own.x, own.y) = (columns[*column].0, self.top + y);
        }
        for (range, dx, dy) in moves {
            for item in &mut self.page().items[range] {
                *item = item.clone().moved(dx, dy);
            }
        }
        self.y = self.placed.iter().map(|p| p.y + p.height).fold(self.top, f64::max);
    }
}

/// The largest part of a line that nothing stands in, seen from the left side of the column.
fn free_part(blockers: &[Blocker], top: f64, height: f64, left: f64, width: f64) -> Option<(f64, f64)> {
    let mut parts = vec![(left, left + width)];
    for blocker in blockers.iter().filter(|b| b.area[1] < top + height && b.area[3] > top + 0.01) {
        if blocker.wrap == Wrap::AboveAndBelow {
            return None;
        }
        let [from, _, to, _] = blocker.area;
        parts = parts.into_iter().flat_map(|(a, b)| [(a, b.min(from)), (a.max(to), b)]).filter(|(a, b)| b > a).collect();
    }
    let widest = parts.into_iter().max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))?;
    Some((widest.0 - left, widest.1 - widest.0))
}
