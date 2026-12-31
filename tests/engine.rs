//! Changes documents, saves them, opens them again, and looks at the pages.

mod common;

use common::{new_doc, picture, reopen};
use quickdocs::blank;
use quickdocs::colors::Color;
use quickdocs::doc::{Doc, Story};
use quickdocs::document::Document;
use quickdocs::edit::PageChange;
use quickdocs::export::{self, Format};
use quickdocs::job::Shared;
use quickdocs::pages::{Pages, Setter};
use quickdocs::styles::Align;
use quickdocs::text::Step;
use quickdocs::typing::{LetterChange, ParagraphChange};
use quickdocs::xml::{Element, build};
use quickdocs::{open, render};

const RED: Color = Color::rgb(200, 30, 30);

fn open_new(doc: Doc) -> Document {
    Document::new(doc, None, "Test".to_owned())
}

/// A document with these blocks as its text.
fn with_blocks(blocks: &str) -> Doc {
    let mut doc = new_doc();
    let new = build(&format!("<w:body>{blocks}</w:body>"));
    let body = doc.body_mut().unwrap();
    let section = body.child("w:sectPr").cloned();
    body.children = new.children;
    body.children.extend(section.map(Into::into));
    doc
}

fn set(doc: &Doc) -> Pages {
    Setter::default().set(doc, None)
}

fn text(doc: &Doc) -> String {
    doc.text(&Story::Body)
}

fn paragraphs(count: usize) -> String {
    (0..count).map(|n| format!("<w:p><w:r><w:t>Line {n}</w:t></w:r></w:p>")).collect()
}

/// How many pixels of a page have nearly this color.
fn count_pixels(doc: &Doc, pages: &Pages, page: usize, color: Color) -> usize {
    let pixels = render::picture(&pages.pages[page], &doc.package, 600);
    let is_near = |a: u8, b: u8| a.abs_diff(b) < 12;
    let own = pixels.pixels().iter().map(|p| p.demultiply());
    own.filter(|p| is_near(p.red(), color.r) && is_near(p.green(), color.g) && is_near(p.blue(), color.b)).count()
}

#[test]
fn letters_and_paragraphs_keep_their_looks() {
    let mut open = open_new(new_doc());
    open.insert("Title\nSome red words");
    open.select_word();
    open.change_letters(LetterChange::Color(Some(RED)));
    open.change_letters(LetterChange::Size(20.0));
    open.change_paragraphs(ParagraphChange::Align(Align::Center));
    open.go_to(0);
    open.set_look("heading 1");
    let doc = reopen(&open.doc);
    assert_eq!(text(&doc), "Title\nSome red words");
    let pages = set(&doc);
    assert_eq!(pages.headings.len(), 1);
    let last = &pages.paragraphs[1].paragraph;
    let run = last.runs.iter().find(|run| run.typed == "words").unwrap();
    assert_eq!((run.style.color, run.style.size), (Some(RED), 20.0));
    assert_eq!(last.format.align, Align::Center);
    assert!(count_pixels(&doc, &pages, 0, RED) > 20);
}

#[test]
fn what_is_not_known_stays() {
    let strange = r#"<w:p><w:pPr><w:strange w:val="1"/></w:pPr><w:r><w:t>One</w:t></w:r><x:thing xmlns:x="urn:x" x:a="b"><x:inside/></x:thing><w:r><w:t xml:space="preserve"> two</w:t></w:r></w:p>"#;
    let mut doc = with_blocks(&format!("{strange}<x:block xmlns:x=\"urn:x\"/>"));
    let part = Element::new("own").with("a", 1);
    doc.package.insert_xml("custom/own.xml", part.clone(), "application/xml");
    let mut open = open_new(doc);
    open.insert("Zero ");
    let new = reopen(&open.doc);
    assert_eq!(text(&new), "Zero One two");
    let p = new.body().child("w:p").unwrap();
    assert!(p.child("w:pPr").unwrap().child("w:strange").is_some());
    assert!(p.child("x:thing").unwrap().child("x:inside").is_some());
    assert!(new.body().child("x:block").is_some());
    assert_eq!(new.package.xml("custom/own.xml"), Some(&part));
}

#[test]
fn saving_without_a_change_gives_the_same_parts() {
    let doc = with_blocks(&paragraphs(3));
    let new = reopen(&doc);
    let names: Vec<_> = doc.package.names().collect();
    assert_eq!(names, new.package.names().collect::<Vec<_>>());
    for name in names {
        assert_eq!(doc.package.xml(name), new.package.xml(name), "{name}");
    }
}

#[test]
fn everything_can_be_undone() {
    let mut open = open_new(with_blocks(&paragraphs(4)));
    let before = open.doc.body().clone();
    open.go_to(1);
    open.insert("new ");
    open.toggle_list(true);
    open.add_table(2, 2);
    open.insert("cell");
    open.add_picture(&picture(40, 20));
    open.set_page_numbers(true);
    open.select_all();
    open.erase(Step::Left);
    let after = open.doc.body().clone();
    while open.can_undo() {
        open.undo();
    }
    assert_eq!(*open.doc.body(), before);
    while open.can_redo() {
        open.redo();
    }
    assert_eq!(*open.doc.body(), after);
}

