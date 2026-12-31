//! Fonts: which one a text gets, and how high its lines are.

use crate::styles::Style;
use parley::fontique::{Blob, Collection, FontInfoOverride, FontWeight, FontWidth};
use parley::style::FontFamilyName;
use parley::{FontContext, FontData, LayoutContext};
use skrifa::raw::TableProvider;
use skrifa::{MetadataProvider, string::StringId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

/// What is needed to set text. Every thread has its own.
pub struct Tools<B: parley::style::Brush> {
    pub fonts: FontContext,
    pub layouts: LayoutContext<B>,
}

/// The fonts of this computer. All threads share what one of them has loaded.
pub fn context() -> FontContext {
    static FONTS: OnceLock<FontContext> = OnceLock::new();
    let shared = FONTS.get_or_init(|| {
        let mut fonts = FontContext::new();
        fonts.collection.make_shared();
        fonts.source_cache.make_shared();
        fonts
    });
    shared.clone()
}

fn with_fonts<T>(work: impl FnOnce(&mut FontContext) -> T) -> T {
    thread_local! {
        static FONTS: RefCell<Option<FontContext>> = const { RefCell::new(None) };
    }
    FONTS.with_borrow_mut(|fonts| work(fonts.get_or_insert_with(context)))
}

/// How many fonts have been added. What is known about names only counts until there is another one.
static ADDED: AtomicUsize = AtomicUsize::new(0);

/// Adds a font that is not on this computer.
pub fn add(name: &str, file: Vec<u8>) {
    let info = FontInfoOverride { family_name: Some(name), ..FontInfoOverride::default() };
    with_fonts(|fonts| fonts.collection.register_fonts(Blob::new(Arc::new(file)), Some(info)));
    ADDED.fetch_add(1, Relaxed);
}

/// The names of all fonts that text can have.
pub fn names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        with_fonts(|fonts| {
            let names = fonts.collection.family_names();
            let mut names: Vec<String> =
                names.filter(|n| !n.starts_with(['@', '.'])).map(str::to_owned).collect();
            names.sort_by_key(|name| name.to_lowercase());
            names.dedup();
            names
        })
    })
}

/// Reads something from the file of a font.
fn with_file<T>(name: &str, read: impl FnOnce(&skrifa::FontRef) -> Option<T>) -> Option<T> {
    with_fonts(|fonts| {
        let found = find(&mut fonts.collection, name)?;
        let family = fonts.collection.family_by_name(&found.family)?;
        let info = family.default_font()?;
        let data = info.load(Some(&mut fonts.source_cache))?;
        read(&skrifa::FontRef::from_index(data.as_ref(), info.index()).ok()?)
    })
}

/// Whether a font has Chinese letters.
pub fn is_for_asian(name: &str) -> bool {
    with_file(name, |file| file.charmap().map('\u{4E2D}')).is_some()
}

/// The Chinese names of fonts that have one, by their usual names. Reading all fonts takes a moment, so
/// call it in the background first.
pub fn chinese_names() -> &'static HashMap<String, String> {
    static NAMES: OnceLock<HashMap<String, String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let own = |name: &String| {
            let chinese = with_file(name, |file| {
                let mut names = file.localized_strings(StringId::FAMILY_NAME);
                let is_it = |language: &str| ["zh-TW", "zh-Hant", "zh-HK"].iter().any(|l| language.starts_with(l));
                names.find(|name| name.language().is_some_and(is_it)).map(|name| name.to_string())
            });
            chinese.filter(|chinese| chinese != name).map(|chinese| (name.clone(), chinese))
        };
        names().iter().filter_map(own).collect()
    })
}

pub fn exists(name: &str) -> bool {
    with_fonts(|fonts| find(&mut fonts.collection, name).is_some())
}

#[derive(Clone, Debug)]
struct Font {
    family: String,
    weight: Option<FontWeight>,
    width: Option<FontWidth>,
}

/// Takes a name such as `Calibri Light` apart, into a family and a weight.
fn with_weight(name: &str) -> Option<(&str, FontWeight)> {
    const ENDS: [(&str, f32); 9] = [
        (" ExtraLight", 200.0), (" Light", 300.0), (" Semilight", 350.0), (" Medium", 500.0),
        (" Semibold", 600.0), (" SemiBold", 600.0), (" Demi", 600.0), (" Black", 900.0),
        (" Heavy", 900.0),
    ];
    ENDS.iter().find_map(|(end, weight)| Some((name.strip_suffix(end)?, FontWeight::new(*weight))))
}

