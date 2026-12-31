//! Changes to text: typing, deleting, and how letters and paragraphs look. This works on the text
//! as it is in the file, so everything that is not changed stays as it was.
//!
//! The text is that of the body, of a header or footer, or of a note. Its paragraphs are counted
//! as in [`flow`], and their letters as in [`inline`].

use crate::colors::Color;
use crate::flow::{self, Spot};
use crate::inline::{self, Around, COLUMN_END, PAGE_END, Piece, THING, What};
use crate::styles::{Align, Caps, Looks, MARKERS, Script, Style, Underline, value};
use crate::xml::{Element, Node};
use std::ops::Range;
use std::sync::Arc;

/// What the format allows inside `w:rPr` and `w:pPr`, in this order.
pub const LETTER_ORDER: [&str; 39] = [
    "w:rStyle", "w:rFonts", "w:b", "w:bCs", "w:i", "w:iCs", "w:caps", "w:smallCaps", "w:strike", "w:dstrike",
    "w:outline", "w:shadow", "w:emboss", "w:imprint", "w:noProof", "w:snapToGrid", "w:vanish", "w:webHidden",
    "w:color", "w:spacing", "w:w", "w:kern", "w:position", "w:sz", "w:szCs", "w:highlight", "w:u", "w:effect",
    "w:bdr", "w:shd", "w:fitText", "w:vertAlign", "w:rtl", "w:cs", "w:em", "w:lang", "w:eastAsianLayout",
    "w:specVanish", "w:oMath",
];
pub const PARAGRAPH_ORDER: [&str; 36] = [
    "w:pStyle", "w:keepNext", "w:keepLines", "w:pageBreakBefore", "w:framePr", "w:widowControl", "w:numPr",
    "w:suppressLineNumbers", "w:pBdr", "w:shd", "w:tabs", "w:suppressAutoHyphens", "w:kinsoku", "w:wordWrap",
    "w:overflowPunct", "w:topLinePunct", "w:autoSpaceDE", "w:autoSpaceDN", "w:bidi", "w:adjustRightInd",
    "w:snapToGrid", "w:spacing", "w:ind", "w:contextualSpacing", "w:mirrorIndents", "w:suppressOverlap", "w:jc",
    "w:textDirection", "w:textAlignment", "w:textboxTightWrap", "w:outlineLvl", "w:divId", "w:cnfStyle", "w:rPr",
    "w:sectPr", "w:pPrChange",
];

/// How far one step moves a paragraph to the right, in twips.
const INDENT: i64 = 480;

/// Something to change about letters.
#[derive(Clone, Debug, PartialEq)]
pub enum LetterChange {
    Bold(bool),
    Italic(bool),
    Underline(bool),
    Strike(bool),
    Script(Script),
    /// In points.
    Size(f64),
    /// `None` for the usual one, which is black.
    Color(Option<Color>),
    /// `None` takes it away.
    Highlight(Option<Color>),
    /// Fonts without Chinese letters are only for the others.
    Font { name: String, is_asian: bool },
    /// Everything about how other letters look.
    Look(Box<Style>),
    /// Takes away everything that the paragraph does not say.
    Plain,
}

/// Something to change about whole paragraphs.
#[derive(Clone, Debug, PartialEq)]
pub enum ParagraphChange {
    Align(Align),
    /// The id of a list. `None` takes the sign away.
    List(Option<String>),
    /// One step to the right or back. In a list, this is one level.
    Level(i64),
    /// The id of a look, such as that of headings.
    Look(String),
    /// As a multiple of the usual height.
    LineSpacing(f64),
    /// In points.
    SpaceBefore(f64),
    SpaceAfter(f64),
    /// The first line begins two letters further to the right.
    FirstLine(bool),
    StartsPage(bool),
}

/// Text from a document, to be put into another place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Copied {
    /// Paragraphs and tables. The first and the last one can be parts of a paragraph.
    pub blocks: Vec<Element>,
}

fn val(name: &str, value: impl ToString) -> Element {
    Element::new(name).with("w:val", value)
}

/// A switch such as `w:b`.
fn switch(name: &str, is_on: bool) -> Element {
    let e = Element::new(name);
    if is_on { e } else { e.with("w:val", "0") }
}

fn length(pieces: &[Piece]) -> usize {
    pieces.iter().map(Piece::length).sum()
}

fn properties(paragraph: &mut Element) -> &mut Element {
    paragraph.need("w:pPr", &["w:pPr"])
}

/// Say that the end of a paragraph is part of a change that waits for a decision.
const CHANGE_MARKS: [&str; 5] = ["w:ins", "w:del", "w:moveFrom", "w:moveTo", "w:rPrChange"];

/// The style that an empty paragraph goes on with.
fn end_style(paragraph: &Element) -> Option<Arc<Element>> {
    let properties = paragraph.child("w:pPr")?;
    let style = properties.children.iter().find(|n| n.is("w:rPr")).and_then(Node::element).cloned()?;
    if !style.elements().any(|e| CHANGE_MARKS.contains(&e.name.as_str())) {
        return Some(style);
    }
    let mut style = (*style).clone();
    style.remove_any(&CHANGE_MARKS);
    Some(style.into())
}

fn set_end_style(paragraph: &mut Element, style: Option<Arc<Element>>) {
    match style {
        Some(style) => {
            let properties = properties(paragraph);
            properties.put((*style).clone(), &PARAGRAPH_ORDER);
        }
        None => {
            if let Some(properties) = paragraph.child_mut("w:pPr") {
                properties.remove("w:rPr");
            }
        }
    }
}

/// Makes sure that a piece begins at this place, and returns its index. Signs cannot be cut, so the
/// place moves behind them.
fn cut(pieces: &mut Vec<Piece>, at: usize) -> usize {
    let mut start = 0;
    for index in 0..pieces.len() {
        if at <= start {
            return index;
        }
        let length = pieces[index].length();
        if at < start + length {
            let What::Letters(text) = &pieces[index].what else { return index + 1 };
            let mut middle = at - start;
            while !text.is_char_boundary(middle) {
                middle -= 1;
            }
            let (left, right) = text.split_at(middle);
            let left = Piece { what: What::Letters(left.to_owned()), ..pieces[index].clone() };
            let right = Piece { what: What::Letters(right.to_owned()), ..pieces[index].clone() };
            pieces.splice(index..=index, [left, right]);
            return index + 1;
        }
        start += length;
    }
    pieces.len()
}

