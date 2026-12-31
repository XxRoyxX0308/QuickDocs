//! Fonts that come inside a document, for computers that do not have them. Google Docs puts all
//! fonts into its files that are not on every computer.

use crate::fonts;
use crate::package::Package;
use crate::xml::{Element, NS_R, NS_W};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

const VERSIONS: [&str; 4] = ["w:embedRegular", "w:embedBold", "w:embedItalic", "w:embedBoldItalic"];

/// Makes the fonts inside a document ready for use, except for those that are on this computer.
pub fn load(package: &Package, main: &str) {
    // What has been loaded before: the name and what is in the file.
    static LOADED: Mutex<Option<HashSet<(String, u64)>>> = Mutex::new(None);
    let Some(part) = package.related(main, "fontTable") else { return };
    let Some(list) = package.xml(&part) else { return };
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    let loaded = loaded.get_or_insert_default();
    for font in list.all("w:font") {
        let Some(name) = font.attr("w:name") else { continue };
        let versions = VERSIONS.iter().filter_map(|version| font.child(version));
        // Two files can have different parts of the same font.
        let is_ours = loaded.iter().any(|(ours, _)| ours == name);
        if versions.clone().next().is_none() || !is_ours && fonts::exists(name) {
            continue;
        }
        for version in versions {
            let rel = version.attr("r:id").and_then(|id| package.rel(&part, id)).filter(|rel| !rel.is_outside);
            let Some(bytes) = rel.and_then(|rel| package.bytes(&rel.target)) else { continue };
            let mut hasher = DefaultHasher::new();
            bytes.hash(&mut hasher);
            if loaded.insert((name.to_owned(), hasher.finish())) {
                fonts::add(name, unlock(&bytes, version.attr("w:fontKey").unwrap_or_default()));
            }
        }
    }
}

/// Word mixes the first bytes of a font with a key, which is written next to it.
fn unlock(bytes: &[u8], key: &str) -> Vec<u8> {
    let digits: String = key.chars().filter(char::is_ascii_hexdigit).collect();
    let mut file = bytes.to_vec();
    if digits.len() == 32 {
        let byte = |index: usize| u8::from_str_radix(&digits[index * 2..index * 2 + 2], 16).unwrap_or(0);
        let key: Vec<u8> = (0..16).rev().map(byte).collect();
        file.iter_mut().take(32).zip(key.iter().cycle()).for_each(|(own, key)| *own ^= key);
    }
    file
}

/// Puts a font with its versions into a document.
pub fn add(package: &mut Package, main: &str, name: &str, versions: [Option<Arc<[u8]>>; 4]) {
    let part = package.related(main, "fontTable").unwrap_or_else(|| {
        let part = "word/fontTable.xml".to_owned();
        let list = Element::new("w:fonts").with("xmlns:w", NS_W).with("xmlns:r", NS_R);
        package.insert_xml(&part, list, &crate::blank::office("wordprocessingml.fontTable"));
        package.relate(main, "fontTable", &part);
        part
    });
    let mut font = Element::new("w:font").with("w:name", name);
    for (kind, bytes) in VERSIONS.iter().zip(versions) {
        let Some(bytes) = bytes else { continue };
        let file = package.add_bytes("word/fonts/font", "ttf", bytes, "application/x-font-ttf");
        let rel = package.relate(&part, "font", &file);
        let key = "{00000000-0000-0000-0000-000000000000}";
        font.push(Element::new(kind).with("r:id", rel).with("w:fontKey", key));
    }
    if let Some(list) = package.xml_mut(&part) {
        list.push(font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blank::{self, DESIGNS};

    #[test]
    fn keys_go_from_the_end() {
        let key = "{01020304-0506-0708-090A-0B0C0D0E0F10}";
        let locked = unlock(&[0; 40], key);
        assert_eq!((locked[0], locked[15], locked[16], locked[32]), (0x10, 0x01, 0x10, 0));
        assert_eq!(unlock(&locked, key), [0; 40]);
    }

    #[test]
    fn fonts_of_a_document_can_be_used() {
        let mut doc = blank::new(&DESIGNS[0]);
        let main = doc.main().to_owned();
        let font: Arc<[u8]> = std::fs::read(r"C:\Windows\Fonts\georgia.ttf").unwrap().into();
        assert!(!fonts::exists("QuickDocs Test Font"));
        add(&mut doc.package, &main, "QuickDocs Test Font", [Some(font), None, None, None]);
        load(&doc.package, &main);
        assert!(fonts::exists("QuickDocs Test Font"));
        doc.write().unwrap();
    }
}
