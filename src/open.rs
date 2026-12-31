//! Opens files of all kinds, by what is in them and not by their names.

use crate::doc::Doc;
use crate::{google, markdown, odt};
use crate::package::{Package, Problem, damaged};
use std::path::Path;

/// The endings of files that can be opened.
pub const ENDINGS: [&str; 8] = ["docx", "docm", "dotx", "dotm", "odt", "md", "markdown", "txt"];

pub struct Opened {
    pub doc: Doc,
    /// The file has another format, so it cannot be saved in the same place.
    pub is_converted: bool,
}

pub fn read(path: &Path) -> Result<Opened, Problem> {
    let bytes = std::fs::read(path).map_err(damaged)?;
    let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    from_bytes(&bytes, &ending, path.parent())
}

/// The folder is where pictures of a Markdown file are looked for.
pub fn from_bytes(bytes: &[u8], ending: &str, folder: Option<&Path>) -> Result<Opened, Problem> {
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        // Files from before 2007 look like this, and so do new ones with a password.
        let name: Vec<u8> = "EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let is_locked = bytes.windows(name.len()).any(|part| part == name);
        return Err(if is_locked { Problem::Locked } else { Problem::Old });
    }
    if matches!(ending, "md" | "markdown") {
        return Ok(Opened { doc: markdown::read(&decode(bytes), folder), is_converted: true });
    }
    if !bytes.starts_with(b"PK") {
        // Anything that is not text has zeros in it.
        let is_text = matches!(ending, "txt" | "text" | "log" | "csv") || !bytes.iter().take(4000).any(|b| *b == 0);
        return match is_text {
            true => Ok(Opened { doc: markdown::read_plain(&decode(bytes)), is_converted: true }),
            false => Err(Problem::Unknown),
        };
    }
    if odt::is_it(bytes) {
        return Ok(Opened { doc: odt::read(bytes)?, is_converted: true });
    }
    let mut doc = Doc::new(Package::read(bytes)?)?;
    if google::is_its_file(&doc.package, doc.main()) {
        google::settle(&mut doc);
    } else if google::origin(&doc.package) != google::Origin::Other {
        google::unpack(&mut doc);
    }
    Ok(Opened { doc, is_converted: matches!(ending, "dotx" | "dotm") })
}

/// Text in the encodings of the last decades: Unicode, or what Windows uses for Chinese.
fn decode(bytes: &[u8]) -> String {
    let pairs = |read: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].as_chunks().0.iter().map(|pair| read(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, ..] => pairs(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => pairs(u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => text.to_owned(),
            Err(_) => encoding_rs::BIG5.decode(bytes).0.into_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Story;

    fn text(bytes: &[u8], ending: &str) -> String {
        from_bytes(bytes, ending, None).ok().unwrap().doc.text(&Story::Body)
    }

    #[test]
    fn text_can_have_many_encodings() {
        assert_eq!(text("\u{4E2D}\u{6587}".as_bytes(), "txt"), "\u{4E2D}\u{6587}");
        assert_eq!(text(&[0xA4, 0xA4, 0xA4, 0xE5], "txt"), "\u{4E2D}\u{6587}");
        assert_eq!(text(&[0xFF, 0xFE, 0x2D, 0x4E], "txt"), "\u{4E2D}");
    }

    #[test]
    fn old_and_strange_files_are_told_apart() {
        let old = [&[0xD0, 0xCF, 0x11, 0xE0][..], &[0; 600]].concat();
        assert!(matches!(from_bytes(&old, "docx", None), Err(Problem::Old)));
        let name: Vec<u8> = "EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(matches!(from_bytes(&[old, name].concat(), "docx", None), Err(Problem::Locked)));
        assert!(matches!(from_bytes(&[1, 0, 2, 0], "bin", None), Err(Problem::Unknown)));
    }
}
