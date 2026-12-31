//! Lists: which sign or number stands before a paragraph.

use crate::xml::{Element, Node, is_true};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Suffix {
    #[default]
    Tab,
    Space,
    Nothing,
}

/// One of the nine levels of a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Level {
    /// Such as `decimal` or `bullet`.
    pub format: String,
    /// The sign, or something like `%1.%2` for numbers.
    pub text: String,
    pub start: i64,
    pub ppr: Option<Arc<Element>>,
    pub rpr: Option<Arc<Element>>,
    pub suffix: Suffix,
    /// How much of the sign stands before its place: nothing, half or all of it.
    pub align: f64,
    /// Paragraphs with this look are on this level.
    look: Option<String>,
    /// Starts again after this level. `None` for all levels above.
    restart: Option<usize>,
    /// Shows all numbers as 1, 2, 3.
    is_plain: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct List {
    /// Lists with the same kind go on counting together.
    kind: String,
    levels: Vec<Level>,
    /// Levels that begin again with this list.
    starts: Vec<(usize, i64)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lists {
    lists: HashMap<String, List>,
}

fn value<'a>(e: &'a Element, name: &str) -> Option<&'a str> {
    e.child(name)?.attr("w:val")
}

fn read_level(e: &Element) -> Option<(usize, Level)> {
    let shared = |name: &str| {
        let found = e.children.iter().find(|n| n.is(name))?;
        found.element().cloned()
    };
    let level = Level {
        format: value(e, "w:numFmt").unwrap_or("decimal").to_owned(),
        text: value(e, "w:lvlText").unwrap_or_default().to_owned(),
        start: value(e, "w:start").and_then(|v| v.parse().ok()).unwrap_or(1),
        ppr: shared("w:pPr"),
        rpr: shared("w:rPr"),
        suffix: match value(e, "w:suff") {
            Some("space") => Suffix::Space,
            Some("nothing") => Suffix::Nothing,
            _ => Suffix::Tab,
        },
        align: match value(e, "w:lvlJc") {
            Some("center") => 0.5,
            Some("right" | "end") => 1.0,
            _ => 0.0,
        },
        look: value(e, "w:pStyle").map(str::to_owned),
        restart: value(e, "w:lvlRestart").and_then(|v| v.parse().ok()),
        is_plain: e.child("w:isLgl").is_some_and(|e| e.attr("w:val").is_none_or(is_true)),
    };
    Some((e.attr("w:ilvl")?.parse().ok().filter(|index| *index < 9)?, level))
}

impl Lists {
    pub fn new(numbering: Option<&Element>) -> Lists {
        let Some(root) = numbering else { return Lists::default() };
        let mut kinds: HashMap<&str, Vec<Level>> = HashMap::new();
        for kind in root.all("w:abstractNum") {
            let Some(id) = kind.attr("w:abstractNumId") else { continue };
            // Some only say which look has the list.
            let link = value(kind, "w:numStyleLink");
            let linked = || root.all("w:abstractNum").find(|k| value(k, "w:styleLink") == link);
            let source = link.and_then(|_| linked()).unwrap_or(kind);
            let mut levels = vec![Level { start: 1, ..Level::default() }; 9];
            for (index, level) in source.all("w:lvl").filter_map(read_level) {
                levels[index] = level;
            }
            kinds.insert(id, levels);
        }
        let mut lists = HashMap::new();
        for num in root.all("w:num") {
            let (Some(id), Some(kind)) = (num.attr("w:numId"), value(num, "w:abstractNumId")) else { continue };
            let mut list = List { kind: kind.to_owned(), ..List::default() };
            list.levels = kinds.get(kind).cloned().unwrap_or_default();
            for change in num.all("w:lvlOverride") {
                let index = change.attr("w:ilvl").and_then(|v| v.parse::<usize>().ok()).unwrap_or(9);
                if let Some((_, new)) = change.child("w:lvl").and_then(read_level)
                    && let Some(level) = list.levels.get_mut(index)
                {
                    *level = new;
                }
                if let Some(start) = value(change, "w:startOverride").and_then(|v| v.parse().ok()) {
                    list.starts.push((index, start));
                }
            }
            lists.insert(id.to_owned(), list);
        }
        Lists { lists }
    }

