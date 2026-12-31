//! Draws the pages of documents into PNG files, to look at them without the window:
//!
//!     cargo run --release --example render -- <folder> <file>...

use quickdocs::pages::Setter;
use quickdocs::{open, render};
use rayon::prelude::*;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().expect("a folder"));
    let files: Vec<PathBuf> = args.map(PathBuf::from).collect();
    files.par_iter().for_each(|file| {
        // One bad file does not stop the others.
        let result = catch_unwind(AssertUnwindSafe(|| draw(&folder, file)));
        println!("{}: {}", file.display(), result.unwrap_or("PANIC".to_owned()));
    });
}

fn draw(folder: &Path, file: &Path) -> String {
    let start = Instant::now();
    let doc = match open::read(file) {
        Ok(opened) => opened.doc,
        Err(problem) => return format!("{problem:?}"),
    };
    let opened = start.elapsed();
    let pages = Setter::default().set(&doc, None);
    let set = start.elapsed() - opened;
    let name = file.file_stem().unwrap_or_default().to_string_lossy();
    for (index, page) in pages.pages.iter().enumerate().take(12) {
        let pixels = render::picture(page, &doc.package, 900);
        pixels.save_png(folder.join(format!("{name}-{:03}.png", index + 1))).unwrap();
    }
    format!("{} pages, opened {opened:?}, set {set:?}", pages.pages.len())
}
