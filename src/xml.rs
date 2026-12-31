//! A small XML tree. Everything in a file is kept, including what QuickDocs does not know,
//! so that saving never loses anything.
//!
//! Elements are shared until one of them changes. A copy of a long document costs next to
//! nothing, and what has the same address is the same as before.

use std::fmt::Write;
use std::sync::Arc;

/// Deeper files are refused, as they would not fit on the stack.
const MAX_DEPTH: usize = 400;

/// The prefixes used in this program, whatever a file calls them.
const PREFIXES: [(&str, &str, &str); 5] = [
    ("w", NS_W, "wordprocessingml/main"),
    ("a", NS_A, "drawingml/main"),
    ("wp", NS_WP, "drawingml/wordprocessingDrawing"),
    ("pic", NS_PIC, "drawingml/picture"),
    ("r", NS_R, "officeDocument/relationships"),
];

pub const NS_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub const NS_WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub const NS_PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
pub const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

#[derive(Clone, Debug)]
pub enum Node {
    Element(Arc<Element>),
    Text(String),
}

impl PartialEq for Node {
    fn eq(&self, other: &Node) -> bool {
        match (self, other) {
            (Node::Element(a), Node::Element(b)) => Arc::ptr_eq(a, b) || a == b,
            (Node::Text(a), Node::Text(b)) => a == b,
            _ => false,
        }
    }
}

impl Node {
    pub fn element(&self) -> Option<&Arc<Element>> {
        match self {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        }
    }

    /// Whether it is an element with this name.
    pub fn is(&self, name: &str) -> bool {
        self.element().is_some_and(|e| e.name == name)
    }
}