    pub fn level(&self, id: &str, level: usize) -> Option<&Level> {
        self.lists.get(id)?.levels.get(level)
    }

    /// The level for paragraphs with a look.
    pub fn level_of(&self, id: &str, look: &str) -> Option<usize> {
        self.lists.get(id)?.levels.iter().position(|level| level.look.as_deref() == Some(look))
    }

    /// Whether a list has numbers, and not signs, on this level.
    pub fn has_numbers(&self, id: &str, level: usize) -> bool {
        self.level(id, level).is_some_and(|l| !matches!(l.format.as_str(), "bullet" | "none"))
    }
}

/// Counts the paragraphs of all lists while going through a document.
#[derive(Clone, Debug, Default)]
pub struct Counter {
    /// The last number of each level, by kind of list.
    counts: HashMap<String, [Option<i64>; 9]>,
    seen: HashSet<String>,
}

impl Counter {
    /// The sign for the next paragraph of a list.
    pub fn next(&mut self, lists: &Lists, id: &str, level: usize) -> Option<String> {
        let list = lists.lists.get(id)?;
        let own = list.levels.get(level)?;
        let counts = self.counts.entry(list.kind.clone()).or_default();
        if self.seen.insert(id.to_owned()) {
            for (index, start) in &list.starts {
                if let Some(count) = counts.get_mut(*index) {
                    *count = Some(start - 1);
                }
            }
        }
        // Everything above has begun, even if nobody has seen it.
        for (index, count) in counts.iter_mut().enumerate().take(level) {
            count.get_or_insert(list.levels[index].start);
        }
        counts[level] = Some(counts[level].map_or(own.start, |count| count + 1));
        for index in level + 1..9 {
            let restart = list.levels[index].restart;
            if restart.is_none_or(|restart| restart > level) {
                counts[index] = None;
            }
        }
        Some(sign(own, &list.levels, counts))
    }
}

fn sign(own: &Level, levels: &[Level], counts: &[Option<i64>; 9]) -> String {
    match own.format.as_str() {
        "none" if !own.text.contains('%') => return own.text.clone(),
        "bullet" => {
            let fonts = own.rpr.as_ref().and_then(|look| look.child("w:rFonts"));
            let font = fonts.and_then(|f| f.attr("w:ascii").or(f.attr("w:hAnsi"))).unwrap_or_default();
            return own.text.chars().map(|sign| usual_sign(sign, font)).collect();
        }
        _ => {}
    }
    let mut out = String::new();
    let mut letters = own.text.chars().peekable();
    while let Some(c) = letters.next() {
        let index = letters.peek().and_then(|c| c.to_digit(10)).filter(|d| c == '%' && (1..=9).contains(d));
        let Some(index) = index.map(|d| d as usize - 1) else {
            out.push(c);
            continue;
        };
        letters.next();
        let level = &levels[index];
        let format = if own.is_plain { "decimal" } else { level.format.as_str() };
        out.push_str(&number(counts[index].unwrap_or(level.start), format));
    }
    out
}

/// What the letters of the font Symbol look like, from `!` to `~`.
const SYMBOLS: [u16; 94] = [
    0x21, 0x2200, 0x23, 0x2203, 0x25, 0x26, 0x220B, 0x28, 0x29, 0x2217, 0x2B, 0x2C, 0x2212, 0x2E, 0x2F, 0x30,
    0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x2245, 0x391,
    0x392, 0x3A7, 0x394, 0x395, 0x3A6, 0x393, 0x397, 0x399, 0x3D1, 0x39A, 0x39B, 0x39C, 0x39D, 0x39F, 0x3A0,
    0x398, 0x3A1, 0x3A3, 0x3A4, 0x3A5, 0x3C2, 0x3A9, 0x39E, 0x3A8, 0x396, 0x5B, 0x2234, 0x5D, 0x22A5, 0x5F,
    0x203E, 0x3B1, 0x3B2, 0x3C7, 0x3B4, 0x3B5, 0x3C6, 0x3B3, 0x3B7, 0x3B9, 0x3D5, 0x3BA, 0x3BB, 0x3BC, 0x3BD,
    0x3BF, 0x3C0, 0x3B8, 0x3C1, 0x3C3, 0x3C4, 0x3C5, 0x3D6, 0x3C9, 0x3BE, 0x3C8, 0x3B6, 0x7B, 0x7C, 0x7D,
    0x223C,
];

