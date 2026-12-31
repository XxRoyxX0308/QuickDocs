//! Puts a paragraph into lines, and draws it. Also knows which letter is where, for typing.

use crate::canvas::{Area, Canvas, Glyph, Letters, Paint};
use crate::colors::Color;
use crate::fonts::{self, Reach, Tools};
use crate::google::{Origin, PIXEL};
use crate::inline::{COLUMN_END, PAGE_END, THING};
use crate::lists::Suffix;
use crate::styles::{Align, Caps, Format, Script, Spacing, Style, Tab, TabAlign, Underline};
use crate::words::{Paragraph, Shown, Sign};
use parley::editing::{Cursor, Selection};
use parley::layout::{Alignment, AlignmentOptions, BreakReason, IndentOptions, PositionedLayoutItem, YieldData};
use parley::style::{FontFamily, FontFeature, FontFeatures, FontStyle, OverflowWrap, StyleProperty, VerticalAlign};
use parley::setting::Tag;
use parley::{Affinity, BaseDirection, Cluster, InlineBox, Language, Layout, LayoutContext, LineBreakContext};
use std::cell::RefCell;
use std::ops::Range;
use tiny_skia::{FillRule, Transform};

/// What letters are drawn with.
#[derive(Clone, Debug, PartialEq)]
struct Ink {
    /// Decides about the height of lines.
    size: f32,
    color: Color,
    highlight: Option<Color>,
    link: Option<String>,
    underline: Underline,
    is_struck: bool,
    /// How far up they are.
    shift: f32,
}

impl Default for Ink {
    fn default() -> Ink {
        let underline = Underline::None;
        Ink { size: 10.0, color: Color::BLACK, highlight: None, link: None, underline, is_struck: false, shift: 0.0 }
    }
}

/// Where the cursor can go inside of a paragraph. Left is where the text comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
}

/// What the place around a paragraph says about its lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    /// The distance between the lines of the page, if the text follows them.
    pub grid: Option<f64>,
    /// Extra space between Chinese letters.
    pub letter_grid: f64,
    /// The distance between tabs.
    pub tab: f64,
    /// The color behind the text.
    pub paper: Color,
    /// Where the document was made.
    pub origin: Origin,
    /// Lines that fill the whole width can have smaller spaces, so that one more word fits.
    pub squeezes: bool,
    /// The end of a paragraph counts in lines that only have a picture. This was so before Word 2013.
    pub counts_ends: bool,
    /// Spaces at the end of a line can be underlined.
    pub underlines_ends: bool,
    /// The end of a paragraph stands on the new page, if there is only a break before it.
    pub splits_ends: bool,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            grid: None,
            letter_grid: 0.0,
            tab: 36.0,
            paper: Color::WHITE,
            origin: Origin::Other,
            squeezes: false,
            counts_ends: false,
            underlines_ends: false,
            splits_ends: false,
        }
    }
}

/// The free part of a line between things that text flows around: given the top and the height of
/// the line, the left side and the width. `None` if there is no room at all.
pub type Room<'a> = &'a dyn Fn(f64, f64) -> Option<(f64, f64)>;

/// A line and its place, in points from the top left corner of the paragraph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub top: f64,
    pub height: f64,
    /// Seen from the top of the line.
    pub baseline: f64,
    /// The part of the height that is only there because lines stand apart.
    pub spare: f64,
    /// What comes after it stands on the next page, or in the next column.
    pub end: Option<End>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Page,
    Column,
}

/// Where the cursor stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caret {
    pub line: usize,
    pub x: f64,
    /// How far it reaches above and below the baseline.
    pub above: f64,
    pub below: f64,
}

/// A paragraph in lines.
pub struct TextLayout {
    layout: Layout<Ink>,
    text: ShownText,
    pub lines: Vec<Line>,
    /// The number or sign before the first line, and where it is.
    sign: Option<(Layout<Ink>, String, f32)>,
    /// What fills the space of a tab, with the number of its box.
    leaders: Vec<(u64, Layout<Ink>, String)>,
    /// The looks of all tabs.
    tabs: Vec<Ink>,
    /// How many things it has.
    things: usize,
    end: Reach,
    /// Underlines go up to the last letter of a line, and not further.
    trims: bool,
}

/// The text as it is drawn. It can differ from what was typed, such as in capitals.
#[derive(Default)]
struct ShownText {
    text: String,
    /// Pairs of places in the typed and in the shown text, if they are not the same.
    places: Vec<(usize, usize)>,
    /// The length of the typed text.
    typed: usize,
}

impl ShownText {
    fn to_shown(&self, at: usize) -> usize {
        if self.places.is_empty() {
            return at.min(self.text.len());
        }
        let index = self.places.partition_point(|p| p.0 < at);
        self.places.get(index).map_or(self.text.len(), |p| p.1)
    }

    fn to_typed(&self, at: usize) -> usize {
        if self.places.is_empty() {
            return at.min(self.typed);
        }
        let index = self.places.partition_point(|p| p.1 < at);
        self.places.get(index).or(self.places.last()).map_or(0, |p| p.0)
    }
}

/// The boxes of tabs have numbers from here on, and those of things begin at 0.
const TABS: u64 = 1 << 32;

/// Letters in one style and one kind of writing.
struct Part<'a> {
    range: Range<usize>,
    style: &'a Style,
    is_asian: bool,
    /// Stands in for a small letter, in small capitals.
    is_small: bool,
}

/// A paragraph on its way into lines.
#[derive(Default)]
struct Source<'a> {
    shown: ShownText,
    parts: Vec<Part<'a>>,
    /// The places of tabs.
    tabs: Vec<usize>,
    /// The places of things, with their numbers.
    things: Vec<(usize, usize)>,
    /// Places after which a new page or column begins.
    page_ends: Vec<(usize, End)>,
}

impl<'a> Source<'a> {
    fn new(paragraph: &'a Paragraph, splits_ends: bool) -> Source<'a> {
        let mut source = Source::default();
        let last_typed = paragraph.runs.iter().rev().find(|run| !run.typed.is_empty());
        let ends_with_page = last_typed.is_some_and(|run| run.typed.ends_with([PAGE_END, COLUMN_END]));
        let is_plain = !ends_with_page
            && paragraph.runs.iter().all(|run| {
                let is_same = matches!(run.shown, Shown::Same | Shown::Thing(_));
                is_same && run.style.caps == Caps::None && !run.typed.contains('\t')
            });
        let whole: usize = paragraph.runs.iter().map(|run| run.typed.len()).sum();
        let mut places = Vec::new();
        for run in &paragraph.runs {
            let mut typed = source.shown.typed;
            source.shown.typed += run.typed.len();
            match &run.shown {
                Shown::Same => {
                    for c in run.typed.chars() {
                        places.push((typed, source.shown.text.len()));
                        typed += c.len_utf8();
                        // A break at the very end takes the end of the paragraph with it.
                        let is_last = ends_with_page && typed == whole;
                        source.push_typed(c, &run.style, is_last && !(splits_ends && c == PAGE_END));
                    }
                }
                Shown::Text(text) => {
                    places.push((typed, source.shown.text.len()));
                    text.chars().for_each(|c| source.push(c, &run.style, false));
                }
                Shown::Thing(index) => {
                    let at = source.shown.text.len();
                    places.push((typed, at));
                    source.things.push((at, *index));
                    source.push(THING, &run.style, false);
                }
                Shown::Nothing => places.push((typed, source.shown.text.len())),
            }
        }
        places.push((source.shown.typed, source.shown.text.len()));
        if !is_plain {
            source.shown.places = places;
        }
        source
    }

    fn push_typed(&mut self, c: char, style: &'a Style, is_last_break: bool) {
        let at = self.shown.text.len();
        match c {
            '\t' => {
                self.tabs.push(at);
                self.push(THING, style, false);
            }
            PAGE_END | COLUMN_END => {
                self.page_ends.push((at, if c == PAGE_END { End::Page } else { End::Column }));
                if !is_last_break {
                    self.push('\n', style, false);
                }
            }
            c if style.caps != Caps::None => {
                let is_small = style.caps == Caps::Small && c.is_lowercase();
                c.to_uppercase().for_each(|c| self.push(c, style, is_small));
            }
            c => self.push(c, style, false),
        }
    }

    fn push(&mut self, c: char, style: &'a Style, is_small: bool) {
        let start = self.shown.text.len();
        self.shown.text.push(c);
        let end = self.shown.text.len();
        let last = self.parts.last_mut().filter(|last| last.range.end == start);
        let was_asian = last.as_ref().is_some_and(|last| last.is_asian);
        // Spaces go with what is before them.
        let is_asian = fonts::is_asian(c) || style.is_asian && fonts::is_shared(c) || c == ' ' && was_asian;
        match last {
            Some(last) if std::ptr::eq(last.style, style) && last.is_asian == is_asian && last.is_small == is_small => {
                last.range.end = end;
            }
            _ => self.parts.push(Part { range: start..end, style, is_asian, is_small }),
        }
    }

    fn style_at(&self, at: usize) -> Option<&Part<'a>> {
        let index = self.parts.partition_point(|part| part.range.end <= at);
        self.parts.get(index)
    }
}

