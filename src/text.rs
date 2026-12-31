//! Puts a paragraph into lines, and draws it. Also knows which letter is where, for typing.

use crate::canvas::{Area, Canvas, Glyph, Letters, Paint};
use crate::colors::Color;
use crate::fonts::{self, Reach, Tools};
use crate::inline::{PAGE_END, THING};
use crate::lists::Suffix;
use crate::styles::{Align, Caps, Format, Script, Spacing, Style, Tab, TabAlign, Underline};
use crate::words::{Paragraph, Shown, Sign};
use parley::editing::{Cursor, Selection};
use parley::layout::{Alignment, AlignmentOptions, IndentOptions, PositionedLayoutItem};
use parley::style::{FontFamily, FontStyle, OverflowWrap, StyleProperty, VerticalAlign};
use parley::{Affinity, BaseDirection, InlineBox, Language, Layout, LayoutContext};
use std::cell::RefCell;
use std::ops::Range;
use tiny_skia::{FillRule, Transform};

/// What letters are drawn with.
#[derive(Clone, Debug, PartialEq)]
struct Ink {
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
        Ink { color: Color::BLACK, highlight: None, link: None, underline, is_struck: false, shift: 0.0 }
    }
}

/// Where the cursor can go inside of a paragraph.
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
}

impl Default for Rules {
    fn default() -> Rules {
        Rules { grid: None, letter_grid: 0.0, tab: 36.0, paper: Color::WHITE }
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
    /// What comes after it stands on the next page.
    pub ends_page: bool,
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
    /// How many things it has.
    things: usize,
    end: Reach,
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
    /// Places after which a new page begins.
    page_ends: Vec<usize>,
}

impl<'a> Source<'a> {
    fn new(paragraph: &'a Paragraph) -> Source<'a> {
        let mut source = Source::default();
        let last_typed = paragraph.runs.iter().rev().find(|run| !run.typed.is_empty());
        let ends_with_page = last_typed.is_some_and(|run| run.typed.ends_with(PAGE_END));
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
                        source.push_typed(c, &run.style, ends_with_page && typed == whole);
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
            PAGE_END => {
                self.page_ends.push(at);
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
        let last = self.parts.last_mut().filter(|last| last.range.end == start && std::ptr::eq(last.style, style));
        let was_asian = last.as_ref().is_some_and(|last| last.is_asian);
        // Spaces go with what is before them.
        let is_asian = fonts::is_asian(c) || style.is_asian && fonts::is_shared(c) || c == ' ' && was_asian;
        match last {
            Some(last) if last.is_asian == is_asian && last.is_small == is_small => last.range.end = end,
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

fn properties(tools: &mut Tools<Ink>, style: &Style, is_asian: bool, is_small: bool, rules: &Rules) -> Vec<StyleProperty<'static, Ink>> {
    let choice = fonts::choose(&mut tools.fonts, style, is_asian);
    let behind = style.highlight.or(style.fill);
    let auto = || if behind.unwrap_or(rules.paper).is_light() { Color::BLACK } else { Color::WHITE };
    let (size, shift) = size_and_shift(style, is_small);
    let ink = Ink {
        color: style.color.unwrap_or_else(auto),
        highlight: behind,
        link: style.link.clone(),
        underline: style.underline,
        is_struck: style.strike,
        shift: shift as f32,
    };
    let language = if is_asian { &style.asian_language } else { &style.language };
    let spacing = style.spacing + if is_asian { rules.letter_grid } else { 0.0 };
    vec![
        StyleProperty::FontFamily(FontFamily::List(choice.families.into())),
        StyleProperty::FontSize(size.max(0.5) as f32),
        StyleProperty::FontWeight(choice.weight),
        StyleProperty::FontWidth(choice.width),
        StyleProperty::FontStyle(if style.italic { FontStyle::Italic } else { FontStyle::Normal }),
        StyleProperty::Locale(language.as_deref().and_then(|l| Language::parse(l).ok())),
        StyleProperty::Brush(ink),
        StyleProperty::LetterSpacing(spacing as f32),
    ]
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

/// How far a line reaches in this style, if it has no letters.
fn reach_of(tools: &mut Tools<Ink>, style: &Style, rules: &Rules) -> Reach {
    let sample = if style.is_asian { "\u{4E2D}" } else { "x" };
    let layout = set_line(tools, sample, style, rules);
    let run = layout.lines().next().and_then(|line| line.runs().next());
    run.map_or(Reach { above: 9.0, below: 3.0 }, |run| fonts::reach(run.font()).times(run.font_size() as f64))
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
        draw_highlights(canvas, &line, place, own);
        if index == 0
            && let Some((layout, text, x)) = &self.sign
            && let Some(sign) = layout.get(0)
        {
            draw_line(canvas, &sign, text, place.pre_translate(*x, 0.0), own);
        }
        // An empty paragraph has a space in its line, which is not a part of the text.
        if !self.text.text.is_empty() {
            draw_line(canvas, &line, &self.text.text, place, own);
        }
        for item in line.items() {
            let PositionedLayoutItem::InlineBox(tab) = item else { continue };
            let leader = self.leaders.iter().find(|(id, ..)| *id == tab.id);
            if let Some((_, layout, text)) = leader
                && let Some(dots) = layout.get(0)
            {
                // The dots of several lines stand below each other.
                let x = tab.x + tab.width - layout.full_width();
                draw_line(canvas, &dots, text, place.pre_translate(x, 0.0), own);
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
            let next = match step {
                Step::Left => cursor.previous_visual(layout),
                Step::Right => cursor.next_visual(layout),
                Step::WordLeft => cursor.previous_logical_word(layout),
                _ => cursor.next_logical_word(layout),
            };
            if next.index() == cursor.index() {
                break;
            }
            cursor = next;
            let to = self.text.to_typed(cursor.index());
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
    let source = Source::new(paragraph);
    let format = &paragraph.format;
    let first = paragraph.first_style();
    let own_indent = format.first_letters.map_or(format.first, |letters| letters * first.size);
    // Something has to fit, however large the distances are.
    let left = format.left.min(width - 10.0).max(-width);
    let inner = (width - left - format.right.min(width / 2.0)).max(10.0);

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
        builder.set_base_direction(direction);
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
    let usual = reach_of(tools, first, rules);
    let usual = line_height(usual.above + usual.below, format.line, format.on_grid.then_some(rules.grid).flatten());
    let around = room.map(|room| Around { room, left, inner, usual });
    if !source.tabs.is_empty() {
        set_tabs(&mut layout, &format.tabs, &source.tabs, &bounds, rules.tab, text);
    }
    layout.set_alignment(align, AlignmentOptions::default());
    let mut gaps = break_lines(&mut layout, &bounds, around.as_ref(), format.hangs, text);
    if align == Alignment::Justify && source.tabs.is_empty() {
        let more = spread(&layout, text);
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
            layout.set_alignment(align, AlignmentOptions::default());
            gaps = break_lines(&mut layout, &bounds, around.as_ref(), format.hangs, text);
        }
    }
    let leaders = leaders(tools, &layout, &source, &format.tabs, &bounds, rules);
    let end = reach_of(tools, &paragraph.end, rules);
    let lines = place_lines(&layout, &source, paragraph, rules, end, &gaps);
    let things = source.things.len();
    TextLayout { layout, text: source.shown, lines, sign, leaders, things, end }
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

/// Breaks the text into lines. Returns how much space there is above each of them, because things
/// that the text flows around leave no room.
fn break_lines(layout: &mut Layout<Ink>, bounds: &Bounds, around: Option<&Around>, hangs: bool, text: &str) -> Vec<f64> {
    // Lines that are a bit longer, for a comma in the margin.
    let mut longer: Vec<(usize, f32)> = Vec::new();
    loop {
        let mut gaps = Vec::new();
        let mut top = 0.0;
        let most = longer.iter().map(|(_, more)| *more).fold(0.0, f32::max);
        let mut breaker = layout.break_lines();
        breaker.state_mut().set_layout_max_advance((bounds.left.abs() + bounds.inner) as f32 + most);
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
            }
            let more = longer.iter().find(|(line, _)| *line == index).map_or(0.0, |(_, more)| *more);
            let state = breaker.state_mut();
            state.set_line_x(x as f32);
            state.set_line_max_advance(width as f32 + more);
            if breaker.break_next().is_none() {
                break;
            }
            top += gap + around.map_or(0.0, |around| around.usual);
            gaps.push(gap);
        }
        breaker.finish();
        let new = hangs.then(|| next_hanging(layout, text, &longer)).flatten();
        match new {
            Some(new) => longer.push(new),
            None => return gaps,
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
fn spread(layout: &Layout<Ink>, text: &str) -> Vec<(Range<usize>, f32)> {
    let mut found = Vec::new();
    for line in layout.lines().take(layout.len().max(1) - 1) {
        let start = line.text_range().start;
        let own = &text[line.text_range()];
        if own.ends_with('\n') || !own.contains(fonts::is_asian) {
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

fn place_lines(layout: &Layout<Ink>, source: &Source, paragraph: &Paragraph, rules: &Rules, end: Reach, gaps: &[f64]) -> Vec<Line> {
    let grid = rules.grid.filter(|_| paragraph.format.on_grid);
    let spacing = paragraph.format.line;
    let mut lines = Vec::new();
    let mut top = 0.0;
    let count = layout.len();
    for (index, line) in layout.lines().enumerate() {
        let mut reach = Reach { above: 0.0, below: 0.0 };
        let mut add = |own: Reach| {
            reach = Reach { above: reach.above.max(own.above), below: reach.below.max(own.below) };
        };
        let mut thing = 0.0_f64;
        let mut has_letters = false;
        for item in line.items() {
            match item {
                PositionedLayoutItem::GlyphRun(run) => {
                    let own = fonts::reach(run.run().font()).times(run.run().font_size() as f64);
                    let shift = run.style().brush.shift as f64;
                    add(Reach { above: own.above + shift, below: own.below - shift });
                    has_letters = true;
                }
                PositionedLayoutItem::InlineBox(own) if own.id < TABS => {
                    thing = thing.max(paragraph.things[own.id as usize].height);
                }
                PositionedLayoutItem::InlineBox(_) => {}
            }
        }
        // The end of the paragraph counts as well, but only if there is nothing else.
        if !has_letters || source.shown.text.is_empty() {
            reach = end;
        }
        let natural = reach.above + reach.below;
        let mut height = line_height(natural, spacing, grid);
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
            height += thing - baseline;
            baseline = thing;
        }
        top += gaps.get(index).copied().unwrap_or(0.0);
        let range = line.text_range();
        let is_last = index + 1 == count;
        let ends_page = source.page_ends.iter().any(|at| range.contains(at) || is_last && *at >= range.end);
        lines.push(Line { top, height, baseline, ends_page });
        top += height;
    }
    lines
}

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

/// The bars that a line needs. The largest letters decide about those that touch each other.
fn bars(line: &parley::Line<Ink>, pick: impl Fn(&Ink) -> Option<(Color, Underline)>) -> Vec<Bar> {
    let mut bars: Vec<Bar> = Vec::new();
    // Where the bars that touch each other begin.
    let mut first = None;
    for item in line.items() {
        let PositionedLayoutItem::GlyphRun(run) = item else { continue };
        let Some((color, kind)) = pick(&run.style().brush) else {
            first = None;
            continue;
        };
        let from = run.offset();
        let new = Bar { from, to: from + run.advance(), color, kind, size: run.run().font_size() };
        let start = *first.get_or_insert(bars.len());
        match bars[start..].last_mut() {
            Some(last) if last.color == color && last.kind == kind => last.to = new.to,
            // A tab can lie between them.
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
fn draw_highlights(canvas: &mut dyn Canvas, line: &parley::Line<Ink>, at: Transform, own: &Line) {
    for bar in bars(line, |ink| Some((ink.highlight?, Underline::Single))) {
        let above = (bar.size * 1.0).min(own.baseline as f32);
        let below = (bar.size * 0.28).min((own.height - own.baseline).max(0.0) as f32);
        let area = Area { x: bar.from, y: -above, w: bar.to - bar.from, h: above + below };
        if let Some(path) = area.path() {
            canvas.fill(&path, &Paint::Solid(bar.color), FillRule::Winding, at);
        }
    }
}

/// Draws a line, with its baseline at 0.
fn draw_line(canvas: &mut dyn Canvas, line: &parley::Line<Ink>, text: &str, at: Transform, own: &Line) {
    let below = bars(line, |ink| (ink.underline != Underline::None).then_some((ink.color, ink.underline)));
    draw_bars(canvas, below, UNDERLINE, at);
    let across = bars(line, |ink| ink.is_struck.then_some((ink.color, Underline::Single)));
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
        assert_eq!(lay(&p, 200.0).lines[0], Line { top: 0.0, height: 30.0, baseline: 24.0, ends_page: false });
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
        let ends: Vec<bool> = layout.lines.iter().map(|line| line.ends_page).collect();
        assert_eq!(ends, [true, false]);
        // At the end there is no empty line after it.
        let layout = lay(&paragraph("one\u{C}"), 300.0);
        assert_eq!((layout.lines.len(), layout.lines[0].ends_page, layout.length()), (1, true, 4));
        assert_eq!(layout.step(3, Step::Right), Some(4));
        let layout = lay(&paragraph("\u{C}"), 300.0);
        assert!(layout.lines.len() == 1 && layout.lines[0].ends_page);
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