/// The same for the second half of the font, from 0xA0 on.
const MORE_SYMBOLS: [u16; 95] = [
    0x20AC, 0x3D2, 0x2032, 0x2264, 0x2044, 0x221E, 0x192, 0x2663, 0x2666, 0x2665, 0x2660, 0x2194, 0x2190,
    0x2191, 0x2192, 0x2193, 0xB0, 0xB1, 0x2033, 0x2265, 0xD7, 0x221D, 0x2202, 0x2022, 0xF7, 0x2260, 0x2261,
    0x2248, 0x2026, 0x23D0, 0x23AF, 0x21B5, 0x2135, 0x2111, 0x211C, 0x2118, 0x2297, 0x2295, 0x2205, 0x2229,
    0x222A, 0x2283, 0x2287, 0x2284, 0x2282, 0x2286, 0x2208, 0x2209, 0x2220, 0x2207, 0xAE, 0xA9, 0x2122, 0x220F,
    0x221A, 0x22C5, 0xAC, 0x2227, 0x2228, 0x21D4, 0x21D0, 0x21D1, 0x21D2, 0x21D3, 0x25CA, 0x2329, 0xAE, 0xA9,
    0x2122, 0x2211, 0x239B, 0x239C, 0x239D, 0x23A1, 0x23A2, 0x23A3, 0x23A7, 0x23A8, 0x23A9, 0x23AA, 0x0, 0x232A,
    0x222B, 0x2320, 0x23AE, 0x2321, 0x239E, 0x239F, 0x23A0, 0x23A4, 0x23A5, 0x23A6, 0x23AB, 0x23AC, 0x23AD,
];

/// Signs from the fonts Symbol and Wingdings, as every font has them.
pub fn usual_sign(sign: char, font: &str) -> char {
    let code = sign as usize;
    if font == "Symbol" && (0xF021..0xF0FF).contains(&code) {
        let place = code - 0xF000;
        let known = SYMBOLS.get(place - 0x21).or(place.checked_sub(0xA0).and_then(|place| MORE_SYMBOLS.get(place)));
        return known.and_then(|code| char::from_u32(*code as u32)).filter(|c| *c != '\0').unwrap_or(sign);
    }
    match sign {
        // Numbers in circles.
        '\u{F081}'..='\u{F08A}' => char::from_u32(sign as u32 - 0xF081 + 0x2460).unwrap_or(sign),
        '\u{F08C}'..='\u{F095}' => char::from_u32(sign as u32 - 0xF08C + 0x2776).unwrap_or(sign),
        '\u{F022}' => '\u{2702}',
        '\u{F028}' => '\u{260E}',
        '\u{F02A}' => '\u{2709}',
        '\u{F046}' => '\u{261E}',
        '\u{F04A}' => '\u{263A}',
        '\u{F04C}' => '\u{2639}',
        '\u{F052}' => '\u{2611}',
        '\u{F06D}' => '\u{274D}',
        '\u{F072}' => '\u{2752}',
        '\u{F0A3}' => '\u{25A1}',
        '\u{F0AB}' => '\u{2605}',
        '\u{F0DF}' => '\u{2190}',
        '\u{F0E1}' => '\u{2191}',
        '\u{F0E2}' => '\u{2193}',
        '\u{F0E8}' => '\u{2794}',
        '\u{F0F0}' => '\u{21E8}',
        '\u{F0FD}' => '\u{2612}',
        '\u{F0B7}' | '\u{F09F}' => '\u{2022}',
        '\u{F06C}' => '\u{25CF}',
        '\u{F0A7}' => '\u{25AA}',
        '\u{F06E}' => '\u{25A0}',
        '\u{F06F}' | '\u{F0A8}' => '\u{25A1}',
        '\u{F071}' => '\u{2751}',
        '\u{F075}' => '\u{25C6}',
        '\u{F076}' => '\u{2756}',
        '\u{F0D8}' => '\u{27A2}',
        '\u{F0E0}' => '\u{2192}',
        '\u{F0FC}' => '\u{2713}',
        '\u{F0FB}' => '\u{2717}',
        '\u{F0FE}' => '\u{2611}',
        '\u{F02D}' | '\u{F0BE}' => '\u{2013}',
        '\u{F0B0}' => '\u{B0}',
        '\u{F0AE}' => '\u{2192}',
        sign => sign,
    }
}