/// Where new text goes, if it is typed before the piece with this index. There can be several
/// places that look the same: text after a field is not a part of it.
fn best_place(pieces: &[Piece], index: usize) -> usize {
    let mut depth = 0;
    let mut best = (0, index);
    for (at, piece) in pieces.iter().enumerate().skip(index) {
        if piece.length() > 0 {
            break;
        }
        match piece.field_mark() {
            Some("begin") => depth += 1,
            Some("end") => depth -= 1,
            _ => {}
        }
        if depth < best.0 {
            best = (depth, at + 1);
        }
    }
    best.1
}

/// The index that something new gets which goes to this place.
pub fn place_of(pieces: &mut Vec<Piece>, at: usize) -> usize {
    let index = cut(pieces, at);
    best_place(pieces, index)
}

/// What new text at this index looks like, and what is around it.
fn style_at(pieces: &[Piece], index: usize) -> Option<(Option<Arc<Element>>, Vec<Around>)> {
    let is_text = |piece: &&Piece| piece.length() > 0;
    let before = pieces[..index].iter().rev().find(is_text);
    let after = pieces[index..].iter().find(is_text);
    let has_look = |piece: &&Piece| match &piece.what {
        What::Letters(_) => true,
        What::Sign(e) => matches!(e.name.as_str(), "w:tab" | "w:br"),
        _ => false,
    };
    let source = pieces[..index].iter().rev().find(has_look).or(pieces[index..].iter().find(has_look));
    let around = match (before, after) {
        (Some(a), Some(b)) => {
            a.around.iter().zip(&b.around).take_while(|(a, b)| a == b).map(|(a, _)| a.clone()).collect()
        }
        // Forms go on, but links and changes by others do not.
        (Some(one), None) | (None, Some(one)) => {
            one.around.iter().take_while(|a| a.element.name == "w:sdt").cloned().collect()
        }
        (None, None) => Vec::new(),
    };
    let source = source.or(before).or(after)?;
    let was_link = source.link().is_some() && !around.iter().any(|a| a.element.name == "w:hyperlink");
    let mut style = source.style.clone();
    if let Some(own) = &style {
        let mut new = (**own).clone();
        new.remove_any(&["w:webHidden", "w:noProof"]);
        if was_link {
            new.remove_any(&["w:rStyle", "w:color", "w:u"]);
        }
        style = Some(Arc::new(new)).filter(|new| !new.children.is_empty());
    }
    Some((style, around))
}

/// The pieces for text without paragraph ends. `\u{b}` is a new line, and `\u{c}` a new page.
fn pieces_of(text: &str, style: &Option<Arc<Element>>, around: &[Around]) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let is_sign = |c: char| matches!(c, '\t' | '\u{b}' | PAGE_END | COLUMN_END | '\u{AD}');
    for part in text.split_inclusive(is_sign) {
        let letters = part.trim_end_matches(is_sign);
        if !letters.is_empty() {
            pieces.push(Piece::letters(letters, style.clone(), around.to_vec()));
        }
        let sign = match part[letters.len()..].chars().next() {
            Some('\t') => Element::new("w:tab"),
            Some('\u{b}') => Element::new("w:br"),
            Some(PAGE_END) => Element::new("w:br").with("w:type", "page"),
            Some(COLUMN_END) => Element::new("w:br").with("w:type", "column"),
            Some(_) => Element::new("w:softHyphen"),
            None => continue,
        };
        pieces.push(Piece::sign(sign, style.clone(), around.to_vec()));
    }
    pieces
}

/// Types text. `\n` begins a new paragraph, `\u{b}` a new line in the same one, and `\u{c}` a new
/// page. Returns the place behind it.
pub fn insert(body: &mut Element, at: Spot, text: &str) -> Spot {
    let text = text.replace("\r\n", "\n").replace('\r', "\n").replace(THING, "");
    let Some(paragraph) = flow::paragraph_mut(body, at.paragraph) else { return at };
    let mut pieces = inline::take_apart(paragraph);
    let index = place_of(&mut pieces, at.at);
    let (style, around) = style_at(&pieces, index).unwrap_or_else(|| (end_style(paragraph), Vec::new()));
    let lines: Vec<&str> = text.split('\n').collect();
    let mut rest = pieces.split_off(index);
    if let [line] = lines[..] {
        pieces.extend(pieces_of(line, &style, &around));
        let end = Spot::new(at.paragraph, length(&pieces));
        pieces.append(&mut rest);
        inline::put_together(paragraph, pieces);
        return end;
    }
    let last = lines.len() - 1;
    let mut new = Vec::new();
    for (index, line) in lines.into_iter().enumerate() {
        let mut own = if index == 0 { std::mem::take(&mut pieces) } else { Vec::new() };
        // Only a link or a form that is cut goes on in the next paragraph.
        own.extend(pieces_of(line, &style, if index == 0 { &around } else { &[] }));
        let typed = length(&own);
        if index == last {
            own.append(&mut rest);
        }
        new.push((own, typed));
    }
    let end = Spot::new(at.paragraph + last, new[last].1);
    let whole = paragraph.clone();
    let parts = new.into_iter().enumerate().map(|(index, (pieces, _))| {
        let mut part = if index == 0 { whole.clone() } else { blank_like(&whole) };
        if index < last {
            // The end of a section stays at the end.
            part.child_mut("w:pPr").into_iter().for_each(|p| p.remove("w:sectPr"));
        }
        if length(&pieces) == 0 {
            set_end_style(&mut part, style.clone());
        }
        inline::put_together(&mut part, pieces);
        part
    });
    replace(body, at.paragraph, parts.collect());
    end
}

/// An empty paragraph that looks like another one.
fn blank_like(paragraph: &Element) -> Element {
    let mut new = Element::new("w:p");
    let mut properties = paragraph.child("w:pPr").cloned();
    if let Some(properties) = &mut properties {
        properties.remove_any(&["w:pageBreakBefore", "w:pPrChange", "w:framePr"]);
        if let Some(style) = properties.child_mut("w:rPr") {
            style.remove_any(&CHANGE_MARKS);
        }
    }
    new.children.extend(properties.map(Node::from));
    new
}

