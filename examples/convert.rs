//! Writes documents as PDF, Markdown or text without the window:
//!
//!     cargo run --release --example convert -- <pdf|md|txt> <folder> <file>...

use quickdocs::export::{self, Format};
use quickdocs::job::Shared;
use quickdocs::open;
use std::path::{Path, PathBuf};

fn main() {
    let mut args = std::env::args().skip(1);
    let ending = args.next().expect("a format");
    let format = Format::ALL.into_iter().find(|f| f.ending() == ending).expect("pdf, md or txt");
    let folder = PathBuf::from(args.next().expect("a folder"));
    for file in args.map(PathBuf::from) {
        let name = Path::new(file.file_name().unwrap()).with_extension(&ending);
        match open::read(&file) {
            Ok(opened) => match export::write(&opened.doc, format, &folder.join(name), &Shared::default()) {
                Ok(path) => println!("{}", path.display()),
                Err(problem) => println!("{}: {problem:?}", file.display()),
            },
            Err(problem) => println!("{}: {problem:?}", file.display()),
        }
    }
}
