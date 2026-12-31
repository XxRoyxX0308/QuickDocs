//! New documents, and the looks that text can have. Everything a document needs is written here, so
//! there is no template file.

use crate::doc::Doc;
use crate::google;
use crate::package::Package;
use crate::xml::{Element, NS_A, NS_R, NS_W, build, escaped};

/// Fonts, colors and distances for a new document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Design {
    /// The name inside the file.
    pub name: &'static str,
    /// For Latin and for Chinese letters.
    heading_fonts: (&'static str, &'static str),
    text_fonts: (&'static str, &'static str),
    /// The size of the text in points.
    size: f64,
    /// As a multiple of the usual height.
    line: f64,
    /// Below every paragraph, in points.
    after: f64,
    is_justified: bool,
    /// The title and the largest headings stand in the middle.
    is_centered: bool,
    heading_color: &'static str,
    accents: [&'static str; 6],
}

/// Word and Google Docs have all of these fonts, so that documents look the same in both.
pub const DESIGNS: [Design; 5] = [
    Design {
        name: "Plain",
        heading_fonts: ("Calibri", "Microsoft JhengHei"),
        text_fonts: ("Calibri", "Microsoft JhengHei"),
        size: 11.0, line: 1.15, after: 8.0, is_justified: false, is_centered: false,
        heading_color: "1F2A33",
        accents: ["2563A8", "D9572E", "1F8A5B", "E0A21B", "7450B0", "5C6B7F"],
    },
    Design {
        name: "Formal",
        heading_fonts: ("Times New Roman", "DFKai-SB"),
        text_fonts: ("Times New Roman", "DFKai-SB"),
        size: 12.0, line: 1.5, after: 0.0, is_justified: true, is_centered: true,
        heading_color: "000000",
        accents: ["1F3864", "833C0B", "385623", "7F6000", "4B306A", "595959"],
    },
    Design {
        name: "Modern",
        heading_fonts: ("Trebuchet MS", "Microsoft JhengHei"),
        text_fonts: ("Trebuchet MS", "Microsoft JhengHei"),
        size: 10.5, line: 1.3, after: 9.0, is_justified: false, is_centered: false,
        heading_color: "1F7A56",
        accents: ["1F7A56", "2B6CB0", "E07A3F", "C9A227", "8E5EA2", "64748B"],
    },
    Design {
        name: "Essay",
        heading_fonts: ("Georgia", "PMingLiU"),
        text_fonts: ("Georgia", "PMingLiU"),
        size: 12.0, line: 1.4, after: 7.0, is_justified: true, is_centered: false,
        heading_color: "6B2D1F",
        accents: ["8C3B2A", "2F5D73", "A9742B", "4F6B3A", "6F4A73", "6B625B"],
    },
    Design {
        name: "Compact",
        heading_fonts: ("Arial", "Microsoft JhengHei"),
        text_fonts: ("Arial", "Microsoft JhengHei"),
        size: 9.5, line: 1.05, after: 4.0, is_justified: false, is_centered: false,
        heading_color: "123B5D",
        accents: ["1B5E8C", "C0432F", "3B7D4F", "D39A1E", "6A4C93", "55606B"],
    },
];

pub const MAIN: &str = "word/document.xml";

/// The names of the looks that every document can have, and their ids. The names are always English
/// inside of a file, and programs show their own ones.
pub const USUAL_LOOKS: [(&str, &str); 7] = [
    ("Normal", "Normal"),
    ("Title", "Title"),
    ("Subtitle", "Subtitle"),
    ("heading 1", "Heading1"),
    ("heading 2", "Heading2"),
    ("heading 3", "Heading3"),
    ("Quote", "Quote"),
];

/// The names of the looks for tables.
pub const TABLE_LOOKS: [&str; 3] = ["Table Grid", "QuickDocs Lines", "QuickDocs Colors"];

pub fn office(kind: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.{kind}+xml")
}

