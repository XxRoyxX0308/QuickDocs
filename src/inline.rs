//! Takes paragraphs apart into pieces that stand next to each other, and puts them together again.
//! The pieces are the same for showing text and for changing it, so both count its letters in the
//! same way.

use crate::lists::usual_sign;
use crate::xml::{Element, Node};
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Stands for something that is not a letter, such as a picture.
pub const THING: char = '\u{FFFC}';
/// Ends a page.
pub const PAGE_END: char = '\u{C}';
/// Ends a column.
pub const COLUMN_END: char = '\u{E}';

/// Something around a row of runs, such as a link.
#[derive(Clone, Debug)]
pub struct Around {
    /// Pieces with the same number are inside the same one.
    id: usize,
    /// Without what is inside.
    pub element: Arc<Element>,
}

impl Around {
    /// One of its own, different from all others.
    pub fn new(element: impl Into<Arc<Element>>) -> Around {
        static LAST: AtomicUsize = AtomicUsize::new(0);
        Around { id: LAST.fetch_add(1, Relaxed), element: element.into() }
    }
}

impl PartialEq for Around {
    fn eq(&self, other: &Around) -> bool {
        self.id == other.id
    }
}

#[derive(Clone, Debug)]
pub enum What {
    Letters(String),
    /// Something in a run that counts as one sign, such as a tab or a picture.
    Sign(Arc<Element>),
    /// Something in a run that has no place in the text, such as the start of a field.
    Hidden(Arc<Element>),
    /// The same next to the runs, such as a formula.
    Thing(Arc<Element>),
    /// Something next to the runs that has no place in the text, such as a bookmark.
    Mark(Arc<Element>),
}

#[derive(Clone, Debug)]
pub struct Piece {
    /// From the outside in.
    pub around: Vec<Around>,
    /// The `w:rPr` of its run.
    pub style: Option<Arc<Element>>,
    pub what: What,
}

impl Piece {
    pub fn letters(text: &str, style: Option<Arc<Element>>, around: Vec<Around>) -> Piece {
        Piece { around, style, what: What::Letters(text.to_owned()) }
    }

    pub fn sign(element: Element, style: Option<Arc<Element>>, around: Vec<Around>) -> Piece {
        Piece { around, style, what: What::Sign(Arc::new(element)) }
    }

    /// What it counts as in the text.
    pub fn text(&self) -> Cow<'_, str> {
        match &self.what {
            What::Letters(text) => Cow::Borrowed(text),
            What::Sign(e) => match e.name.as_str() {
                "w:tab" | "w:ptab" => "\t".into(),
                "w:br" if e.attr("w:type") == Some("page") => "\u{C}".into(),
                "w:br" if e.attr("w:type") == Some("column") => "\u{E}".into(),
                "w:br" | "w:cr" => "\n".into(),
                "w:noBreakHyphen" => "\u{2011}".into(),
                "w:softHyphen" => "\u{AD}".into(),
                "w:sym" => symbol(e).to_string().into(),
                _ => "\u{FFFC}".into(),
            },
            What::Thing(_) => "\u{FFFC}".into(),
            What::Hidden(_) | What::Mark(_) => "".into(),
        }
    }

    pub fn length(&self) -> usize {
        match &self.what {
            What::Letters(text) => text.len(),
            What::Hidden(_) | What::Mark(_) => 0,
            _ => self.text().len(),
        }
    }

    /// The start, the middle or the end of a field.
    pub fn field_mark(&self) -> Option<&str> {
        match &self.what {
            What::Hidden(e) if e.name == "w:fldChar" => e.attr("w:fldCharType"),
            _ => None,
        }
    }

    pub fn is_in_run(&self) -> bool {
        matches!(self.what, What::Letters(_) | What::Sign(_) | What::Hidden(_))
    }

    /// The link that it is a part of.
    pub fn link(&self) -> Option<&Around> {
        self.around.iter().rev().find(|a| a.element.name == "w:hyperlink")
    }
}

/// The letter of a `w:sym`, which is given by its number in a font.
fn symbol(e: &Element) -> char {
    let code = e.attr("w:char").and_then(|c| u32::from_str_radix(c, 16).ok());
    let code = code.map(|c| if c < 0x100 { c + 0xF000 } else { c });
    code.and_then(char::from_u32).map_or(THING, |sign| usual_sign(sign, e.attr("w:font").unwrap_or_default()))
}