/// Puts other blocks in the place of a paragraph.
fn replace(body: &mut Element, paragraph: usize, blocks: Vec<Element>) {
    let Some(way) = flow::path(body, paragraph) else { return };
    let Some((last, before)) = way.split_last() else { return };
    if let Some(parent) = flow::at_mut(body, before) {
        parent.children.splice(last..=last, blocks.into_iter().map(Node::from));
    }
}

/// Puts something that counts as one letter into the text, such as a picture.
pub fn insert_sign(body: &mut Element, at: Spot, sign: Element) -> Spot {
    let Some(paragraph) = flow::paragraph_mut(body, at.paragraph) else { return at };
    let mut pieces = inline::take_apart(paragraph);
    let index = place_of(&mut pieces, at.at);
    let (style, around) = style_at(&pieces, index).unwrap_or_else(|| (end_style(paragraph), Vec::new()));
    pieces.insert(index, Piece::sign(sign, style, around));
    let end = length(&pieces[..=index]);
    inline::put_together(paragraph, pieces);
    Spot::new(at.paragraph, end)
}

/// The fields of a paragraph: the pieces from the beginning to the end, if both are there.
fn fields(pieces: &[Piece]) -> Vec<Range<usize>> {
    let (mut open, mut found) = (Vec::new(), Vec::new());
    for (index, piece) in pieces.iter().enumerate() {
        match piece.field_mark() {
            Some("begin") => open.push(index),
            Some("end") => found.extend(open.pop().map(|start| start..index + 1)),
            _ => {}
        }
    }
    found
}

/// Takes out the text between two places of a paragraph, together with the fields and marks that
/// are only about this text.
fn remove_between(pieces: &mut Vec<Piece>, from: usize, to: usize) {
    if from >= to {
        return;
    }
    let end = cut(pieces, to);
    let count = pieces.len();
    let mut start = cut(pieces, from);
    let end = end + pieces.len() - count;
    // Something that cannot be cut is deleted as a whole.
    if length(&pieces[..start]) > from {
        start -= 1;
    }
    let mut is_gone: Vec<bool> =
        (0..pieces.len()).map(|index| (start..end).contains(&index) && pieces[index].length() > 0).collect();
    for field in fields(pieces) {
        let had_text = pieces[field.clone()].iter().any(|p| p.length() > 0);
        let is_empty = field.clone().all(|index| is_gone[index] || pieces[index].length() == 0);
        let is_inside = field.start >= start && field.end <= end;
        if is_empty && (had_text || is_inside) {
            // The bookmarks in it stay.
            field.filter(|index| matches!(pieces[*index].what, What::Hidden(_))).for_each(|index| is_gone[index] = true);
        }
    }
    // Marks come in pairs.
    let mark = |index: usize| match &pieces[index].what {
        What::Mark(e) => {
            let name = e.name.strip_suffix("Start").or(e.name.strip_suffix("End"))?;
            Some((name, e.attr("w:id")?))
        }
        _ => None,
    };
    let marks: Vec<usize> = (start..end).filter(|index| mark(*index).is_some()).collect();
    for &index in &marks {
        is_gone[index] |= marks.iter().filter(|other| mark(**other) == mark(index)).count() == 2;
    }
    let mut index = 0;
    pieces.retain(|_| {
        index += 1;
        !is_gone[index - 1]
    });
}

/// Deletes the text between two places of one paragraph.
fn clear(body: &mut Element, paragraph: usize, from: usize, to: usize) {
    let Some(p) = flow::paragraph_mut(body, paragraph) else { return };
    let mut pieces = inline::take_apart(p);
    let style = {
        let mut left = pieces.clone();
        let index = cut(&mut left, from);
        left[index..].iter().find(|piece| piece.length() > 0).and_then(|piece| piece.style.clone())
    };
    remove_between(&mut pieces, from, to);
    if length(&pieces) == 0 && style.is_some() {
        // An empty paragraph goes on in the same style.
        set_end_style(p, style);
    }
    inline::put_together(p, pieces);
}

fn is_block(node: &Node) -> bool {
    ["w:p", "w:tbl", "w:sdt", "w:customXml"].iter().any(|name| node.is(name))
}

/// The length of a paragraph in bytes.
pub fn length_of(body: &Element, paragraph: usize) -> usize {
    flow::paragraph(body, paragraph).map_or(0, |p| length(&inline::take_apart(p)))
}

