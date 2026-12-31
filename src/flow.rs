//! Paragraphs in the order in which they are read. They have numbers, also those inside of tables,
//! so that a place in the text is just a paragraph and the bytes before it.

use crate::xml::{Element, Node};
use std::sync::Arc;

/// A place between two letters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Spot {
    pub paragraph: usize,
    pub at: usize,
}

impl Spot {
    pub fn new(paragraph: usize, at: usize) -> Spot {
        Spot { paragraph, at }
    }
}

/// Whether paragraphs can be inside of an element.
fn is_around(name: &str) -> bool {
    matches!(name, "w:tbl" | "w:tr" | "w:tc" | "w:sdt" | "w:sdtContent" | "w:customXml")
}

pub fn count(e: &Element) -> usize {
    e.elements()
        .map(|e| match e.name.as_str() {
            "w:p" => 1,
            name if is_around(name) => count(e),
            _ => 0,
        })
        .sum()
}

/// Calls `visit` for every paragraph below an element, in order.
pub fn each<'a>(e: &'a Element, visit: &mut impl FnMut(&'a Arc<Element>)) {
    for e in e.children.iter().filter_map(Node::element) {
        match e.name.as_str() {
            "w:p" => visit(e),
            name if is_around(name) => each(e, visit),
            _ => {}
        }
    }
}

/// Calls `visit` for every paragraph and table right inside of an element, also if there is a
/// content control around them.
pub fn blocks<'a>(e: &'a Element, visit: &mut impl FnMut(&'a Arc<Element>)) {
    for e in e.children.iter().filter_map(Node::element) {
        match e.name.as_str() {
            "w:p" | "w:tbl" => visit(e),
            "w:sdt" | "w:sdtContent" | "w:customXml" => blocks(e, visit),
            _ => {}
        }
    }
}

/// The same for changing them.
pub fn blocks_mut(e: &mut Element, visit: &mut impl FnMut(&mut Element)) {
    for e in e.elements_mut() {
        match e.name.as_str() {
            "w:p" | "w:tbl" => visit(e),
            "w:sdt" | "w:sdtContent" | "w:customXml" => blocks_mut(e, visit),
            _ => {}
        }
    }
}

/// The way to a paragraph: the index of a child on each level.
pub fn path(e: &Element, paragraph: usize) -> Option<Vec<usize>> {
    let mut left = paragraph;
    let mut way = Vec::new();
    let mut e = e;
    'down: loop {
        for (index, child) in e.children.iter().enumerate() {
            let Some(child) = child.element() else { continue };
            let own = match child.name.as_str() {
                "w:p" => 1,
                name if is_around(name) => count(child),
                _ => 0,
            };
            if left < own {
                way.push(index);
                if child.name == "w:p" {
                    return Some(way);
                }
                e = child;
                continue 'down;
            }
            left -= own;
        }
        return None;
    }
}

pub fn at<'a>(e: &'a Element, way: &[usize]) -> Option<&'a Arc<Element>> {
    let (last, before) = way.split_last()?;
    let parent = before.iter().try_fold(e, |e, index| e.children.get(*index)?.element().map(Arc::as_ref));
    parent?.children.get(*last)?.element()
}

/// Everything on the way gets a copy of its own, and all the rest stays shared.
pub fn at_mut<'a>(e: &'a mut Element, way: &[usize]) -> Option<&'a mut Element> {
    way.iter().try_fold(e, |e, index| e.nth_mut(*index))
}

pub fn paragraph(e: &Element, index: usize) -> Option<&Arc<Element>> {
    at(e, &path(e, index)?)
}

pub fn paragraph_mut(e: &mut Element, index: usize) -> Option<&mut Element> {
    let way = path(e, index)?;
    at_mut(e, &way)
}

/// The way to the innermost element with this name around a paragraph, such as `w:tc`.
pub fn around(e: &Element, paragraph: usize, name: &str) -> Option<Vec<usize>> {
    let way = path(e, paragraph)?;
    (1..way.len()).rev().map(|end| &way[..end]).find(|way| at(e, way).is_some_and(|e| e.name == name)).map(<[usize]>::to_vec)
}

/// The number of the first paragraph in the element at the end of a way.
pub fn first_in(e: &Element, way: &[usize]) -> usize {
    let mut e = e;
    let mut before = 0;
    for &index in way {
        let children = e.children.iter().take(index).filter_map(Node::element);
        before += children
            .map(|e| match e.name.as_str() {
                "w:p" => 1,
                name if is_around(name) => count(e),
                _ => 0,
            })
            .sum::<usize>();
        let Some(next) = e.children.get(index).and_then(Node::element) else { break };
        e = next;
    }
    before
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::build;

    #[test]
    fn paragraphs_have_numbers_everywhere() {
        let body = build(
            r#"<w:body><w:p n="0"/><w:sectPr/><w:tbl><w:tblPr/><w:tr><w:tc><w:p n="1"/></w:tc><w:tc><w:p n="2"/><w:p n="3"/></w:tc></w:tr></w:tbl><w:sdt><w:sdtContent><w:p n="4"/></w:sdtContent></w:sdt><w:p n="5"/></w:body>"#,
        );
        assert_eq!(count(&body), 6);
        for n in 0..6 {
            assert_eq!(paragraph(&body, n).unwrap().attr("n"), Some(n.to_string().as_str()));
            assert_eq!(first_in(&body, &path(&body, n).unwrap()), n);
        }
        assert!(paragraph(&body, 6).is_none());
        let cell = around(&body, 3, "w:tc").unwrap();
        assert_eq!((first_in(&body, &cell), at(&body, &cell).unwrap().name.as_str()), (2, "w:tc"));
        assert!(around(&body, 4, "w:tc").is_none());
        let mut all = 0;
        blocks(&body, &mut |_| all += 1);
        assert_eq!(all, 4);
    }
}
