//! How letters and paragraphs look. Most of that is not written next to the text: it has a name,
//! such as `Heading 1`, and can be based on another look.

use crate::colors::{Color, Palette};
use crate::google::{self, Origin};
use crate::lists::Lists;
use crate::package::Package;
use crate::xml::{Element, is_true};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Points in a twip, the unit of most numbers in a file.
pub const TWIP: f64 = 1.0 / 20.0;

/// Letters, with everything looked up.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    /// In points.
    pub size: f64,
    pub bold: bool,
    pub italic: bool,
    pub underline: Underline,
    pub strike: bool,
    /// `None` for black, or white on dark paper.
    pub color: Option<Color>,
    pub highlight: Option<Color>,
    /// A color behind the letters that is not from a marker.
    pub fill: Option<Color>,
    pub latin: Option<String>,
    pub asian: Option<String>,
    /// Signs that Latin and Chinese have in common, such as quotes, come from the Chinese font.
    pub is_asian: bool,
    pub language: Option<String>,
    pub asian_language: Option<String>,
    pub script: Script,
    /// How far up it is, in points.
    pub shift: f64,
    /// Extra space between letters in points.
    pub spacing: f64,
    /// From which size on some letters, such as those of `To`, stand closer together. `None` for never.
    pub kerning: Option<f64>,
    /// Letters such as `fi` can become one sign.
    pub joins_letters: bool,
    pub caps: Caps,
    pub is_hidden: bool,
    /// Where it leads: an address, or `#` and the name of a place in the document.
    pub link: Option<String>,
}