/// Deletes everything between two places, and returns where the cursor is afterwards. Cells of a
/// table are only emptied, but tables that are inside as a whole are deleted.
pub fn remove(body: &mut Element, from: Spot, to: Spot) -> Spot {
    let (Some(start), Some(end)) = (flow::path(body, from.paragraph), flow::path(body, to.paragraph)) else {
        return from;
    };
    if from >= to {
        return from;
    }
    if from.paragraph == to.paragraph {
        clear(body, from.paragraph, from.at, to.at);
        return from;
    }
    // Where the ways to both places part.
    let depth = start.iter().zip(&end).take_while(|(a, b)| a == b).count();
    let (mut first, mut last) = (start[depth], end[depth]);
    let is_in_table = depth > 0
        && flow::at(body, &start[..depth]).is_some_and(|e| matches!(e.name.as_str(), "w:tbl" | "w:tr" | "w:sdtContent" | "w:sdt"));
    let has_same_parent = start.len() == depth + 1 && end.len() == depth + 1;
    if is_in_table && !has_same_parent {
        for paragraph in from.paragraph..=to.paragraph {
            let own = if paragraph == from.paragraph { from.at } else { 0 };
            clear(body, paragraph, own, if paragraph == to.paragraph { to.at } else { usize::MAX });
        }
        return from;
    }
    let parent_way = start[..depth].to_vec();
    if !has_same_parent {
        // One end is in a table next to the other end.
        let count = |e: &Element, index: usize| flow::first_in(e, &[&parent_way[..], &[index]].concat());
        let first_number = count(body, first);
        let is_whole_table = start.len() > depth + 1 && from == Spot::new(first_number, 0);
        if start.len() > depth + 1 && !is_whole_table {
            let after = count(body, first + 1);
            for paragraph in from.paragraph..after {
                clear(body, paragraph, if paragraph == from.paragraph { from.at } else { 0 }, usize::MAX);
            }
        } else if start.len() == depth + 1 {
            clear(body, from.paragraph, from.at, usize::MAX);
        }
        for paragraph in count(body, last)..=to.paragraph {
            clear(body, paragraph, 0, if paragraph == to.paragraph { to.at } else { usize::MAX });
        }
        let Some(parent) = (if parent_way.is_empty() { Some(&mut *body) } else { flow::at_mut(body, &parent_way) }) else {
            return from;
        };
        // An empty line after a table goes away, unless it is what keeps two tables apart.
        let is_paragraph = |parent: &Element, index: usize| parent.children.get(index).is_some_and(|n| n.is("w:p"));
        if is_paragraph(parent, last) && is_paragraph(parent, last + 1) && first + 1 == last {
            let is_empty = parent.children[last].element().is_some_and(|p| inline::text(p).is_empty());
            last += is_empty as usize;
        }
        // An empty line before a table goes away as well.
        let is_empty_line = is_paragraph(parent, first)
            && parent.children[first].element().is_some_and(|p| inline::text(p).is_empty())
            && first + 1 == last
            && to.at == 0
            && !(first > 0 && parent.children[first - 1].is("w:tbl"));
        first += !(is_whole_table || is_empty_line) as usize;
        let mut index = 0;
        parent.children.retain(|node| {
            index += 1;
            !(first..last).contains(&(index - 1)) || !is_block(node)
        });
        return from;
    }

    let Some(parent) = (if parent_way.is_empty() { Some(&mut *body) } else { flow::at_mut(body, &parent_way) }) else {
        return from;
    };
    let (Some(Node::Element(a)), Some(Node::Element(b))) = (parent.children.get(first), parent.children.get(last)) else {
        return from;
    };
    let (mut pieces, mut rest) = (inline::take_apart(a), inline::take_apart(b));
    let gone = pieces.iter().find(|piece| piece.length() > 0).and_then(|piece| piece.style.clone());
    remove_between(&mut pieces, from.at, usize::MAX);
    remove_between(&mut rest, 0, to.at);
    // The first paragraph decides how both look, unless there is nothing left of it.
    let is_blank = from.at == 0 && length(&rest) > 0;
    let mut joined = if is_blank { (**b).clone() } else { (**a).clone() };
    let section = b.at(&["w:pPr", "w:sectPr"]).cloned();
    pieces.append(&mut rest);
    if length(&pieces) == 0 && gone.is_some() {
        set_end_style(&mut joined, gone);
    }
    inline::put_together(&mut joined, pieces);
    match section {
        Some(section) => properties(&mut joined).put(section, &PARAGRAPH_ORDER),
        None => joined.child_mut("w:pPr").into_iter().for_each(|p| p.remove("w:sectPr")),
    }
    parent.children[last] = joined.into();
    let mut index = 0;
    parent.children.retain(|node| {
        index += 1;
        !(first..last).contains(&(index - 1)) || !is_block(node)
    });
    from
}

// ---- Letters ----

/// Changes how letters look. Paragraphs that are covered up to their end also go on like that.
pub fn change_letters(body: &mut Element, from: Spot, to: Spot, change: &LetterChange) {
    for index in from.paragraph..=to.paragraph {
        let Some(p) = flow::paragraph_mut(body, index) else { return };
        let mut pieces = inline::take_apart(p);
        let whole = length(&pieces);
        let start = if index == from.paragraph { from.at } else { 0 };
        let end = if index == to.paragraph { to.at } else { usize::MAX };
        let count = pieces.len();
        let last = cut(&mut pieces, end);
        let added = pieces.len() - count;
        let first = cut(&mut pieces, start);
        let last = last + pieces.len() - count - added;
        for piece in &mut pieces[first.min(last)..last] {
            if !piece.is_in_run() {
                continue;
            }
            let mut style = piece.style.as_deref().cloned().unwrap_or_else(|| Element::new("w:rPr"));
            apply(&mut style, change);
            piece.style = Some(Arc::new(style)).filter(|style| !style.children.is_empty());
        }
        inline::put_together(p, pieces);
        if index < to.paragraph || start == 0 && end >= whole {
            let mut style = end_style(p).as_deref().cloned().unwrap_or_else(|| Element::new("w:rPr"));
            apply(&mut style, change);
            set_end_style(p, Some(Arc::new(style)).filter(|style| !style.children.is_empty()));
        }
    }
}

fn set_fonts(style: &mut Element, latin: Option<&str>, asian: Option<&str>) {
    let fonts = style.need("w:rFonts", &LETTER_ORDER);
    if let Some(name) = latin {
        ["w:asciiTheme", "w:hAnsiTheme", "w:cstheme"].iter().for_each(|theme| fonts.unset(theme));
        ["w:ascii", "w:hAnsi", "w:cs"].iter().for_each(|kind| fonts.set(kind, name));
    }
    if let Some(name) = asian {
        fonts.unset("w:eastAsiaTheme");
        fonts.set("w:eastAsia", name);
    }
}