fn with_tools<T>(work: impl FnOnce(&mut Tools<Ink>) -> T) -> T {
    thread_local! {
        static TOOLS: RefCell<Option<Tools<Ink>>> = const { RefCell::new(None) };
    }
    TOOLS.with_borrow_mut(|tools| {
        work(tools.get_or_insert_with(|| Tools { fonts: fonts::context(), layouts: LayoutContext::new() }))
    })
}

/// Raised and lowered letters are smaller.
const SMALL: f64 = 0.65;

/// The size that letters are drawn in, and how far up.
fn size_and_shift(style: &Style, is_small: bool) -> (f64, f64) {
    let size = style.size * if is_small { 0.8 } else { 1.0 };
    match style.script {
        Script::Normal => (size, style.shift),
        Script::Raised => (size * SMALL, style.shift + size * 0.35),
        Script::Lowered => (size * SMALL, style.shift - size * 0.14),
    }
}

fn ink(style: &Style, is_small: bool, rules: &Rules) -> Ink {
    let behind = style.highlight.or(style.fill);
    // Word only takes white letters if it is really dark behind them.
    let auto = || if behind.unwrap_or(rules.paper).light() > 62.0 { Color::BLACK } else { Color::WHITE };
    let (size, shift) = size_and_shift(style, is_small);
    Ink {
        size: size as f32,
        color: style.color.unwrap_or_else(auto),
        highlight: behind,
        link: style.link.clone(),
        underline: style.underline,
        is_struck: style.strike,
        shift: shift as f32,
    }
}

fn properties(tools: &mut Tools<Ink>, style: &Style, is_asian: bool, is_small: bool, rules: &Rules) -> Vec<StyleProperty<'static, Ink>> {
    let choice = fonts::choose(&mut tools.fonts, style, is_asian);
    let size = size_and_shift(style, is_small).0;
    let language = if is_asian { &style.asian_language } else { &style.language };
    let spacing = style.spacing + if is_asian { rules.letter_grid } else { 0.0 };
    vec![
        StyleProperty::FontFamily(FontFamily::List(choice.families.into())),
        StyleProperty::FontSize(width_size(size, rules.origin).max(0.5) as f32),
        StyleProperty::FontWeight(choice.weight),
        StyleProperty::FontWidth(choice.width),
        StyleProperty::FontStyle(if style.italic { FontStyle::Italic } else { FontStyle::Normal }),
        StyleProperty::Locale(language.as_deref().and_then(|l| Language::parse(l).ok())),
        StyleProperty::Brush(ink(style, is_small, rules)),
        StyleProperty::LetterSpacing(spacing as f32),
        StyleProperty::FontFeatures(features(style.kerning.is_some_and(|from| size >= from), style.joins_letters)),
    ]
}

/// The size that decides how wide letters are. Google Docs cuts it off after some digits.
fn width_size(size: f64, origin: Origin) -> f64 {
    const STEP: f64 = PIXEL / 64.0;
    if origin == Origin::Other { size } else { (size / STEP + 1e-6).floor() * STEP }
}

/// What letters do to each other.
fn features(has_kerning: bool, joins_letters: bool) -> FontFeatures<'static> {
    let one = |name: &[u8; 4], is_on: bool| FontFeature::new(Tag::new(name), is_on as u16);
    FontFeatures::List(vec![one(b"kern", has_kerning), one(b"liga", joins_letters), one(b"clig", joins_letters)].into())
}

/// Where a new line can begin in documents that were made in Google Docs, if this is not as usual: in
/// Latin text only after spaces, but even before some signs of Chinese text.
fn google_break(around: LineBreakContext) -> Option<bool> {
    let (a, b) = (around.before, around.after);
    if [a, b].iter().any(|c| c.is_whitespace() || *c == THING) {
        return None;
    }
    // The signs are comma, colon, semicolon and wave, and then comma, period and bracket.
    match (fonts::is_asian(a), fonts::is_asian(b)) {
        (false, false) => (!a.is_alphanumeric() || !b.is_alphanumeric()).then_some(false),
        (_, true) if "\u{FF0C}\u{FF1A}\u{FF1B}\u{FF5E}".contains(b) => Some(true),
        (false, true) if a.is_alphanumeric() && "\u{3001}\u{3002}\u{FF09}".contains(b) => Some(true),
        (true, false) if !b.is_alphanumeric() && !",.:;!?)]}%'\"\u{2019}\u{201C}\u{201D}".contains(b) => Some(true),
        _ => None,
    }
}

/// The same for Word, which leaves addresses and words like "and/or" in one piece, but not numbers with
/// hyphens.
fn word_break(around: LineBreakContext) -> Option<bool> {
    let (a, b) = (around.before, around.after);
    if [a, b].iter().any(|c| c.is_whitespace() || *c == THING || fonts::is_asian(*c)) {
        return None;
    }
    let is_inside = around.before_before.is_some_and(char::is_alphanumeric);
    match a {
        '/' | '?' | '!' | '}' | '|' => Some(false),
        '-' if is_inside && b.is_ascii_digit() => Some(true),
        _ => None,
    }
}

/// How Google Docs treats the spots between letters. It puts words into lines one by one, so spaces do
/// not come closer to letters.
fn google_spots(text: &str, origin: Origin) -> Vec<(Range<usize>, StyleProperty<'static, Ink>)> {
    let mut spots = Vec::new();
    if origin == Origin::Other {
        return spots;
    }
    for ((at, a), b) in text.char_indices().zip(text.chars().skip(1)) {
        let range = at..at + a.len_utf8();
        if (a == ' ') != (b == ' ') {
            // Small letters hardly move at spaces, and every spot costs some time.
            let space = if a == ' ' { range } else { range.end..range.end + 1 };
            if !(a.is_lowercase() || b.is_lowercase()) {
                spots.push((space, StyleProperty::FontFeatures(features(false, false))));
            }
        }
    }
    spots
}

/// A single line in one style, such as the number of a list.
fn set_line(tools: &mut Tools<Ink>, text: &str, style: &Style, rules: &Rules) -> Layout<Ink> {
    let is_asian = text.contains(fonts::is_asian) || style.is_asian;
    let properties = properties(tools, style, is_asian, false, rules);
    let mut builder = tools.layouts.ranged_builder(&mut tools.fonts, text, 1.0, false);
    for property in properties {
        builder.push_default(property);
    }
    let mut layout = builder.build(text);
    layout.break_all_lines(None);
    layout
}

/// How far the letters of a run reach. The style is only given for Chinese letters.
fn reach_in(run: &parley::Run<Ink>, asian: Option<&Style>, size: f64) -> Reach {
    let named = asian.and_then(|style| fonts::reach_of_latin(style.asian.as_deref()?));
    named.unwrap_or_else(|| fonts::reach(run.font())).times(size)
}

/// The same for the sign of a list. Its font counts, even if the sign itself comes from another one.
fn sign_reach(tools: &mut Tools<Ink>, sign: &Sign, rules: &Rules) -> Reach {
    let sample = sign.text.chars().next().unwrap_or('1');
    let named = sign.style.latin.as_deref().filter(|_| !fonts::is_asian(sample)).and_then(fonts::reach_of_latin);
    named.map_or_else(|| reach_of(tools, &sign.style, sample, rules), |named| named.times(sign.style.size))
}

/// How high the letters of a paragraph can be before anything is said about spacing.
pub fn natural_height(paragraph: &Paragraph) -> f64 {
    let source = Source::new(paragraph, false);
    with_tools(|tools| natural_of(tools, &source, paragraph))
}

fn natural_of(tools: &mut Tools<Ink>, source: &Source, paragraph: &Paragraph) -> f64 {
    let rules = Rules::default();
    let mut most = Reach { above: 0.0, below: 0.0 };
    for part in &source.parts {
        let letters = &source.shown.text[part.range.clone()];
        let Some(sample) = letters.chars().find(|c| !c.is_whitespace() && *c != THING) else { continue };
        let own = reach_of(tools, part.style, if part.is_asian { '\u{4E2D}' } else { sample }, &rules);
        most = most.max(own);
    }
    if most.above == 0.0 {
        most = reach_of(tools, &paragraph.end, 'x', &rules);
    }
    most.above + most.below
}

/// The size of the largest letters in a paragraph.
pub fn largest(paragraph: &Paragraph) -> f64 {
    let runs = paragraph.runs.iter().filter(|run| run.typed.contains(|c: char| !c.is_whitespace() && c != THING));
    let most = runs.map(|run| run.style.size).fold(0.0, f64::max);
    if most > 0.0 { most } else { paragraph.end.size }
}

/// How far a line reaches in this style, if it has no letters.
fn end_reach(tools: &mut Tools<Ink>, style: &Style, rules: &Rules) -> Reach {
    reach_of(tools, style, if style.is_asian { '\u{4E2D}' } else { 'x' }, rules)
}

