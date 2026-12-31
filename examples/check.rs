//! Changes documents in many places, saves them and opens them again, to find mistakes:
//!
//!     cargo run --release --example check -- <file>...

use quickdocs::doc::{Doc, Story};
use quickdocs::document::Document;
use quickdocs::export::{self, Format};
use quickdocs::job::Shared;
use quickdocs::{flow, inline, open};
use quickdocs::pages::Setter;
use quickdocs::text::Step;
use quickdocs::typing::{LetterChange, ParagraphChange};
use rayon::prelude::*;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn main() {
    let files: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    files.par_iter().for_each(|file| {
        let result = catch_unwind(AssertUnwindSafe(|| check(file)));
        println!("{}: {}", file.display(), result.unwrap_or("PANIC".to_owned()));
    });
}

fn reopen(doc: &Doc) -> Result<Doc, String> {
    let bytes = doc.write()?;
    open::from_bytes(&bytes, "docx", None).map(|opened| opened.doc).map_err(|problem| format!("{problem:?}"))
}

fn check(file: &Path) -> String {
    let doc = match open::read(file) {
        Ok(opened) => opened.doc,
        Err(problem) => return format!("skipped, {problem:?}"),
    };
    let mut wrong = Vec::new();
    let start = Instant::now();
    // Saving changes nothing.
    match reopen(&doc) {
        Ok(new) => {
            if new.text(&Story::Body) != doc.text(&Story::Body) {
                wrong.push("text after saving".to_owned());
            }
            let count = |doc: &Doc| Setter::default().set(doc, None).pages.len();
            if count(&new) != count(&doc) {
                wrong.push("pages after saving".to_owned());
            }
        }
        Err(problem) => wrong.push(problem),
    }
    let before = doc.text(&Story::Body);
    let opened = start.elapsed();
    let mut open = Document::new(doc, None, "check".to_owned());
    let count = flow::count(open.doc.body());
    let length_of = |doc: &Doc, paragraph: usize| flow::paragraph(doc.body(), paragraph).map_or(0, |p| inline::text(p).len());
    let mut slowest = 0;
    for step in 0..12 {
        let paragraph = count * step / 12;
        let length = length_of(&open.doc, paragraph);
        open.go_to(paragraph);
        let start = Instant::now();
        open.insert("\u{6E2C}x");
        open.caret();
        slowest = slowest.max(start.elapsed().as_millis());
        let new = length_of(&open.doc, paragraph);
        if new != length + 4 {
            wrong.push(format!("typing in {paragraph}: {length} to {new}"));
        }
        match step % 6 {
            0 => open.insert("\n"),
            1 => open.erase(Step::Left),
            2 => {
                open.select_paragraph();
                open.change_letters(LetterChange::Bold(true));
                open.toggle_list(true);
            }
            3 => {
                open.step(Step::WordRight, false);
                open.step(Step::WordLeft, true);
                open.erase(Step::Left);
            }
            4 => {
                open.select_paragraph();
                let clip = open.copy();
                open.go_down(3, false);
                clip.iter().for_each(|clip| open.paste(clip));
            }
            _ => {
                open.change_paragraphs(ParagraphChange::SpaceAfter(12.0));
                open.add_table(2, 3);
                open.next_cell(false);
                open.insert("cell");
            }
        }
        open.finish_change();
    }
    let changed = open.doc.text(&Story::Body);
    match reopen(&open.doc) {
        Ok(new) if new.text(&Story::Body) != changed => wrong.push("text after changes".to_owned()),
        Ok(_) => {}
        Err(problem) => wrong.push(format!("after changes, {problem}")),
    }
    let edited = start.elapsed() - opened;
    // Every page can be drawn, and the lines on screen are those of a new layout.
    let fresh = Setter::default().set(&open.doc, None);
    if fresh.pages.len() != open.pages().pages.len() {
        wrong.push(format!("{} pages, or {} from the start", open.pages().pages.len(), fresh.pages.len()));
    }
    let last = open.doc.clone();
    while open.can_undo() {
        open.undo();
    }
    if open.doc.text(&Story::Body) != before {
        wrong.push("undo".to_owned());
    }
    while open.can_redo() {
        open.redo();
    }
    if open.doc.text(&Story::Body) != changed {
        wrong.push("redo".to_owned());
    }
    // Everything of one paragraph and all paragraphs at once.
    open.select_all();
    open.erase(Step::Left);
    open.insert("a");
    open.go_to(0);
    let target = std::env::temp_dir().join("quickdocs-test").join("check");
    let _ = std::fs::create_dir_all(&target);
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    if fresh.pages.len() < 60 {
        for format in Format::ALL {
            let target = target.join(format!("{name}.{}", format.ending()));
            if let Err(problem) = export::write(&last, format, &target, &Shared::default()) {
                wrong.push(format!("{}: {problem:?}", format.ending()));
            }
            let _ = std::fs::remove_file(target);
        }
    }
    let result = if wrong.is_empty() { "fine".to_owned() } else { format!("WRONG {}", wrong.join("; ")) };
    format!("{result}, {} pages, slowest typing {slowest} ms, opened {opened:?}, edited {edited:?}, all {:?}", fresh.pages.len(), start.elapsed())
}