fn find(fonts: &mut Collection, name: &str) -> Option<Font> {
    let name = name.trim().trim_start_matches('@');
    if fonts.family_id(name).is_some() {
        return Some(Font { family: name.to_owned(), weight: None, width: None });
    }
    // Google Docs writes this name for Chinese text in Arial. The font itself is hardly found any more.
    if name.eq_ignore_ascii_case("Arial Unicode MS") {
        return find(fonts, "Arial");
    }
    if let Some((family, weight)) = with_weight(name).filter(|found| fonts.family_id(found.0).is_some()) {
        return Some(Font { family: family.to_owned(), weight: Some(weight), width: None });
    }
    let family = name.strip_suffix(" Narrow").filter(|family| fonts.family_id(family).is_some())?;
    Some(Font { family: family.to_owned(), weight: None, width: Some(FontWidth::CONDENSED) })
}

/// A font that looks somewhat like one that is not on this computer.
fn similar(name: &str) -> &'static str {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["aptos", "segoe", "open sans", "roboto", "lato", "google sans", "source sans", "inter"]) {
        "Segoe UI"
    } else if has(&["mono", "courier", "consol", "code"]) {
        "Consolas"
    } else if has(&["carlito"]) {
        "Calibri"
    } else if has(&["serif", "times", "garamond", "roman", "georgia", "palatino", "bookman", "schoolbook", "baskerville", "caslon", "didot", "playfair", "merriweather", "caladea", "minion"])
        && !has(&["sans"])
    {
        "Times New Roman"
    } else {
        "Arial"
    }
}

/// The same for Chinese, Japanese and Korean fonts, whose names can be in Chinese as well: Kai looks
/// like it is written with a brush, and Ming and Song have serifs.
fn similar_asian(name: &str) -> &'static str {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    if has(&["kai", "\u{6977}"]) {
        "DFKai-SB"
    } else if has(&["ming", "song", "sun", "serif", "mincho", "\u{660E}", "\u{5B8B}"]) {
        "PMingLiU"
    } else {
        "Microsoft JhengHei"
    }
}

/// Fonts for letters that the chosen font does not have.
const SPARE: [&str; 5] =
    ["Microsoft JhengHei", "Segoe UI", "Segoe UI Symbol", "Segoe UI Emoji", "Cambria Math"];

/// The fonts for a piece of text, the best one first, and how they are used.
#[derive(Clone)]
pub struct Choice {
    pub families: Vec<FontFamilyName<'static>>,
    pub weight: FontWeight,
    pub width: FontWidth,
}

/// Chinese letters have a font of their own next to the one for Latin letters.
pub fn choose(fonts: &mut FontContext, style: &Style, is_asian: bool) -> Choice {
    let latin = style.latin.as_deref().unwrap_or("Times New Roman");
    let asian = style.asian.as_deref().filter(|name| !name.is_empty());
    let order = if is_asian { [asian, Some(latin)] } else { [Some(latin), asian] };
    let mut families: Vec<FontFamilyName<'static>> = Vec::new();
    let (mut weight, mut width) = (None, None);
    for (index, name) in order.into_iter().enumerate() {
        let Some(name) = name else { continue };
        let is_asian_name = is_asian == (index == 0);
        match find(&mut fonts.collection, name) {
            Some(font) => {
                if families.is_empty() {
                    (weight, width) = (font.weight, font.width);
                }
                families.push(FontFamilyName::Named(font.family.into()));
            }
            None => {
                if families.is_empty() {
                    weight = with_weight(name.trim()).map(|(_, weight)| weight);
                }
                let other = if is_asian_name { similar_asian(name) } else { similar(name) };
                families.push(FontFamilyName::named(other));
            }
        }
    }
    let language = style.asian_language.as_deref().unwrap_or_default();
    let spare = match language {
        l if l.starts_with("ja") => Some("Yu Gothic"),
        l if l.starts_with("ko") => Some("Malgun Gothic"),
        l if l.starts_with("zh-CN") || l.starts_with("zh-SG") => Some("Microsoft YaHei"),
        _ => None,
    };
    families.extend(spare.into_iter().chain(SPARE).map(FontFamilyName::named));
    Choice {
        families,
        // Bold letters of a font such as `Arial Black` are not less heavy than others.
        weight: match weight {
            Some(weight) if !style.bold || weight.value() > FontWeight::BOLD.value() => weight,
            _ if style.bold => FontWeight::BOLD,
            _ => FontWeight::NORMAL,
        },
        width: width.unwrap_or(FontWidth::NORMAL),
    }
}

/// How far the lines of a font reach, as shares of the size of its letters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    pub above: f64,
    pub below: f64,
}

impl Reach {
    /// For fonts that do not say it.
    const USUAL: Reach = Reach { above: 0.9, below: 0.25 };

    pub fn times(self, size: f64) -> Reach {
        Reach { above: self.above * size, below: self.below * size }
    }

    /// As far as both of them.
    pub fn max(self, other: Reach) -> Reach {
        Reach { above: self.above.max(other.above), below: self.below.max(other.below) }
    }
}