fn reach_of(tools: &mut Tools<Ink>, style: &Style, sample: char, rules: &Rules) -> Reach {
    let layout = set_line(tools, &sample.to_string(), style, rules);
    let run = layout.lines().next().and_then(|line| line.runs().next());
    let size = size_and_shift(style, false).0;
    run.map_or(Reach { above: 9.0, below: 3.0 }, |run| reach_in(&run, fonts::is_asian(sample).then_some(style), size))
}

impl TextLayout {
    /// Sets a paragraph into an area with this width, in points.
    pub fn new(paragraph: &Paragraph, width: f64, rules: &Rules, room: Option<Room>) -> TextLayout {
        with_tools(|tools| set(tools, paragraph, width, rules, room))
    }

    pub fn height(&self) -> f64 {
        self.lines.last().map_or(0.0, |line| line.top + line.height)
    }

    /// The bytes of the typed text.
    pub fn length(&self) -> usize {
        self.text.typed
    }

    /// Whether there is anything in it but space.
    pub fn is_empty(&self) -> bool {
        self.text.typed == 0
    }

    /// The typed text in a line.
    pub fn line_range(&self, line: usize) -> Range<usize> {
        let Some(own) = self.layout.get(line) else { return 0..0 };
        let range = own.text_range();
        let end = if line + 1 >= self.lines.len() { self.text.typed } else { self.text.to_typed(range.end) };
        self.text.to_typed(range.start).min(end)..end
    }

    /// The things in a line: their numbers, and their left sides.
    pub fn things(&self, line: usize) -> Vec<(usize, f64)> {
        if self.things == 0 {
            return Vec::new();
        }
        let items = self.layout.get(line).into_iter().flat_map(|line| line.items());
        let things = items.filter_map(|item| match item {
            PositionedLayoutItem::InlineBox(thing) if thing.id < TABS => Some((thing.id as usize, thing.x as f64)),
            _ => None,
        });
        things.collect()
    }

    /// Draws a line, with the place of its top left corner.
    pub fn draw(&self, canvas: &mut dyn Canvas, index: usize, at: Transform) {
        let (Some(line), Some(own)) = (self.layout.get(index), self.lines.get(index)) else { return };
        let place = at.pre_translate(0.0, own.baseline as f32);
        draw_highlights(canvas, &line, &self.tabs, place, own);
        if index == 0
            && let Some((layout, text, x)) = &self.sign
            && let Some(sign) = layout.get(0)
        {
            draw_line(canvas, &sign, (text, &[]), f32::MAX, place.pre_translate(*x, 0.0), own);
        }
        // An empty paragraph has a space in its line, which is not a part of the text.
        if !self.text.text.is_empty() {
            let end = if self.trims { end_of_letters(&line, &self.text.text) } else { f32::MAX };
            draw_line(canvas, &line, (&self.text.text, &self.tabs), end, place, own);
        }
        for item in line.items() {
            let PositionedLayoutItem::InlineBox(tab) = item else { continue };
            let leader = self.leaders.iter().find(|(id, ..)| *id == tab.id);
            if let Some((_, layout, text)) = leader
                && let Some(dots) = layout.get(0)
            {
                // The dots of several lines stand below each other.
                let x = tab.x + tab.width - layout.full_width();
                draw_line(canvas, &dots, (text, &[]), f32::MAX, place.pre_translate(x, 0.0), own);
            }
        }
    }

    /// The place in the typed text that is closest to a point of a line.
    pub fn hit(&self, line: usize, x: f64) -> usize {
        let Some(own) = self.layout.get(line) else { return 0 };
        let metrics = own.metrics();
        let middle = (metrics.block_min_coord + metrics.block_max_coord) / 2.0;
        let cursor = Cursor::from_point(&self.layout, x as f32, middle);
        let range = own.text_range();
        let mut at = cursor.index().clamp(range.start, range.end.max(range.start));
        // The end of a wrapped line is also the start of the next one. Stay on this one.
        if line + 1 < self.lines.len() && at == range.end && at > range.start {
            let last = self.text.text[..at].char_indices().next_back();
            at = last.map_or(at, |(index, _)| index).max(range.start);
        }
        self.text.to_typed(at)
    }

    fn cursor_at(&self, at: usize) -> Cursor {
        Cursor::from_byte_index(&self.layout, self.text.to_shown(at), Affinity::Downstream)
    }

    fn line_of(&self, cursor: Cursor) -> (usize, f64) {
        let place = cursor.geometry(&self.layout, 1.0);
        let middle = ((place.y0 + place.y1) / 2.0) as f32;
        let above = self.layout.lines().take_while(|line| line.metrics().block_max_coord <= middle);
        (above.count().min(self.lines.len().max(1) - 1), place.x0)
    }

    /// Where the cursor stands at a place in the typed text.
    pub fn caret(&self, at: usize) -> Caret {
        let (line, x) = self.line_of(self.cursor_at(at));
        // As high as the letters around it.
        let shown = self.text.to_shown(at);
        let runs = self.layout.get(line).into_iter().flat_map(|line| line.runs());
        let runs = runs.filter(|run| run.text_range().start <= shown).last();
        let first = || self.layout.get(line).and_then(|line| line.runs().next());
        let is_text = |run: &parley::layout::Run<Ink>| self.text.text.get(run.text_range()).is_some_and(|t| t != "\u{FFFC}");
        let reach = match runs.or_else(first).filter(is_text) {
            Some(run) => {
                let size = run.font_size() as f64;
                Reach { above: size * 0.95, below: size * 0.25 }
            }
            None => self.end,
        };
        Caret { line, x, above: reach.above, below: reach.below }
    }

    /// The parts of lines between two places: the line, its left and its right side.
    pub fn areas(&self, from: usize, to: usize) -> Vec<(usize, f64, f64)> {
        let selection = Selection::new(self.cursor_at(from), self.cursor_at(to));
        let areas = selection.geometry(&self.layout);
        areas.into_iter().map(|(area, line)| (line, area.x0, area.x1)).collect()
    }

    /// Where a step leads. `None` if that is out of this paragraph.
    pub fn step(&self, at: usize, step: Step) -> Option<usize> {
        let layout = &self.layout;
        let mut cursor = self.cursor_at(at);
        let one = Selection::from(cursor);
        match step {
            Step::LineStart => return Some(self.text.to_typed(one.line_start(layout, false).focus().index())),
            Step::LineEnd => {
                let line = self.line_of(cursor).0;
                let range = self.line_range(line);
                let text = &self.text.text;
                let shown = self.text.to_shown(range.end);
                let ends_with_break = shown > 0 && text[..shown].ends_with('\n');
                let is_last = line + 1 >= self.lines.len();
                if is_last && !ends_with_break || range.is_empty() {
                    return Some(range.end);
                }
                let last = text[..shown].char_indices().next_back().map_or(0, |(index, _)| index);
                return Some(self.text.to_typed(last).max(range.start));
            }
            _ => {}
        }
        // Some letters are not shown, and places next to them look the same.
        for _ in 0..64 {
            let index = cursor.index();
            let letter = |at: usize| Some(Cluster::from_byte_index(layout, at)?.text_range());
            let next = match step {
                Step::Left => index.checked_sub(1).and_then(letter).map_or(index, |range| range.start),
                Step::Right => letter(index).map_or(index, |range| range.end),
                Step::WordLeft => cursor.previous_logical_word(layout).index(),
                _ => cursor.next_logical_word(layout).index(),
            };
            if next == index {
                break;
            }
            cursor = Cursor::from_byte_index(layout, next, Affinity::Downstream);
            let to = self.text.to_typed(next);
            if to != at {
                return Some(to);
            }
        }
        // What is left are signs at the end that nobody sees, such as the end of the page.
        match step {
            Step::Left | Step::WordLeft if at > 0 => Some(0),
            Step::Right | Step::WordRight if at < self.text.typed => Some(self.text.typed),
            _ => None,
        }
    }

    /// The word around a place.
    pub fn word(&self, at: usize) -> (usize, usize) {
        let text = &self.text.text;
        let shown = self.text.to_shown(at);
        // Letters of a kind belong together. Chinese has no spaces, so each letter is a word.
        let kind = |c: char| match c {
            c if c.is_whitespace() => 0,
            c if fonts::is_asian(c) => 3,
            c if c.is_alphanumeric() || c == '_' || c == '\'' => 1,
            _ => 2,
        };
        let next = text[shown..].chars().next().or_else(|| text[..shown].chars().next_back());
        let Some(own) = next.map(kind) else { return (at, at) };
        let before = text[..shown].chars().rev().take_while(|&c| kind(c) == own && own != 3);
        let start = shown - before.map(char::len_utf8).sum::<usize>();
        let after = text[shown..].chars().take_while(|&c| kind(c) == own);
        let after = after.take(if own == 3 { 1 } else { usize::MAX });
        let end = shown + after.map(char::len_utf8).sum::<usize>();
        (self.text.to_typed(start), self.text.to_typed(end))
    }
}