pub(crate) fn apply(style: &mut Element, change: &LetterChange) {
    let mut put = |e: Element| style.put(e, &LETTER_ORDER);
    match change {
        LetterChange::Bold(on) => put(switch("w:b", *on)),
        LetterChange::Italic(on) => put(switch("w:i", *on)),
        LetterChange::Underline(on) => put(val("w:u", if *on { "single" } else { "none" })),
        LetterChange::Strike(on) => {
            put(switch("w:strike", *on));
            style.remove("w:dstrike");
        }
        LetterChange::Script(script) => put(val(
            "w:vertAlign",
            match script {
                Script::Normal => "baseline",
                Script::Raised => "superscript",
                Script::Lowered => "subscript",
            },
        )),
        LetterChange::Size(size) => {
            // In half points.
            let size = (size.clamp(1.0, 1638.0) * 2.0).round() as i64;
            put(val("w:sz", size));
            put(val("w:szCs", size));
        }
        LetterChange::Color(color) => put(val("w:color", color.map_or("auto".to_owned(), |c| c.hex()))),
        LetterChange::Highlight(color) => {
            style.remove_any(&["w:highlight", "w:shd"]);
            let Some(color) = color else { return };
            // The marker has only a few colors. All others are a color behind the text.
            let e = match MARKERS.iter().find(|(_, marker)| marker == color) {
                Some((name, _)) => val("w:highlight", name),
                None => val("w:shd", "clear").with("w:color", "auto").with("w:fill", color.hex()),
            };
            style.put(e, &LETTER_ORDER);
        }
        LetterChange::Font { name, is_asian } => set_fonts(style, Some(name), is_asian.then_some(name)),
        LetterChange::Look(look) => {
            for change in [
                LetterChange::Bold(look.bold),
                LetterChange::Italic(look.italic),
                LetterChange::Underline(look.underline != Underline::None),
                LetterChange::Strike(look.strike),
                LetterChange::Script(look.script),
                LetterChange::Size(look.size),
                LetterChange::Color(look.color),
                LetterChange::Highlight(look.highlight.or(look.fill)),
            ] {
                apply(style, &change);
            }
            style.remove("w:rStyle");
            set_fonts(style, look.latin.as_deref(), look.asian.as_deref());
            let mut put = |e: Element| style.put(e, &LETTER_ORDER);
            put(switch("w:caps", look.caps == Caps::All));
            put(switch("w:smallCaps", look.caps == Caps::Small));
            put(val("w:spacing", (look.spacing * 20.0).round() as i64));
        }
        LetterChange::Plain => {
            let is_kept = |n: &Node| ["w:lang", "w:noProof"].iter().any(|name| n.is(name));
            style.children.retain(is_kept);
        }
    }
}

// ---- Links ----

/// Lets text lead somewhere, or no longer. The link is a `w:hyperlink` without anything in it.
pub fn set_link(body: &mut Element, from: Spot, to: Spot, link: Option<Element>, look: Option<&str>) {
    for index in from.paragraph..=to.paragraph {
        let Some(p) = flow::paragraph_mut(body, index) else { return };
        let mut pieces = inline::take_apart(p);
        let start = if index == from.paragraph { from.at } else { 0 };
        let end = if index == to.paragraph { to.at } else { usize::MAX };
        let count = pieces.len();
        let last = cut(&mut pieces, end);
        let added = pieces.len() - count;
        let first = cut(&mut pieces, start);
        let last = last + pieces.len() - count - added;
        let own = link.clone().map(Around::new);
        for piece in &mut pieces[first.min(last)..last] {
            let had_link = piece.link().is_some();
            piece.around.retain(|a| a.element.name != "w:hyperlink");
            let mut style = piece.style.as_deref().cloned().unwrap_or_else(|| Element::new("w:rPr"));
            match &own {
                Some(own) => {
                    piece.around.push(own.clone());
                    // Links keep the look that they have already.
                    if let Some(look) = look.filter(|_| !had_link && piece.is_in_run()) {
                        style.put(val("w:rStyle", look), &LETTER_ORDER);
                    }
                }
                None if had_link => style.remove_any(&["w:rStyle", "w:color", "w:u"]),
                None => {}
            }
            if piece.is_in_run() {
                piece.style = Some(Arc::new(style)).filter(|style| !style.children.is_empty());
            }
        }
        inline::put_together(p, pieces);
    }
}

/// Where the link at a place starts and ends.
pub fn link_around(body: &Element, spot: Spot) -> Option<(usize, usize)> {
    let pieces = inline::take_apart(flow::paragraph(body, spot.paragraph)?);
    let mut links: Vec<(usize, usize, &Around)> = Vec::new();
    let mut start = 0;
    for piece in &pieces {
        let end = start + piece.length();
        if let Some(link) = piece.link() {
            match links.last_mut().filter(|last| last.2 == link) {
                Some(last) => last.1 = end,
                None => links.push((start, end, link)),
            }
        }
        start = end;
    }
    links.into_iter().find(|link| (link.0..=link.1).contains(&spot.at)).map(|link| (link.0, link.1))
}

// ---- Paragraphs ----

/// Changes the paragraphs from the first to the last one given.
pub fn change_paragraphs(body: &mut Element, from: usize, to: usize, change: &ParagraphChange, looks: &Looks) {
    for index in from..=to {
        let Some(p) = flow::paragraph_mut(body, index) else { return };
        change_paragraph(p, change, looks);
    }
}

fn change_paragraph(p: &mut Element, change: &ParagraphChange, looks: &Looks) {
    if let ParagraphChange::Look(id) = change {
        set_look(p, id, looks);
        return;
    }
    let old = p.child("w:pPr").cloned();
    let list = looks.list(old.as_ref());
    let style = properties(p);
    let mut spacing = |name: &str, others: &[&str], twips: f64| {
        let e = style.need("w:spacing", &PARAGRAPH_ORDER);
        others.iter().for_each(|other| e.unset(other));
        e.set(name, twips.round() as i64);
    };
    match change {
        ParagraphChange::Align(align) => {
            let name = match align {
                Align::Left => "left",
                Align::Center => "center",
                Align::Right => "right",
                Align::Justify => "both",
            };
            style.put(val("w:jc", name), &PARAGRAPH_ORDER);
        }
        ParagraphChange::List(new) => {
            style.remove_any(&["w:numPr", "w:ind"]);
            let level = list.map_or(0, |(_, level)| level);
            let own = match new {
                Some(id) => Some((id.as_str(), level)),
                // A list that comes with the look has to be taken away in so many words.
                None => looks.list(Some(style)).map(|_| ("0", 0)),
            };
            if let Some((id, level)) = own {
                let e = Element::new("w:numPr").add(val("w:ilvl", level)).add(val("w:numId", id));
                style.put(e, &PARAGRAPH_ORDER);
            }
        }
        ParagraphChange::Level(step) => match list {
            Some((id, level)) => {
                let level = (level as i64 + step).clamp(0, 8);
                let e = Element::new("w:numPr").add(val("w:ilvl", level)).add(val("w:numId", id));
                style.put(e, &PARAGRAPH_ORDER);
                // A distance of its own would hide the one of the new level.
                style.remove("w:ind");
            }
            None => {
                let mut format = looks.of(value(style, "w:pStyle"), &[]).1;
                looks.paragraph(&mut format, style);
                let left = ((format.left * 20.0).round() as i64 + step * INDENT).max(0);
                let e = style.need("w:ind", &PARAGRAPH_ORDER);
                ["w:leftChars", "w:start", "w:startChars"].iter().for_each(|name| e.unset(name));
                e.set("w:left", left);
            }
        },
        ParagraphChange::LineSpacing(share) => spacing("w:line", &["w:lineRule"], share * 240.0),
        ParagraphChange::SpaceBefore(points) => {
            spacing("w:before", &["w:beforeLines", "w:beforeAutospacing"], points * 20.0);
        }
        ParagraphChange::SpaceAfter(points) => {
            spacing("w:after", &["w:afterLines", "w:afterAutospacing"], points * 20.0);
        }
        ParagraphChange::FirstLine(is_on) => {
            let e = style.need("w:ind", &PARAGRAPH_ORDER);
            e.unset("w:hanging");
            e.unset("w:hangingChars");
            e.set("w:firstLineChars", if *is_on { 200 } else { 0 });
            e.set("w:firstLine", if *is_on { INDENT } else { 0 });
        }
        ParagraphChange::StartsPage(is_on) => style.put(switch("w:pageBreakBefore", *is_on), &PARAGRAPH_ORDER),
        ParagraphChange::Look(_) => {}
    }
    if style.children.is_empty() {
        p.remove("w:pPr");
    }
}

