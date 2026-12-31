//! The open document, with what is selected and where the cursor is. Everything the window can do
//! with a document goes through here, and can be undone.

use crate::colors::Color;
use crate::doc::{Doc, History, Step as Saved, Story};
use crate::drawing::{self, Drawing};
use crate::edit::{PageChange, TableChange};
use crate::flow::{self, Spot};
use crate::images::Import;
use crate::inline::{COLUMN_END, PAGE_END, THING};
use crate::package::{Package, Problem};
use crate::pages::{Item, Laid, LineItem, Pages, Setter};
use crate::styles::{Format, Kind, Style, Underline};
use crate::text::Step;
use crate::typing::{self, Copied, LetterChange, ParagraphChange};
use crate::words::{Section, Shown};
use crate::xml::Element;
use crate::{fonts, lists, table};
use std::path::PathBuf;
use std::sync::Arc;

/// What people type as an address, in a way that a browser understands.
fn web_address(text: &str) -> Option<String> {
    let text = text.trim().replace(' ', "%20");
    let is_whole = text.contains("://") || ["mailto:", "tel:", "#"].iter().any(|start| text.starts_with(start));
    match text.as_str() {
        "" => None,
        _ if is_whole => Some(text),
        _ if text.contains('@') && !text.contains('/') => Some(format!("mailto:{text}")),
        _ => Some(format!("https://{text}")),
    }
}

/// Where the cursor is, and what is selected.
#[derive(Clone, Debug, PartialEq)]
pub struct Typing {
    pub story: Story,
    /// Headers and footers are on many pages. This is the one that somebody works on.
    pub page: usize,
    pub cursor: Spot,
    /// The other end of the selection. The same as the cursor if nothing is selected.
    pub anchor: Spot,
    /// Letters of an input method that are not final yet.
    pub composing: Option<(Spot, Spot)>,
    /// What the next letters will look like, chosen before typing them.
    next: Vec<LetterChange>,
    /// The cursor goes up and down along this line, also over shorter lines.
    column: Option<f64>,
}

impl Default for Typing {
    fn default() -> Typing {
        let start = Spot::default();
        Typing { story: Story::Body, page: 0, cursor: start, anchor: start, composing: None, next: Vec::new(), column: None }
    }
}

impl Typing {
    /// The selected part, from start to end.
    pub fn range(&self) -> (Spot, Spot) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    pub fn is_selecting(&self) -> bool {
        self.cursor != self.anchor
    }
}

/// The cursor on its page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caret {
    pub page: usize,
    pub x: f64,
    pub top: f64,
    pub height: f64,
}

/// A picture or another drawing on a page.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub page: usize,
    /// Left, top, width and height.
    pub area: [f64; 4],
    pub story: Story,
    pub spot: Spot,
    pub drawing: Drawing,
}

/// How the text at the cursor looks.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub style: Style,
    pub format: Format,
    /// The name of its look inside of the file, such as `heading 1`.
    pub name: String,
    /// Whether it is in a list, and whether this has numbers.
    pub list: Option<bool>,
    /// The letters are Chinese, Japanese or Korean, which have a font of their own.
    pub is_asian: bool,
}

/// A place that was found.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub story: Story,
    pub from: Spot,
    pub to: Spot,
}

/// Text that was copied, and the document that it is from.
#[derive(Clone)]
pub struct Clip {
    doc: Doc,
    story: Story,
    copied: Copied,
    /// What other programs get.
    pub text: String,
}

/// The table around the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct TableInfo {
    pub rows: usize,
    pub columns: usize,
    pub look: Option<String>,
    pub fill: Option<Color>,
}

/// Changes of another kind begin a new row, so that they are undone on their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Typing,
    Letters,
    Paragraphs,
    Other,
}

pub struct Document {
    pub doc: Doc,
    /// Where it is saved. `None` for new and converted documents.
    pub path: Option<PathBuf>,
    /// The file name without its ending.
    pub name: String,
    saved: Doc,
    is_changed: bool,
    history: History,
    /// The state before a row of small changes, which become one undo step.
    before: Option<Saved>,
    /// What the changes in this row are about.
    row: Row,
    typing: Typing,
    setter: Setter,
    pages: Pages,
    /// Another one whenever the text has changed.
    version: u64,
    /// The cursor has moved, so the window should show it.
    has_moved: bool,
}

impl Document {
    pub fn new(doc: Doc, path: Option<PathBuf>, name: String) -> Document {
        let mut document = Document {
            saved: doc.clone(),
            doc,
            path,
            name,
            is_changed: false,
            history: History::default(),
            before: None,
            row: Row::Other,
            typing: Typing::default(),
            setter: Setter::default(),
            pages: Pages::default(),
            version: 0,
            has_moved: false,
        };
        document.refresh();
        document
    }

    pub fn open(bytes: &[u8], path: Option<PathBuf>, name: String) -> Result<Document, Problem> {
        Ok(Document::new(Doc::new(Package::read(bytes)?)?, path, name))
    }

    pub fn pages(&self) -> &Pages {
        &self.pages
    }

