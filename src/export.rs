//! Saves a document in other formats.

use crate::doc::Doc;
use crate::job::{Failure, Shared, other};
use crate::pages::{Pages, Setter};
use crate::{markdown, pdf};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Markdown,
    Text,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Pdf, Format::Markdown, Format::Text];

    pub fn ending(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Markdown => "md",
            Format::Text => "txt",
        }
    }
}

/// Writes to a second file first, so that a crash halfway never damages the one that is there.
pub fn save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    let temp = path.with_file_name(name);
    let written = std::fs::File::create(&temp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    let done = written.and_then(|()| std::fs::rename(&temp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    done
}

/// Writes a document in another format, and returns the path.
pub fn write(doc: &Doc, format: Format, path: &Path, shared: &Shared) -> Result<PathBuf, Failure> {
    let bytes = match format {
        Format::Pdf => {
            let pages: Pages = Setter::default().set(doc, None);
            let title = path.file_stem().unwrap_or_default().to_string_lossy();
            let count = pages.pages.len().max(1) as f64;
            let bytes = pdf::write(&pages, &doc.package, &title, |done| {
                shared.report(done as f64 / count);
                !shared.is_cancelled()
            });
            bytes.map_err(other)?.ok_or(Failure::Cancelled)?
        }
        Format::Markdown => markdown::write(doc).into_bytes(),
        Format::Text => markdown::write_plain(doc).into_bytes(),
    };
    save(path, &bytes).map_err(other)?;
    Ok(path.to_owned())
}