/// The root of a part.
pub fn part(name: &str, inside: &str) -> Element {
    build(&format!(r#"<{name} xmlns:w="{NS_W}" xmlns:r="{NS_R}">{inside}</{name}>"#))
}

/// A document with the design and one empty paragraph, on A4 paper.
pub fn new(design: &Design) -> Doc {
    let body = r#"<w:p/><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>"#;
    let mut package = Package::default();
    package.insert_xml(MAIN, part("w:document", &format!("<w:body>{body}</w:body>")), &office("wordprocessingml.document.main"));
    package.relate("", "officeDocument", MAIN);
    let settings = r#"<w:zoom w:percent="100"/><w:defaultTabStop w:val="480"/><w:characterSpacingControl w:val="doNotCompress"/><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat><w:themeFontLang w:val="en-US" w:eastAsia="zh-TW"/>"#;
    let mut add = |kind: &str, name: &str, tree: Element, content_type: &str| {
        package.insert_xml(name, tree, content_type);
        package.relate(MAIN, kind, name);
    };
    add("styles", "word/styles.xml", styles(design), &office("wordprocessingml.styles"));
    add("settings", "word/settings.xml", part("w:settings", settings), &office("wordprocessingml.settings"));
    add("theme", "word/theme/theme1.xml", theme(design), &office("theme"));
    google::mark(&mut package, google::Origin::Here);
    Doc::new(package).expect("it has all parts it needs")
}

fn theme(design: &Design) -> Element {
    let names = ["accent1", "accent2", "accent3", "accent4", "accent5", "accent6"];
    let colors: String = [("dk1", "000000"), ("lt1", "FFFFFF"), ("dk2", design.heading_color), ("lt2", "EEF1F0")]
        .into_iter()
        .chain(names.into_iter().zip(design.accents))
        .chain([("hlink", design.accents[0]), ("folHlink", design.accents[4])])
        .map(|(name, hex)| format!(r#"<a:{name}><a:srgbClr val="{hex}"/></a:{name}>"#))
        .collect();
    let font = |name: &str, (latin, asian): (&str, &str)| {
        format!(r#"<a:{name}><a:latin typeface="{latin}"/><a:ea typeface="{asian}"/><a:cs typeface=""/></a:{name}>"#)
    };
    let solid = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let line = |width: u32| {
        format!(r#"<a:ln w="{width}" cap="flat" cmpd="sng" algn="ctr">{solid}<a:prstDash val="solid"/><a:miter lim="800000"/></a:ln>"#)
    };
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    build(&format!(
        r#"<a:theme xmlns:a="{NS_A}" name="{name}"><a:themeElements><a:clrScheme name="{name}">{colors}</a:clrScheme><a:fontScheme name="{name}">{}{}</a:fontScheme><a:fmtScheme name="{name}"><a:fillStyleLst>{solid}{solid}{solid}</a:fillStyleLst><a:lnStyleLst>{}{}{}</a:lnStyleLst><a:effectStyleLst>{effect}{effect}{effect}</a:effectStyleLst><a:bgFillStyleLst>{solid}{solid}{solid}</a:bgFillStyleLst></a:fmtScheme></a:themeElements><a:objectDefaults/><a:extraClrSchemeLst/></a:theme>"#,
        font("majorFont", design.heading_fonts),
        font("minorFont", design.text_fonts),
        line(6350),
        line(12_700),
        line(19_050),
        name = escaped(design.name),
    ))
}

fn twips(points: f64) -> i64 {
    (points * 20.0).round() as i64
}

fn styles(design: &Design) -> Element {
    let size = (design.size * 2.0).round() as i64;
    let align = if design.is_justified { r#"<w:jc w:val="both"/>"# } else { "" };
    let defaults = format!(
        r#"<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia" w:cstheme="minorBidi"/><w:kern w:val="2"/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/><w:lang w:val="en-US" w:eastAsia="zh-TW" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:overflowPunct w:val="0"/><w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/><w:spacing w:after="{}" w:line="{}" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>"#,
        twips(design.after),
        (design.line * 240.0).round() as i64,
    );
    let usual = format!(r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/><w:pPr>{align}</w:pPr></w:style>"#);
    let mut styles = part("w:styles", &format!("{defaults}{usual}"));
    for name in ["Default Paragraph Font", "Normal Table"].iter().chain(USUAL_LOOKS[1..].iter().map(|(name, _)| name)) {
        styles.children.extend(look(name, design).map(Into::into));
    }
    for name in ["List Paragraph", "header", "footer", "Hyperlink", "Table Grid"] {
        styles.children.extend(look(name, design).map(Into::into));
    }
    styles
}

/// A look with one of the names that every program knows. Documents get it when they need it.
pub fn look(name: &str, design: &Design) -> Option<Element> {
    let style = |kind: &str, id: &str, about: &str, inside: &str| {
        let own = if name.starts_with("QuickDocs") { r#" w:customStyle="1""# } else { "" };
        build(&format!(r#"<w:style w:type="{kind}"{own} w:styleId="{id}"><w:name w:val="{name}"/>{about}{inside}</w:style>"#))
    };
    let heading_fonts = r#"<w:rFonts w:asciiTheme="majorHAnsi" w:hAnsiTheme="majorHAnsi" w:eastAsiaTheme="majorEastAsia" w:cstheme="majorBidi"/>"#;
    let color = design.heading_color;
    let next = r#"<w:basedOn w:val="Normal"/><w:next w:val="Normal"/>"#;
    let letters = |share: f64, more: &str, color: &str| {
        // Sizes are whole points, or halves of them for small ones.
        let size = (design.size * share).round() as i64 * 2;
        format!(r#"<w:rPr>{heading_fonts}{more}<w:color w:val="{color}"/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/></w:rPr>"#)
    };
    let paragraph = |before: f64, after: f64, is_centered: bool, level: Option<usize>| {
        let align = if is_centered { "center" } else { "left" };
        let level = level.map(|level| format!(r#"<w:outlineLvl w:val="{level}"/>"#)).unwrap_or_default();
        format!(
            r#"<w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{}" w:after="{}"/><w:jc w:val="{align}"/>{level}</w:pPr>"#,
            twips(before),
            twips(after),
        )
    };
    let base = |id: &str| format!(r#"<w:basedOn w:val="{id}"/>"#);
    let e = match name {
        "Default Paragraph Font" => {
            let mut e = style("character", "DefaultParagraphFont", "<w:semiHidden/>", "");
            e.set("w:default", 1);
            e
        }
        "Normal Table" => {
            let margins = r#"<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>"#;
            let mut e = style("table", "TableNormal", "<w:semiHidden/>", margins);
            e.set("w:default", 1);
            e
        }
        "Title" => style("paragraph", "Title", &format!("{next}<w:qFormat/>"), &format!(
            "{}{}",
            paragraph(0.0, 6.0, design.is_centered, None),
            letters(2.4, "<w:b/>", color),
        )),
        "Subtitle" => style("paragraph", "Subtitle", &format!("{next}<w:qFormat/>"), &format!(
            "{}{}",
            paragraph(0.0, 14.0, design.is_centered, None),
            letters(1.3, "", "5C666E"),
        )),
        "heading 1" => style("paragraph", "Heading1", &format!("{next}<w:qFormat/>"), &format!(
            "{}{}",
            paragraph(18.0, 6.0, design.is_centered, Some(0)),
            letters(1.6, "<w:b/>", color),
        )),
        "heading 2" => style("paragraph", "Heading2", &format!("{next}<w:qFormat/>"), &format!(
            "{}{}",
            paragraph(13.0, 4.0, false, Some(1)),
            letters(1.3, "<w:b/>", color),
        )),
        "heading 3" => style("paragraph", "Heading3", &format!("{next}<w:qFormat/>"), &format!(
            "{}{}",
            paragraph(10.0, 3.0, false, Some(2)),
            letters(1.1, "<w:b/>", color),
        )),
        "Quote" => {
            let accent = design.accents[0];
            style("paragraph", "Quote", &format!("{next}<w:qFormat/>"), &format!(
                r#"<w:pPr><w:pBdr><w:left w:val="single" w:sz="18" w:space="10" w:color="{accent}" w:themeColor="accent1"/></w:pBdr><w:ind w:left="480" w:right="480"/></w:pPr><w:rPr><w:i/><w:color w:val="4A545C"/></w:rPr>"#
            ))
        }
        "QuickDocs Code" => style("paragraph", "QuickDocsCode", &base("Normal"),
            r#"<w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F1F3F2"/><w:spacing w:after="0" w:line="260" w:lineRule="atLeast"/><w:jc w:val="left"/></w:pPr><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:noProof/><w:sz w:val="19"/><w:szCs w:val="19"/></w:rPr>"#),
        "List Paragraph" => style("paragraph", "ListParagraph", &format!("{}<w:qFormat/>", base("Normal")),
            r#"<w:pPr><w:ind w:left="480"/><w:contextualSpacing/></w:pPr>"#),
        "header" | "footer" => {
            let id = if name == "header" { "Header" } else { "Footer" };
            style("paragraph", id, &base("Normal"),
                r#"<w:pPr><w:tabs><w:tab w:val="center" w:pos="4513"/><w:tab w:val="right" w:pos="9026"/></w:tabs><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr>"#)
        }
        "footnote text" => style("paragraph", "FootnoteText", &base("Normal"),
            r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/><w:jc w:val="left"/></w:pPr><w:rPr><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr>"#),
        "footnote reference" => style("character", "FootnoteReference", "", r#"<w:rPr><w:vertAlign w:val="superscript"/></w:rPr>"#),
        "Hyperlink" => style("character", "Hyperlink", "", &format!(
            r#"<w:rPr><w:color w:val="{}" w:themeColor="hyperlink"/><w:u w:val="single"/></w:rPr>"#, design.accents[0]
        )),
        "TOC Heading" => style("paragraph", "TOCHeading", &format!("{next}<w:qFormat/>"), &format!(
            "{}{}",
            paragraph(12.0, 8.0, design.is_centered, None),
            letters(1.6, "<w:b/>", color),
        )),
        "toc 1" | "toc 2" | "toc 3" => {
            let level: i64 = name[4..].parse().unwrap_or(1);
            style("paragraph", &format!("TOC{level}"), next, &format!(
                r#"<w:pPr><w:spacing w:after="80"/><w:ind w:left="{}"/><w:jc w:val="left"/></w:pPr>"#, (level - 1) * 240
            ))
        }
        "Table Grid" => {
            let sides = ["top", "left", "bottom", "right", "insideH", "insideV"];
            table_style("TableGrid", name, &sides, "single", r#"w:color="auto""#, "")
        }
        "QuickDocs Lines" => {
            let head = r#"<w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:tcBorders><w:bottom w:val="single" w:sz="12" w:space="0" w:color="auto"/></w:tcBorders></w:tcPr></w:tblStylePr>"#;
            table_style("QuickDocsLines", name, &["top", "bottom", "insideH"], "single", r#"w:color="A5ADB3""#, head)
        }
        "QuickDocs Colors" => {
            let accent = design.accents[0];
            let head = format!(
                r#"<w:tblStylePr w:type="firstRow"><w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="{accent}" w:themeFill="accent1"/></w:tcPr></w:tblStylePr><w:tblStylePr w:type="band2Horz"><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="EDF1F0"/></w:tcPr></w:tblStylePr>"#
            );
            let color = format!(r#"w:color="{accent}" w:themeColor="accent1""#);
            table_style("QuickDocsColors", name, &["top", "bottom"], "single", &color, &head)
        }
        _ => return None,
    };
    Some(e)
}

/// The space around the text in the cells of new tables, in twips: above and below, and at the sides.
/// These are whole pixels, and so are the lines, as Google Docs makes them whole anyway. This way,
/// tables are as high there as they are in Word.
const CELL_SPACE: [i64; 2] = [45, 105];

/// How wide the lines of new tables are, in eighths of a point.
const LINE_WIDTH: u32 = 6;

fn table_style(id: &str, name: &str, sides: &[&str], kind: &str, color: &str, more: &str) -> Element {
    let [above, beside] = CELL_SPACE;
    let edges: String = sides
        .iter()
        .map(|side| format!(r#"<w:{side} w:val="{kind}" w:sz="{LINE_WIDTH}" w:space="0" {color}/>"#))
        .collect();
    let own = if name.starts_with("QuickDocs") { r#" w:customStyle="1""# } else { "" };
    build(&format!(
        r#"<w:style w:type="table"{own} w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="TableNormal"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblStyleRowBandSize w:val="1"/><w:tblBorders>{edges}</w:tblBorders><w:tblCellMar><w:top w:w="{above}" w:type="dxa"/><w:left w:w="{beside}" w:type="dxa"/><w:bottom w:w="{above}" w:type="dxa"/><w:right w:w="{beside}" w:type="dxa"/></w:tblCellMar></w:tblPr>{more}</w:style>"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Setter;
    use crate::styles::{Kind, Looks};

    #[test]
    fn new_documents_can_be_read_again() {
        for design in &DESIGNS {
            let doc = new(design);
            let again = Doc::new(Package::read(&doc.write().unwrap()).unwrap()).unwrap();
            assert_eq!(again.body(), doc.body());
            let looks = Looks::new(&again.package, again.main());
            assert!(looks.is_modern);
            for (name, id) in USUAL_LOOKS {
                assert_eq!(looks.named(name, Kind::Paragraph).unwrap().id, id);
            }
            let (heading, format) = looks.of(Some("Heading1"), &[]);
            assert!(heading.bold && heading.size > design.size && format.level == Some(0));
            assert_eq!(looks.of(None, &[]).0.size, design.size);
            assert_eq!(Setter::default().set(&doc, None).pages.len(), 1);
        }
    }
}