impl Default for Style {
    fn default() -> Style {
        Style {
            size: 10.0,
            bold: false,
            italic: false,
            underline: Underline::None,
            strike: false,
            color: None,
            highlight: None,
            fill: None,
            latin: None,
            asian: None,
            is_asian: false,
            language: None,
            asian_language: None,
            script: Script::Normal,
            shift: 0.0,
            spacing: 0.0,
            kerning: None,
            joins_letters: false,
            caps: Caps::None,
            is_hidden: false,
            link: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Underline {
    None,
    Single,
    Double,
    Thick,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    Normal,
    Raised,
    Lowered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caps {
    None,
    Small,
    All,
}

/// Paragraphs, with everything looked up. All distances are in points.
#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    /// The id of the look it has.
    pub style: String,
    pub align: Align,
    pub left: f64,
    pub right: f64,
    /// Where the first line begins, seen from the others.
    pub first: f64,
    /// The same in letters, which counts more.
    pub first_letters: Option<f64>,
    pub before: f64,
    pub after: f64,
    pub line: Spacing,
    /// No space to neighbors with the same look.
    pub joins_same: bool,
    /// The space before and after is the usual one of web pages, which first and last paragraphs do not have.
    pub is_auto: (bool, bool),
    pub keeps_next: bool,
    pub keeps_lines: bool,
    pub starts_page: bool,
    /// Never leaves a single line behind on a page.
    pub avoids_single: bool,
    /// 0 for the largest headings.
    pub level: Option<usize>,
    pub tabs: Vec<Tab>,
    pub fill: Option<Color>,
    pub edges: Edges,
    /// The id of its list, and the level in there.
    pub list: Option<(String, usize)>,
    /// The distances that it had before the list changed them.
    without_list: (f64, f64),
    /// Follows the lines of the page.
    pub on_grid: bool,
    /// Leaves some space between Chinese and Latin letters.
    pub spaces_asian: bool,
    /// The same between Chinese letters and digits.
    pub spaces_digits: bool,
    /// Commas and full stops may stand in the margin.
    pub hangs: bool,
    pub is_rtl: bool,
}

impl Default for Format {
    fn default() -> Format {
        Format {
            style: String::new(),
            align: Align::Left,
            left: 0.0,
            right: 0.0,
            first: 0.0,
            first_letters: None,
            before: 0.0,
            after: 0.0,
            line: Spacing::Share(1.0),
            joins_same: false,
            is_auto: (false, false),
            keeps_next: false,
            keeps_lines: false,
            starts_page: false,
            avoids_single: true,
            level: None,
            tabs: Vec::new(),
            fill: None,
            edges: Edges::default(),
            list: None,
            without_list: (0.0, 0.0),
            on_grid: true,
            spaces_asian: true,
            spaces_digits: true,
            hangs: true,
            is_rtl: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
}

/// The height of lines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spacing {
    /// Of what the font asks for.
    Share(f64),
    AtLeast(f64),
    Exactly(f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tab {
    pub at: f64,
    pub align: TabAlign,
    /// What fills the space, such as dots.
    pub leader: Option<char>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabAlign {
    Left,
    Center,
    Right,
    Decimal,
}

/// A line around something.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    pub width: f64,
    /// `None` for the color of the text.
    pub color: Option<Color>,
    pub kind: EdgeKind,
    /// The space to the text.
    pub space: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Solid,
    Double,
    Dotted,
    Dashed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: Option<Edge>,
    pub left: Option<Edge>,
    pub bottom: Option<Edge>,
    pub right: Option<Edge>,
    /// Between neighbors with the same edges.
    pub between: Option<Edge>,
}

impl Edges {
    pub fn is_empty(&self) -> bool {
        [self.top, self.left, self.bottom, self.right, self.between].iter().all(Option::is_none)
    }
}

/// A length in points. Most have no unit and are twips.
pub fn length(value: &str) -> Option<f64> {
    let value = value.trim();
    let units = [("pt", 1.0), ("cm", 72.0 / 2.54), ("mm", 72.0 / 25.4), ("in", 72.0), ("pc", 12.0), ("pi", 12.0)];
    let with_unit = units.iter().find_map(|(unit, points)| Some((value.strip_suffix(unit)?, *points)));
    let (number, points) = with_unit.unwrap_or((value, TWIP));
    number.parse::<f64>().ok().filter(|n| n.is_finite()).map(|n| n * points)
}

pub fn length_of(e: &Element, name: &str) -> Option<f64> {
    e.attr(name).and_then(length)
}

/// Whether a switch such as `<w:b/>` is on.
pub fn is_on(e: &Element) -> bool {
    e.attr("w:val").is_none_or(is_true)
}

/// The value of a child, such as `w:jc`.
pub fn value<'a>(parent: &'a Element, name: &str) -> Option<&'a str> {
    parent.child(name)?.attr("w:val")
}

/// Colors and fonts that a document has names for.
#[derive(Clone, Debug, Default)]
pub struct Theme {
    pub palette: Palette,
    fonts: HashMap<String, String>,
}

impl Theme {
    fn new(theme: Option<&Element>, settings: Option<&Element>) -> Theme {
        let palette = Palette::new(theme);
        let mut fonts = HashMap::new();
        let asian = settings.and_then(|s| s.child("w:themeFontLang")).and_then(|l| l.attr("w:eastAsia"));
        let script = match asian.unwrap_or_default() {
            l if l.starts_with("ja") => "Jpan",
            l if l.starts_with("ko") => "Hang",
            l if l.starts_with("zh-CN") || l.starts_with("zh-SG") => "Hans",
            _ => "Hant",
        };
        let scheme = theme.and_then(|t| t.at(&["a:themeElements", "a:fontScheme"]));
        for (kind, name) in [("major", "a:majorFont"), ("minor", "a:minorFont")] {
            let Some(list) = scheme.and_then(|s| s.child(name)) else { continue };
            let font = |name: &str| {
                list.child(name).and_then(|f| f.attr("typeface")).filter(|f| !f.is_empty()).map(str::to_owned)
            };
            let by_script = || {
                let own = list.all("a:font").find(|f| f.attr("script") == Some(script))?;
                own.attr("typeface").map(str::to_owned)
            };
            for (use_, font) in [
                ("HAnsi", font("a:latin")),
                ("Ascii", font("a:latin")),
                ("Bidi", font("a:cs")),
                ("EastAsia", font("a:ea").or_else(by_script)),
            ] {
                fonts.extend(font.map(|font| (format!("{kind}{use_}"), font)));
            }
        }
        Theme { palette, fonts }
    }

    /// Reads a color from an attribute. A color of the theme counts more than the one that is written
    /// next to it, as in Word.
    pub fn color(&self, e: &Element, name: &str) -> Option<Color> {
        let own = e.attr(name).and_then(Color::from_hex);
        let (role, tint, shade) = match name {
            "w:fill" => ("w:themeFill", "w:themeFillTint", "w:themeFillShade"),
            _ => ("w:themeColor", "w:themeTint", "w:themeShade"),
        };
        let Some(name) = e.attr(role) else { return own };
        let name = match name {
            "dark1" | "text1" => "dk1",
            "light1" | "background1" => "lt1",
            "dark2" | "text2" => "dk2",
            "light2" | "background2" => "lt2",
            "hyperlink" => "hlink",
            "followedHyperlink" => "folHlink",
            name => name,
        };
        let Some(color) = self.palette.named(name) else { return own };
        let share = |name: &str| e.attr(name).and_then(|v| u8::from_str_radix(v, 16).ok()).map(|v| v as f32 / 255.0);
        // Word knows best how light or dark these are.
        if let Some(tint) = share(tint) {
            return own.or(Some(color.mix(Color::WHITE, 1.0 - tint)));
        }
        share(shade).map_or(Some(color), |shade| own.or(Some(color.mix(Color::BLACK, 1.0 - shade))))
    }

    /// Reads a line such as `w:top`. `None` if there is no line.
    pub fn edge(&self, e: &Element) -> Option<Edge> {
        let kind = match e.attr("w:val")? {
            "nil" | "none" => return None,
            "double" | "triple" | "thinThickSmallGap" | "thickThinSmallGap" => EdgeKind::Double,
            "dotted" => EdgeKind::Dotted,
            "dashed" | "dashSmallGap" | "dotDash" | "dotDotDash" => EdgeKind::Dashed,
            _ => EdgeKind::Solid,
        };
        Some(Edge {
            // In eighths of a point.
            width: (e.number("w:sz").unwrap_or(4.0) / 8.0).clamp(0.25, 12.0),
            color: self.color(e, "w:color"),
            kind,
            space: e.number("w:space").unwrap_or(0.0),
        })
    }

    /// Reads the color behind something from `w:shd`.
    pub fn fill(&self, e: &Element) -> Option<Color> {
        let fill = self.color(e, "w:fill");
        // Patterns are a mix of two colors.
        let share = match e.attr("w:val").unwrap_or("clear") {
            "clear" | "nil" => return fill,
            "solid" => 1.0,
            pattern => pattern.strip_prefix("pct").and_then(|p| p.parse::<f32>().ok()).unwrap_or(0.0) / 100.0,
        };
        let front = self.color(e, "w:color").unwrap_or(Color::BLACK);
        Some(fill.unwrap_or(Color::WHITE).mix(front, share))
    }
}

/// The colors of the marker.
pub const MARKERS: [(&str, Color); 15] = [
    ("yellow", Color::rgb(255, 255, 0)),
    ("green", Color::rgb(0, 255, 0)),
    ("cyan", Color::rgb(0, 255, 255)),
    ("magenta", Color::rgb(255, 0, 255)),
    ("lightGray", Color::rgb(192, 192, 192)),
    ("red", Color::rgb(255, 0, 0)),
    ("blue", Color::rgb(0, 0, 255)),
    ("darkBlue", Color::rgb(0, 0, 128)),
    ("darkCyan", Color::rgb(0, 128, 128)),
    ("darkGreen", Color::rgb(0, 128, 0)),
    ("darkMagenta", Color::rgb(128, 0, 128)),
    ("darkRed", Color::rgb(128, 0, 0)),
    ("darkYellow", Color::rgb(128, 128, 0)),
    ("darkGray", Color::rgb(128, 128, 128)),
    ("black", Color::rgb(0, 0, 0)),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Paragraph,
    Letters,
    Table,
    List,
}

/// A look with a name.
#[derive(Clone, Debug)]
pub struct Look {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub base: Option<String>,
    /// The look of the paragraph after it.
    pub next: Option<String>,
    /// Word offers it in its main list.
    pub is_offered: bool,
    pub element: Arc<Element>,
}

/// All looks of a document, and what they refer to.
#[derive(Clone, Debug, Default)]
pub struct Looks {
    pub theme: Theme,
    pub lists: Lists,
    /// In the order of the file.
    all: Vec<Look>,
    index: HashMap<String, usize>,
    pub usual: String,
    usual_table: Option<String>,
    start: (Style, Format),
    resolved: HashMap<String, (Style, Format)>,
    /// The distance between two tabs, if there is no other.
    pub tab: f64,
    /// Space before and after paragraphs is added up. Otherwise the larger one counts.
    pub adds_space: bool,
    /// Spaces at the end of a line can be underlined.
    pub underlines_ends: bool,
    /// The file is made for Word 2013 and later, which do some things in another way.
    pub is_modern: bool,
    /// The file is made for Word 2007 and before.
    pub is_old: bool,
    /// Even pages have headers of their own.
    pub has_even_pages: bool,
    /// The color of the pages, if they are not white.
    pub paper: Option<Color>,
    /// Where the document was made. Only what Word has made follows all the rules of Word.
    pub origin: Origin,
}

impl Looks {
    pub fn new(package: &Package, main: &str) -> Looks {
        let part = |kind: &str| package.related(main, kind).and_then(|name| package.xml(&name));
        let settings = part("settings");
        let theme = Theme::new(part("theme"), settings);
        let mut looks = Looks { theme, lists: Lists::new(part("numbering")), ..Looks::default() };
        looks.tab = settings
            .and_then(|s| value(s, "w:defaultTabStop"))
            .and_then(length)
            .filter(|tab| *tab >= 1.0)
            .unwrap_or(36.0);
        looks.adds_space = settings
            .and_then(|s| s.at(&["w:compat", "w:doNotUseHTMLParagraphAutoSpacing"]))
            .is_some_and(is_on);
        looks.underlines_ends = settings.and_then(|s| s.at(&["w:compat", "w:ulTrailSpace"])).is_some_and(is_on);
        let modes = settings.and_then(|s| s.child("w:compat")).into_iter().flat_map(|c| c.all("w:compatSetting"));
        let mode = modes.filter(|m| m.attr("w:name") == Some("compatibilityMode")).find_map(|m| m.number("w:val"));
        looks.is_modern = mode.is_some_and(|mode| mode >= 15.0);
        looks.is_old = mode.is_none_or(|mode| mode < 14.0);
        looks.origin = google::origin(package);
        looks.has_even_pages = settings.and_then(|s| s.child("w:evenAndOddHeaders")).is_some_and(is_on);
        let shows_paper = settings.and_then(|s| s.child("w:displayBackgroundShape")).is_some_and(is_on);
        let paper = package.xml(main).and_then(|root| root.child("w:background")).filter(|_| shows_paper);
        looks.paper = paper.and_then(|e| looks.theme.color(e, "w:color")).filter(|color| *color != Color::WHITE);
        let styles = part("styles");
        for e in styles.into_iter().flat_map(|s| s.children.iter()).filter_map(|n| n.element()) {
            looks.add(e);
        }
        if looks.usual.is_empty() {
            looks.usual = looks.named("Normal", Kind::Paragraph).map(|look| look.id.clone()).unwrap_or_default();
        }
        if let Some(defaults) = styles.and_then(|s| s.child("w:docDefaults")) {
            let (mut style, mut format) = looks.start.clone();
            if let Some(rpr) = defaults.at(&["w:rPrDefault", "w:rPr"]) {
                looks.letters(&mut style, rpr);
            }
            if let Some(ppr) = defaults.at(&["w:pPrDefault", "w:pPr"]) {
                looks.paragraph(&mut format, ppr);
            }
            looks.start = (style, format);
        }
        let ids: Vec<String> =
            looks.all.iter().filter(|l| l.kind == Kind::Paragraph).map(|l| l.id.clone()).collect();
        for id in ids {
            let mut look = looks.start.clone();
            looks.apply(&mut look, &id);
            look.1.style = id.clone();
            looks.resolved.insert(id, look);
        }
        looks
    }

    fn add(&mut self, e: &Arc<Element>) {
        let (true, Some(id)) = (e.name == "w:style", e.attr("w:styleId")) else { return };
        let kind = match e.attr("w:type") {
            Some("character") => Kind::Letters,
            Some("table") => Kind::Table,
            Some("numbering") => Kind::List,
            _ => Kind::Paragraph,
        };
        let is_usual = e.flag("w:default") == Some(true);
        if is_usual && kind == Kind::Paragraph {
            self.usual = id.to_owned();
        }
        if is_usual && kind == Kind::Table {
            self.usual_table = Some(id.to_owned());
        }
        let text = |name: &str| value(e, name).map(str::to_owned);
        let has = |name: &str| e.child(name).is_some_and(is_on);
        self.index.insert(id.to_owned(), self.all.len());
        self.all.push(Look {
            id: id.to_owned(),
            name: text("w:name").unwrap_or_else(|| id.to_owned()),
            kind,
            base: text("w:basedOn"),
            next: text("w:next"),
            is_offered: has("w:qFormat") && !has("w:hidden") && !has("w:semiHidden"),
            element: e.clone(),
        });
    }

    pub fn get(&self, id: &str) -> Option<&Look> {
        self.index.get(id).map(|&index| &self.all[index])
    }

    pub fn all(&self) -> &[Look] {
        &self.all
    }

    /// The look with this name. Upper and lower case do not matter, as programs do not agree.
    pub fn named(&self, name: &str, kind: Kind) -> Option<&Look> {
        self.all.iter().find(|l| l.kind == kind && l.name.eq_ignore_ascii_case(name))
    }

    /// A look and those it is based on, the most basic one first.
    pub fn chain(&self, id: &str) -> Vec<&Look> {
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut next = self.get(id);
        while let Some(look) = next.filter(|look| seen.insert(look.id.as_str())) {
            chain.push(look);
            next = look.base.as_deref().and_then(|base| self.get(base));
        }
        chain.reverse();
        chain
    }

    fn apply(&self, (style, format): &mut (Style, Format), id: &str) {
        for look in self.chain(id) {
            if let Some(rpr) = look.element.child("w:rPr") {
                self.letters(style, rpr);
            }
            if let Some(ppr) = look.element.child("w:pPr") {
                self.paragraph_in(format, ppr, Some(&look.id));
            }
        }
    }

    /// Whether tables follow the rules of Google Docs.
    pub fn is_ours(&self) -> bool {
        self.origin != Origin::Other
    }

    /// The letters and the paragraph of a look, or of the usual one if there is no such look. In
    /// tables, what the table says counts less than the look.
    pub fn of(&self, id: Option<&str>, table: &[Arc<Element>]) -> (Style, Format) {
        let id = id.filter(|id| self.resolved.contains_key(*id)).unwrap_or(&self.usual);
        if table.is_empty() {
            return self.resolved.get(id).cloned().unwrap_or_else(|| self.start.clone());
        }
        let mut look = self.start.clone();
        for part in table {
            if let Some(rpr) = part.child("w:rPr") {
                self.letters(&mut look.0, rpr);
            }
            if let Some(ppr) = part.child("w:pPr") {
                self.paragraph(&mut look.1, ppr);
            }
        }
        let (table_size, usual_size) = (look.0.size, self.start.0.size);
        self.apply(&mut look, id);
        // Word lets the size of a table win if the usual look only repeats what holds everywhere.
        if id == self.usual && table_size != usual_size && look.0.size == usual_size {
            look.0.size = table_size;
        }
        look.1.style = id.to_owned();
        look
    }

    /// The list that a paragraph with this `w:pPr` is in, and its level.
    pub fn list(&self, ppr: Option<&Element>) -> Option<(String, usize)> {
        let by_look = self.resolved.get(ppr.and_then(|p| value(p, "w:pStyle")).unwrap_or(&self.usual));
        let by_look = by_look.and_then(|look| look.1.list.clone());
        let Some(own) = ppr.and_then(|p| p.child("w:numPr")) else { return by_look };
        let level = value(own, "w:ilvl").and_then(|v| v.parse().ok());
        let id = value(own, "w:numId").map(str::to_owned).or(by_look.as_ref().map(|l| l.0.clone()))?;
        (id != "0").then(|| (id, level.or(by_look.map(|l| l.1)).unwrap_or(0).min(8)))
    }

    /// The looks for a table, the most important one last.
    pub fn table_chain(&self, id: Option<&str>) -> Vec<&Look> {
        let id = id.filter(|id| self.get(id).is_some()).or(self.usual_table.as_deref());
        id.map_or(Vec::new(), |id| self.chain(id))
    }

    /// Changes letters by what `w:rPr` next to them says, including a look with a name.
    pub fn letters_with_look(&self, style: &mut Style, rpr: &Element) {
        if let Some(id) = value(rpr, "w:rStyle") {
            let mut own = Style { bold: false, italic: false, strike: false, caps: Caps::None, ..style.clone() };
            for look in self.chain(id) {
                if let Some(rpr) = look.element.child("w:rPr") {
                    self.letters(&mut own, rpr);
                }
            }
            // Bold letters in a bold paragraph are not bold, so that they still stand out.
            own.bold ^= style.bold;
            own.italic ^= style.italic;
            own.strike ^= style.strike;
            if own.caps == Caps::None {
                own.caps = style.caps;
            }
            *style = own;
        }
        self.letters(style, rpr);
    }

    /// Changes letters by what `w:rPr` says.
    pub fn letters(&self, style: &mut Style, rpr: &Element) {
        for e in rpr.elements() {
            let val = e.attr("w:val");
            match e.name.as_str() {
                "w:sz" => {
                    // In half points.
                    let size = val.and_then(|v| v.parse::<f64>().ok()).map(|v| v / 2.0);
                    style.size = size.filter(|s| (0.5..=1638.0).contains(s)).unwrap_or(style.size);
                }
                "w:b" => style.bold = is_on(e),
                "w:i" => style.italic = is_on(e),
                "w:strike" | "w:dstrike" => style.strike = is_on(e),
                "w:vanish" => style.is_hidden = is_on(e),
                "w:u" => {
                    style.underline = match val.unwrap_or("single") {
                        "none" => Underline::None,
                        "double" | "wavyDouble" => Underline::Double,
                        "thick" => Underline::Thick,
                        "dotted" | "dottedHeavy" => Underline::Dotted,
                        kind if kind.contains("ash") => Underline::Dashed,
                        _ => Underline::Single,
                    }
                }
                "w:color" => style.color = self.theme.color(e, "w:val"),
                "w:highlight" => {
                    style.highlight = MARKERS.iter().find(|(name, _)| Some(*name) == val).map(|(_, color)| *color);
                }
                "w:shd" => style.fill = self.theme.fill(e),
                "w:caps" if is_on(e) => style.caps = Caps::All,
                "w:smallCaps" if is_on(e) => style.caps = Caps::Small,
                "w:caps" if style.caps == Caps::All => style.caps = Caps::None,
                "w:smallCaps" if style.caps == Caps::Small => style.caps = Caps::None,
                "w:vertAlign" => {
                    style.script = match val {
                        Some("superscript") => Script::Raised,
                        Some("subscript") => Script::Lowered,
                        _ => Script::Normal,
                    }
                }
                "w:position" => {
                    style.shift = val.and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) / 2.0;
                }
                "w:spacing" => style.spacing = val.and_then(length).unwrap_or(0.0),
                "w:kern" => style.kerning = val.and_then(|v| v.parse::<f64>().ok()).filter(|v| *v > 0.0).map(|v| v / 2.0),
                "w14:ligatures" => style.joins_letters = e.attr("w14:val").is_some_and(|val| val != "none"),
                "w:lang" => {
                    style.language = val.map(str::to_owned).or(style.language.take());
                    style.asian_language =
                        e.attr("w:eastAsia").map(str::to_owned).or(style.asian_language.take());
                }
                "w:rFonts" => self.fonts(style, e),
                _ => {}
            }
        }
    }

    fn fonts(&self, style: &mut Style, e: &Element) {
        let font = |theme: &str, own: &str| {
            let by_theme = e.attr(theme).and_then(|name| self.theme.fonts.get(name)).cloned();
            by_theme.or_else(|| e.attr(own).filter(|name| !name.is_empty()).map(str::to_owned))
        };
        let latin = font("w:asciiTheme", "w:ascii").or_else(|| font("w:hAnsiTheme", "w:hAnsi"));
        style.latin = latin.or(style.latin.take());
        style.asian = font("w:eastAsiaTheme", "w:eastAsia").or(style.asian.take());
        if let Some(hint) = e.attr("w:hint") {
            style.is_asian = hint == "eastAsia";
        }
    }

    /// Changes a paragraph by what `w:pPr` says.
    pub fn paragraph(&self, format: &mut Format, ppr: &Element) {
        self.paragraph_in(format, ppr, None);
    }

    /// The look is the one that the change comes from.
    fn paragraph_in(&self, format: &mut Format, ppr: &Element, look: Option<&str>) {
        // The distances of the list count less than those next to it.
        if let Some(list) = ppr.child("w:numPr") {
            let id = value(list, "w:numId").map(str::to_owned).or(format.list.take().map(|l| l.0));
            let level = value(list, "w:ilvl").and_then(|l| l.parse::<usize>().ok());
            match id {
                Some(id) if id != "0" => {
                    let by_look = || look.and_then(|look| self.lists.level_of(&id, look));
                    let level = level.or_else(by_look).unwrap_or(0).min(8);
                    if format.list.is_none() {
                        format.without_list = (format.left, format.first);
                    }
                    if let Some(ppr) = self.lists.level(&id, level).and_then(|l| l.ppr.as_ref()) {
                        self.distances(format, ppr);
                    }
                    format.list = Some((id, level));
                }
                _ => {
                    format.list = None;
                    (format.left, format.first) = format.without_list;
                }
            }
        }
        self.distances(format, ppr);
        for e in ppr.elements() {
            let val = e.attr("w:val");
            match e.name.as_str() {
                "w:jc" => {
                    format.align = match val.unwrap_or_default() {
                        "center" => Align::Center,
                        "right" | "end" => Align::Right,
                        "both" | "distribute" | "thaiDistribute" => Align::Justify,
                        _ => Align::Left,
                    }
                }
                "w:keepNext" => format.keeps_next = is_on(e),
                "w:keepLines" => format.keeps_lines = is_on(e),
                "w:pageBreakBefore" => format.starts_page = is_on(e),
                "w:widowControl" => format.avoids_single = is_on(e),
                "w:contextualSpacing" => format.joins_same = is_on(e),
                "w:snapToGrid" => format.on_grid = is_on(e),
                "w:autoSpaceDE" => format.spaces_asian = is_on(e),
                "w:autoSpaceDN" => format.spaces_digits = is_on(e),
                "w:overflowPunct" => format.hangs = is_on(e),
                "w:bidi" => format.is_rtl = is_on(e),
                "w:outlineLvl" => {
                    format.level = val.and_then(|v| v.parse().ok()).filter(|level| *level < 9);
                }
                "w:shd" => format.fill = self.theme.fill(e),
                "w:pBdr" => {
                    for edge in e.elements() {
                        let own = self.theme.edge(edge);
                        match edge.local() {
                            "top" => format.edges.top = own,
                            "left" | "start" => format.edges.left = own,
                            "bottom" => format.edges.bottom = own,
                            "right" | "end" => format.edges.right = own,
                            "between" => format.edges.between = own,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn distances(&self, format: &mut Format, ppr: &Element) {
        if let Some(e) = ppr.child("w:ind") {
            let get = |names: [&str; 2]| names.iter().find_map(|name| length_of(e, name));
            format.left = get(["w:left", "w:start"]).unwrap_or(format.left);
            format.right = get(["w:right", "w:end"]).unwrap_or(format.right);
            if let Some(hanging) = length_of(e, "w:hanging") {
                format.first = -hanging;
                format.first_letters = None;
            } else if let Some(first) = length_of(e, "w:firstLine") {
                format.first = first;
                format.first_letters = None;
            }
            // In hundredths of a letter.
            let letters = |name: &str| e.number(name).map(|n| n / 100.0);
            if let Some(letters) = letters("w:firstLineChars").or(letters("w:hangingChars").map(|l| -l)) {
                format.first_letters = Some(letters).filter(|l| *l != 0.0);
            }
        }
        if let Some(e) = ppr.child("w:spacing") {
            let gap = |own: &str, auto: &str, lines: &str| {
                if e.flag(auto) == Some(true) {
                    return Some(14.0);
                }
                length_of(e, own).or_else(|| Some(e.number(lines)? / 100.0 * 12.0))
            };
            format.before = gap("w:before", "w:beforeAutospacing", "w:beforeLines").unwrap_or(format.before);
            format.after = gap("w:after", "w:afterAutospacing", "w:afterLines").unwrap_or(format.after);
            format.is_auto.0 = e.flag("w:beforeAutospacing").unwrap_or(format.is_auto.0);
            format.is_auto.1 = e.flag("w:afterAutospacing").unwrap_or(format.is_auto.1);
            if let Some(line) = length_of(e, "w:line").map(|line| line.abs()).filter(|line| *line > 0.0) {
                format.line = match e.attr("w:lineRule") {
                    Some("exact") => Spacing::Exactly(line),
                    Some("atLeast") => Spacing::AtLeast(line),
                    // A whole line is 12 points.
                    _ => Spacing::Share(line / 12.0),
                };
            }
        }
        if let Some(tabs) = ppr.child("w:tabs") {
            for tab in tabs.all("w:tab") {
                let Some(at) = length_of(tab, "w:pos") else { continue };
                format.tabs.retain(|known| (known.at - at).abs() > 0.5);
                let align = match tab.attr("w:val").unwrap_or("left") {
                    "clear" | "bar" => continue,
                    "center" => TabAlign::Center,
                    "right" | "end" => TabAlign::Right,
                    "decimal" => TabAlign::Decimal,
                    _ => TabAlign::Left,
                };
                let leader = match tab.attr("w:leader").unwrap_or("none") {
                    "dot" => Some('.'),
                    "hyphen" => Some('-'),
                    "underscore" | "heavy" => Some('_'),
                    "middleDot" => Some('\u{B7}'),
                    _ => None,
                };
                format.tabs.push(Tab { at, align, leader });
            }
            format.tabs.sort_by(|a, b| a.at.total_cmp(&b.at));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::build;

    fn looks(styles: &str) -> Looks {
        let mut package = Package::default();
        package.insert_xml("word/document.xml", build("<w:document/>"), "x");
        package.insert_xml("word/styles.xml", build(&format!("<w:styles>{styles}</w:styles>")), "x");
        package.relate("word/document.xml", "styles", "word/styles.xml");
        Looks::new(&package, "word/document.xml")
    }

    #[test]
    fn looks_are_based_on_each_other() {
        let looks = looks(
            r#"<w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault>
            <w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259"/></w:pPr></w:pPrDefault></w:docDefaults>
            <w:style w:type="paragraph" w:default="1" w:styleId="a"><w:name w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="b"><w:name w:val="heading 1"/><w:basedOn w:val="a"/>
            <w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
            <w:style w:type="character" w:styleId="c"><w:name w:val="Strong"/><w:rPr><w:b/></w:rPr></w:style>"#,
        );
        let (style, format) = looks.of(Some("b"), &[]);
        assert_eq!((style.size, style.bold, format.level, format.after), (16.0, true, Some(0), 8.0));
        assert!(matches!(format.line, Spacing::Share(share) if (share - 1.079).abs() < 0.001));
        // An unknown look is the usual one.
        assert_eq!(looks.of(Some("zzz"), &[]).1.style, "a");
        assert_eq!(looks.named("Heading 1", Kind::Paragraph).unwrap().id, "b");
        // Strong letters in a bold heading are not bold.
        let mut inside = style;
        looks.letters_with_look(&mut inside, &build(r#"<w:rPr><w:rStyle w:val="c"/></w:rPr>"#));
        assert!(!inside.bold);
    }

    #[test]
    fn a_circle_of_looks_ends() {
        let looks = looks(
            r#"<w:style w:type="paragraph" w:styleId="a"><w:basedOn w:val="b"/></w:style>
            <w:style w:type="paragraph" w:styleId="b"><w:basedOn w:val="a"/></w:style>"#,
        );
        assert_eq!(looks.chain("a").len(), 2);
    }

    #[test]
    fn lengths_can_have_units() {
        assert_eq!(length("240"), Some(12.0));
        assert_eq!(length("12pt"), Some(12.0));
        assert_eq!(length("1in"), Some(72.0));
        assert_eq!(length("wide"), None);
    }

    #[test]
    fn colors_of_the_theme_count_more_than_those_next_to_them() {
        let theme = build(r#"<a:theme><a:themeElements><a:clrScheme><a:accent1><a:srgbClr val="8A5A2B"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#);
        let theme = Theme { palette: Palette::new(Some(&theme)), ..Theme::default() };
        let fill = |about: &str| theme.color(&build(&format!("<w:shd {about}/>")), "w:fill").map(Color::hex);
        assert_eq!(fill(r#"w:fill="2563A8" w:themeFill="accent1""#).as_deref(), Some("8A5A2B"));
        // The written one is what Word has made of a light or dark one, or of one that is not there.
        assert_eq!(fill(r#"w:fill="E8D9C9" w:themeFill="accent1" w:themeFillTint="33""#).as_deref(), Some("E8D9C9"));
        assert_eq!(fill(r#"w:fill="2563A8" w:themeFill="accent2""#).as_deref(), Some("2563A8"));
        assert_eq!(fill(r#"w:fill="auto""#), None);
        let letters = |about: &str| theme.color(&build(&format!("<w:color {about}/>")), "w:val").map(Color::hex);
        assert_eq!(letters(r#"w:val="404040" w:themeColor="accent1" w:themeTint="BF""#).as_deref(), Some("404040"));
        assert_eq!(letters(r#"w:themeColor="accent1" w:themeShade="80""#).as_deref(), Some("452D16"));
    }

    #[test]
    fn distances_can_be_in_letters() {
        let mut format = Format::default();
        let looks = Looks::default();
        looks.paragraph(&mut format, &build(r#"<w:pPr><w:ind w:firstLineChars="200" w:firstLine="480"/></w:pPr>"#));
        assert_eq!((format.first, format.first_letters), (24.0, Some(2.0)));
        looks.paragraph(&mut format, &build(r#"<w:pPr><w:ind w:hanging="240"/></w:pPr>"#));
        assert_eq!((format.first, format.first_letters), (-12.0, None));
    }
}