/// Gives a paragraph another look. What was changed by hand goes away, as people expect the text to
/// look like others with this look. Only words that stand out in the text still do.
fn set_look(p: &mut Element, id: &str, looks: &Looks) {
    let style = properties(p);
    style.children.retain(|n| n.is("w:sectPr") || n.is("w:pageBreakBefore") || n.is("w:framePr"));
    if id != looks.usual {
        style.put(val("w:pStyle", id), &PARAGRAPH_ORDER);
    }
    let mut pieces = inline::take_apart(p);
    let whole = length(&pieces);
    let mut shares: Vec<(Node, usize)> = Vec::new();
    for piece in &pieces {
        for own in piece.style.iter().flat_map(|style| &style.children) {
            match shares.iter_mut().find(|(known, _)| known == own) {
                Some((_, share)) => *share += piece.length(),
                None => shares.push((own.clone(), piece.length())),
            }
        }
    }
    let is_kept = |n: &Node| ["w:lang", "w:noProof", "w:rStyle", "w:webHidden", "w:vertAlign"].iter().any(|name| n.is(name));
    let most: Vec<Node> = shares.into_iter().filter(|(n, share)| share * 2 > whole && !is_kept(n)).map(|(n, _)| n).collect();
    for piece in &mut pieces {
        if let Some(style) = &piece.style
            && style.children.iter().any(|own| most.contains(own))
        {
            let mut style = (**style).clone();
            style.children.retain(|own| !most.contains(own));
            piece.style = Some(Arc::new(style)).filter(|style| !style.children.is_empty());
        }
    }
    if properties(p).children.is_empty() {
        p.remove("w:pPr");
    }
    inline::put_together(p, pieces);
}

// ---- Copying ----

/// The plain text between two places.
pub fn text_between(body: &Element, from: Spot, to: Spot) -> String {
    let mut lines = Vec::new();
    for index in from.paragraph..=to.paragraph {
        let Some(p) = flow::paragraph(body, index) else { break };
        let text = inline::text(p);
        let start = if index == from.paragraph { from.at } else { 0 };
        let end = if index == to.paragraph { to.at.min(text.len()) } else { text.len() };
        lines.push(text.get(start..end).unwrap_or_default().replace([THING, PAGE_END, COLUMN_END, '\u{AD}'], ""));
    }
    lines.join("\n")
}

/// Everything between two places, with its look. Tables are only copied as a whole.
pub fn copy(body: &Element, from: Spot, to: Spot) -> Copied {
    let mut copied = Copied::default();
    let mut index = from.paragraph;
    while index <= to.paragraph {
        // The outermost table around a paragraph, if all of it is selected.
        let table = flow::path(body, index).and_then(|way| {
            let way = (1..way.len()).map(|end| &way[..end]).find(|way| flow::at(body, way).is_some_and(|e| e.name == "w:tbl"))?;
            let table = flow::at(body, way)?;
            let last = index + flow::count(table);
            let starts = index > from.paragraph || from.at == 0;
            let is_whole = starts && flow::first_in(body, way) == index && last <= to.paragraph + 1;
            (is_whole && (last <= to.paragraph || to.at >= length_of(body, to.paragraph))).then_some((table, last))
        });
        if let Some((table, next)) = table {
            copied.blocks.push((**table).clone());
            index = next;
            continue;
        }
        let Some(p) = flow::paragraph(body, index) else { break };
        let mut p = (**p).clone();
        let mut pieces = inline::take_apart(&p);
        if index == to.paragraph {
            remove_between(&mut pieces, to.at, usize::MAX);
        }
        if index == from.paragraph {
            remove_between(&mut pieces, 0, from.at);
        }
        // Places have names, and names have to be the only ones.
        pieces.retain(|piece| !matches!(&piece.what, What::Mark(e) if e.name.ends_with("Start") || e.name.ends_with("End")));
        inline::put_together(&mut p, pieces);
        p.child_mut("w:pPr").into_iter().for_each(|p| p.remove("w:sectPr"));
        p.attrs.clear();
        copied.blocks.push(p);
        index += 1;
    }
    copied
}

