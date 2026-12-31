//! Makes small documents for the tests.
#![allow(dead_code)]

use quickdocs::blank::{self, DESIGNS};
use quickdocs::doc::Doc;
use quickdocs::images::{self, Import};
use quickdocs::package::Package;
use std::path::PathBuf;

/// An empty folder for one test. The place is always the same, so old files do not pile up.
pub fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("quickdocs-test").join(env!("CARGO_CRATE_NAME")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn new_doc() -> Doc {
    blank::new(&DESIGNS[0])
}

/// Saves a document and opens it again.
pub fn reopen(doc: &Doc) -> Doc {
    Doc::new(Package::read(&doc.write().unwrap()).unwrap()).unwrap()
}

/// A picture with the left half in one color and the right half in another.
pub fn picture(width: u32, height: u32) -> Import {
    images::import(png(width, height)).unwrap()
}

pub fn png(width: u32, height: u32) -> Vec<u8> {
    let color = |x: u32| if x < width / 2 { [220, 40, 40] } else { [40, 90, 220] };
    let image = image::RgbImage::from_fn(width, height, |x, _| image::Rgb(color(x)));
    let mut bytes = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    bytes
}