/// Whether the things inside of an element belong to the text of the paragraph.
fn is_around(name: &str) -> bool {
    matches!(
        name,
        "w:hyperlink" | "w:ins" | "w:moveTo" | "w:smartTag" | "w:customXml" | "w:sdt" | "w:fldSimple" | "w:dir" | "w:bdo"
    )
}

/// Children that describe the element around them.
fn is_about(name: &str) -> bool {
    matches!(name, "w:sdtPr" | "w:sdtEndPr" | "w:smartTagPr" | "w:customXmlPr" | "w:fldData")
}

/// The pieces of a paragraph, without its `w:pPr`.
pub fn take_apart(paragraph: &Element) -> Vec<Piece> {
    let mut pieces = Vec::new();
    collect(paragraph, &mut Vec::new(), &mut pieces);
    pieces
}

fn collect(parent: &Element, around: &mut Vec<Around>, pieces: &mut Vec<Piece>) {
    for e in parent.children.iter().filter_map(Node::element) {
        match e.name.as_str() {
            // Old results of the spelling check do not fit any more once something changes.
            "w:pPr" | "w:proofErr" => {}
            "w:r" => collect_run(e, around, pieces),
            name if is_about(name) => {}
            name if is_around(name) => {
                let inside = if name == "w:sdt" { e.child("w:sdtContent") } else { Some(&**e) };
                let count = pieces.len();
                let own = e.children.iter().filter(|n| n.element().is_some_and(|c| is_about(&c.name)));
                let shell = Element { name: e.name.clone(), attrs: e.attrs.clone(), children: own.cloned().collect() };
                around.push(Around::new(shell));
                inside.into_iter().for_each(|inside| collect(inside, around, pieces));
                around.pop();
                if pieces.len() == count {
                    // Nothing in there could bring it back later.
                    pieces.push(Piece { around: around.clone(), style: None, what: What::Mark(e.clone()) });
                }
            }
            "m:oMath" | "m:oMathPara" => {
                pieces.push(Piece { around: around.clone(), style: None, what: What::Thing(e.clone()) });
            }
            _ => pieces.push(Piece { around: around.clone(), style: None, what: What::Mark(e.clone()) }),
        }
    }
}

fn collect_run(run: &Element, around: &[Around], pieces: &mut Vec<Piece>) {
    let style = run.children.iter().find(|n| n.is("w:rPr")).and_then(Node::element);
    let mut push = |what| pieces.push(Piece { around: around.to_vec(), style: style.cloned(), what });
    for e in run.children.iter().filter_map(Node::element) {
        match e.name.as_str() {
            "w:rPr" | "w:lastRenderedPageBreak" => {}
            "w:t" => {
                let text = e.text().replace(['\n', '\t'], " ");
                let is_whole = e.attr("xml:space") == Some("preserve");
                let text = if is_whole { text.as_str() } else { text.trim_matches(' ') };
                if !text.is_empty() {
                    push(What::Letters(text.to_owned()));
                }
            }
            "w:tab" | "w:ptab" | "w:br" | "w:cr" | "w:noBreakHyphen" | "w:softHyphen" | "w:sym" | "w:drawing"
            | "w:pict" | "w:object" | "w:footnoteReference" | "w:endnoteReference" | "w:footnoteRef"
            | "w:endnoteRef" | "w:pgNum" | "w:ruby" => push(What::Sign(e.clone())),
            "mc:AlternateContent" if e.find("drawing").is_some() || e.find("pict").is_some() => {
                push(What::Sign(e.clone()));
            }
            _ => push(What::Hidden(e.clone())),
        }
    }
}