fn set(tools: &mut Tools<Ink>, paragraph: &Paragraph, width: f64, rules: &Rules, room: Option<Room>) -> TextLayout {
    let source = Source::new(paragraph, rules.splits_ends);
    let format = &paragraph.format;
    let first = paragraph.first_style();
    let own_indent = format.first_letters.map_or(format.first, |letters| letters * first.size);
    // Something has to fit, however large the distances are.
    let left = format.left.min(width - 10.0).max(-width);
    let inner = width - left - format.right;
    let inner = if inner < 10.0 { (width - left).max(10.0) } else { inner };

    let mut indent = own_indent;
    let sign = paragraph.sign.as_ref().filter(|sign| !sign.text.is_empty()).map(|sign| {
        let (layout, x, end) = place_sign(tools, sign, left + own_indent, paragraph, rules);
        indent = end - left;
        (layout, sign.text.clone(), x)
    });

    // A paragraph without letters still has a line.
    let text = if source.shown.text.is_empty() { " " } else { source.shown.text.as_str() };
    let mut styles = Vec::new();
    for part in &source.parts {
        styles.push((part.range.clone(), properties(tools, part.style, part.is_asian, part.is_small, rules)));
    }
    let base = properties(tools, first, first.is_asian, false, rules);
    let direction = if format.is_rtl { BaseDirection::Rtl } else { BaseDirection::Ltr };
    let mut spaces = spaces_between(&source, &paragraph.format);
    let spots = google_spots(text, rules.origin);
    let build = |tools: &mut Tools<Ink>, spaces: &[(Range<usize>, f32)]| {
        let mut builder = tools.layouts.ranged_builder(&mut tools.fonts, text, 1.0, false);
        base.iter().for_each(|property| builder.push_default(property.clone()));
        builder.push_default(StyleProperty::OverflowWrap(OverflowWrap::Anywhere));
        for (range, properties) in &styles {
            properties.iter().for_each(|property| builder.push(property.clone(), range.clone()));
        }
        for (range, space) in spaces {
            builder.push(StyleProperty::LetterSpacing(*space), range.clone());
        }
        for (range, property) in &spots {
            builder.push(property.clone(), range.clone());
        }
        builder.set_base_direction(direction);
        match rules.origin {
            Origin::Google => builder.set_line_break_override(Some(&google_break)),
            Origin::Other => builder.set_line_break_override(Some(&word_break)),
            Origin::Here => {}
        }
        let new = |id: u64, index: usize, width: f32| InlineBox {
            id,
            index,
            width,
            height: 0.0,
            baseline: None,
            vertical_align: VerticalAlign::BASELINE,
        };
        let tabs = source.tabs.iter().enumerate().map(|(n, at)| new(TABS + n as u64, *at, 0.0));
        let things = source.things.iter().map(|(at, n)| new(*n as u64, *at, paragraph.things[*n].width as f32));
        let mut boxes: Vec<InlineBox> = tabs.chain(things).collect();
        boxes.sort_by_key(|own| own.index);
        boxes.into_iter().for_each(|own| builder.push_inline_box(own));
        let mut layout = builder.build(text);
        layout.set_text_indent(indent as f32, IndentOptions::default());
        layout
    };
    let mut layout = build(tools, &spaces);
    let align = match format.align {
        // Which side is the start depends on the direction of the text.
        Align::Left if format.is_rtl => Alignment::Right,
        Align::Left => Alignment::Left,
        Align::Center => Alignment::Center,
        Align::Right => Alignment::Right,
        Align::Justify => Alignment::Justify,
    };
    let bounds = Bounds { left, inner, hanging: own_indent < 0.0 };
    let usual = end_reach(tools, first, rules);
    let usual = line_height(usual.above + usual.below, format.line, format.on_grid.then_some(rules.grid).flatten());
    let around = room.map(|room| Around { room, left, inner, usual });
    if !source.tabs.is_empty() {
        set_tabs(&mut layout, &format.tabs, &source.tabs, &bounds, rules.tab, text);
    }
    layout.set_alignment(align, AlignmentOptions::default());
    let is_even = align == Alignment::Justify;
    let free = if is_even && rules.squeezes && !format.is_rtl { spaces_of(&mut layout, text) } else { Vec::new() };
    let (mut gaps, squeezed) = break_lines(&mut layout, &bounds, around.as_ref(), format.hangs, text, &free);
    if is_even {
        let mut more = if source.tabs.is_empty() { spread(&layout, text, &squeezed) } else { Vec::new() };
        more.extend(squeezed.into_iter().flat_map(|(_, spaces)| spaces));
        if !more.is_empty() {
            for (place, more) in more {
                match spaces.iter_mut().find(|(range, _)| *range == place) {
                    Some((_, space)) => *space += more,
                    None => {
                        let own = source.style_at(place.start).map_or(0.0, |part| own_space(part, rules));
                        spaces.push((place, own + more));
                    }
                }
            }
            layout = build(tools, &spaces);
            if !source.tabs.is_empty() {
                set_tabs(&mut layout, &format.tabs, &source.tabs, &bounds, rules.tab, text);
            }
            layout.set_alignment(align, AlignmentOptions::default());
            (gaps, _) = break_lines(&mut layout, &bounds, around.as_ref(), format.hangs, text, &[]);
        }
    }
    let leaders = leaders(tools, &layout, &source, &format.tabs, &bounds, rules);
    let end = end_reach(tools, &paragraph.end, rules);
    let start = paragraph.sign.as_ref().filter(|_| sign.is_some()).map(|sign| sign_reach(tools, sign, rules));
    // The line of a horizontal rule is as high as letters would be there.
    let is_rule = |run: &&crate::words::Run| matches!(run.shown, Shown::Thing(index) if paragraph.things[index].is_rule);
    let rule = paragraph.runs.iter().find(is_rule).map(|run| end_reach(tools, &run.style, rules));
    let picture = |index: usize| {
        let is_own = |run: &&crate::words::Run| matches!(run.shown, Shown::Thing(own) if own == index);
        let run = paragraph.runs.iter().find(is_own).filter(|_| !paragraph.things[index].is_rule)?;
        let own = end_reach(tools, &run.style, rules);
        Some(if rules.counts_ends { own.max(end) } else { own })
    };
    let pictures = (0..paragraph.things.len()).map(picture).collect();
    let reaches = Reaches { start, end: rule.unwrap_or(end), pictures };
    let mut lines = place_lines(&layout, &source, paragraph, rules, &reaches, &gaps);
    if let (Origin::Google, Spacing::Share(share)) = (rules.origin, format.line) {
        let height = natural_of(tools, &source, paragraph) * share / largest(paragraph);
        even_lines(&mut lines, &layout, &source, paragraph, height);
    }
    let things = source.things.len();
    let trims = !rules.underlines_ends && !format.is_rtl;
    let tabs = source.tabs.iter().filter_map(|at| source.style_at(*at)).map(|part| ink(part.style, false, rules)).collect();
    TextLayout { layout, text: source.shown, lines, sign, leaders, tabs, things, end, trims }
}

fn own_space(part: &Part, rules: &Rules) -> f32 {
    (part.style.spacing + if part.is_asian { rules.letter_grid } else { 0.0 }) as f32
}

/// The sides of a paragraph inside of its area.
struct Bounds {
    left: f64,
    inner: f64,
    /// The first line begins before the others.
    hanging: bool,
}

/// Things that the text flows around.
struct Around<'a> {
    room: Room<'a>,
    left: f64,
    inner: f64,
    /// The height that lines have most likely.
    usual: f64,
}

/// Sets the sign of a list. Returns it with its left side and the place where the text begins.
fn place_sign(tools: &mut Tools<Ink>, sign: &Sign, at: f64, paragraph: &Paragraph, rules: &Rules) -> (Layout<Ink>, f32, f64) {
    let layout = set_line(tools, &sign.text, &sign.style, rules);
    let width = layout.full_width() as f64;
    let x = at - width * sign.align;
    let end = x + width;
    let left = paragraph.format.left;
    let text = match sign.suffix {
        Suffix::Nothing => end,
        Suffix::Space => end + sign.style.size * 0.25,
        Suffix::Tab => {
            let own = paragraph.format.tabs.iter().map(|tab| tab.at).find(|at| *at > end + 0.5);
            let hanging = (left > end - 0.5).then_some(left);
            let usual = ((end + 0.5) / rules.tab).floor() * rules.tab + rules.tab;
            match (own, hanging) {
                (Some(own), Some(hanging)) => own.min(hanging),
                (own, hanging) => own.or(hanging).unwrap_or(usual),
            }
        }
    };
    (layout, x as f32, text)
}

/// Commas and full stops that may stand in the margin.
const HANGING: &str = "\u{3001}\u{3002}\u{FF0C}\u{FF0E}";

/// How much smaller spaces can get, so that one more word fits into a line. Word does so since 2013,
/// but only if they would get wider by about twice as much otherwise.
const SQUEEZE: f32 = 0.25;
const WIDEN: f32 = 1.9;

/// A space in a text: the bytes, where it begins if everything was one line, and how wide it is. Tabs
/// and pictures are in here as well, but have no width.
struct Space {
    range: Range<usize>,
    from: f32,
    width: f32,
}