#[test]
fn text_flows_over_pages() {
    let doc = with_blocks(&paragraphs(120));
    let pages = set(&doc);
    assert!(pages.pages.len() >= 3);
    // After a change in the middle, the pages are the same as if they were made from the start.
    let mut open = open_new(doc);
    for paragraph in [60, 5, 110] {
        open.go_to(paragraph);
        open.insert(&"many more words ".repeat(30));
        open.insert("\n");
    }
    open.caret();
    let fresh = set(&open.doc);
    let lines = |pages: &Pages| pages.pages.iter().map(|page| page.lines().count()).collect::<Vec<_>>();
    assert_eq!(lines(open.pages()), lines(&fresh));
}

#[test]
fn rows_after_a_high_header_end_somewhere() {
    // The header takes half of each page, and the row below it cannot be split and never fits.
    let row = |about: &str| format!("<w:tr><w:trPr>{about}</w:trPr><w:tc><w:p><w:r><w:t>x</w:t></w:r></w:p></w:tc></w:tr>");
    let head = row(r#"<w:trHeight w:val="6000" w:hRule="exact"/><w:tblHeader/>"#);
    let high = row(r#"<w:trHeight w:val="9000" w:hRule="exact"/><w:cantSplit/>"#);
    let doc = with_blocks(&format!("<w:tbl>{head}{high}{high}{high}</w:tbl><w:p/>"));
    assert!((3..=5).contains(&set(&doc).pages.len()));
}

#[test]
fn pages_can_be_changed() {
    let mut open = open_new(with_blocks(&paragraphs(100)));
    let count = open.pages().pages.len();
    open.change_pages(PageChange::Turned(true));
    open.change_pages(PageChange::Columns(2));
    let doc = reopen(&open.doc);
    let pages = set(&doc);
    let section = &pages.sections[0];
    assert!(section.width > section.height);
    assert_eq!(section.columns.len(), 2);
    assert!(pages.pages.len() <= count);
}

#[test]
fn other_formats_are_written() {
    let folder = common::folder("formats");
    let mut open = open_new(new_doc());
    open.insert("Heading\nSome text\n");
    open.add_picture(&picture(60, 30));
    open.go_to(0);
    open.set_look("heading 1");
    for format in Format::ALL {
        let path = folder.join("file").with_extension(format.ending());
        export::write(&open.doc, format, &path, &Shared::default()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        match format.ending() {
            "pdf" => assert!(bytes.starts_with(b"%PDF")),
            _ => assert!(String::from_utf8(bytes).unwrap().contains("Some text")),
        }
    }
    let markdown = open::read(&folder.join("file.md")).unwrap();
    assert!(markdown.is_converted);
    assert!(text(&markdown.doc).starts_with("Heading\nSome text"));
    assert_eq!(set(&markdown.doc).headings.len(), 1);
}

#[test]
fn a_thing_goes_to_another_document() {
    let mut first = open_new(new_doc());
    first.insert("Look: ");
    first.add_picture(&picture(200, 100));
    first.add_note();
    first.insert("a note");
    first.go_to(0);
    first.select_all();
    let clip = first.copy().unwrap();
    let mut second = open_new(blank::new(&blank::DESIGNS[2]));
    second.paste(&clip);
    let doc = reopen(&second.doc);
    let pages = set(&doc);
    assert!(text(&doc).starts_with("Look: \u{FFFC}"));
    assert!(count_pixels(&doc, &pages, 0, Color::rgb(220, 40, 40)) > 100);
}

#[test]
fn copies_have_no_open_changes() {
    let text = r#"<w:p><w:pPr><w:rPr><w:moveFrom w:id="1"/><w:b/></w:rPr></w:pPr><w:r><w:t>old</w:t></w:r><w:ins w:id="2"><w:r><w:t>new</w:t></w:r></w:ins><w:del w:id="3"><w:r><w:delText>gone</w:delText></w:r></w:del></w:p><w:p/>"#;
    let mut open = open_new(with_blocks(text));
    open.select_all();
    let clip = open.copy().unwrap();
    open.go_to(1);
    open.paste(&clip);
    assert_eq!(self::text(&open.doc), "oldnew\noldnew\n");
    let mut names = Vec::new();
    open.doc.body().elements().nth(1).unwrap().walk(&mut |e| names.push(e.name.clone()));
    assert!(names.contains(&"w:b".to_owned()));
    assert!(!names.iter().any(|name| ["w:moveFrom", "w:ins", "w:del"].contains(&name.as_str())), "{names:?}");
}

#[test]
fn words_are_found_everywhere() {
    let table = "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>a line here</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>";
    let mut open = open_new(with_blocks(&(paragraphs(3) + table)));
    let found = open.find("line", false);
    assert_eq!(found.len(), 4);
    assert_eq!(open.find("line", true).len(), 1);
    open.replace(&found, "row");
    assert_eq!(text(&open.doc), "row 0\nrow 1\nrow 2\na row here\n");
    assert_eq!(open.find("line", false).len(), 0);
}