    pub fn typing(&self) -> &Typing {
        &self.typing
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Whether the cursor has moved since the last call.
    pub fn take_moved(&mut self) -> bool {
        std::mem::take(&mut self.has_moved)
    }

    pub fn is_changed(&self) -> bool {
        self.is_changed
    }

    /// Call when this version is in the file.
    pub fn mark_saved(&mut self, saved: Doc) {
        self.saved = saved;
        self.is_changed = self.doc != self.saved;
    }

    /// Call after anything has changed what is shown.
    fn refresh(&mut self) {
        self.pages = self.setter.set(&self.doc, Some(&self.pages));
        self.version += 1;
        if self.doc.story(&self.typing.story).is_none() {
            self.typing = Typing::default();
        }
        let (cursor, anchor) = (self.clamped(self.typing.cursor), self.clamped(self.typing.anchor));
        (self.typing.cursor, self.typing.anchor) = (cursor, anchor);
    }

    /// The same place, or the closest one that is there.
    fn clamped(&self, spot: Spot) -> Spot {
        let last = self.count().max(1) - 1;
        if spot.paragraph > last {
            return Spot::new(last, self.length(last));
        }
        Spot::new(spot.paragraph, spot.at.min(self.length(spot.paragraph)))
    }

    // ---- Changes and undo ----

    /// Makes a change that can be undone.
    pub fn edit<T>(&mut self, change: impl FnOnce(&mut Doc) -> T) -> T {
        self.finish_change();
        let result = self.change(change);
        self.finish_change();
        result
    }

    /// Makes one of a row of changes, such as moving a slider or typing. They become one undo step
    /// when [`Self::finish_change`] is called.
    pub fn change<T>(&mut self, change: impl FnOnce(&mut Doc) -> T) -> T {
        let before = (self.doc.clone(), self.typing.clone());
        let result = change(&mut self.doc);
        self.before.get_or_insert(before);
        self.refresh();
        result
    }

    fn begin(&mut self, row: Row) {
        if self.row != row {
            self.finish_change();
            self.row = row;
        }
    }

    /// The same, but always starting from the state before the row. This way, dragging something
    /// back undoes the whole drag.
    pub fn drag<T>(&mut self, change: impl FnOnce(&mut Doc) -> T) -> T {
        if let Some((doc, _)) = &self.before {
            self.doc = doc.clone();
        }
        self.change(change)
    }

    /// Goes back to the state before a row of changes.
    pub fn cancel_change(&mut self) {
        if let Some((doc, typing)) = self.before.take() {
            (self.doc, self.typing) = (doc, typing);
            self.refresh();
        }
    }

    pub fn finish_change(&mut self) {
        self.row = Row::Other;
        if let Some(before) = self.before.take()
            && before.0 != self.doc
        {
            self.history.record(before);
            self.is_changed = self.doc != self.saved;
        }
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo() || self.before.as_ref().is_some_and(|before| before.0 != self.doc)
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo(&mut self) {
        self.finish_change();
        let before = self.history.undo((self.doc.clone(), self.typing.clone()));
        self.go_back(before);
    }

    pub fn redo(&mut self) {
        self.finish_change();
        let after = self.history.redo((self.doc.clone(), self.typing.clone()));
        self.go_back(after);
    }

    fn go_back(&mut self, step: Option<Saved>) {
        let Some((doc, typing)) = step else { return };
        (self.doc, self.typing) = (doc, typing);
        self.typing.composing = None;
        self.is_changed = self.doc != self.saved;
        self.has_moved = true;
        self.refresh();
    }

    // ---- Where things are ----

    /// The lines of a paragraph in the text with the cursor, with their pages.
    fn lines(&self, paragraph: usize) -> Vec<(usize, &LineItem)> {
        let Some(story) = self.pages.story(&self.typing.story) else { return Vec::new() };
        let lines = self.pages.lines_of(story, paragraph, self.typing.page);
        if !lines.is_empty() || self.typing.story == Story::Body {
            return lines;
        }
        // The page with the note, or another one with this header.
        let has_it = |page: usize| !self.pages.lines_of(story, paragraph, page).is_empty();
        let page = (0..self.pages.pages.len()).find(|page| has_it(*page));
        page.map_or(Vec::new(), |page| self.pages.lines_of(story, paragraph, page))
    }

    fn laid(&self, paragraph: usize) -> Option<Arc<Laid>> {
        self.lines(paragraph).first().map(|(_, line)| line.laid.clone())
    }

    /// The number of paragraphs in the text with the cursor.
    fn count(&self) -> usize {
        match self.typing.story {
            Story::Body => self.pages.paragraphs.len(),
            _ => self.body().map_or(0, flow::count),
        }
    }

    fn body(&self) -> Option<&Element> {
        self.doc.story(&self.typing.story)
    }

    fn length(&self, paragraph: usize) -> usize {
        match (&self.typing.story, self.pages.paragraphs.get(paragraph)) {
            (Story::Body, Some(laid)) => laid.text.length(),
            _ => self.body().map_or(0, |body| typing::length_of(body, paragraph)),
        }
    }

    pub fn caret(&self) -> Option<Caret> {
        self.caret_at(self.typing.cursor)
    }

    fn caret_at(&self, spot: Spot) -> Option<Caret> {
        let lines = self.lines(spot.paragraph);
        let caret = lines.first()?.1.laid.text.caret(spot.at);
        let (page, line) = lines.iter().find(|(_, line)| line.line == caret.line).or(lines.last())?;
        let own = line.laid.text.lines.get(line.line)?;
        // Not higher than a line that cuts off its letters.
        let height = (caret.above + caret.below).min(own.height.max(4.0));
        Some(Caret { page: *page, x: line.x + caret.x, top: line.y + own.baseline + caret.below - height, height })
    }

    /// The parts of a page that text covers, from one place to another.
    pub fn areas(&self, page: usize, story: &Story, from: Spot, to: Spot) -> Vec<[f64; 4]> {
        let (Some(story), Some(page)) = (self.pages.story(story), self.pages.pages.get(page)) else { return Vec::new() };
        let mut areas = Vec::new();
        // The selected parts of the lines of the last paragraph, by its number.
        let mut known = None;
        for line in page.lines().filter(|line| line.story == Some(story)) {
            let paragraph = line.paragraph;
            if !(from.paragraph..=to.paragraph).contains(&paragraph) {
                continue;
            }
            let text = &line.laid.text;
            if known.as_ref().is_none_or(|(known, _): &(usize, Vec<_>)| *known != paragraph) {
                let start = if paragraph == from.paragraph { from.at } else { 0 };
                let end = if paragraph == to.paragraph { to.at } else { text.length() };
                known = Some((paragraph, if start < end { text.areas(start, end) } else { Vec::new() }));
            }
            let height = text.lines[line.line].height;
            for (_, left, right) in known.iter().flat_map(|k| &k.1).filter(|area| area.0 == line.line) {
                areas.push([line.x + left, line.y, right - left, height]);
            }
            // The end of a paragraph is something that can be selected as well.
            if paragraph < to.paragraph && line.line + 1 == text.lines.len() {
                areas.push([line.x + text.caret(text.length()).x, line.y, 4.0, height]);
            }
        }
        areas
    }

    /// The selected parts of a page.
    pub fn selection(&self, page: usize) -> Vec<[f64; 4]> {
        let typing = &self.typing;
        if !typing.is_selecting() || matches!(typing.story, Story::Margin(_)) && page != typing.page {
            return Vec::new();
        }
        let (from, to) = typing.range();
        self.areas(page, &typing.story, from, to)
    }

    /// Whether a place on a page is above or below the text.
    pub fn is_in_margin(&self, page: usize, y: f64) -> bool {
        self.pages.pages.get(page).is_some_and(|page| y < page.top || y > page.bottom)
    }

    /// Whether a click at this height goes to the header and footer, and not to the text.
    fn goes_to_margin(&self, page: usize, y: f64) -> bool {
        matches!(self.typing.story, Story::Margin(_)) && self.is_in_margin(page, y)
    }

    /// The place in a text that is closest to a point on a page.
    fn hit(&self, page: usize, (x, y): (f64, f64), allows: impl Fn(&Story) -> bool) -> Option<(Story, Spot)> {
        let own = self.pages.pages.get(page)?;
        let is_inside = |[left, top, w, h]: [f64; 4]| (left..=left + w).contains(&x) && (top..=top + h).contains(&y);
        // Inside of a table, only its own cell counts.
        let cells = own.items.iter().filter_map(|item| match item {
            Item::Cell { area, .. } if is_inside(*area) => Some(*area),
            _ => None,
        });
        let cell = cells.min_by(|a, b| (a[2] * a[3]).total_cmp(&(b[2] * b[3])));
        let is_near = |line: &&LineItem| {
            let story = line.story.and_then(|story| self.pages.stories.get(story));
            story.is_some_and(&allows)
        };
        let in_cell = |line: &LineItem| {
            cell.is_none_or(|[left, top, w, h]| {
                (left - 0.1..left + w).contains(&line.x) && (top - 0.1..top + h).contains(&line.y)
            })
        };
        let distance = |line: &LineItem| {
            let height = line.laid.text.lines[line.line].height;
            let outside = |value: f64, start: f64, end: f64| (start - value).max(value - end).max(0.0);
            let (dx, dy) = (outside(x, line.x, line.x + line.laid.width), outside(y, line.y, line.y + height));
            let is_elsewhere = if in_cell(line) { 0.0 } else { 1e9 };
            dx * dx + dy * dy + is_elsewhere
        };
        let line = own.lines().filter(is_near).min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
        let story = self.pages.stories.get(line.story?)?.clone();
        Some((story, Spot::new(line.paragraph, line.laid.text.hit(line.line, x - line.x))))
    }

    /// All pictures and other drawings of a page, with those in front last.
    fn drawings(&self, page: usize) -> Vec<Picked> {
        let Some(own) = self.pages.pages.get(page) else { return Vec::new() };
        let mut found = [Vec::new(), Vec::new(), Vec::new()];
        let story = |index: Option<usize>| index.and_then(|index| self.pages.stories.get(index)).cloned();
        for item in &own.items {
            match item {
                Item::Float { story: Some(index), paragraph, laid, index: number, x, y } => {
                    let (at, drawing) = &laid.paragraph.floats[*number];
                    let Some(story) = story(Some(*index)) else { continue };
                    let is_behind = drawing.place.as_ref().is_some_and(|place| place.is_behind);
                    let area = [*x, *y, drawing.width, drawing.height];
                    let picked = Picked { page, area, story, spot: Spot::new(*paragraph, *at), drawing: drawing.clone() };
                    found[if is_behind { 0 } else { 2 }].push(picked);
                }
                Item::Line(line) => {
                    let things = line.laid.text.things(line.line);
                    let Some(story) = story(line.story).filter(|_| !things.is_empty()) else { continue };
                    for (number, x) in things {
                        let drawing = &line.laid.paragraph.things[number];
                        let mut at = 0;
                        for run in line.laid.paragraph.runs.iter().take_while(|run| run.shown != Shown::Thing(number)) {
                            at += run.typed.len();
                        }
                        let top = line.y + line.laid.text.lines[line.line].baseline - drawing.height;
                        let area = [line.x + x, top, drawing.width, drawing.height];
                        let spot = Spot::new(line.paragraph, at);
                        found[1].push(Picked { page, area, story: story.clone(), spot, drawing: drawing.clone() });
                    }
                }
                _ => {}
            }
        }
        found.concat()
    }

    /// The drawing at a point of a page.
    pub fn drawing_at(&self, page: usize, (x, y): (f64, f64)) -> Option<Picked> {
        let in_margin = self.goes_to_margin(page, y);
        let is_it = |picked: &Picked| {
            let [left, top, w, h] = picked.area;
            let is_inside = (left..=left + w).contains(&x) && (top..=top + h).contains(&y);
            is_inside && matches!(picked.story, Story::Margin(_)) == in_margin
        };
        self.drawings(page).into_iter().rev().find(is_it)
    }

    /// The selected drawing, if there is nothing else selected.
    pub fn picked(&self) -> Option<Picked> {
        let (from, to) = self.typing.range();
        if from.paragraph != to.paragraph || to.at - from.at != THING.len_utf8() {
            return None;
        }
        let first = self.lines(from.paragraph).first()?.0;
        let last = (first + 2).min(self.pages.pages.len());
        let is_it = |picked: &Picked| picked.spot == from && picked.story == self.typing.story;
        (first..last).find_map(|page| self.drawings(page).into_iter().find(is_it))
    }

    // ---- The cursor ----

    fn set_cursor(&mut self, spot: Spot, keeps_anchor: bool) {
        // What was typed before is a change of its own.
        if self.typing.cursor != spot {
            self.finish_change();
            self.typing.next.clear();
        }
        self.typing.cursor = spot;
        self.typing.column = None;
        self.has_moved = true;
        if !keeps_anchor {
            self.typing.anchor = spot;
        }
    }

    /// Goes to another text, such as a header.
    fn enter(&mut self, story: Story, page: usize) {
        if self.typing.story != story {
            self.finish_change();
            self.typing = Typing { story, ..Typing::default() };
        }
        self.typing.page = page;
    }

    /// Puts the cursor to a point of a page, or moves only the end of the selection there.
    pub fn click(&mut self, page: usize, point: (f64, f64), keeps_anchor: bool) {
        let in_margin = self.goes_to_margin(page, point.1);
        let old = self.typing.story.clone();
        let found = self.hit(page, point, |story| match keeps_anchor {
            true => *story == old,
            false => matches!(story, Story::Margin(_)) == in_margin,
        });
        if let Some((story, spot)) = found {
            if !keeps_anchor {
                self.enter(story, page);
            }
            self.set_cursor(spot, keeps_anchor);
        }
    }

    pub fn pick(&mut self, picked: &Picked) {
        self.enter(picked.story.clone(), picked.page);
        self.set_cursor(Spot::new(picked.spot.paragraph, picked.spot.at + THING.len_utf8()), false);
        self.typing.anchor = picked.spot;
        self.has_moved = false;
    }

    /// Whether there is nothing in the document yet.
    pub fn is_blank(&self) -> bool {
        self.pages.paragraphs.len() == 1 && self.length(0) == 0 && self.typing.story == Story::Body
    }

    /// The place in the text with the cursor that is closest to a point of a page.
    pub fn place_at(&self, page: usize, point: (f64, f64)) -> Option<(Spot, Caret)> {
        let (_, spot) = self.hit(page, point, |story| *story == self.typing.story)?;
        Some((spot, self.caret_at(spot)?))
    }

    /// Takes what is selected to another place of the same text.
    pub fn move_selection(&mut self, to: Spot) {
        let (from, end) = self.typing.range();
        let Some(clip) = self.copy().filter(|_| from.paragraph == end.paragraph && !(from..=end).contains(&to)) else { return };
        let story = self.typing.story.clone();
        let spot = self.edit(|doc| {
            doc.story_mut(&story).map(|body| typing::remove(body, from, end));
            let is_behind = to.paragraph == end.paragraph && to > end;
            let to = Spot::new(to.paragraph, if is_behind { to.at - (end.at - from.at) } else { to.at });
            doc.paste(&story, to, &clip.doc, &clip.story, &clip.copied)
        });
        self.set_cursor(spot, false);
        self.typing.anchor = Spot::new(spot.paragraph, spot.at.saturating_sub(end.at - from.at));
    }

    pub fn select_word(&mut self) {
        let Some(laid) = self.laid(self.typing.cursor.paragraph) else { return };
        let paragraph = self.typing.cursor.paragraph;
        let (from, to) = laid.text.word(self.typing.cursor.at);
        self.typing.anchor = Spot::new(paragraph, from);
        self.typing.cursor = Spot::new(paragraph, to);
    }

    /// Selects the paragraph with the cursor.
    pub fn select_paragraph(&mut self) {
        let paragraph = self.typing.cursor.paragraph;
        self.typing.anchor = Spot::new(paragraph, 0);
        self.typing.cursor = Spot::new(paragraph, self.length(paragraph));
    }

    pub fn select_all(&mut self) {
        let last = self.count().max(1) - 1;
        self.set_cursor(Spot::new(last, self.length(last)), false);
        self.typing.anchor = Spot::default();
        self.has_moved = false;
    }

    /// Selects something that was found.
    pub fn select(&mut self, found: &Found) {
        let page = match found.story {
            Story::Body => self.pages.page_of(found.from.paragraph),
            _ => self.typing.page,
        };
        self.enter(found.story.clone(), page);
        self.set_cursor(found.to, false);
        self.typing.anchor = found.from;
    }

    /// Puts the cursor to the start of a paragraph in the body, such as a heading.
    pub fn go_to(&mut self, paragraph: usize) {
        self.enter(Story::Body, self.pages.page_of(paragraph));
        self.set_cursor(Spot::new(paragraph, 0), false);
        self.has_moved = true;
    }

    /// Goes to a place that has a name, which links can lead to.
    pub fn go_to_place(&mut self, name: &str) -> bool {
        let paragraph = self.pages.places.get(name).copied();
        paragraph.into_iter().for_each(|paragraph| self.go_to(paragraph));
        paragraph.is_some()
    }

    /// The next paragraph in a direction that can be seen. Cells that belong to others are hidden.
    fn neighbor(&self, paragraph: usize, is_back: bool) -> Option<usize> {
        let count = self.count();
        let mut next = paragraph;
        loop {
            next = if is_back { next.checked_sub(1)? } else { next + 1 };
            if next >= count {
                return None;
            }
            if !self.lines(next).is_empty() {
                return Some(next);
            }
        }
    }

    fn next_spot(&self, spot: Spot, step: Step) -> Spot {
        let Some(laid) = self.laid(spot.paragraph) else { return spot };
        if let Some(at) = laid.text.step(spot.at, step) {
            return Spot::new(spot.paragraph, at);
        }
        let next = match step {
            Step::Left | Step::WordLeft => self.neighbor(spot.paragraph, true).map(|p| Spot::new(p, self.length(p))),
            Step::Right | Step::WordRight => self.neighbor(spot.paragraph, false).map(|p| Spot::new(p, 0)),
            _ => None,
        };
        next.unwrap_or(spot)
    }

    pub fn step(&mut self, step: Step, keeps_anchor: bool) {
        let (from, to) = self.typing.range();
        // Without Shift, the arrows go to the ends of what is selected.
        let is_leaving = self.typing.is_selecting() && !keeps_anchor;
        // The arrows follow what one sees.
        let cursor = self.typing.cursor;
        let step = match step {
            _ if !self.laid(cursor.paragraph).is_some_and(|laid| laid.paragraph.format.is_rtl) => step,
            Step::Left => Step::Right,
            Step::Right => Step::Left,
            Step::WordLeft => Step::WordRight,
            Step::WordRight => Step::WordLeft,
            step => step,
        };
        let spot = match step {
            Step::Left if is_leaving => from,
            Step::Right if is_leaving => to,
            _ => self.next_spot(cursor, step),
        };
        self.set_cursor(spot, keeps_anchor);
    }

    /// Goes to the start or the end of the whole text.
    pub fn go_to_end(&mut self, is_start: bool, keeps_anchor: bool) {
        let last = self.count().max(1) - 1;
        let spot = if is_start { Spot::default() } else { Spot::new(last, self.length(last)) };
        self.set_cursor(spot, keeps_anchor);
    }

    /// Goes some lines up or down.
    pub fn go_down(&mut self, lines: i32, keeps_anchor: bool) {
        let mut spot = self.typing.cursor;
        let Some(caret) = self.caret_at(spot) else { return };
        let x = self.typing.column.unwrap_or(caret.x);
        for _ in 0..lines.unsigned_abs() {
            match self.line_beyond(spot, x, lines < 0) {
                Some(next) if next != spot => spot = next,
                _ => {
                    let end = self.count().max(1) - 1;
                    if lines < 0 && spot.paragraph == 0 {
                        spot = Spot::default();
                    } else if lines > 0 && spot.paragraph == end {
                        spot = Spot::new(end, self.length(end));
                    }
                    break;
                }
            }
        }
        self.set_cursor(spot, keeps_anchor);
        self.typing.column = Some(x);
    }

    /// The place above or below another one.
    fn line_beyond(&self, spot: Spot, x: f64, is_up: bool) -> Option<Spot> {
        let lines = self.lines(spot.paragraph);
        let own = lines.first()?.1.laid.text.caret(spot.at).line;
        let index = lines.iter().position(|(_, line)| line.line == own)?;
        let on_line = |line: &LineItem| Spot::new(line.paragraph, line.laid.text.hit(line.line, x - line.x));
        let next = if is_up { index.checked_sub(1) } else { Some(index + 1) };
        if let Some((_, line)) = next.and_then(|next| lines.get(next)) {
            return Some(on_line(line));
        }
        let body = self.body()?;
        let is_in_table = |paragraph: usize| flow::path(body, paragraph).is_some_and(|way| way.len() > 1);
        let neighbor = self.neighbor(spot.paragraph, is_up);
        if let Some(next) = neighbor
            && !is_in_table(spot.paragraph)
            && !is_in_table(next)
        {
            let lines = self.lines(next);
            return (if is_up { lines.last() } else { lines.first() }).map(|(_, line)| on_line(line));
        }
        // Around tables, the closest line in this direction counts.
        let (page, line) = lines[index];
        let story = line.story;
        let end = line.y + line.laid.text.lines[line.line].height;
        let far = |other: &LineItem| {
            let height = other.laid.text.lines[other.line].height;
            let across = (other.x - x).max(x - other.x - other.laid.width).max(0.0);
            (if is_up { -other.y - height } else { other.y }) + across * 1000.0
        };
        let best = |page: usize, limit: Option<f64>| {
            let page = self.pages.pages.get(page)?;
            let is_beyond = |other: &&LineItem| {
                let height = other.laid.text.lines[other.line].height;
                let is_there = limit.is_none_or(|limit| if is_up { other.y + height <= limit + 0.6 } else { other.y >= limit - 0.6 });
                other.story == story && is_there
            };
            page.lines().filter(is_beyond).min_by(|a, b| far(a).total_cmp(&far(b))).map(on_line)
        };
        let here = best(page, Some(if is_up { line.y } else { end }));
        let next_page = || if is_up { best(page.checked_sub(1)?, None) } else { best(page + 1, None) };
        here.or_else(|| if self.typing.story == Story::Body { next_page() } else { None })
    }

    // ---- Typing ----

    /// Changes the text, and puts the cursor where the change says.
    fn retype(&mut self, change: impl FnOnce(&mut Element, &Typing) -> Spot) {
        self.begin(Row::Typing);
        let typing = self.typing.clone();
        let spot = self.change(|doc| doc.story_mut(&typing.story).map(|body| change(body, &typing)));
        if let Some(spot) = spot {
            let spot = self.clamped(spot);
            (self.typing.cursor, self.typing.anchor) = (spot, spot);
            self.typing.composing = None;
            self.typing.column = None;
            self.has_moved = true;
        }
    }

    /// Types text, in place of what is selected. `\n` begins a new paragraph.
    pub fn insert(&mut self, text: &str) {
        let is_typed = |c: char| !c.is_control() || matches!(c, '\n' | '\r' | '\t' | '\u{b}' | PAGE_END | COLUMN_END);
        let text: String = text.chars().filter(|c| is_typed(*c)).collect();
        if text.is_empty() {
            return;
        }
        let mut look = None;
        if text == "\n" {
            self.finish_change();
            if !self.typing.is_selecting() {
                if self.length(self.typing.cursor.paragraph) == 0 && self.leave_list() {
                    return;
                }
                look = self.next_look();
            }
        }
        self.retype(|body, typing| {
            let (from, to) = typing.composing.unwrap_or(typing.range());
            let from = typing::remove(body, from, to);
            let end = typing::insert(body, from, &text);
            for change in &typing.next {
                typing::change_letters(body, from, end, change);
            }
            end
        });
        if text != "\n" {
            self.typing.next.clear();
        }
        if let Some(look) = look {
            self.apply_to_paragraphs(ParagraphChange::Look(look));
        }
    }

    /// After a heading comes usual text.
    fn next_look(&self) -> Option<String> {
        let cursor = self.typing.cursor;
        if cursor.at < self.length(cursor.paragraph) {
            return None;
        }
        let laid = self.laid(cursor.paragraph)?;
        let own = self.pages.looks.get(&laid.paragraph.format.style)?;
        own.next.clone().filter(|next| *next != own.id && self.pages.looks.get(next).is_some())
    }

    /// Shows letters of an input method that are not final yet.
    pub fn compose(&mut self, text: &str) {
        if text.is_empty() && self.typing.composing.is_none() {
            return;
        }
        let next = self.typing.next.clone();
        let mut start = Spot::default();
        self.retype(|body, typing| {
            let (from, to) = typing.composing.unwrap_or(typing.range());
            start = typing::remove(body, from, to);
            let end = typing::insert(body, start, text);
            for change in &typing.next {
                typing::change_letters(body, start, end, change);
            }
            end
        });
        self.typing.composing = (self.typing.cursor != start).then_some((start, self.typing.cursor));
        self.typing.next = next;
    }

    /// Ends what an input method has begun, with its final text.
    pub fn commit(&mut self, text: &str) {
        if text.is_empty() {
            self.compose("");
        } else {
            self.insert(text);
        }
    }

    /// Deletes what is selected, or else up to where a step leads.
    pub fn erase(&mut self, step: Step) {
        let (mut from, mut to) = self.typing.range();
        if from == to {
            // Backspace at the start of a line in a list ends the list first.
            if step == Step::Left && from.at == 0 && self.leave_list() {
                return;
            }
            let other = self.next_spot(from, step);
            // The cells of a table stay apart.
            let cell = |spot: Spot| flow::around(self.body()?, spot.paragraph, "w:tc");
            if cell(from).is_some() && cell(from) != cell(other) {
                return;
            }
            (from, to) = (from.min(other), to.max(other));
        }
        if from != to {
            self.retype(|body, _| typing::remove(body, from, to));
        }
    }

    /// Takes the paragraph with the cursor out of its list, or one level up.
    fn leave_list(&mut self) -> bool {
        let list = self.laid(self.typing.cursor.paragraph).and_then(|laid| laid.paragraph.format.list.clone());
        let Some((_, level)) = list else { return false };
        let change = if level > 0 { ParagraphChange::Level(-1) } else { ParagraphChange::List(None) };
        self.change_paragraphs(change);
        true
    }

    /// Tab goes to the next cell, one level deeper in a list, or is a letter like others.
    pub fn tab(&mut self, is_back: bool) {
        let cursor = self.typing.cursor;
        let is_list = self.laid(cursor.paragraph).is_some_and(|laid| laid.paragraph.format.list.is_some());
        if self.table_way().is_some() {
            self.next_cell(is_back);
        } else if self.typing.range().0.paragraph != self.typing.range().1.paragraph || is_list && cursor.at == 0 || is_back {
            self.change_paragraphs(ParagraphChange::Level(if is_back { -1 } else { 1 }));
        } else {
            self.insert("\t");
        }
    }

    // ---- The look of text ----

    pub fn look(&self) -> Option<Look> {
        let (from, _) = self.typing.range();
        let laid = self.laid(from.paragraph)?;
        let paragraph = &laid.paragraph;
        // A cursor takes on the look of the letter before it, and a selection of the first in it.
        let is_selecting = self.typing.is_selecting();
        let mut end = 0;
        let run = paragraph.runs.iter().filter(|run| !run.typed.is_empty()).find(|run| {
            end += run.typed.len();
            end > from.at || end == from.at && !is_selecting
        });
        let mut style = run.or(paragraph.runs.last()).map_or(&paragraph.end, |run| &run.style).clone();
        for change in &self.typing.next {
            match change.clone() {
                LetterChange::Bold(on) => style.bold = on,
                LetterChange::Italic(on) => style.italic = on,
                LetterChange::Underline(on) => style.underline = if on { Underline::Single } else { Underline::None },
                LetterChange::Strike(on) => style.strike = on,
                LetterChange::Script(script) => style.script = script,
                LetterChange::Size(size) => style.size = size,
                LetterChange::Color(color) => style.color = color,
                LetterChange::Highlight(color) => (style.highlight, style.fill) = (color, None),
                LetterChange::Font { name, is_asian } => {
                    style.asian = if is_asian { Some(name.clone()) } else { style.asian };
                    style.latin = Some(name);
                }
                LetterChange::Look(look) => style = Style { link: style.link, ..*look },
                LetterChange::Plain => {
                    let base = self.pages.looks.of(Some(&paragraph.format.style), &[]).0;
                    style = Style { link: style.link, ..base };
                }
            }
        }
        let looks = &self.pages.looks;
        let list = paragraph.format.list.as_ref().map(|(id, level)| looks.lists.has_numbers(id, *level));
        let name = looks.get(&paragraph.format.style).map(|look| look.name.clone()).unwrap_or_else(|| "Normal".to_owned());
        // Without letters, the language of the window says nothing about what comes next.
        let text = paragraph.text();
        let near = text.get(..from.at).and_then(|before| before.chars().next_back()).filter(|_| !is_selecting);
        let near = near.or_else(|| text.get(from.at..).and_then(|after| after.chars().next()));
        let is_asian = near.map_or(style.is_asian, |c| fonts::is_asian(c) || style.is_asian && fonts::is_shared(c));
        Some(Look { style, format: paragraph.format.clone(), name, list, is_asian })
    }

    /// Changes the look of selected letters, or of the next ones that are typed.
    pub fn change_letters(&mut self, change: LetterChange) {
        let (from, to) = self.typing.range();
        if from != to || self.length(from.paragraph) == 0 {
            let story = self.typing.story.clone();
            self.begin(Row::Letters);
            self.change(|doc| {
                if let Some(body) = doc.story_mut(&story) {
                    typing::change_letters(body, from, to, &change);
                }
            });
            return;
        }
        let kind = std::mem::discriminant(&change);
        let is_whole = matches!(change, LetterChange::Look(_) | LetterChange::Plain);
        self.typing.next.retain(|known| std::mem::discriminant(known) != kind && !is_whole);
        self.typing.next.push(change);
    }

    /// Changes the paragraphs with the cursor or with selected text.
    pub fn change_paragraphs(&mut self, change: ParagraphChange) {
        self.begin(Row::Paragraphs);
        self.apply_to_paragraphs(change);
    }

    fn apply_to_paragraphs(&mut self, change: ParagraphChange) {
        let (from, to) = self.typing.range();
        let (story, looks) = (self.typing.story.clone(), self.pages.looks.clone());
        self.change(|doc| {
            if let Some(body) = doc.story_mut(&story) {
                typing::change_paragraphs(body, from.paragraph, to.paragraph, &change, &looks);
            }
        });
    }

    /// Gives paragraphs a look by its name, such as `heading 1`.
    pub fn set_look(&mut self, name: &str) {
        self.finish_change();
        let id = self.change(|doc| doc.need_look(name, Kind::Paragraph));
        self.apply_to_paragraphs(ParagraphChange::Look(id));
        self.finish_change();
    }

    fn list_of(&self, paragraph: usize) -> Option<(String, bool)> {
        let (id, level) = self.laid(paragraph)?.paragraph.format.list.clone()?;
        let has_numbers = self.pages.looks.lists.has_numbers(&id, level);
        Some((id, has_numbers))
    }

    /// Makes a list of paragraphs, or takes them out of it if they are such a list already.
    pub fn toggle_list(&mut self, has_numbers: bool) {
        self.finish_change();
        let (from, to) = self.typing.range();
        let is_it = |list: &(String, bool)| list.1 == has_numbers;
        if (from.paragraph..=to.paragraph).all(|p| self.list_of(p).as_ref().is_some_and(is_it)) {
            self.apply_to_paragraphs(ParagraphChange::List(None));
        } else {
            // The same list as the one right above or below goes on.
            let neighbors = [from.paragraph.checked_sub(1), Some(to.paragraph + 1)];
            let known = neighbors.into_iter().flatten().find_map(|p| self.list_of(p).filter(is_it));
            let id = match known {
                Some((id, _)) => Some(id),
                None => self.change(|doc| doc.add_list(has_numbers)),
            };
            self.apply_to_paragraphs(ParagraphChange::List(id));
        }
        self.finish_change();
    }

    /// Lets the list count from 1 again, from the cursor on.
    pub fn restart_list(&mut self) {
        let first = self.typing.range().0.paragraph;
        let Some((id, true)) = self.list_of(first) else { return };
        let same: Vec<usize> =
            (first..self.count()).filter(|p| self.list_of(*p).is_some_and(|(other, _)| other == id)).collect();
        let (story, looks) = (self.typing.story.clone(), self.pages.looks.clone());
        self.edit(|doc| {
            let new = doc.restart_list(&id);
            let Some(body) = doc.story_mut(&story).filter(|_| new.is_some()) else { return };
            let change = ParagraphChange::List(new);
            same.into_iter().for_each(|p| typing::change_paragraphs(body, p, p, &change, &looks));
        });
    }

    /// Lets the selected letters lead to an address, or no longer. Without a selection this is about
    /// the link around the cursor, or about the address itself as new text.
    pub fn set_link(&mut self, address: Option<&str>) {
        let address = address.and_then(web_address);
        self.finish_change();
        let (mut from, mut to) = self.typing.range();
        if from == to {
            let around = self.body().and_then(|body| typing::link_around(body, from));
            if let Some((start, end)) = around {
                (from.at, to.at) = (start, end);
            } else if let Some(address) = &address {
                self.insert(address.strip_prefix("mailto:").unwrap_or(address));
                to = self.typing.cursor;
            }
        }
        let story = self.typing.story.clone();
        self.change(|doc| doc.set_link(&story, from, to, address.as_deref()));
        self.finish_change();
    }

    // ---- Copying ----

    pub fn copy(&self) -> Option<Clip> {
        let typing = &self.typing;
        let body = self.body().filter(|_| typing.is_selecting())?;
        let (from, to) = typing.range();
        let (copied, text) = (typing::copy(body, from, to), typing::text_between(body, from, to));
        Some(Clip { doc: self.doc.clone(), story: typing.story.clone(), copied, text })
    }

    /// Puts copied text into the place of what is selected, with its look.
    pub fn paste(&mut self, clip: &Clip) {
        self.finish_change();
        let typing = self.typing.clone();
        let spot = self.change(|doc| {
            let (from, to) = typing.range();
            let at = doc.story_mut(&typing.story).map_or(from, |body| typing::remove(body, from, to));
            doc.paste(&typing.story, at, &clip.doc, &clip.story, &clip.copied)
        });
        self.finish_change();
        self.set_cursor(self.clamped(spot), false);
    }

    // ---- Pictures ----

    /// The width of the column with the cursor.
    pub fn room(&self) -> f64 {
        self.laid(self.typing.cursor.paragraph).map_or(400.0, |laid| laid.width)
    }

    fn section(&self) -> Option<&Section> {
        let page = self.caret().map_or(0, |caret| caret.page);
        self.pages.sections.get(self.pages.pages.get(page)?.section)
    }

    /// Adds a picture as large as it is, but no larger than the column.
    pub fn add_picture(&mut self, new: &Import) {
        let own = (new.width.max(1) as f64 * 0.75, new.height.max(1) as f64 * 0.75);
        let high = self.section().map_or(500.0, |s| (s.height - s.top - s.bottom) * 0.7);
        let scale = (self.room() / own.0).min(high / own.1).min(1.0);
        let typing = self.typing.clone();
        let spot = self.edit(|doc| {
            let (from, to) = typing.range();
            let at = doc.story_mut(&typing.story).map_or(from, |body| typing::remove(body, from, to));
            doc.add_picture(&typing.story, at, new, own.0 * scale, own.1 * scale)
        });
        self.set_cursor(spot, false);
    }

    /// Gives the selected drawing another size, as one of a row of changes.
    pub fn resize(&mut self, width: f64, height: f64) {
        let Some(picked) = self.picked() else { return };
        self.change(|doc| doc.change_picture(&picked.story, picked.spot, |e| drawing::resize(e, width, height)));
    }

    /// Changes the words for people who cannot see the selected picture.
    pub fn describe(&mut self, text: &str) {
        let Some(picked) = self.picked() else { return };
        let change = |e: &mut Element| {
            e.walk_mut(&mut |e| {
                if e.name == "wp:docPr" {
                    e.set("descr", text);
                }
            });
        };
        self.change(|doc| doc.change_picture(&picked.story, picked.spot, change));
    }

    // ---- Breaks, notes and contents ----

    /// What comes next stands on a new page.
    pub fn break_page(&mut self) {
        self.finish_change();
        if self.typing.story == Story::Body && self.table_way().is_none() {
            self.insert(&format!("{PAGE_END}\n"));
            self.finish_change();
        }
    }

    /// Adds a note at the foot of the page, and puts the cursor into it.
    pub fn add_note(&mut self) {
        if self.typing.story != Story::Body {
            return;
        }
        let at = self.typing.range().1;
        if let Some(story) = self.edit(|doc| doc.add_note(at)) {
            let page = self.caret_at(at).map_or(0, |caret| caret.page);
            self.enter(story, page);
            self.set_cursor(Spot::new(0, self.length(0)), false);
        }
    }

    /// Adds a list of all headings at the cursor, or writes the one that is there again.
    pub fn write_contents(&mut self) {
        self.finish_change();
        self.enter(Story::Body, self.typing.page);
        let at = self.typing.cursor.paragraph;
        let mut spot = None;
        // The list itself moves the headings to other pages, so their numbers are only known later.
        for _ in 0..2 {
            let headings: Vec<_> = self
                .pages
                .headings
                .iter()
                .filter(|heading| heading.level < 3)
                .map(|heading| (heading.level, heading.text.clone(), heading.paragraph, self.page_label(heading.paragraph)))
                .collect();
            let room = self.pages.sections.first().map_or(400.0, |section| section.columns[0].1);
            spot = self.change(|doc| doc.write_contents(at, &headings, room));
        }
        self.finish_change();
        if let Some(spot) = spot {
            self.set_cursor(self.clamped(spot), false);
        }
    }

    pub fn has_contents(&self) -> bool {
        self.doc.contents().is_some()
    }

    /// The number that a page shows, such as `iv`.
    fn page_label(&self, paragraph: usize) -> String {
        let Some(page) = self.pages.pages.get(self.pages.page_of(paragraph)) else { return String::new() };
        lists::number(page.number, &self.pages.sections[page.section].number_format)
    }

    // ---- Tables ----

    fn table_way(&self) -> Option<Vec<usize>> {
        flow::around(self.body()?, self.typing.cursor.paragraph, "w:tbl")
    }

    /// The table with the cursor.
    pub fn table(&self) -> Option<TableInfo> {
        let paragraph = self.typing.cursor.paragraph;
        let body = self.body()?;
        let table = flow::at(body, &self.table_way()?)?;
        let read = table::read(table, &self.pages.looks, self.room());
        let cell = flow::at(body, &flow::around(body, paragraph, "w:tc")?)?;
        let own = read.rows.iter().flat_map(|row| &row.cells).find(|own| Arc::ptr_eq(&own.element, cell));
        Some(TableInfo {
            rows: read.rows.len(),
            columns: read.widths.len(),
            look: self.doc.table_look(&self.typing.story, paragraph),
            fill: own.and_then(|own| own.fill),
        })
    }

    pub fn add_table(&mut self, rows: usize, columns: usize) {
        let (at, room, story) = (self.typing.cursor, self.room(), self.typing.story.clone());
        let spot = self.edit(|doc| doc.add_table(&story, at, rows, columns, room));
        self.set_cursor(spot, false);
    }

    pub fn change_table(&mut self, change: TableChange) {
        let (paragraph, story) = (self.typing.cursor.paragraph, self.typing.story.clone());
        if let Some(spot) = self.edit(|doc| doc.change_table(&story, paragraph, change)) {
            self.set_cursor(self.clamped(spot), false);
        }
    }

    pub fn set_table_look(&mut self, name: &str) {
        let (paragraph, story) = (self.typing.cursor.paragraph, self.typing.story.clone());
        self.edit(|doc| doc.set_table_look(&story, paragraph, name));
    }

    /// The color behind the cells with the cursor or with selected text.
    pub fn set_cell_fill(&mut self, color: Option<Color>) {
        let (from, to) = self.typing.range();
        let story = self.typing.story.clone();
        self.change(|doc| doc.set_cell_fill(&story, from.paragraph, to.paragraph, color));
    }

    /// Goes to the next or last cell, and adds a row after the very last one.
    pub fn next_cell(&mut self, is_back: bool) {
        let (Some(body), Some(table)) = (self.body(), self.table_way()) else { return };
        let cell = |paragraph: usize| flow::around(body, paragraph, "w:tc").filter(|way| way.starts_with(&table));
        let own = cell(self.typing.cursor.paragraph);
        let mut next = self.typing.cursor.paragraph;
        while let Some(other) = self.neighbor(next, is_back) {
            next = other;
            match cell(next) {
                None => break,
                Some(way) if Some(&way) != own.as_ref() => {
                    let first = flow::first_in(body, &way);
                    let last = first + flow::at(body, &way).map_or(1, |cell| flow::count(cell)) - 1;
                    let end = Spot::new(last, self.length(last));
                    self.set_cursor(end, false);
                    self.typing.anchor = Spot::new(first, 0);
                    return;
                }
                _ => {}
            }
        }
        if !is_back {
            // The new row begins with its first cell.
            let first = flow::first_in(body, &table);
            let rows = self.table().map_or(1, |table| table.rows);
            self.change_table(TableChange::AddRow(true));
            let Some(body) = self.body() else { return };
            let row = flow::at(body, &table).map(|table| {
                let before = table::rows(table).into_iter().take(rows);
                before.map(|row| flow::count(row)).sum::<usize>()
            });
            self.set_cursor(Spot::new(first + row.unwrap_or(0), 0), false);
        }
    }

    /// The line between two columns at a point of a page: a paragraph in the cell at its left, and
    /// the number of columns before the line.
    pub fn column_edge_at(&self, page: usize, (x, y): (f64, f64), reach: f64) -> Option<(usize, usize)> {
        let page = self.pages.pages.get(page)?;
        let mut cells = page.items.iter().filter_map(|item| match item {
            Item::Cell { area: [left, top, w, h], paragraph, column }
                if (*top..top + h).contains(&y) && (left + w - x).abs() <= reach =>
            {
                Some((*paragraph, *column))
            }
            _ => None,
        });
        let (paragraph, column) = cells.next()?;
        let body = self.doc.body();
        let cell = flow::at(body, &flow::around(body, paragraph, "w:tc")?)?;
        Some((paragraph, column + table::span(cell)))
    }

    /// Moves the line between two columns, as one of a row of changes.
    pub fn drag_column_edge(&mut self, (paragraph, edge): (usize, usize), by: f64) {
        let doc = self.before.as_ref().map_or(&self.doc, |(doc, _)| doc);
        let body = doc.body();
        let Some(table) = flow::around(body, paragraph, "w:tbl").and_then(|way| flow::at(body, &way)) else { return };
        let page = &self.pages.pages[self.pages.page_of(paragraph)];
        let room = self.pages.sections[page.section].columns[0].1;
        let widths = table::read(table, &self.pages.looks, room).widths;
        self.drag(|doc| doc.move_column_edge(&Story::Body, paragraph, &widths, edge, by));
    }

    // ---- Pages ----

    /// The page that somebody looks at decides which section this is about.
    pub fn section_of(&self, page: usize) -> Option<&Section> {
        self.pages.sections.get(self.pages.pages.get(page)?.section)
    }

    pub fn change_pages(&mut self, change: PageChange) {
        self.edit(|doc| doc.change_pages(change));
    }

    /// Sets the margins on all sides, as one of a row of changes.
    pub fn change_margins(&mut self, points: f64) {
        self.change(|doc| doc.change_pages(PageChange::Margins(points)));
    }

    pub fn set_page_numbers(&mut self, is_on: bool) {
        self.edit(|doc| doc.set_page_numbers(is_on));
    }

    /// Goes to the header or footer of a page, which is added if there is none.
    pub fn enter_margin(&mut self, page: usize, is_footer: bool) {
        let Some(own) = self.pages.pages.get(page) else { return };
        let (section, kind) = (own.section, own.kind);
        if let Some(part) = self.edit(|doc| doc.need_margin(section, kind, is_footer)) {
            self.enter(Story::Margin(part), page);
            self.go_to_end(false, false);
        }
    }

    /// Goes back from a header, footer or note to the text of the page.
    pub fn leave_margin(&mut self) {
        if self.typing.story == Story::Body {
            return;
        }
        let page = self.caret().map_or(self.typing.page, |caret| caret.page);
        let first = self.pages.pages.get(page).and_then(|page| page.lines().find(|line| line.story == Some(0)));
        let paragraph = first.map_or(0, |line| line.paragraph);
        self.enter(Story::Body, page);
        self.set_cursor(Spot::new(paragraph, 0), false);
        self.has_moved = false;
    }

    // ---- Finding ----

    /// All places with these words, in the body and in the notes.
    pub fn find(&self, words: &str, is_exact: bool) -> Vec<Found> {
        let same = |a: char, b: char| a == b || !is_exact && a.to_lowercase().eq(b.to_lowercase());
        let wanted: Vec<char> = words.chars().collect();
        let mut found = Vec::new();
        if wanted.is_empty() {
            return found;
        }
        let mut search = |story: &Story, paragraph: usize, text: &str| {
            let letters: Vec<(usize, char)> = text.char_indices().collect();
            let mut at = 0;
            while at + wanted.len() <= letters.len() {
                if letters[at..].iter().zip(&wanted).all(|((_, a), b)| same(*a, *b)) {
                    let end = letters.get(at + wanted.len()).map_or(text.len(), |(index, _)| *index);
                    let (from, to) = (Spot::new(paragraph, letters[at].0), Spot::new(paragraph, end));
                    found.push(Found { story: story.clone(), from, to });
                    at += wanted.len();
                } else {
                    at += 1;
                }
            }
        };
        for (paragraph, laid) in self.pages.paragraphs.iter().enumerate() {
            search(&Story::Body, paragraph, &laid.paragraph.text());
        }
        for story in self.pages.stories.iter().filter(|story| matches!(story, Story::Note(..))) {
            for (paragraph, text) in self.doc.text(story).split('\n').enumerate() {
                search(story, paragraph, text);
            }
        }
        found
    }

    /// Puts other words into all these places, as one change.
    pub fn replace(&mut self, places: &[Found], words: &str) {
        self.edit(|doc| {
            for place in places.iter().rev() {
                let Some(body) = doc.story_mut(&place.story) else { continue };
                // Typed behind the old words, the new ones look the same.
                if !words.is_empty() {
                    typing::insert(body, place.to, words);
                }
                typing::remove(body, place.from, place.to);
            }
        });
        if let [place] = places {
            self.enter(place.story.clone(), self.typing.page);
            self.set_cursor(Spot::new(place.from.paragraph, place.from.at + words.len()), false);
        }
    }

    /// How many words the text has. Every Chinese letter is one.
    pub fn count_words(&self) -> usize {
        self.pages.paragraphs.iter().map(|laid| laid.words).sum()
    }

    /// The text of what is selected.
    pub fn selected_text(&self) -> String {
        let (from, to) = self.typing.range();
        self.body().map_or(String::new(), |body| typing::text_between(body, from, to))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blank::{self, DESIGNS};

    fn document(text: &str) -> Document {
        let mut document = Document::new(blank::new(&DESIGNS[0]), None, "Test".to_owned());
        document.insert(text);
        document.finish_change();
        document
    }

    fn text(document: &Document) -> String {
        document.doc.text(&Story::Body)
    }

    fn put(document: &mut Document, paragraph: usize, at: usize) {
        document.set_cursor(Spot::new(paragraph, at), false);
    }

    #[test]
    fn typing_can_be_undone() {
        let mut d = document("One");
        d.insert(" two");
        d.finish_change();
        d.erase(Step::WordLeft);
        assert_eq!(text(&d), "One ");
        d.undo();
        assert_eq!((text(&d).as_str(), d.typing().cursor.at), ("One two", 7));
        d.undo();
        d.undo();
        assert_eq!((text(&d).as_str(), d.is_changed()), ("", false));
        d.redo();
        assert_eq!(text(&d), "One");
    }

    #[test]
    fn an_input_method_shows_its_letters() {
        let mut d = document("ab");
        put(&mut d, 0, 1);
        d.compose("\u{3105}");
        d.compose("\u{3105}\u{311A}");
        assert_eq!(text(&d), "a\u{3105}\u{311A}b");
        d.commit("\u{516B}");
        assert_eq!((text(&d).as_str(), d.typing().composing), ("a\u{516B}b", None));
        d.undo();
        assert_eq!(text(&d), "ab");
    }

    #[test]
    fn the_cursor_goes_up_and_down() {
        let mut d = document("A long first line\nab\nA long third line");
        put(&mut d, 0, 10);
        d.go_down(1, false);
        assert_eq!(d.typing().cursor, Spot::new(1, 2));
        // It remembers where it came from.
        d.go_down(1, false);
        assert!(d.typing().cursor.paragraph == 2 && (9..=11).contains(&d.typing().cursor.at));
        d.go_down(-2, true);
        assert_eq!(d.typing().cursor, Spot::new(0, 10));
        d.go_down(-1, false);
        assert_eq!(d.typing().cursor, Spot::new(0, 0));
        d.go_to_end(false, false);
        d.step(Step::Right, false);
        assert_eq!(d.typing().cursor, Spot::new(2, 17));
    }

    #[test]
    fn erasing_takes_one_letter_at_the_start_of_a_line() {
        let mut d = document(&"\u{6E05}\u{6668}".repeat(60));
        put(&mut d, 0, 0);
        d.go_down(1, false);
        let at = d.typing().cursor.at;
        d.erase(Step::Left);
        assert_eq!((d.typing().cursor.at, text(&d).chars().count()), (at - 3, 119));
    }

    #[test]
    fn headings_are_followed_by_text() {
        let mut d = document("Title");
        d.set_look("heading 1");
        assert_eq!(d.look().unwrap().name, "heading 1");
        put(&mut d, 0, 5);
        d.insert("\n");
        d.insert("Text");
        assert_eq!(d.look().unwrap().name, "Normal");
        assert_eq!(d.pages().headings.len(), 1);
        d.write_contents();
        assert_eq!(text(&d), "Title\nTitle\t1\nText");
        assert!(d.has_contents());
    }

    #[test]
    fn lists_begin_and_end() {
        let mut d = document("one\ntwo");
        d.select_all();
        d.toggle_list(true);
        assert_eq!(d.look().unwrap().list, Some(true));
        put(&mut d, 1, 3);
        d.insert("\n");
        assert_eq!(d.look().unwrap().list, Some(true));
        // Enter in an empty line ends the list.
        d.insert("\n");
        assert_eq!((d.look().unwrap().list, d.count()), (None, 3));
        put(&mut d, 1, 0);
        d.tab(false);
        assert_eq!(d.look().unwrap().format.list.unwrap().1, 1);
        d.erase(Step::Left);
        assert_eq!(d.look().unwrap().format.list.unwrap().1, 0);
        d.restart_list();
        let sign = |p: usize| d.pages().paragraphs[p].paragraph.sign.as_ref().map(|s| s.text.clone());
        assert_eq!((sign(0), sign(1)), (Some("1.".to_owned()), Some("1.".to_owned())));
    }

    #[test]
    fn tab_goes_through_a_table() {
        let mut d = document("before");
        d.add_table(2, 2);
        for letter in ["a", "b", "c", "d"] {
            d.insert(letter);
            d.tab(false);
        }
        d.insert("e");
        assert_eq!(text(&d), "before\na\nb\nc\nd\ne\n\n");
        assert_eq!(d.table().map(|t| (t.rows, t.columns)), Some((3, 2)));
        d.tab(true);
        assert_eq!(d.selected_text(), "d");
        // Up and down stay in the column.
        d.go_down(-1, false);
        assert_eq!(d.typing().cursor.paragraph, 2);
        d.go_down(-1, false);
        assert_eq!(d.typing().cursor.paragraph, 0);
        d.go_down(1, false);
        assert_eq!(d.typing().cursor.paragraph, 2);
        // The cells do not run into each other.
        put(&mut d, 2, 0);
        d.erase(Step::Left);
        assert_eq!(d.typing().cursor, Spot::new(2, 0));
    }

    #[test]
    fn letters_get_their_look_before_they_are_typed() {
        let mut d = document("ab");
        d.change_letters(LetterChange::Bold(true));
        assert!(d.look().unwrap().style.bold && d.before.is_none());
        d.insert("c");
        d.insert("d");
        d.finish_change();
        let runs = &d.pages().paragraphs[0].paragraph.runs;
        assert_eq!((runs[1].typed.as_str(), runs[1].style.bold, runs[0].style.bold), ("cd", true, false));
    }

    #[test]
    fn words_are_found_and_replaced() {
        let mut d = document("Tea, tea and TEA\n\u{8336}tea");
        assert_eq!(d.find("tea", false).len(), 4);
        let places = d.find("tea", true);
        assert_eq!(places.len(), 2);
        d.replace(&places, "coffee");
        assert_eq!(text(&d), "Tea, coffee and TEA\n\u{8336}coffee");
        assert_eq!(d.count_words(), 6);
        d.undo();
        assert_eq!(d.find("tea", false).len(), 4);
    }

    #[test]
    fn headers_belong_to_their_pages() {
        let mut d = document("Text\n");
        d.break_page();
        assert_eq!(d.pages().pages.len(), 2);
        d.enter_margin(1, false);
        d.insert("Header");
        assert_eq!(d.caret().unwrap().page, 1);
        let page = d.pages().pages[1].clone();
        assert!(d.caret().unwrap().top < page.top);
        // A click into the text leaves it again.
        d.click(1, (100.0, page.top + 5.0), false);
        assert_eq!(d.typing().story, Story::Body);
        d.click(1, (100.0, 20.0), false);
        assert_eq!(d.typing().story, Story::Body);
        d.set_page_numbers(true);
        assert!(d.doc.has_page_numbers());
    }

    #[test]
    fn a_picture_can_be_picked_and_resized() {
        let mut d = document("ab");
        put(&mut d, 0, 1);
        let mut bytes = Vec::new();
        let image = image::RgbaImage::from_pixel(80, 40, image::Rgba([255, 0, 0, 255]));
        image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        d.add_picture(&crate::images::import(bytes).unwrap());
        assert_eq!(d.typing().cursor.at, 4);
        let caret = d.caret().unwrap();
        let picked = d.drawing_at(0, (caret.x - 5.0, caret.top)).unwrap();
        assert_eq!((picked.spot.at, picked.area[2], picked.area[3]), (1, 60.0, 30.0));
        d.pick(&picked);
        d.resize(120.0, 60.0);
        assert_eq!(d.picked().unwrap().area[2], 120.0);
        let clip = d.copy().unwrap();
        d.erase(Step::Right);
        assert_eq!(text(&d), "ab");
        d.paste(&clip);
        assert_eq!(d.doc.body().child("w:p").unwrap().all("w:r").count(), 1);
        assert_eq!(text(&d), format!("a{THING}b"));
    }

    #[test]
    fn links_are_made_of_words_or_addresses() {
        let mut d = document("see here");
        d.typing.anchor = Spot::new(0, 4);
        d.set_link(Some("a.b/c d"));
        assert_eq!(d.look().unwrap().style.link.as_deref(), Some("https://a.b/c%20d"));
        put(&mut d, 0, 6);
        d.set_link(None);
        assert_eq!(d.look().unwrap().style.link, None);
        d.go_to_end(false, false);
        d.set_link(Some("me@a.b"));
        assert_eq!(text(&d), "see hereme@a.b");
    }

    #[test]
    fn looking_changes_nothing() {
        let mut d = document("One\nTwo");
        d.mark_saved(d.doc.clone());
        d.click(0, (100.0, 100.0), false);
        d.select_word();
        d.select_all();
        d.go_down(1, true);
        d.leave_margin();
        d.finish_change();
        assert!(!d.is_changed() && d.doc == d.saved);
    }
}