fn spaces_of(layout: &mut Layout<Ink>, text: &str) -> Vec<Space> {
    layout.break_all_lines(None);
    let mut from = 0.0;
    let mut spaces = Vec::new();
    for run in layout.lines().flat_map(|line| line.runs().collect::<Vec<_>>()) {
        for cluster in run.clusters() {
            let (range, width) = (cluster.text_range(), cluster.advance());
            match text.get(range.clone()) {
                Some(" ") => spaces.push(Space { range, from, width }),
                Some(own) if own.starts_with(THING) => spaces.push(Space { range, from, width: 0.0 }),
                _ => {}
            }
            from += width;
        }
    }
    spaces
}

/// Lines with smaller spaces: their numbers, and how much each space of them changes.
type Squeezed = Vec<(usize, Vec<(Range<usize>, f32)>)>;

/// Breaks the text into lines. Returns how much space there is above each of them, because things
/// that the text flows around leave no room. The spaces are only given if they can get smaller.
fn break_lines(layout: &mut Layout<Ink>, bounds: &Bounds, around: Option<&Around>, hangs: bool, text: &str, spaces: &[Space]) -> (Vec<f64>, Squeezed) {
    // Lines that are a bit longer, for a comma in the margin.
    let mut longer: Vec<(usize, f32)> = Vec::new();
    loop {
        let mut gaps = Vec::new();
        let mut squeezed = Vec::new();
        let mut top = 0.0;
        // Where the line begins if everything was one line.
        let mut from = 0.0;
        let most = longer.iter().map(|(_, more)| *more).fold(0.0, f32::max);
        let mut breaker = layout.break_lines();
        let most = (bounds.left.abs() + bounds.inner) as f32 + most;
        breaker.state_mut().set_layout_max_advance(if spaces.is_empty() { most } else { most * (1.0 + SQUEEZE) });
        for index in 0.. {
            let mut gap = 0.0;
            let (mut x, mut width) = (bounds.left, bounds.inner);
            if let Some(around) = around {
                // Looks further down until there is a place with some room.
                for _ in 0..2000 {
                    let own = (around.room)(top + gap, around.usual);
                    if let Some((left, room)) = own.filter(|(_, room)| *room >= 36.0) {
                        let right = (left + room).min(around.left + around.inner);
                        x = left.max(around.left);
                        width = (right - x).max(10.0);
                        break;
                    }
                    gap += 4.0;
                }
                // The line begins right below what was in its way.
                while gap > 0.0 && (around.room)(top + gap - 0.25, around.usual).is_some_and(|(_, room)| room >= 36.0) {
                    gap -= 0.25;
                }
            }
            let more = longer.iter().find(|(line, _)| *line == index).map_or(0.0, |(_, more)| *more);
            let width = width as f32 + more;
            let state = breaker.state_mut();
            state.set_line_x(x as f32);
            state.set_line_max_advance(width);
            let Some(end) = breaker.break_next() else { break };
            if let (YieldData::LineBreak(line), false) = (end, spaces.is_empty()) {
                let mut advance = line.metrics.advance;
                // Only what is behind a tab can move.
                let inside = |to: f32| {
                    let place = |at: f32| spaces.partition_point(|space| space.from + space.width / 2.0 < at);
                    let own = &spaces[place(from)..place(to + 0.05)];
                    let start = own.iter().rposition(|space| space.width == 0.0).map_or(0, |tab| tab + 1);
                    own[start..].iter()
                };
                let sum = |to: f32| inside(to).map(|space| space.width).sum::<f32>();
                let free = sum(from + advance);
                if line.reason == BreakReason::Regular && free > 0.0 {
                    let own = advance - line.metrics.hanging_advance;
                    let wider = (width - line.metrics.indent - own) / sum(from + own).max(0.1);
                    // Tries again with more room, and then with less, until only one more word fits.
                    let mut most = width + free * SQUEEZE;
                    let mut more = None;
                    loop {
                        breaker.revert();
                        breaker.state_mut().set_line_max_advance(most);
                        let Some(YieldData::LineBreak(line)) = breaker.break_next() else { break };
                        if line.metrics.advance < advance + 0.05 {
                            break;
                        }
                        most = line.metrics.indent + line.metrics.advance - line.metrics.hanging_advance - 0.05;
                        more = Some(line.metrics);
                    }
                    let changes = more.and_then(|more| {
                        let own = more.advance - more.hanging_advance;
                        let over = own - (width - more.indent) + 0.05;
                        let smaller = over / sum(from + own).max(0.1);
                        let changes = || inside(from + own).map(|space| (space.range.clone(), -smaller * space.width));
                        (smaller <= SQUEEZE.min(wider / WIDEN)).then(|| (more.advance, changes().collect::<Vec<_>>()))
                    });
                    let mut own = width;
                    if let Some((longer, changes)) = changes {
                        (advance, own) = (longer, most + 0.1);
                        squeezed.push((index, changes));
                    }
                    breaker.revert();
                    breaker.state_mut().set_line_max_advance(own);
                    breaker.break_next();
                }
                from += advance;
            }
            top += gap + around.map_or(0.0, |around| around.usual);
            gaps.push(gap);
        }
        breaker.finish();
        let new = hangs.then(|| next_hanging(layout, text, &longer)).flatten();
        match new {
            Some(new) => longer.push(new),
            None => return (gaps, squeezed),
        }
    }
}

/// The first line that could keep its last letter if the comma after it stood in the margin.
fn next_hanging(layout: &Layout<Ink>, text: &str, known: &[(usize, f32)]) -> Option<(usize, f32)> {
    let start = known.last().map_or(0, |(line, _)| line + 1);
    for index in start..layout.len().max(1) - 1 {
        let next = layout.get(index + 1)?;
        let mut letters = text[next.text_range()].char_indices();
        let (Some((_, first)), Some((second, sign))) = (letters.next(), letters.next()) else { continue };
        if !fonts::is_asian(first) || !HANGING.contains(sign) || HANGING.contains(first) {
            continue;
        }
        let from = next.text_range().start;
        let mut clusters = next.runs().flat_map(|run| run.clusters().collect::<Vec<_>>());
        let mut width = |at: usize| clusters.find(|c| c.text_range().contains(&(from + at))).map(|c| c.advance());
        let (own, sign) = (width(0)?, width(second)?);
        let metrics = *layout.get(index)?.metrics();
        let room = metrics.inline_max_coord - metrics.inline_min_coord;
        let free = room - metrics.indent - metrics.advance + metrics.hanging_advance;
        if own <= free + 0.05 && own + sign > free {
            return Some((index, sign + 0.1));
        }
    }
    None
}

/// Latin letters and numbers have some space to the Chinese ones next to them.
fn spaces_between(source: &Source, format: &Format) -> Vec<(Range<usize>, f32)> {
    let mut spaces = Vec::new();
    let text = &source.shown.text;
    if !text.contains(fonts::is_ideograph) {
        return spaces;
    }
    let is_latin = |c: char| match c.is_numeric() {
        true => format.spaces_digits && !fonts::is_asian(c),
        false => format.spaces_asian && c.is_alphabetic() && !fonts::is_asian(c),
    };
    let pairs = text.char_indices().zip(text.chars().skip(1));
    for ((at, a), b) in pairs {
        if fonts::is_ideograph(a) && is_latin(b) || is_latin(a) && fonts::is_ideograph(b) {
            let Some(part) = source.style_at(at) else { continue };
            let space = part.style.spacing + part.style.size / 4.0;
            spaces.push((at..at + a.len_utf8(), space as f32));
        }
    }
    spaces
}

/// Lines that fill the whole width have wider spaces. Chinese has no spaces, so there all letters
/// move apart. Returns the letters that need more space behind them, and how much.
fn spread(layout: &Layout<Ink>, text: &str, squeezed: &Squeezed) -> Vec<(Range<usize>, f32)> {
    let mut found = Vec::new();
    for (index, line) in layout.lines().take(layout.len().max(1) - 1).enumerate() {
        let start = line.text_range().start;
        let own = &text[line.text_range()];
        let is_done = squeezed.iter().any(|(line, _)| *line == index);
        if is_done || own.ends_with('\n') || !own.contains(fonts::is_asian) {
            continue;
        }
        let own = own.trim_end_matches(' ');
        let pairs = own.char_indices().zip(own.chars().skip(1));
        let is_free = |c: char| c == ' ' || fonts::is_asian(c);
        let places = pairs.filter(|((_, a), b)| is_free(*a) || fonts::is_asian(*b));
        let places: Vec<_> = places.map(|((at, a), _)| start + at..start + at + a.len_utf8()).collect();
        let metrics = line.metrics();
        let room = metrics.inline_max_coord - metrics.inline_min_coord;
        // A bit less, so that the line does not break earlier.
        let free = room - metrics.indent - metrics.advance + metrics.hanging_advance - 0.05;
        if free > 0.0 && !places.is_empty() {
            let each = free / places.len() as f32;
            found.extend(places.into_iter().map(|place| (place, each)));
        }
    }
    found
}