/// How high Word makes the lines of a font. It goes by the numbers that Windows has always used, and
/// gives fonts for Chinese, Japanese and Korean some more room.
pub fn reach(font: &FontData) -> Reach {
    thread_local! {
        static KNOWN: RefCell<HashMap<(u64, u32), Reach>> = RefCell::default();
    }
    let key = (font.data.id(), font.index);
    KNOWN.with_borrow_mut(|known| *known.entry(key).or_insert_with(|| read_reach(font).unwrap_or(Reach::USUAL)))
}

/// The same for a font without Chinese letters, by its name. Text in such a font keeps the lines of it,
/// even if its Chinese letters have to come from another font.
pub fn reach_of_latin(name: &str) -> Option<Reach> {
    thread_local! {
        static KNOWN: RefCell<HashMap<String, (usize, Option<Reach>)>> = RefCell::default();
    }
    let added = ADDED.load(Relaxed);
    if let Some((_, known)) = KNOWN.with_borrow(|known| known.get(name).copied()).filter(|known| known.0 == added) {
        return known;
    }
    let own = with_fonts(|fonts| {
        let found = find(&mut fonts.collection, name)?;
        let info = fonts.collection.family_by_name(&found.family)?.default_font()?.clone();
        let data = info.load(Some(&mut fonts.source_cache))?;
        let file = skrifa::FontRef::from_index(data.as_ref(), info.index()).ok()?;
        let has_chinese = file.charmap().map('\u{4E2D}').is_some();
        (!has_chinese).then(|| reach(&FontData::new(data, info.index())))
    });
    KNOWN.with_borrow_mut(|known| known.insert(name.to_owned(), (added, own)));
    own
}

/// What Word multiplies the lines of Chinese, Japanese and Korean fonts with.
const ASIAN_ROOM: f64 = 1.3;

fn read_reach(font: &FontData) -> Option<Reach> {
    let file = skrifa::FontRef::from_index(font.data.data(), font.index).ok()?;
    let units = file.head().ok()?.units_per_em().max(1) as f64;
    let hhea = file.hhea().ok()?;
    let (ascent, descent) = (hhea.ascender().to_i16() as f64, -hhea.descender().to_i16() as f64);
    let gap = hhea.line_gap().to_i16() as f64;
    let Ok(os2) = file.os2() else {
        return Some(Reach { above: (ascent + gap) / units, below: descent / units });
    };
    // The gap between lines is above the letters.
    let (mut above, mut below) = (os2.us_win_ascent() as f64, os2.us_win_descent() as f64);
    if above + below <= 0.0 {
        (above, below) = (ascent, descent);
    }
    let more = (gap - (above + below - ascent - descent)).max(0.0);
    // The fonts for these languages say so with one of these bits.
    let is_asian = os2.ul_code_page_range_1().unwrap_or(0) & (0b1_1111 << 17) != 0;
    let more = if is_asian { 0.0 } else { more };
    let mut reach = Reach { above: (above + more) / units, below: below / units };
    if is_asian {
        let room = (reach.above + reach.below) * (ASIAN_ROOM - 1.0) / 2.0;
        reach = Reach { above: reach.above + room, below: reach.below + room };
    }
    Some(reach)
}

/// Whether a letter belongs to Chinese, Japanese or Korean writing.
pub fn is_asian(letter: char) -> bool {
    matches!(letter, '\u{1100}'..='\u{11FF}' | '\u{2E80}'..='\u{9FFF}' | '\u{A960}'..='\u{A97F}'
        | '\u{AC00}'..='\u{D7FF}' | '\u{F900}'..='\u{FAFF}' | '\u{FE30}'..='\u{FE4F}'
        | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{3FFFF}')
}

/// The same without punctuation.
pub fn is_ideograph(letter: char) -> bool {
    matches!(letter, '\u{3005}'..='\u{3007}' | '\u{3041}'..='\u{30FA}' | '\u{3400}'..='\u{9FFF}'
        | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

/// Signs that Latin and Chinese writing have in common, and that look different in both.
pub fn is_shared(letter: char) -> bool {
    matches!(letter, '\u{B7}' | '\u{D7}' | '\u{F7}' | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205E}'
        | '\u{2100}'..='\u{2BFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_told_apart() {
        assert!(is_asian('\u{4E2D}') && is_asian('\u{3002}') && !is_asian('a') && !is_asian('\u{2026}'));
        assert!(is_ideograph('\u{4E2D}') && !is_ideograph('\u{3002}'));
        assert!(is_shared('\u{2026}') && !is_shared('.'));
    }

    #[test]
    fn missing_fonts_have_a_replacement() {
        assert_eq!(similar("Garamond Premier"), "Times New Roman");
        assert_eq!(similar("Source Sans Pro"), "Segoe UI");
        assert_eq!(similar_asian("\u{6A19}\u{6977}\u{9AD4}"), "DFKai-SB");
        assert!(with_weight("Calibri Light").is_some() && with_weight("Calibri").is_none());
    }
}
