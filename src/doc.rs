//! A document as it is in the file, and the steps to go back.

use crate::flow;
use crate::google;
use crate::package::{Package, Problem};
use crate::xml::{Element, Node};

const MACROS: &str = "application/vnd.ms-word.document.macroEnabled.main+xml";
const PLAIN: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

/// A text that is read on its own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Story {
    Body,
    /// The part with a header or footer.
    Margin(String),
    /// `f` for one at the foot of the page or `e` for one at the end, and its id.
    Note(char, String),
}

/// Cloning is cheap, as everything is shared until it changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    pub package: Package,
    main: String,
}

impl Doc {
    pub fn new(package: Package) -> Result<Doc, Problem> {
        let main = package.related("", "officeDocument").ok_or(Problem::Unknown)?;
        crate::embedded::load(&package, &main);
        let mut doc = Doc { package, main };
        let body = doc.package.xml(&doc.main).and_then(|root| root.child("w:body")).ok_or(Problem::Unknown)?;
        // There is always a place to type.
        if flow::count(body) == 0
            && let Some(body) = doc.body_mut()
        {
            let end = body.children.iter().position(|n| n.is("w:sectPr")).unwrap_or(body.children.len());
            body.children.insert(end, Element::new("w:p").into());
        }
        Ok(doc)
    }

    /// The name of the part with the text.
    pub fn main(&self) -> &str {
        &self.main
    }

    pub fn body(&self) -> &Element {
        self.package.xml(&self.main).and_then(|root| root.child("w:body")).expect("was there when it was opened")
    }

    pub fn body_mut(&mut self) -> Option<&mut Element> {
        self.package.xml_mut(&self.main)?.child_mut("w:body")
    }

    fn notes_part(&self, kind: char) -> Option<String> {
        self.package.related(&self.main, if kind == 'f' { "footnotes" } else { "endnotes" })
    }

    /// The text that stands for the line above the notes of a page.
    pub fn separator(&self) -> Option<Story> {
        let notes = self.package.xml(&self.notes_part('f')?)?;
        let own = notes.all("w:footnote").find(|e| e.attr("w:type") == Some("separator"))?;
        Some(Story::Note('f', own.attr("w:id")?.to_owned()))
    }

    /// The part that a text is in, whose references it uses.
    pub fn part_of(&self, story: &Story) -> Option<String> {
        match story {
            Story::Body => Some(self.main.clone()),
            Story::Margin(part) => Some(part.clone()),
            Story::Note(kind, _) => self.notes_part(*kind),
        }
    }

    /// The element with the paragraphs of a text.
    pub fn story(&self, story: &Story) -> Option<&Element> {
        match story {
            Story::Body => Some(self.body()),
            Story::Margin(part) => self.package.xml(part),
            Story::Note(kind, id) => {
                let root = self.package.xml(&self.notes_part(*kind)?)?;
                root.elements().find(|e| e.attr("w:id") == Some(id))
            }
        }
    }

    pub fn story_mut(&mut self, story: &Story) -> Option<&mut Element> {
        match story {
            Story::Body => self.body_mut(),
            Story::Margin(part) => self.package.xml_mut(part),
            Story::Note(kind, id) => {
                let part = self.notes_part(*kind)?;
                self.package.xml_mut(&part)?.find_mut(|e| e.attr("w:id") == Some(id))
            }
        }
    }

    /// Makes the content fit to the ending of the file name, as Word insists on that.
    pub fn set_ending(&mut self, ending: &str) {
        let has_macros = self.package.content_type(&self.main).is_some_and(|t| t.contains("macroEnabled"));
        let wanted = match ending {
            "docm" if has_macros => return,
            "docm" => MACROS,
            _ => PLAIN,
        };
        if self.package.content_type(&self.main) != Some(wanted) {
            let main = self.main.clone();
            self.package.set_type(&main, wanted);
        }
    }

    pub fn write(&self) -> Result<Vec<u8>, String> {
        if google::origin(&self.package) == google::Origin::Other {
            return self.package.write();
        }
        let mut packed = self.clone();
        google::pack(&mut packed);
        packed.package.write()
    }

    /// The text of a story, with a line for each paragraph.
    pub fn text(&self, story: &Story) -> String {
        let mut lines = Vec::new();
        if let Some(e) = self.story(story) {
            flow::each(e, &mut |p| lines.push(crate::inline::text(p)));
        }
        lines.join("\n")
    }

    /// All `w:sectPr`, which say how the pages look. The last one is not inside of a paragraph.
    pub fn sections(&self) -> Vec<&Element> {
        let mut sections = Vec::new();
        for e in self.body().children.iter().filter_map(Node::element) {
            match e.name.as_str() {
                "w:p" => sections.extend(e.at(&["w:pPr", "w:sectPr"])),
                "w:sectPr" => sections.push(e),
                _ => {}
            }
        }
        sections
    }

    /// Changes every `w:sectPr`.
    pub fn change_sections(&mut self, mut change: impl FnMut(&mut Element)) {
        let Some(body) = self.body_mut() else { return };
        if !body.children.iter().any(|n| n.is("w:sectPr")) {
            body.push(Element::new("w:sectPr"));
        }
        for index in 0..body.children.len() {
            let node = body.children[index].element();
            let has_one = |e: &Element| e.name == "w:sectPr" || e.at(&["w:pPr", "w:sectPr"]).is_some();
            if !node.is_some_and(|e| has_one(e)) {
                continue;
            }
            let Some(e) = body.nth_mut(index) else { continue };
            if e.name == "w:sectPr" {
                change(e);
            } else if let Some(section) = e.at_mut(&["w:pPr", "w:sectPr"]) {
                change(section);
            }
        }
    }
}

#[derive(Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
}

/// A document, and where the cursor was in it.
pub type Step = (Doc, crate::document::Typing);

impl History {
    /// Call with the state before a change.
    pub fn record(&mut self, before: Step) {
        self.undo.push(before);
        self.redo.clear();
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Takes the state from before, and keeps the one that is given for later.
    pub fn undo(&mut self, now: Step) -> Option<Step> {
        let before = self.undo.pop()?;
        self.redo.push(now);
        Some(before)
    }

    pub fn redo(&mut self, now: Step) -> Option<Step> {
        let after = self.redo.pop()?;
        self.undo.push(now);
        Some(after)
    }
}