/// Widens each tab so that the text after it begins at the next stop.
fn set_tabs(layout: &mut Layout<Ink>, stops: &[Tab], tabs: &[usize], bounds: &Bounds, usual: f64, text: &str) {
    layout.set_alignment(Alignment::Left, AlignmentOptions::default());
    let inner = bounds.inner as f32;
    // Which box belongs to a tab.
    let boxes: Vec<usize> = (0..tabs.len())
        .filter_map(|n| layout.inline_boxes().position(|own| own.id == TABS + n as u64))
        .collect();
    for (index, &own_box) in boxes.iter().enumerate() {
        layout.break_all_lines(Some(inner));
        let caret = |at: usize| layout.primary_caret(at).map(|(line, x)| (line.metrics().baseline, x as f64));
        let Some((line, x)) = caret(tabs[index]) else { continue };
        let x = x + bounds.left;
        let own = stops.iter().find(|stop| stop.at > x + 0.5).copied();
        let next = ((x + 0.5) / usual).floor() * usual + usual;
        // Hanging paragraphs have a stop where their other lines begin.
        let hanging = (bounds.hanging && x + 0.5 < bounds.left).then_some(bounds.left);
        let plain = |at| Tab { at, align: TabAlign::Left, leader: None };
        let stop = match (own, hanging) {
            (Some(own), Some(hanging)) if hanging < own.at => plain(hanging),
            (own, hanging) => own.unwrap_or(plain(hanging.unwrap_or(next))),
        };
        // The text up to the next tab, for stops that it does not begin at.
        let start = tabs[index] + THING.len_utf8();
        let line_end = text[start..].find('\n').map_or(text.len(), |at| start + at);
        let end = tabs.get(index + 1).copied().unwrap_or(line_end).min(line_end);
        let end = match stop.align {
            TabAlign::Decimal => text[start..end].find('.').map_or(end, |at| start + at),
            _ => end,
        };
        let after = match (caret(start), caret(end)) {
            (Some((_, from)), Some((below, to))) if below == line => to - from,
            _ => 0.0,
        };
        let share = match stop.align {
            TabAlign::Left => 0.0,
            TabAlign::Center => 0.5,
            TabAlign::Right | TabAlign::Decimal => 1.0,
        };
        // Stops behind the right side only reach that far.
        let most = bounds.left + bounds.inner - x - after - 0.1;
        let mut width = stop.at - x - after * share;
        if share > 0.0 {
            width = width.min(most);
        }
        layout.edit_inline_box(own_box, |tab| tab.width = width.max(1.0) as f32);
    }
}

/// Dots and lines that fill the space of a tab.
fn leaders(tools: &mut Tools<Ink>, layout: &Layout<Ink>, source: &Source, stops: &[Tab], bounds: &Bounds, rules: &Rules) -> Vec<(u64, Layout<Ink>, String)> {
    let mut leaders = Vec::new();
    if source.tabs.is_empty() || stops.iter().all(|stop| stop.leader.is_none()) {
        return leaders;
    }
    for item in layout.lines().flat_map(|line| line.items()) {
        let PositionedLayoutItem::InlineBox(tab) = item else { continue };
        let Some(index) = tab.id.checked_sub(TABS) else { continue };
        let x = tab.x as f64;
        let stop = stops.iter().find(|stop| stop.at > x + 0.5);
        let Some(leader) = stop.and_then(|stop| stop.leader).filter(|_| x < bounds.left + bounds.inner) else { continue };
        let Some(part) = source.style_at(source.tabs[index as usize]) else { continue };
        let style = Style { link: None, underline: Underline::None, ..part.style.clone() };
        let one = set_line(tools, &String::from(leader).repeat(10), &style, rules).full_width() / 10.0;
        let count = (tab.width / one.max(0.5)).floor().min(2000.0) as usize;
        let text = String::from(leader).repeat(count);
        leaders.push((tab.id, set_line(tools, &text, &style, rules), text));
    }
    leaders
}

/// How high a line is that needs this much. On a grid, the letters take as many whole steps as they need,
/// and the spacing only counts if it asks for more than that.
fn line_height(natural: f64, spacing: Spacing, grid: Option<f64>) -> f64 {
    let on_grid = |height: f64| match grid {
        Some(pitch) => ((height - 0.01) / pitch).ceil().max(1.0) * pitch,
        None => height,
    };
    match (spacing, grid) {
        (Spacing::Share(share), Some(pitch)) => on_grid(natural).max(pitch * share),
        (Spacing::Share(share), None) => natural * share,
        (Spacing::AtLeast(least), _) => on_grid(natural.max(least)),
        (Spacing::Exactly(height), _) => height,
    }
}

/// How far things reach that are not letters of a line.
struct Reaches {
    /// The sign of a list, in the first line.
    start: Option<Reach>,
    /// The end of the paragraph.
    end: Reach,
    /// The letters that would stand where the pictures are. `None` for horizontal rules.
    pictures: Vec<Option<Reach>>,
}

fn place_lines(layout: &Layout<Ink>, source: &Source, paragraph: &Paragraph, rules: &Rules, reaches: &Reaches, gaps: &[f64]) -> Vec<Line> {
    let grid = rules.grid.filter(|_| paragraph.format.on_grid);
    let spacing = paragraph.format.line;
    let mut lines = Vec::new();
    let mut top = 0.0;
    let count = layout.len();
    for (index, line) in layout.lines().enumerate() {
        let mut reach = Reach { above: 0.0, below: 0.0 };
        let mut thing = 0.0_f64;
        let mut picture = None;
        let mut has_letters = false;
        for item in line.items() {
            match item {
                PositionedLayoutItem::GlyphRun(run) => {
                    let part = source.style_at(run.run().text_range().start);
                    let size = run.style().brush.size as f64;
                    let own = reach_in(run.run(), part.filter(|part| part.is_asian).map(|part| part.style), size);
                    let shift = run.style().brush.shift as f64;
                    reach = reach.max(Reach { above: own.above + shift, below: own.below - shift });
                    has_letters = true;
                }
                PositionedLayoutItem::InlineBox(own) if own.id < TABS => {
                    thing = thing.max(paragraph.things[own.id as usize].height);
                    picture = reaches.pictures[own.id as usize].map(|own: Reach| own.max(picture.unwrap_or(own)));
                }
                PositionedLayoutItem::InlineBox(_) => {}
            }
        }
        // The end of the paragraph counts as well, but only if there is nothing else.
        if !has_letters || source.shown.text.is_empty() {
            // Word has no room for letters below pictures that are alone in a line, but Google Docs has.
            // Things that are as small as letters, such as check boxes, stand where letters would.
            let alone = picture.filter(|own| rules.origin == Origin::Other && thing > own.above);
            reach = alone.map_or(reaches.end, |own| Reach { above: own.above + own.below, below: 0.0 });
        }
        // So does the sign of a list.
        if let Some(start) = reaches.start.filter(|_| index == 0) {
            reach = reach.max(start);
        }
        let natural = reach.above + reach.below;
        let mut height = line_height(natural, spacing, grid);
        let mut spare = (height - natural).max(0.0);
        let mut baseline = match spacing {
            // Most of a fixed height is above the letters.
            Spacing::Exactly(_) => height * 0.8,
            // On a grid, two thirds of the free room are above the letters.
            Spacing::Share(_) if grid.is_some() => (height - natural) * 2.0 / 3.0 + reach.above,
            // Wider lines have their room below the letters, narrower ones lose it above.
            Spacing::Share(share) => reach.above - if share < 1.0 { natural - height } else { 0.0 },
            Spacing::AtLeast(_) => height - reach.below - if grid.is_some() { (height - natural) / 2.0 } else { 0.0 },
        };
        if thing > baseline && !matches!(spacing, Spacing::Exactly(_)) {
            // Below a picture is the room for the letters, and that of wider lines. Lines do not get
            // wider by the height of the picture.
            let is_free = matches!(spacing, Spacing::Share(_)) && grid.is_none();
            let above = if is_free && rules.origin != Origin::Other { google_height(thing) } else { thing };
            height = above + if is_free { reach.below + height - natural } else { height - baseline };
            (baseline, spare) = (above, if is_free { spare } else { 0.0 });
        }
        top += gaps.get(index).copied().unwrap_or(0.0);
        let range = line.text_range();
        let is_last = index + 1 == count;
        let mut ends = source.page_ends.iter().filter(|(at, _)| range.contains(at) || is_last && *at >= range.end);
        lines.push(Line { top, height, baseline, spare, end: ends.next().map(|(_, end)| *end) });
        top += height;
    }
    lines
}