impl From<Element> for Node {
    fn from(element: Element) -> Node {
        Node::Element(Arc::new(element))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    /// With its prefix, such as `w:p`.
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Element {
    pub fn new(name: &str) -> Element {
        Element { name: name.to_owned(), ..Element::default() }
    }

    pub fn with(mut self, name: &str, value: impl ToString) -> Element {
        self.set(name, value);
        self
    }

    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, child: Element) -> Element {
        self.push(child);
        self
    }

    pub fn with_text(mut self, text: &str) -> Element {
        self.set_text(text);
        self
    }

    /// The name without its prefix.
    pub fn local(&self) -> &str {
        local(&self.name)
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.attr(name)?.trim().parse().ok().filter(|n: &f64| n.is_finite())
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        self.attr(name).map(is_true)
    }

    pub fn set(&mut self, name: &str, value: impl ToString) {
        let value = value.to_string();
        match self.attrs.iter_mut().find(|(n, _)| n == name) {
            Some((_, old)) => *old = value,
            None => self.attrs.push((name.to_owned(), value)),
        }
    }

    pub fn unset(&mut self, name: &str) {
        self.attrs.retain(|(n, _)| n != name);
    }

    pub fn elements(&self) -> impl DoubleEndedIterator<Item = &Element> + Clone {
        self.children.iter().filter_map(|node| node.element().map(Arc::as_ref))
    }

    /// All children, each with a copy of its own from now on. Use [`Self::child_mut`] or
    /// [`Self::find_mut`] if only one of them changes.
    pub fn elements_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut Element> {
        self.children.iter_mut().filter_map(|node| match node {
            Node::Element(element) => Some(Arc::make_mut(element)),
            Node::Text(_) => None,
        })
    }

    /// The child with this index, if it is an element.
    pub fn nth_mut(&mut self, index: usize) -> Option<&mut Element> {
        match self.children.get_mut(index)? {
            Node::Element(element) => Some(Arc::make_mut(element)),
            Node::Text(_) => None,
        }
    }

    /// The first child that is what somebody looks for.
    pub fn find_mut(&mut self, is_it: impl Fn(&Element) -> bool) -> Option<&mut Element> {
        let index = self.children.iter().position(|n| n.element().is_some_and(|e| is_it(e)))?;
        self.nth_mut(index)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl DoubleEndedIterator<Item = &'a Element> + Clone {
        self.elements().filter(move |e| e.name == name)
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|e| e.name == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Element> {
        self.find_mut(|e| e.name == name)
    }

    /// Follows the names down, such as `["w:pPr", "w:numPr"]`.
    pub fn at(&self, path: &[&str]) -> Option<&Element> {
        path.iter().try_fold(self, |element, name| element.child(name))
    }

    pub fn at_mut(&mut self, path: &[&str]) -> Option<&mut Element> {
        path.iter().try_fold(self, |element, name| element.child_mut(name))
    }

    /// The first element with this local name, anywhere below.
    pub fn find(&self, name: &str) -> Option<&Element> {
        self.elements().find_map(|e| if e.local() == name { Some(e) } else { e.find(name) })
    }

    /// Calls `visit` for this element and all below it.
    pub fn walk<'a>(&'a self, visit: &mut impl FnMut(&'a Element)) {
        visit(self);
        for element in self.elements() {
            element.walk(visit);
        }
    }

    pub fn walk_mut(&mut self, visit: &mut impl FnMut(&mut Element)) {
        visit(self);
        for element in self.elements_mut() {
            element.walk_mut(visit);
        }
    }

    pub fn push(&mut self, child: Element) {
        self.children.push(child.into());
    }

    pub fn remove(&mut self, name: &str) {
        self.remove_any(&[name]);
    }

    pub fn remove_any(&mut self, names: &[&str]) {
        self.children.retain(|n| !matches!(n, Node::Element(e) if names.contains(&e.name.as_str())));
    }

    /// Puts a child in the place that the format asks for: before the first element that comes
    /// later in `order`. One with the same name is replaced.
    pub fn put(&mut self, child: Element, order: &[&str]) {
        self.remove(&child.name);
        let rank = |name: &str| order.iter().position(|o| *o == name);
        let own = rank(&child.name).unwrap_or(order.len());
        let later = |node: &Node| match node {
            Node::Element(e) => rank(&e.name).unwrap_or(order.len()) > own,
            Node::Text(_) => false,
        };
        let index = self.children.iter().position(later).unwrap_or(self.children.len());
        self.children.insert(index, child.into());
    }

    /// The child with this name, added in the right place if there is none.
    pub fn need(&mut self, name: &str, order: &[&str]) -> &mut Element {
        if self.child(name).is_none() {
            self.put(Element::new(name), order);
        }
        self.child_mut(name).expect("was just added")
    }

    /// The text directly inside this element.
    pub fn text(&self) -> String {
        let texts = self.children.iter().filter_map(|node| match node {
            Node::Text(text) => Some(text.as_str()),
            Node::Element(_) => None,
        });
        texts.collect()
    }

    pub fn set_text(&mut self, text: &str) {
        // Control characters are not allowed in XML at all.
        let text = text.chars().filter(|c| is_allowed(*c)).collect();
        self.children = vec![Node::Text(text)];
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out =
            String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n");
        self.write(&mut out);
        out.into_bytes()
    }

    fn write(&self, out: &mut String) {
        let _ = write!(out, "<{}", self.name);
        for (name, value) in &self.attrs {
            let _ = write!(out, " {name}=\"");
            escape(value, true, out);
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        for node in &self.children {
            match node {
                Node::Element(element) => element.write(out),
                Node::Text(text) => escape(text, false, out),
            }
        }
        let _ = write!(out, "</{}>", self.name);
    }
}

pub fn local(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

pub fn is_true(value: &str) -> bool {
    matches!(value.trim(), "1" | "true" | "on" | "t")
}

fn is_allowed(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

fn escape(text: &str, in_attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if in_attribute => out.push_str("&quot;"),
            '\n' if in_attribute => out.push_str("&#10;"),
            '\t' if in_attribute => out.push_str("&#9;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}

/// Text from elsewhere, ready to be put between quotes in [`build`].
pub fn escaped(text: &str) -> String {
    let mut out = String::new();
    escape(text, true, &mut out);
    out
}

/// Builds an element from trusted XML in this program.
pub fn build(xml: &str) -> Element {
    parse(xml.as_bytes()).unwrap_or_else(|error| panic!("{error} in {xml}"))
}

pub fn parse(bytes: &[u8]) -> Result<Element, String> {
    let text = decode(bytes);
    let mut reader = Reader { rest: &text };
    let mut root: Option<Element> = None;
    let mut open: Vec<Element> = Vec::new();
    while !reader.rest.is_empty() {
        if let Some(end) = reader.rest.find('<').filter(|&end| end > 0) {
            let text = reader.take(end);
            if let Some(parent) = open.last_mut() {
                push_text(parent, unescape(text));
            }
        } else if reader.skip("<!--") {
            reader.until("-->")?;
        } else if reader.skip("<![CDATA[") {
            let text = reader.until("]]>")?.to_owned();
            if let Some(parent) = open.last_mut() {
                push_text(parent, text);
            }
        } else if reader.skip("<?") {
            reader.until("?>")?;
        } else if reader.skip("<!") {
            reader.until(">")?;
        } else if reader.skip("</") {
            let name = reader.until(">")?.trim();
            let element = open.pop().filter(|e| e.name == name).ok_or("a tag is not closed")?;
            match open.last_mut() {
                Some(parent) => parent.push(element),
                None => root = root.or(Some(element)),
            }
        } else if reader.skip("<") {
            let (element, is_empty) = reader.tag()?;
            if !is_empty {
                open.push(element);
                if open.len() > MAX_DEPTH {
                    return Err("too many tags inside each other".to_owned());
                }
            } else if let Some(parent) = open.last_mut() {
                parent.push(element);
            } else {
                root = root.or(Some(element));
            }
        } else {
            // Text after the last tag.
            break;
        }
    }
    if !open.is_empty() {
        return Err("the file ends too early".to_owned());
    }
    let mut root = root.ok_or("there is nothing in the file")?;
    use_own_prefixes(&mut root);
    Ok(root)
}

fn push_text(parent: &mut Element, text: String) {
    if let Some(Node::Text(before)) = parent.children.last_mut() {
        before.push_str(&text);
    } else if !text.is_empty() {
        parent.children.push(Node::Text(text));
    }
}

fn decode(bytes: &[u8]) -> String {
    let wide = |from: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].as_chunks().0.iter().map(|&pair| from(pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, ..] => wide(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => wide(u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> &'a str {
        let (taken, rest) = self.rest.split_at(length);
        self.rest = rest;
        taken
    }

    fn skip(&mut self, start: &str) -> bool {
        let rest = self.rest.strip_prefix(start);
        self.rest = rest.unwrap_or(self.rest);
        rest.is_some()
    }

    fn until(&mut self, end: &str) -> Result<&'a str, String> {
        let at = self.rest.find(end).ok_or("the file ends too early")?;
        let taken = self.take(at);
        self.rest = &self.rest[end.len()..];
        Ok(taken)
    }

    fn name(&mut self) -> &'a str {
        let is_end = |c: char| c.is_whitespace() || matches!(c, '=' | '/' | '>' | '<');
        self.take(self.rest.find(is_end).unwrap_or(self.rest.len()))
    }

    fn space(&mut self) {
        self.rest = self.rest.trim_start();
    }

    /// What follows `<`. The second value is true for a tag that closes itself.
    fn tag(&mut self) -> Result<(Element, bool), String> {
        let mut element = Element::new(self.name());
        if element.name.is_empty() {
            return Err("a tag has no name".to_owned());
        }
        loop {
            self.space();
            if self.skip("/>") {
                return Ok((element, true));
            }
            if self.skip(">") {
                return Ok((element, false));
            }
            let name = self.name();
            self.space();
            if name.is_empty() || !self.skip("=") {
                return Err(format!("a tag cannot be read: {}", element.name));
            }
            self.space();
            let quote = if self.skip("\"") { "\"" } else { "'" };
            if quote == "'" && !self.skip("'") {
                return Err(format!("a value has no quotes: {name}"));
            }
            let value = unescape(self.until(quote)?);
            element.attrs.push((name.to_owned(), value));
        }
    }
}

fn unescape(text: &str) -> String {
    if !text.contains(['&', '\r']) {
        return text.to_owned();
    }
    // Line ends count as one character, however they are written.
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest.find(';').map(|end| &rest[1..end]);
        match entity.and_then(entity_char) {
            Some(c) => {
                out.push(c);
                rest = &rest[entity.map_or(0, str::len) + 2..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity_char(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let digits = entity.strip_prefix('#')?;
            let code = match digits.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => digits.parse().ok()?,
            };
            char::from_u32(code).filter(|c| is_allowed(*c))
        }
    }
}

/// A few programs write `<ns0:p>` instead of `<w:p>`. This gives the well-known names their
/// usual prefixes, so that the rest of the program can rely on them.
fn use_own_prefixes(root: &mut Element) {
    let mut renames: Vec<(String, &str)> = Vec::new();
    root.walk(&mut |element| {
        for (name, value) in &element.attrs {
            let prefix = match name.strip_prefix("xmlns") {
                Some("") => "",
                Some(rest) if rest.starts_with(':') => &rest[1..],
                _ => continue,
            };
            // The strict variant of the format has other addresses for the same things.
            let own = PREFIXES.iter().find(|(_, usual, strict)| {
                let start = "http://purl.oclc.org/ooxml/";
                value == usual || value.strip_prefix(start).is_some_and(|rest| rest == *strict)
            });
            if let Some((own, ..)) = own
                && *own != prefix
                && !renames.iter().any(|(from, _)| from == prefix)
            {
                renames.push((prefix.to_owned(), own));
            }
        }
    });
    if renames.is_empty() {
        return;
    }
    let renamed = |name: &str, is_attribute: bool| -> Option<String> {
        let (prefix, local) = name.split_once(':').unwrap_or(("", name));
        if is_attribute && prefix.is_empty() {
            return None;
        }
        let (_, own) = renames.iter().find(|(from, _)| from == prefix)?;
        Some(format!("{own}:{local}"))
    };
    root.walk_mut(&mut |element| {
        if let Some(name) = renamed(&element.name, false) {
            element.name = name;
        }
        for (name, _) in &mut element.attrs {
            let declared = if name == "xmlns" { Some("") } else { name.strip_prefix("xmlns:") };
            if let Some(prefix) = declared {
                if let Some((_, own)) = renames.iter().find(|(from, _)| from == prefix) {
                    *name = format!("xmlns:{own}");
                }
            } else if let Some(new) = renamed(name, true) {
                *name = new;
            }
        }
        let mut seen = Vec::new();
        element.attrs.retain(|(name, _)| {
            let is_new = !seen.contains(name);
            seen.push(name.clone());
            is_new
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(xml: &str) -> String {
        let bytes = parse(xml.as_bytes()).unwrap().to_bytes();
        let text = String::from_utf8(bytes).unwrap();
        text.split_once("\r\n").unwrap().1.to_owned()
    }

    #[test]
    fn nothing_is_lost() {
        let xml = r#"<w:p xmlns:w="x" a="1 &amp; &quot;2&quot;"><w:t> two  spaces </w:t><b/>&lt;tail</w:p>"#;
        assert_eq!(round_trip(xml), xml);
    }

    #[test]
    fn entities_comments_and_cdata() {
        let root = parse(b"<?xml version='1.0'?><!-- hi --><a>&#65;&#x42;<![CDATA[<C>]]>&unknown;</a>");
        assert_eq!(root.unwrap().text(), "AB<C>&unknown;");
        let wide: Vec<u8> = [0xFF, 0xFE].into_iter().chain("<a b='c'/>".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(parse(&wide).unwrap().attr("b"), Some("c"));
    }

    #[test]
    fn broken_files_are_errors() {
        for xml in ["", "text", "<a>", "<a></b>", "<a b=c/>", "<a b='c", "<a", "<>", "</a>"] {
            assert!(parse(xml.as_bytes()).is_err(), "{xml}");
        }
        assert!(parse("<a>".repeat(100_000).as_bytes()).is_err());
    }

    #[test]
    fn unusual_prefixes_become_the_usual_ones() {
        let xml = format!(r#"<document xmlns="{NS_W}" xmlns:d="{NS_A}" xmlns:q="{NS_R}"><d:off q:id="1" x="2"/></document>"#);
        let root = parse(xml.as_bytes()).unwrap();
        assert_eq!(root.name, "w:document");
        assert_eq!(root.child("a:off").unwrap().attr("r:id"), Some("1"));
        assert_eq!(root.attr("xmlns:w"), Some(NS_W));
        let strict = r#"<w:p xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"/>"#;
        assert_eq!(parse(strict.as_bytes()).unwrap().name, "w:p");
    }

    #[test]
    fn a_change_leaves_everything_else_shared() {
        let old = build("<x><one/><two><three/></two></x>");
        let mut new = old.clone();
        new.child_mut("two").unwrap().set("a", 1);
        let same = |i: usize| Arc::ptr_eq(old.children[i].element().unwrap(), new.children[i].element().unwrap());
        assert!(same(0) && !same(1));
        assert_eq!(old.child("two").unwrap().attr("a"), None);
        assert_ne!(old, new);
    }

    #[test]
    fn children_go_where_the_format_wants_them() {
        let order = ["one", "two", "three"];
        let mut e = build("<x><one/><three/><other/></x>");
        e.put(Element::new("two"), &order);
        e.put(Element::new("one").with("new", 1), &order);
        let names: Vec<_> = e.elements().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["one", "two", "three", "other"]);
        assert_eq!(e.child("one").unwrap().attr("new"), Some("1"));
    }
}