/// Puts pieces into a paragraph, in place of those that it has.
pub fn put_together(paragraph: &mut Element, pieces: Vec<Piece>) {
    paragraph.children.retain(|node| node.is("w:pPr"));
    // What is still open: the elements around, and the run.
    let mut open: Vec<(usize, Element)> = Vec::new();
    let mut run: Option<Element> = None;

    fn close_run(paragraph: &mut Element, open: &mut [(usize, Element)], run: &mut Option<Element>) {
        if let Some(run) = run.take() {
            open.last_mut().map_or(paragraph, |(_, e)| e).push(run);
        }
    }
    fn close_to(paragraph: &mut Element, open: &mut Vec<(usize, Element)>, depth: usize) {
        while open.len() > depth {
            let Some((_, mut e)) = open.pop() else { return };
            if e.name == "w:sdt" {
                let (about, inside) = e.children.into_iter().partition(|n: &Node| n.element().is_some_and(|c| is_about(&c.name)));
                e.children = about;
                e.push(Element { name: "w:sdtContent".to_owned(), attrs: Vec::new(), children: inside });
            }
            open.last_mut().map_or(&mut *paragraph, |(_, e)| e).push(e);
        }
    }

    for piece in pieces {
        let shared = open.iter().zip(&piece.around).take_while(|((id, _), around)| *id == around.id).count();
        if shared < open.len() || shared < piece.around.len() {
            close_run(paragraph, &mut open, &mut run);
            close_to(paragraph, &mut open, shared);
            open.extend(piece.around[shared..].iter().map(|a| (a.id, (*a.element).clone())));
        }
        if !piece.is_in_run() {
            close_run(paragraph, &mut open, &mut run);
            if let What::Thing(e) | What::Mark(e) = piece.what {
                open.last_mut().map_or(&mut *paragraph, |(_, e)| e).children.push(Node::Element(e));
            }
            continue;
        }
        let same = run.as_ref().is_some_and(|run| run.child("w:rPr") == piece.style.as_deref());
        if !same {
            close_run(paragraph, &mut open, &mut run);
            let children = piece.style.into_iter().map(Node::Element).collect();
            run = Some(Element { name: "w:r".to_owned(), attrs: Vec::new(), children });
        }
        let Some(run) = &mut run else { continue };
        match piece.what {
            What::Letters(text) => {
                let last = run.children.len().wrapping_sub(1);
                match run.nth_mut(last).filter(|e| e.name == "w:t") {
                    Some(before) => set_text(before, &(before.text() + &text)),
                    None => {
                        let mut e = Element::new("w:t");
                        set_text(&mut e, &text);
                        run.push(e);
                    }
                }
            }
            What::Sign(e) | What::Hidden(e) => run.children.push(Node::Element(e)),
            _ => {}
        }
    }
    close_run(paragraph, &mut open, &mut run);
    close_to(paragraph, &mut open, 0);
}

fn set_text(e: &mut Element, text: &str) {
    e.set_text(text);
    if text.starts_with(' ') || text.ends_with(' ') || text.contains("  ") {
        e.set("xml:space", "preserve");
    }
}

/// The text of a paragraph, with signs for what is not a letter.
pub fn text(paragraph: &Element) -> String {
    take_apart(paragraph).iter().map(Piece::text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::build;

    const PARAGRAPH: &str = r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:bookmarkStart w:id="0" w:name="x"/><w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve">One </w:t><w:tab/><w:t>two</w:t></w:r><w:hyperlink r:id="rId4"><w:r><w:t>link</w:t></w:r></w:hyperlink><w:bookmarkEnd w:id="0"/><w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>control</w:t></w:r></w:sdtContent></w:sdt><w:del w:id="1"><w:r><w:delText>gone</w:delText></w:r></w:del></w:p>"#;

    #[test]
    fn nothing_is_lost_on_the_way() {
        let old = build(PARAGRAPH);
        assert_eq!(text(&old), "One \ttwolinkcontrol");
        let mut new = old.clone();
        put_together(&mut new, take_apart(&old));
        assert_eq!(new, old);
    }

    #[test]
    fn runs_that_look_the_same_are_joined() {
        let mut p = build(
            r#"<w:p><w:r w:rsidR="1"><w:t>Hel</w:t></w:r><w:proofErr w:type="spellStart"/><w:r><w:t>lo </w:t></w:r><w:r><w:t xml:space="preserve"> you </w:t></w:r></w:p>"#,
        );
        let pieces = take_apart(&p);
        put_together(&mut p, pieces);
        assert_eq!(p, build(r#"<w:p><w:r><w:t xml:space="preserve">Hello you </w:t></w:r></w:p>"#));
    }

    #[test]
    fn signs_count_as_one_letter() {
        let p = build(
            r#"<w:p><w:r><w:br w:type="page"/><w:br/><w:sym w:font="Wingdings" w:char="F0FC"/><w:drawing/><w:noBreakHyphen/></w:r><m:oMath/></w:p>"#,
        );
        assert_eq!(text(&p), "\u{C}\n\u{2713}\u{FFFC}\u{2011}\u{FFFC}");
        assert_eq!(take_apart(&p).iter().map(Piece::length).sum::<usize>(), text(&p).len());
    }
}