/// Google Docs gives lines the same height in all fonts: only the size of the letters counts. The
/// height is the one for one point of it.
fn even_lines(lines: &mut [Line], layout: &Layout<Ink>, source: &Source, paragraph: &Paragraph, height: f64) {
    let mut moved = 0.0;
    for (index, (own, line)) in lines.iter_mut().zip(layout.lines()).enumerate() {
        let mut size = 0.0_f64;
        let mut thing = 0.0_f64;
        for item in line.items() {
            match item {
                PositionedLayoutItem::GlyphRun(run) => {
                    let letters = source.shown.text.get(run.run().text_range()).unwrap_or_default();
                    let has_letters = letters.contains(|c: char| !c.is_whitespace());
                    size = size.max(if has_letters { run.style().brush.size as f64 } else { 0.0 });
                }
                PositionedLayoutItem::InlineBox(own) if own.id < TABS => thing = thing.max(paragraph.things[own.id as usize].height),
                PositionedLayoutItem::InlineBox(_) => {}
            }
        }
        if size == 0.0 {
            let part = source.style_at(line.text_range().start).filter(|_| thing == 0.0 && !source.shown.text.is_empty());
            size = part.map_or(paragraph.end.size, |part| part.style.size);
        }
        let sign = paragraph.sign.as_ref().filter(|_| index == 0);
        let size = sign.map_or(size, |sign| size.max(sign.style.size));
        let was = own.height;
        own.top += moved;
        own.height = (height * size / PIXEL).round() * PIXEL;
        own.baseline = GOOGLE_BASELINE * size;
        own.spare = 0.0;
        if thing > 0.0 {
            let more = (google_height(thing) - own.baseline).max(0.0);
            own.height = ((own.height + more) / PIXEL).round() * PIXEL;
            own.baseline += more;
        }
        moved += own.height - was;
    }
}

/// Pictures in a line of Google Docs have some room above them.
fn google_height(picture: f64) -> f64 {
    ((picture / PIXEL).round() + 2.0) * PIXEL
}

/// How far below the top of a line the letters stand in Google Docs, for one point of their size.
const GOOGLE_BASELINE: f64 = 0.96;

// ---- Drawing ----

/// Where the lines below and across letters begin, seen from the baseline, and how high they are, as
/// shares of the size of the letters. Every font has its own idea of this, but what goes across Latin
/// and Chinese letters should be one straight bar.
const UNDERLINE: (f32, f32) = (0.12, 0.055);
const STRIKE: (f32, f32) = (-0.32, 0.055);

/// A bar along letters.
#[derive(Clone, Copy)]
struct Bar {
    from: f32,
    to: f32,
    color: Color,
    kind: Underline,
    /// The size of the largest letters.
    size: f32,
}

/// Where the last letter of a line ends that is not a space.
fn end_of_letters(line: &parley::Line<Ink>, text: &str) -> f32 {
    let mut end = f32::MIN;
    for item in line.items() {
        match item {
            PositionedLayoutItem::GlyphRun(run) => {
                let mut ranges = glyph_ranges(&run);
                for glyph in run.positioned_glyphs() {
                    if text.get(ranges.next().unwrap_or(0..0)) != Some(" ") {
                        end = end.max(glyph.x + glyph.advance);
                    }
                }
            }
            PositionedLayoutItem::InlineBox(own) => end = end.max(own.x + own.width),
        }
    }
    end
}

/// The bars that a line needs, up to a place at its end. The largest letters decide about those that
/// touch each other.
fn bars(line: &parley::Line<Ink>, tabs: &[Ink], end: f32, pick: impl Fn(&Ink) -> Option<(Color, Underline)>) -> Vec<Bar> {
    let mut bars: Vec<Bar> = Vec::new();
    // Where the bars that touch each other begin.
    let mut first = None;
    for item in line.items() {
        let (from, width, look, size) = match &item {
            PositionedLayoutItem::GlyphRun(run) => {
                (run.offset(), run.advance(), pick(&run.style().brush), run.run().font_size())
            }
            PositionedLayoutItem::InlineBox(own) => {
                let tab = own.id.checked_sub(TABS).and_then(|index| tabs.get(index as usize));
                (own.x, own.width, tab.and_then(&pick), tab.map_or(0.0, |tab| tab.size))
            }
        };
        let to = (from + width).min(end);
        if to <= from {
            continue;
        }
        let Some((color, kind)) = look else {
            first = None;
            continue;
        };
        let new = Bar { from, to, color, kind, size };
        let start = *first.get_or_insert(bars.len());
        match bars[start..].last_mut() {
            Some(last) if last.color == color && last.kind == kind => last.to = new.to,
            Some(last) => {
                last.to = from;
                bars.push(new);
            }
            None => bars.push(new),
        }
        let size = bars[start..].iter().map(|bar| bar.size).fold(new.size, f32::max);
        bars[start..].iter_mut().for_each(|bar| bar.size = size);
    }
    bars
}

fn draw_bars(canvas: &mut dyn Canvas, bars: Vec<Bar>, (start, height): (f32, f32), at: Transform) {
    for bar in bars {
        let mut fill = |x: f32, y: f32, w: f32, h: f32| {
            if let Some(path) = (Area { x, y, w, h }).path() {
                canvas.fill(&path, &Paint::Solid(bar.color), FillRule::Winding, at);
            }
        };
        let (y, h) = (start * bar.size, (height * bar.size).max(0.4));
        let width = bar.to - bar.from;
        match bar.kind {
            Underline::Double => {
                fill(bar.from, y - h * 0.4, width, h * 0.7);
                fill(bar.from, y + h, width, h * 0.7);
            }
            Underline::Thick => fill(bar.from, y, width, h * 2.0),
            Underline::Dotted | Underline::Dashed => {
                let dash = if bar.kind == Underline::Dotted { h } else { h * 4.0 };
                let step = dash + if bar.kind == Underline::Dotted { h } else { h * 2.0 };
                for n in 0..((width / step).ceil() as usize).min(5000) {
                    let x = bar.from + step * n as f32;
                    fill(x, y, dash.min(bar.to - x), h);
                }
            }
            _ => fill(bar.from, y, width, h),
        }
    }
}

/// Highlights are as high as their line, so that those of several lines touch each other.
fn draw_highlights(canvas: &mut dyn Canvas, line: &parley::Line<Ink>, tabs: &[Ink], at: Transform, own: &Line) {
    for bar in bars(line, tabs, f32::MAX, |ink| Some((ink.highlight?, Underline::Single))) {
        let above = (bar.size * 1.0).min(own.baseline as f32);
        let below = (bar.size * 0.28).min((own.height - own.baseline).max(0.0) as f32);
        let area = Area { x: bar.from, y: -above, w: bar.to - bar.from, h: above + below };
        if let Some(path) = area.path() {
            canvas.fill(&path, &Paint::Solid(bar.color), FillRule::Winding, at);
        }
    }
}

/// Draws a line, with its baseline at 0. Underlines go up to `end`.
fn draw_line(canvas: &mut dyn Canvas, line: &parley::Line<Ink>, (text, tabs): (&str, &[Ink]), end: f32, at: Transform, own: &Line) {
    let below = bars(line, tabs, end, |ink| (ink.underline != Underline::None).then_some((ink.color, ink.underline)));
    draw_bars(canvas, below, UNDERLINE, at);
    let across = bars(line, tabs, end, |ink| ink.is_struck.then_some((ink.color, Underline::Single)));
    draw_bars(canvas, across, STRIKE, at);
    for item in line.items() {
        let PositionedLayoutItem::GlyphRun(run) = item else { continue };
        let ink = &run.style().brush;
        if let Some(link) = &ink.link {
            let area = Area { x: run.offset(), y: -own.baseline as f32, w: run.advance(), h: own.height as f32 };
            canvas.link(area, link, at);
        }
        // The glyphs of a run come without the letters they stand for, so go through both.
        let mut glyphs = Vec::new();
        let mut ranges = glyph_ranges(&run);
        for glyph in run.positioned_glyphs() {
            let range = ranges.next().unwrap_or(0..0);
            let letter = text.get(range.clone()).and_then(|t| t.chars().next());
            if matches!(letter, Some('\n' | '\t' | THING | '\u{AD}')) {
                continue;
            }
            glyphs.push(Glyph {
                id: glyph.id,
                x: glyph.x,
                y: glyph.y - run.baseline() - ink.shift,
                advance: glyph.advance,
                range,
                is_upright: false,
            });
        }
        let synthesis = run.run().synthesis();
        let coords: Vec<i16> = run.run().normalized_coords().iter().map(|c| c.to_bits()).collect();
        let axes = synthesis.variation_settings().map(|(tag, value)| (tag.to_bytes(), value));
        let axes: Vec<_> = axes.collect();
        canvas.letters(
            &Letters {
                font: run.run().font(),
                coords: &coords,
                axes: &axes,
                size: run.run().font_size(),
                color: ink.color,
                fake_bold: synthesis.embolden(),
                slant: synthesis.skew().map_or(0.0, |angle| -angle.to_radians().tan()),
                glyphs,
                text,
            },
            at,
        );
    }
}