/// Puts copied text into another place, and returns the end of it.
pub fn paste(body: &mut Element, at: Spot, copied: &Copied) -> Spot {
    let Some(first) = copied.blocks.first() else { return at };
    let mut at = at;
    if copied.blocks.len() == 1 && first.name == "w:p" {
        let Some(p) = flow::paragraph_mut(body, at.paragraph) else { return at };
        let mut pieces = inline::take_apart(p);
        let index = place_of(&mut pieces, at.at);
        let new = inline::take_apart(first);
        let end = length(&pieces[..index]) + length(&new);
        pieces.splice(index..index, new);
        inline::put_together(p, pieces);
        return Spot::new(at.paragraph, end);
    }
    let was_empty = length_of(body, at.paragraph) == 0;
    insert(body, at, "\n");
    let mut blocks = copied.blocks.clone();
    let last = blocks.pop_if(|e| e.name == "w:p");
    let mut middle = blocks.into_iter();
    if first.name == "w:p" {
        let start = middle.next().unwrap_or_default();
        if at.at == 0 {
            // The new text brings its own look.
            replace(body, at.paragraph, vec![start]);
        } else if let Some(p) = flow::paragraph_mut(body, at.paragraph) {
            let mut pieces = inline::take_apart(p);
            pieces.extend(inline::take_apart(&start));
            inline::put_together(p, pieces);
        }
    } else if was_empty || at.at == 0 {
        let table = middle.next().unwrap_or_default();
        let count = flow::count(&table);
        replace(body, at.paragraph, vec![table]);
        at.paragraph += count - 1;
    }
    let mut next = at.paragraph + 1;
    let middle: Vec<Element> = middle.collect();
    let count = middle.iter().map(|e| if e.name == "w:p" { 1 } else { flow::count(e) }).sum::<usize>();
    if let Some(rest) = flow::paragraph(body, next).cloned() {
        let blocks = middle.into_iter().chain([(*rest).clone()]).collect();
        replace(body, next, blocks);
        next += count;
    }
    let Some(last) = last else { return Spot::new(next, 0) };
    let new = inline::take_apart(&last);
    let end = length(&new);
    if let Some(p) = flow::paragraph_mut(body, next) {
        let mut pieces = new;
        let is_empty = inline::text(p).is_empty();
        pieces.extend(inline::take_apart(p));
        if is_empty {
            let section = p.at(&["w:pPr", "w:sectPr"]).cloned();
            *p = last;
            section.into_iter().for_each(|section| properties(p).put(section, &PARAGRAPH_ORDER));
        }
        inline::put_together(p, pieces);
    }
    Spot::new(next, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::build;

    fn body() -> Element {
        build(
            r#"<w:body><w:p w:id="1"><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">Hello </w:t></w:r><w:r><w:rPr><w:i/></w:rPr><w:t>world</w:t></w:r></w:p><w:p><w:r><w:t>Second</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p><w:r><w:t>End</w:t></w:r></w:p><w:sectPr/></w:body>"#,
        )
    }

    fn all(body: &Element) -> String {
        text_between(body, Spot::default(), Spot::new(usize::MAX - 1, usize::MAX))
    }

    fn runs(body: &Element) -> Vec<(String, String)> {
        let mut runs = Vec::new();
        flow::each(body, &mut |p| {
            for piece in inline::take_apart(p) {
                let style = piece.style.iter().flat_map(|s| s.elements()).map(|e| e.local()).collect::<Vec<_>>().join(" ");
                runs.push((piece.text().into_owned(), style));
            }
        });
        runs
    }

    fn change(body: &mut Element, from: usize, to: usize, change: ParagraphChange) {
        change_paragraphs(body, from, to, &change, &Looks::default());
    }

    #[test]
    fn typed_text_looks_like_the_text_before_it() {
        let mut b = body();
        assert_eq!(insert(&mut b, Spot::new(0, 6), "big "), Spot::new(0, 10));
        assert_eq!(all(&b), "Hello big world\nSecond\na\nb\nEnd");
        assert_eq!(runs(&b)[0], ("Hello big ".to_owned(), "b".to_owned()));
        insert(&mut b, Spot::new(1, 0), "\u{4F60}\t\u{b}");
        assert_eq!(inline::text(flow::paragraph(&b, 1).unwrap()), "\u{4F60}\t\nSecond");
    }

    #[test]
    fn new_lines_become_paragraphs() {
        let mut b = body();
        assert_eq!(insert(&mut b, Spot::new(0, 5), ",\r\nmy\n"), Spot::new(2, 0));
        assert_eq!(all(&b), "Hello,\nmy\n world\nSecond\na\nb\nEnd");
        let first: Vec<_> = b.all("w:p").take(3).collect();
        assert!(first.iter().all(|p| p.at(&["w:pPr", "w:jc"]).is_some()));
        // Only one paragraph can have the id.
        assert_eq!(first.iter().filter(|p| p.attr("w:id").is_some()).count(), 1);
        // An empty paragraph remembers the look.
        let mut b = body();
        insert(&mut b, Spot::new(0, 11), "\n");
        insert(&mut b, Spot::new(1, 0), "x");
        assert_eq!(runs(&b)[2], ("x".to_owned(), "i".to_owned()));
    }

    #[test]
    fn sections_end_where_they_did() {
        let mut b = build(r#"<w:body><w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>ab</w:t></w:r></w:p><w:p/></w:body>"#);
        insert(&mut b, Spot::new(0, 1), "\n");
        let has_end: Vec<bool> = b.all("w:p").map(|p| p.at(&["w:pPr", "w:sectPr"]).is_some()).collect();
        assert_eq!(has_end, [false, true, false]);
        remove(&mut b, Spot::new(0, 1), Spot::new(1, 0));
        assert!(b.child("w:p").unwrap().at(&["w:pPr", "w:sectPr"]).is_some());
    }

    #[test]
    fn deleting_joins_paragraphs() {
        let mut b = body();
        assert_eq!(remove(&mut b, Spot::new(0, 3), Spot::new(1, 3)), Spot::new(0, 3));
        assert_eq!(all(&b), "Helond\na\nb\nEnd");
        assert!(b.child("w:p").unwrap().at(&["w:pPr", "w:jc"]).is_some());
        // Nothing is left of the first one, so the second one keeps its look.
        let mut b = body();
        remove(&mut b, Spot::new(0, 0), Spot::new(1, 0));
        assert!(b.child("w:p").unwrap().child("w:pPr").is_none());
        let mut b = body();
        remove(&mut b, Spot::new(0, 0), Spot::new(0, 11));
        insert(&mut b, Spot::new(0, 0), "x");
        assert_eq!(runs(&b)[0], ("x".to_owned(), "b".to_owned()));
    }

    #[test]
    fn tables_are_deleted_as_a_whole_or_emptied() {
        let mut b = body();
        remove(&mut b, Spot::new(1, 3), Spot::new(4, 1));
        assert_eq!(all(&b), "Hello world\nSecnd");
        let mut b = body();
        remove(&mut b, Spot::new(2, 0), Spot::new(3, 1));
        assert_eq!(all(&b), "Hello world\nSecond\n\n\nEnd");
        let mut b = body();
        remove(&mut b, Spot::new(3, 0), Spot::new(4, 1));
        assert_eq!(all(&b), "Hello world\nSecond\na\n\nnd");
        let mut b = body();
        remove(&mut b, Spot::new(1, 1), Spot::new(2, 1));
        assert_eq!(all(&b), "Hello world\nS\n\nb\nEnd");
        // From the very start of a table on, all of it goes away.
        let mut b = body();
        assert_eq!(remove(&mut b, Spot::new(2, 0), Spot::new(4, 3)), Spot::new(2, 0));
        assert_eq!(all(&b), "Hello world\nSecond\n");
    }

    #[test]
    fn text_after_a_field_is_not_a_part_of_it() {
        let field = r#"<w:r><w:t>No. </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText>PAGE</w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>9</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
        let mut b = build(&format!("<w:body><w:p>{}</w:p></w:body>", field.replace("No. ", "No.")));
        insert(&mut b, Spot::new(0, 4), "!");
        assert_eq!(all(&b), "No.9!");
        let names: Vec<_> = b.child("w:p").unwrap().elements().flat_map(|r| r.elements()).map(|e| e.local().to_owned()).collect();
        assert_eq!(names, ["t", "fldChar", "instrText", "fldChar", "t", "fldChar", "t"]);
        // Without its result it is gone.
        remove(&mut b, Spot::new(0, 3), Spot::new(0, 4));
        assert_eq!(b.child("w:p").unwrap(), &build("<w:p><w:r><w:t>No.!</w:t></w:r></w:p>"));
    }

    #[test]
    fn letters_change_only_in_the_range() {
        let mut b = body();
        change_letters(&mut b, Spot::new(0, 3), Spot::new(0, 8), &LetterChange::Size(20.0));
        let texts: Vec<_> = runs(&b).into_iter().take(4).map(|r| (r.0, r.1.contains("sz"))).collect();
        assert_eq!(texts, [("Hel", false), ("lo ", true), ("wo", true), ("rld", false)].map(|(t, on)| (t.to_owned(), on)));
        let mut style = Element::new("w:rPr");
        for change in [
            LetterChange::Font { name: "Arial".to_owned(), is_asian: false },
            LetterChange::Highlight(Some(Color::rgb(255, 255, 0))),
            LetterChange::Color(Some(Color::rgb(1, 2, 3))),
            LetterChange::Bold(true),
        ] {
            apply(&mut style, &change);
        }
        let order: Vec<_> = style.elements().map(|e| e.name.as_str()).collect();
        assert_eq!(order, ["w:rFonts", "w:b", "w:color", "w:highlight"]);
        assert!(style.child("w:rFonts").unwrap().attr("w:eastAsia").is_none());
    }

    #[test]
    fn links_come_and_go() {
        let mut b = body();
        let link = Element::new("w:hyperlink").with("r:id", "rId1");
        set_link(&mut b, Spot::new(0, 6), Spot::new(0, 11), Some(link), Some("Hyperlink"));
        assert_eq!(link_around(&b, Spot::new(0, 8)), Some((6, 11)));
        // Typing behind a link does not make it longer, but typing inside does.
        insert(&mut b, Spot::new(0, 11), "!");
        insert(&mut b, Spot::new(0, 8), "o");
        assert_eq!(link_around(&b, Spot::new(0, 8)), Some((6, 12)));
        assert_eq!(runs(&b)[2], ("!".to_owned(), "i".to_owned()));
        set_link(&mut b, Spot::new(0, 6), Spot::new(0, 12), None, None);
        assert_eq!((all(&b).lines().next(), link_around(&b, Spot::new(0, 8))), (Some("Hello woorld!"), None));
    }

    #[test]
    fn paragraphs_change() {
        let mut b = body();
        change(&mut b, 0, 1, ParagraphChange::Align(Align::Right));
        change(&mut b, 0, 1, ParagraphChange::Level(2));
        change(&mut b, 0, 1, ParagraphChange::SpaceAfter(6.0));
        let style = b.child("w:p").unwrap().child("w:pPr").unwrap();
        assert_eq!(style.elements().map(|e| e.local()).collect::<Vec<_>>(), ["spacing", "ind", "jc"]);
        assert_eq!(style.child("w:ind").unwrap().attr("w:left"), Some("960"));
        change(&mut b, 0, 0, ParagraphChange::List(Some("4".to_owned())));
        assert_eq!(b.child("w:p").unwrap().at(&["w:pPr", "w:numPr", "w:numId"]).unwrap().attr("w:val"), Some("4"));
        change(&mut b, 0, 0, ParagraphChange::List(None));
        assert!(b.child("w:p").unwrap().at(&["w:pPr", "w:numPr"]).is_none());
    }

    #[test]
    fn a_new_look_replaces_changes_by_hand() {
        let mut b = build(
            r#"<w:body><w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:sz w:val="40"/></w:rPr><w:t>A long line </w:t></w:r><w:r><w:rPr><w:i/><w:sz w:val="40"/></w:rPr><w:t>with</w:t></w:r></w:p></w:body>"#,
        );
        change(&mut b, 0, 0, ParagraphChange::Look("Heading1".to_owned()));
        assert_eq!(b.child("w:p").unwrap().child("w:pPr").unwrap(), &build(r#"<w:pPr><w:pStyle w:val="Heading1"/></w:pPr>"#));
        assert_eq!(runs(&b), [("A long line".to_owned(), String::new()), ("with".to_owned(), "i".to_owned())]);
    }

    #[test]
    fn copied_text_keeps_its_look() {
        let source = body();
        let part = copy(&source, Spot::new(0, 6), Spot::new(0, 11));
        let mut b = body();
        assert_eq!(paste(&mut b, Spot::new(1, 3), &part), Spot::new(1, 8));
        assert_eq!(runs(&b)[3], ("world".to_owned(), "i".to_owned()));
        let whole = copy(&source, Spot::new(0, 6), Spot::new(4, 2));
        assert_eq!(whole.blocks.iter().map(|e| e.local()).collect::<Vec<_>>(), ["p", "p", "tbl", "p"]);
        let mut b = body();
        assert_eq!(paste(&mut b, Spot::new(1, 3), &whole), Spot::new(5, 2));
        assert_eq!(all(&b), "Hello world\nSecworld\nSecond\na\nb\nEnond\na\nb\nEnd");
        // A part of a table is only its text.
        assert_eq!(copy(&source, Spot::new(3, 0), Spot::new(3, 1)).blocks[0].name, "w:p");
    }
}