/// Writes a number in one of the ways that lists and page numbers have.
pub fn number(n: i64, format: &str) -> String {
    let pick = |signs: &str| -> Option<String> {
        let index = usize::try_from(n - 1).ok()?;
        signs.chars().nth(index).map(String::from)
    };
    let decimal = || n.to_string();
    match format {
        "decimalZero" => format!("{n:02}"),
        "upperRoman" => roman(n),
        "lowerRoman" => roman(n).to_lowercase(),
        "upperLetter" => letters(n),
        "lowerLetter" => letters(n).to_lowercase(),
        "ordinal" => {
            let end = match (n % 10, n % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            format!("{n}{end}")
        }
        "decimalFullWidth" | "decimalFullWidth2" => {
            let wide = |c: char| c.to_digit(10).and_then(|d| char::from_u32(0xFF10 + d)).unwrap_or(c);
            decimal().chars().map(wide).collect()
        }
        "decimalEnclosedCircle" | "decimalEnclosedCircleChinese" => match n {
            1..=20 => char::from_u32(0x2460 + n as u32 - 1).map_or_else(decimal, String::from),
            _ => decimal(),
        },
        "decimalEnclosedParen" => match n {
            1..=20 => char::from_u32(0x2474 + n as u32 - 1).map_or_else(decimal, String::from),
            _ => format!("({n})"),
        },
        "decimalEnclosedFullstop" => format!("{n}."),
        "ideographTraditional" => {
            pick("\u{7532}\u{4E59}\u{4E19}\u{4E01}\u{620A}\u{5DF1}\u{5E9A}\u{8F9B}\u{58EC}\u{7678}").unwrap_or_else(decimal)
        }
        "ideographZodiac" => {
            pick("\u{5B50}\u{4E11}\u{5BC5}\u{536F}\u{8FB0}\u{5DF3}\u{5348}\u{672A}\u{7533}\u{9149}\u{620C}\u{4EA5}")
                .unwrap_or_else(decimal)
        }
        "taiwaneseCountingThousand" | "taiwaneseCounting" | "chineseCounting" | "chineseCountingThousand"
        | "japaneseCounting" | "koreanCounting" => chinese(n, "\u{4E00}\u{4E8C}\u{4E09}\u{56DB}\u{4E94}\u{516D}\u{4E03}\u{516B}\u{4E5D}", "\u{5341}\u{767E}\u{5343}"),
        "ideographLegalTraditional" | "chineseLegalSimplified" | "japaneseLegal" => chinese(
            n,
            "\u{58F9}\u{8CB3}\u{53C3}\u{8086}\u{4F0D}\u{9678}\u{67D2}\u{634C}\u{7396}",
            "\u{62FE}\u{4F70}\u{4EDF}",
        ),
        "ideographDigital" | "taiwaneseDigital" | "japaneseDigitalTenThousand" | "koreanDigital" => {
            let signs: Vec<char> =
                "\u{25CB}\u{4E00}\u{4E8C}\u{4E09}\u{56DB}\u{4E94}\u{516D}\u{4E03}\u{516B}\u{4E5D}".chars().collect();
            decimal().chars().map(|c| c.to_digit(10).map_or(c, |d| signs[d as usize])).collect()
        }
        "none" => String::new(),
        _ => decimal(),
    }
}

fn roman(n: i64) -> String {
    if !(1..4000).contains(&n) {
        return n.to_string();
    }
    let signs = [
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"), (50, "L"), (40, "XL"),
        (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ];
    let mut rest = n;
    let mut out = String::new();
    for (value, sign) in signs {
        while rest >= value {
            out.push_str(sign);
            rest -= value;
        }
    }
    out
}

/// A to Z, and then AA, BB and so on.
fn letters(n: i64) -> String {
    match n {
        1..=780 => {
            let letter = (b'A' + ((n - 1) % 26) as u8) as char;
            String::from(letter).repeat(((n - 1) / 26 + 1) as usize)
        }
        _ => n.to_string(),
    }
}

/// Numbers up to 9999 in Chinese, such as the words for "two hundred and five".
fn chinese(n: i64, digits: &str, units: &str) -> String {
    if !(1..10_000).contains(&n) {
        return n.to_string();
    }
    let digits: Vec<char> = digits.chars().collect();
    let units: Vec<char> = units.chars().collect();
    let mut out = String::new();
    let mut skipped = false;
    for place in (0..4).rev() {
        let digit = (n / 10_i64.pow(place) % 10) as usize;
        if digit == 0 {
            skipped = !out.is_empty();
            continue;
        }
        if std::mem::take(&mut skipped) {
            out.push('\u{96F6}');
        }
        // Ten to nineteen begin with the word for ten.
        if !(digit == 1 && place == 1 && out.is_empty()) {
            out.push(digits[digit - 1]);
        }
        if place > 0 {
            out.push(units[place as usize - 1]);
        }
    }
    out
}

/// What the format allows inside `w:numbering`, in this order.
const ORDER: [&str; 4] = ["w:numPicBullet", "w:abstractNum", "w:num", "w:numIdMacAtCleanup"];

/// Adds a list with nine levels of signs or numbers, and returns its id.
pub fn add(numbering: &mut Element, has_numbers: bool) -> String {
    let free = |name: &str, id: &str| {
        let taken = numbering.all(name).filter_map(|e| e.attr(id)?.parse::<i64>().ok());
        taken.max().unwrap_or(0) + 1
    };
    let (kind, id) = (free("w:abstractNum", "w:abstractNumId"), free("w:num", "w:numId"));
    let mut list = Element::new("w:abstractNum").with("w:abstractNumId", kind);
    list.push(Element::new("w:multiLevelType").with("w:val", "hybridMultilevel"));
    for level in 0..9 {
        let (format, text) = if has_numbers {
            (["decimal", "lowerLetter", "lowerRoman"][level % 3], format!("%{}.", level + 1))
        } else {
            ("bullet", ["\u{2022}", "\u{25E6}", "\u{25AA}"][level % 3].to_owned())
        };
        let val = |name: &str, value: &str| Element::new(name).with("w:val", value);
        let place = Element::new("w:ind").with("w:left", 480 * (level + 1)).with("w:hanging", 360);
        let mut own = Element::new("w:lvl")
            .with("w:ilvl", level)
            .add(val("w:start", "1"))
            .add(val("w:numFmt", format))
            .add(val("w:lvlText", &text))
            .add(val("w:lvlJc", "left"))
            .add(Element::new("w:pPr").add(place));
        if !has_numbers {
            let font = Element::new("w:rFonts").with("w:ascii", "Arial").with("w:hAnsi", "Arial");
            own.push(Element::new("w:rPr").add(font.with("w:hint", "default")));
        }
        list.push(own);
    }
    insert_last(numbering, list);
    let link = Element::new("w:abstractNumId").with("w:val", kind);
    insert_last(numbering, Element::new("w:num").with("w:numId", id).add(link));
    id.to_string()
}

/// Makes a list that looks like another one and counts from the start, and returns its id.
pub fn restart(numbering: &mut Element, id: &str) -> Option<String> {
    let kind = value(numbering.all("w:num").find(|e| e.attr("w:numId") == Some(id))?, "w:abstractNumId")?.to_owned();
    let taken = numbering.all("w:num").filter_map(|e| e.attr("w:numId")?.parse::<i64>().ok());
    let new = taken.max().unwrap_or(0) + 1;
    let mut num = Element::new("w:num").with("w:numId", new);
    num.push(Element::new("w:abstractNumId").with("w:val", kind));
    for level in 0..9 {
        let start = Element::new("w:startOverride").with("w:val", 1);
        num.push(Element::new("w:lvlOverride").with("w:ilvl", level).add(start));
    }
    insert_last(numbering, num);
    Some(new.to_string())
}

/// Lets a level of a list begin with another number.
pub fn begin_at(numbering: &mut Element, id: &str, level: usize, start: i64) {
    let Some(num) = numbering.elements_mut().find(|e| e.name == "w:num" && e.attr("w:numId") == Some(id)) else { return };
    let start = Element::new("w:startOverride").with("w:val", start);
    num.push(Element::new("w:lvlOverride").with("w:ilvl", level).add(start));
}

/// Puts a child behind all others of its kind.
fn insert_last(parent: &mut Element, child: Element) {
    let rank = |name: &str| ORDER.iter().position(|o| *o == name).unwrap_or(ORDER.len());
    let own = rank(&child.name);
    let is_later = |node: &Node| node.element().is_some_and(|e| rank(&e.name) > own);
    let index = parent.children.iter().position(is_later).unwrap_or(parent.children.len());
    parent.children.insert(index, child.into());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::build;

    #[test]
    fn numbers_in_many_ways() {
        for (n, format, text) in [
            (4, "upperRoman", "IV"),
            (28, "lowerLetter", "bb"),
            (12, "decimalEnclosedCircle", "\u{246B}"),
            (2, "ideographTraditional", "\u{4E59}"),
            (13, "taiwaneseCountingThousand", "\u{5341}\u{4E09}"),
            (20, "taiwaneseCountingThousand", "\u{4E8C}\u{5341}"),
            (105, "chineseCounting", "\u{4E00}\u{767E}\u{96F6}\u{4E94}"),
            (110, "chineseCounting", "\u{4E00}\u{767E}\u{4E00}\u{5341}"),
            (22, "ordinal", "22nd"),
            (7, "unheard of", "7"),
            (0, "upperRoman", "0"),
        ] {
            assert_eq!(number(n, format), text, "{format}");
        }
    }

    #[test]
    fn signs_depend_on_their_font() {
        assert_eq!((usual_sign('\u{F0A8}', "Symbol"), usual_sign('\u{F0A8}', "Wingdings")), ('\u{2666}', '\u{25A1}'));
        assert_eq!((usual_sign('\u{F061}', "Symbol"), usual_sign('\u{F0B3}', "Symbol")), ('\u{3B1}', '\u{2265}'));
        assert_eq!((usual_sign('\u{F0FE}', "Symbol"), usual_sign('\u{F083}', "Wingdings")), ('\u{23AD}', '\u{2462}'));
        assert_eq!((usual_sign('a', "Symbol"), usual_sign('\u{F0F0}', "Symbol")), ('a', '\u{F0F0}'));
    }

    #[test]
    fn levels_count_on_their_own() {
        let mut root = Element::new("w:numbering");
        let id = add(&mut root, true);
        let other = restart(&mut root, &id).unwrap();
        let signs = add(&mut root, false);
        let names: Vec<&str> = root.elements().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["w:abstractNum", "w:abstractNum", "w:num", "w:num", "w:num"]);
        let lists = Lists::new(Some(&root));
        let mut counter = Counter::default();
        let mut next = |id: &str, level| counter.next(&lists, id, level).unwrap();
        let all: Vec<String> = [0, 0, 1, 1, 2, 0, 1].map(|level| next(&id, level)).into();
        assert_eq!(all, ["1.", "2.", "a.", "b.", "i.", "3.", "a."]);
        assert_eq!([next(&other, 0), next(&other, 0), next(&signs, 0)], ["1.", "2.", "\u{2022}"]);
        assert!(lists.has_numbers(&id, 0) && !lists.has_numbers(&signs, 0));
    }

    #[test]
    fn numbers_of_several_levels() {
        let root = build(
            r#"<w:numbering><w:abstractNum w:abstractNumId="0">
            <w:lvl w:ilvl="0"><w:start w:val="3"/><w:numFmt w:val="upperRoman"/><w:lvlText w:val="%1"/></w:lvl>
            <w:lvl w:ilvl="1"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1.%2"/><w:isLgl/></w:lvl>
            </w:abstractNum><w:num w:numId="5"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#,
        );
        let lists = Lists::new(Some(&root));
        let mut counter = Counter::default();
        assert_eq!(counter.next(&lists, "5", 1).as_deref(), Some("3.1"));
        assert_eq!(counter.next(&lists, "5", 0).as_deref(), Some("IV"));
        assert_eq!(counter.next(&lists, "5", 1).as_deref(), Some("4.1"));
        assert_eq!(counter.next(&lists, "6", 0), None);
    }
}