/// The letters that each glyph of a run stands for, in the order in which they are drawn.
fn glyph_ranges<'a>(run: &parley::GlyphRun<'a, Ink>) -> impl Iterator<Item = Range<usize>> {
    let start = run.offset();
    let end = start + run.advance();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut x = None;
    for cluster in run.run().visual_clusters() {
        // Letters that are joined into one sign belong to it together.
        if cluster.is_ligature_continuation()
            && let Some(last) = ranges.last_mut()
        {
            let own = cluster.text_range();
            *last = last.start.min(own.start)..last.end.max(own.end);
        }
        let from = *x.get_or_insert_with(|| cluster.visual_offset().unwrap_or(start));
        let middle = from + cluster.advance() / 2.0;
        x = Some(from + cluster.advance());
        let is_inside = middle >= start - 0.01 && middle <= end + 0.01;
        if is_inside && cluster.style_index() == run.style_index() {
            ranges.extend(cluster.glyphs().map(|_| cluster.text_range()));
        }
    }
    ranges.into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::styles::Format;
    use crate::words::Run;

    fn paragraph(text: &str) -> Paragraph {
        let style = Style { size: 12.0, latin: Some("Arial".to_owned()), ..Style::default() };
        Paragraph {
            runs: vec![Run { typed: text.to_owned(), style: style.clone(), shown: Shown::Same, note: None }],
            format: Format::default(),
            end: style,
            sign: None,
            things: Vec::new(),
            floats: Vec::new(),
            has_notes: false,
        }
    }

    fn lay(paragraph: &Paragraph, width: f64) -> TextLayout {
        TextLayout::new(paragraph, width, &Rules::default(), None)
    }

    fn lines(layout: &TextLayout) -> Vec<Range<usize>> {
        (0..layout.lines.len()).map(|line| layout.line_range(line)).collect()
    }

    #[test]
    fn lines_have_the_height_of_word() {
        let mut p = paragraph("Hello");
        let layout = lay(&p, 200.0);
        // Arial: 0.905 + 0.212 + 0.033.
        assert!((layout.height() - 12.0 * 1.149).abs() < 0.05, "{}", layout.height());
        p.format.line = Spacing::Share(2.0);
        assert!((lay(&p, 200.0).height() - 24.0 * 1.149).abs() < 0.1);
        p.format.line = Spacing::Exactly(30.0);
        let line = lay(&p, 200.0).lines.remove(0);
        assert_eq!((line.height, line.baseline), (30.0, 24.0));
        // Only the letters have to fit at the end of a page.
        assert!((line.height - line.spare - 12.0 * 1.149).abs() < 0.05);
        // On a grid, lines take whole steps.
        p.format.line = Spacing::Share(1.0);
        let rules = Rules { grid: Some(18.0), ..Rules::default() };
        assert_eq!(TextLayout::new(&p, 200.0, &rules, None).height(), 18.0);
    }

    #[test]
    fn empty_paragraphs_have_one_line() {
        let layout = lay(&paragraph(""), 200.0);
        assert_eq!((layout.lines.len(), layout.length()), (1, 0));
        assert_eq!((layout.caret(0).x, layout.hit(0, 100.0)), (0.0, 0));
        assert_eq!((layout.step(0, Step::Left), layout.step(0, Step::Right)), (None, None));
    }

    #[test]
    fn tabs_go_to_their_stops() {
        let mut p = paragraph("a\tb\tc");
        let x = |p: &Paragraph, at: usize| lay(p, 300.0).caret(at).x;
        assert!((x(&p, 2) - 36.0).abs() < 0.1 && (x(&p, 4) - 72.0).abs() < 0.1);
        p.format.tabs = vec![Tab { at: 290.0, align: TabAlign::Right, leader: Some('.') }];
        p.runs[0].typed = "a\t12".to_owned();
        let layout = lay(&p, 300.0);
        assert!((layout.caret(4).x - 290.0).abs() < 0.2, "{}", layout.caret(4).x);
        assert_eq!((layout.leaders.len(), layout.lines.len()), (1, 1));
        // Typed places stay the same, although a tab is drawn as something else.
        assert_eq!((layout.length(), layout.hit(0, 299.0)), (4, 4));
    }

    #[test]
    fn capitals_keep_their_places() {
        let mut p = paragraph("Stra\u{DF}e x");
        p.runs[0].style.caps = Caps::All;
        let layout = lay(&p, 300.0);
        assert_eq!(layout.text.text, "STRASSE X");
        assert_eq!(layout.word(1), (0, 7));
        assert_eq!(layout.step(4, Step::Right), Some(6));
        assert_eq!(layout.step(6, Step::Left), Some(4));
    }

    #[test]
    fn a_page_can_end_inside() {
        let p = paragraph("one\u{C}two");
        let layout = lay(&p, 300.0);
        let ends: Vec<bool> = layout.lines.iter().map(|line| line.end.is_some()).collect();
        assert_eq!(ends, [true, false]);
        // At the end there is no empty line after it.
        let layout = lay(&paragraph("one\u{C}"), 300.0);
        assert_eq!((layout.lines.len(), layout.lines[0].end, layout.length()), (1, Some(End::Page), 4));
        assert_eq!(layout.step(3, Step::Right), Some(4));
        let layout = lay(&paragraph("\u{C}"), 300.0);
        assert!(layout.lines.len() == 1 && layout.lines[0].end.is_some());
    }

    #[test]
    fn chinese_commas_can_stand_in_the_margin() {
        let style = |size| Style { size, asian: Some("Microsoft JhengHei".to_owned()), ..Style::default() };
        // Ten letters, a comma, and more.
        let text = "\u{4E00}".repeat(10) + "\u{FF0C}" + &"\u{4E8C}".repeat(12);
        let mut p = paragraph(&text);
        p.runs[0].style = style(10.0);
        assert_eq!(lines(&lay(&p, 100.5))[0], 0..33);
        p.format.hangs = false;
        assert_eq!(lines(&lay(&p, 100.5))[0], 0..27);
        // Both sides are straight if they should be.
        p.format.align = Align::Justify;
        let layout = lay(&p, 105.0);
        let end = layout.areas(0, 60).first().unwrap().2;
        assert!((end - 105.0).abs() < 0.5, "{end}");
    }

    #[test]
    fn text_flows_around_things() {
        let p = paragraph(&"word ".repeat(40));
        let room = |top: f64, _: f64| match top {
            top if top < 20.0 => Some((100.0, 100.0)),
            top if top < 40.0 => None,
            _ => Some((0.0, 200.0)),
        };
        let layout = TextLayout::new(&p, 200.0, &Rules::default(), Some(&room));
        assert!(layout.areas(0, 4)[0].1 >= 100.0);
        assert!(layout.lines[2].top >= 40.0 && layout.lines[2].top < 46.0, "{:?}", layout.lines[2]);
        let third = layout.line_range(2);
        assert!(layout.areas(third.start, third.end)[0].1 < 1.0);
    }

    #[test]
    fn every_program_ends_lines_at_other_places() {
        // The width is that of the first words, which end with one of the signs.
        let first = |text: &str, sign: &str, origin: Origin| {
            let at = text.find(sign).unwrap() + sign.len();
            let width = lay(&paragraph(&text[..at]), 1000.0).caret(at).x + 1.0;
            let rules = Rules { origin, ..Rules::default() };
            let layout = TextLayout::new(&paragraph(text), width, &rules, None);
            text[layout.line_range(0)].trim_end().to_owned()
        };
        for (text, sign, word, google) in [
            ("one two/three", "/", "one", "one"),
            ("one two-three", "-", "one two-", "one"),
            ("one page-12", "-", "one page-", "one"),
            ("one (two)three", ")", "one", "one"),
        ] {
            assert_eq!(first(text, sign, Origin::Other), word, "{text} in Word");
            assert_eq!(first(text, sign, Origin::Google), google, "{text} in Google Docs");
        }
        assert_eq!(first("one two/three", "/", Origin::Here), "one two/");
    }

    #[test]
    fn justified_lines_can_be_squeezed() {
        let mut p = paragraph("aa bb cc dd ee ff gg hh ii jj kk");
        let width = lay(&p, 1000.0).caret(p.text().len()).x;
        let count = |p: &Paragraph, squeezes: bool| {
            let rules = Rules { squeezes, ..Rules::default() };
            TextLayout::new(p, width - 2.0, &rules, None).lines.len()
        };
        assert_eq!(count(&p, true), 2);
        p.format.align = Align::Justify;
        assert_eq!((count(&p, false), count(&p, true)), (2, 1));
    }

    #[test]
    fn a_step_is_one_letter_everywhere() {
        // Lines of Chinese text end between two letters, and Hebrew goes to the left.
        for text in ["\u{6E05}\u{6668}\u{7684}".repeat(20), "a-b/ \u{5E9}\u{5DC}\u{5D5}\u{5DD} ".repeat(20)] {
            let layout = lay(&paragraph(&text), 100.0);
            assert!(layout.lines.len() > 3);
            let mut at = 0;
            for c in text.chars() {
                assert_eq!(layout.step(at, Step::Right), Some(at + c.len_utf8()));
                assert_eq!(layout.step(at + c.len_utf8(), Step::Left), Some(at));
                at += c.len_utf8();
            }
        }
    }

    #[test]
    fn signs_stand_before_the_text() {
        let mut p = paragraph("item");
        (p.format.left, p.format.first) = (36.0, -18.0);
        let sign = |suffix| Sign { text: "1.".to_owned(), style: p.end.clone(), suffix, align: 0.0 };
        let mut with = p.clone();
        with.sign = Some(sign(Suffix::Tab));
        assert!((lay(&with, 300.0).caret(0).x - 36.0).abs() < 0.1);
        with.sign = Some(sign(Suffix::Space));
        let x = lay(&with, 300.0).caret(0).x;
        assert!(x > 28.0 && x < 34.0, "{x}");
    }
}
