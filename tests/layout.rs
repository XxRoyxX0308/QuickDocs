//! Puts documents onto pages the way that Word does it. The numbers were measured there.

mod common;

use common::new_doc;
use quickdocs::doc::{Doc, Story};
use quickdocs::document::Document;
use quickdocs::flow::Spot;
use quickdocs::pages::{Item, Pages, Setter};
use quickdocs::render;
use quickdocs::typing::ParagraphChange;
use quickdocs::xml::{Element, build};

/// A page with room for 10 lines of [`line`], and 300 points wide.
const SECTION: &str = r#"<w:sectPr><w:pgSz w:w="8000" w:h="6000"/><w:pgMar w:top="1000" w:bottom="1000" w:left="1000" w:right="1000" w:header="200" w:footer="200"/></w:sectPr>"#;

/// The look of a line that is 20 points high.
const LINE: &str = r#"<w:spacing w:line="400" w:lineRule="exact"/>"#;

fn line(text: &str) -> String {
    with(text, "")
}

/// A paragraph that says something more about itself.
fn with(text: &str, look: &str) -> String {
    format!(r#"<w:p><w:pPr>{look}{LINE}</w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn lines(count: usize) -> String {
    (0..count).map(|n| line(&format!("line{n}"))).collect()
}

fn part(doc: &Doc, name: &str) -> String {
    doc.package.related(doc.main(), name).unwrap()
}

/// A document that another program has made for this version of Word: 14 is Word 2010.
fn from_word(mode: u32, blocks: &str) -> Doc {
    let mut doc = new_doc();
    let about = build("<Properties><Application>Microsoft Office Word</Application></Properties>");
    let kind = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties";
    doc.package.insert_xml("docProps/app.xml", about, kind);
    let styles = build(
        r#"<w:styles><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="20"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#,
    );
    let settings = build(&format!(
        r#"<w:settings><w:displayBackgroundShape/><w:compat><w:compatSetting w:name="compatibilityMode" w:val="{mode}"/></w:compat></w:settings>"#
    ));
    for (name, new) in [("styles", styles), ("settings", settings)] {
        let part = part(&doc, name);
        *doc.package.xml_mut(&part).unwrap() = new;
    }
    let body = build(&format!("<w:body>{blocks}{SECTION}</w:body>"));
    *doc.body_mut().unwrap() = body;
    doc
}

fn set(doc: &Doc) -> Pages {
    Setter::default().set(doc, None)
}

/// The page, the left side and the top of each line, with its text.
fn places(pages: &Pages) -> Vec<(String, usize, f64, f64)> {
    let mut all = Vec::new();
    for (number, page) in pages.pages.iter().enumerate() {
        for line in page.lines() {
            let text = line.laid.paragraph.text();
            let range = line.laid.text.line_range(line.line);
            all.push((text[range].trim().to_owned(), number, line.x.round(), line.y.round()));
        }
    }
    all
}

/// The page and the height of the first line that begins with a text.
fn place(pages: &Pages, text: &str) -> (usize, f64) {
    let all = places(pages);
    let found = all.iter().find(|own| own.0.starts_with(text)).unwrap_or_else(|| panic!("{text} is not in {all:?}"));
    (found.1, found.3)
}

/// How many pixels of the first page are neither white, nor black, nor gray.
fn count_colored(doc: &Doc) -> usize {
    let pixels = render::picture(&set(doc).pages[0], &doc.package, 800);
    let own = pixels.pixels().iter().map(|p| p.demultiply());
    own.filter(|p| p.red().abs_diff(p.blue()) > 40).count()
}

/// A table with one cell in each row.
fn table(about: &str, rows: &[(&str, String)]) -> String {
    let row = |(about, text): &(&str, String)| format!(r#"<w:tr><w:trPr>{about}</w:trPr><w:tc>{text}</w:tc></w:tr>"#);
    let rows: String = rows.iter().map(row).collect();
    format!(r#"<w:tbl><w:tblPr>{about}</w:tblPr><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>{rows}</w:tbl>"#)
}

// ---- Tables ----

#[test]
fn the_height_of_a_row_is_that_of_its_content() {
    let borders = r#"<w:tblBorders><w:top w:val="single" w:sz="16"/><w:bottom w:val="single" w:sz="16"/><w:insideH w:val="single" w:sz="16"/></w:tblBorders><w:tblCellMar><w:top w:w="100" w:type="dxa"/><w:bottom w:w="60" w:type="dxa"/></w:tblCellMar>"#;
    let high = r#"<w:trHeight w:val="1000"/>"#;
    let doc = from_word(15, &(table(borders, &[(high, line("a")), ("", line("b"))]) + &line("end")));
    let pages = set(&doc);
    // The line above it, the margins and 50 points.
    assert_eq!((place(&pages, "a").1, place(&pages, "b").1), (57.0, 117.0));
    assert_eq!(place(&pages, "end").1, 142.0);
}

#[test]
fn new_tables_have_whole_pixels() {
    let mut doc = new_doc();
    doc.add_table(&Story::Body, Spot::default(), 3, 1, 300.0);
    let pages = set(&doc);
    let lines: Vec<(f64, f64)> = pages.pages[0].lines().map(|line| (line.y, line.laid.text.height())).collect();
    // Google Docs makes the margins of cells and their lines whole pixels, which would move all below.
    let [(first, text), (second, _), ..] = lines[..] else { panic!("three rows") };
    assert!((second - first - text - 2.0 * 2.25 - 0.75).abs() < 0.01, "{lines:?}");
}

#[test]
fn high_rows_move_to_the_next_page() {
    let rows = |look: &str| table("", &[(look, line("a") + &line("b") + &line("c"))]);
    // A row can go on on the next page, but not if its least height does not fit.
    let pages = set(&from_word(15, &(lines(8) + &rows("") + &line("end"))));
    assert_eq!((place(&pages, "b").0, place(&pages, "c").0), (0, 1));
    let pages = set(&from_word(15, &(lines(8) + &rows(r#"<w:trHeight w:val="1000"/>"#) + &line("end"))));
    assert_eq!(place(&pages, "a"), (1, 50.0));
}

#[test]
fn single_rows_can_have_other_lines() {
    let own = |about: &str| format!(r#"<w:tr>{about}<w:tc><w:p/></w:tc></w:tr>"#);
    let other = r#"<w:tblPrEx><w:tblBorders><w:top w:val="single" w:sz="24" w:color="C81E1E"/></w:tblBorders></w:tblPrEx>"#;
    let blocks = format!(r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>{}{}</w:tbl><w:p/>"#, own(other), own(""));
    let pages = set(&from_word(15, &blocks));
    let edges = pages.pages[0].items.iter().filter(|item| matches!(item, Item::Edge { .. }));
    assert_eq!(edges.count(), 1);
}

#[test]
fn text_flows_around_a_table() {
    let about = r#"<w:tblpPr w:leftFromText="200" w:rightFromText="200" w:vertAnchor="page" w:horzAnchor="page" w:tblpX="1000" w:tblpY="1800"/>"#;
    let blocks = lines(3) + &table(about, &[("", line("in a table"))]) + &lines(3);
    let pages = set(&from_word(15, &blocks));
    let all = places(&pages);
    let find = |text: &str| all.iter().filter(|own| own.0 == text).map(|own| (own.2, own.3)).collect::<Vec<_>>();
    assert_eq!(find("in a table"), [(55.0, 90.0)]);
    // The line at the same height begins next to it, and all others at the usual side.
    assert_eq!(find("line2")[0].1, 90.0);
    let line = pages.pages[0].lines().find(|line| line.laid.paragraph.text() == "line2").unwrap();
    assert_eq!(line.laid.text.caret(0).x.round(), 110.0);
    assert_eq!(find("line0"), [(50.0, 50.0), (50.0, 110.0)]);
}

#[test]
fn a_table_at_a_place_of_its_own_can_be_long() {
    let about = r#"<w:tblpPr w:vertAnchor="text" w:tblpY="800"/>"#;
    let row = |n: usize| ("", line(&format!("row{n}a")) + &line(&format!("row{n}b")));
    let blocks = line("before") + &table(about, &[row(0), row(1), row(2), row(3), row(4)]) + &line("after");
    let pages = set(&from_word(15, &blocks));
    assert_eq!(place(&pages, "row0a"), (0, 110.0));
    assert_eq!((place(&pages, "row2b").0, place(&pages, "row3b")), (0, (1, 50.0)));
    // The text goes on next to the last part.
    assert_eq!(place(&pages, "after"), (1, 50.0));
    // A row that is higher than a page, below another one that comes again on every page.
    let head = ("<w:tblHeader/>", line("head"));
    let high = (r#"<w:trHeight w:val="6000" w:hRule="exact"/>"#, line("high"));
    let pages = set(&from_word(15, &(table(about, &[head, row(0), high, row(1)]) + &line("after"))));
    assert_eq!((place(&pages, "high"), place(&pages, "row1a").0), ((1, 70.0), 2));
}

#[test]
fn a_table_above_its_text_comes_to_an_end() {
    let about = r#"<w:tblpPr w:tblpYSpec="bottom"/>"#;
    let rows: Vec<(&str, String)> = (0..14).map(|n| ("", line(&format!("row{n}")))).collect();
    let pages = set(&from_word(15, &(lines(2) + &table(about, &rows).replace("2000", "6000") + &line("after"))));
    assert!(pages.pages.len() < 6);
    assert_eq!(places(&pages).len(), 17);
}

#[test]
fn tables_stand_next_to_each_other_or_below() {
    let about = |x: usize| format!(r#"<w:tblpPr w:vertAnchor="text" w:horzAnchor="margin" w:tblpX="{x}" w:tblpY="0"/>"#);
    let blocks = table(&about(0), &[("", line("one"))]) + &table("", &[("", line("two"))]) + &line("end");
    let pages = set(&from_word(15, &blocks));
    let all = places(&pages);
    assert_eq!((all[0].2, all[1].2, all[1].3), (55.0, 155.0, 50.0));
    let blocks = table(&about(3000), &[("", line("one"))]) + &table(&about(3500), &[("", line("two"))]) + &line("end");
    assert_eq!(place(&set(&from_word(15, &blocks)), "two").1, 70.0);
}

// ---- Pages ----

#[test]
fn headings_stay_with_their_text() {
    let next = "<w:keepNext/>";
    let pages = set(&from_word(15, &(lines(8) + &with("a", next) + &with("b", next) + &line("c"))));
    assert_eq!((pages.pages.len(), place(&pages, "a")), (2, (1, 50.0)));
    // They do not if there are too many of them for one page.
    let many: String = (0..12).map(|n| with(&format!("next{n}"), next)).collect();
    let pages = set(&from_word(15, &(lines(3) + &many)));
    assert_eq!(place(&pages, "next0"), (0, 110.0));
}

#[test]
fn breaks_take_away_the_space_above() {
    let space = r#"<w:spacing w:before="400" w:line="400" w:lineRule="exact"/>"#;
    let own = |text: &str, look: &str| format!(r#"<w:p><w:pPr>{look}{space}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#);
    let page = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let blocks = own("a", "") + page + &own("b", "") + &own("c", "<w:pageBreakBefore/>");
    let pages = set(&from_word(15, &blocks));
    assert_eq!((place(&pages, "a"), place(&pages, "b"), place(&pages, "c")), ((0, 70.0), (1, 50.0), (2, 50.0)));
    // In older files, the end of the paragraph with the break stands on the next page.
    let line = r#"<w:p><w:pPr><w:spacing w:line="400" w:lineRule="exact"/></w:pPr><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let at = |mode: u32| place(&set(&from_word(mode, &(lines(1) + line + &with("b", "")))), "b");
    assert_eq!((at(12), at(14), at(15)), ((1, 70.0), (1, 50.0), (1, 50.0)));
}

#[test]
fn the_empty_end_of_a_section_needs_no_page() {
    let end = |look: &str| format!("<w:p><w:pPr>{LINE}{look}</w:pPr></w:p>");
    let blocks = lines(10) + &end(SECTION) + &lines(1);
    assert_eq!(set(&from_word(15, &blocks)).pages.len(), 2);
    assert_eq!(set(&from_word(15, &(lines(10) + &end("") + &end(SECTION) + &lines(1)))).pages.len(), 3);
}

#[test]
fn columns_can_end_early() {
    let section = SECTION.replace("</w:sectPr>", r#"<w:cols w:num="2" w:space="400"/></w:sectPr>"#);
    let text = r#"<w:p><w:pPr><w:spacing w:line="400" w:lineRule="exact"/></w:pPr><w:r><w:t>a</w:t><w:br w:type="column"/><w:t>b</w:t></w:r></w:p>"#;
    let mut doc = from_word(15, text);
    let body = doc.body_mut().unwrap();
    body.remove("w:sectPr");
    body.push(build(&section));
    let all = places(&set(&doc));
    assert_eq!((all[0].2, all[1].2, all[1].3, all[1].1), (50.0, 210.0, 50.0, 0));
}

#[test]
fn text_flows_around_what_stands_in_the_footer() {
    let mut doc = from_word(15, &lines(10));
    let footer = table(r#"<w:tblpPr w:vertAnchor="page" w:horzAnchor="margin" w:tblpY="4600"/>"#, &[("", line("wide"))]);
    let footer = footer.replace(r#"<w:gridCol w:w="2000"/>"#, r#"<w:gridCol w:w="6000"/>"#);
    let main = doc.main().to_owned();
    let kind = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
    doc.package.insert_xml("word/footer9.xml", build(&format!("<w:ftr>{footer}<w:p/></w:ftr>")), kind);
    let rel = doc.package.relate(&main, "footer", "word/footer9.xml");
    let section = doc.body_mut().unwrap().child_mut("w:sectPr").unwrap();
    section.children.insert(0, Element::new("w:footerReference").with("w:type", "default").with("r:id", rel).into());
    let pages = set(&doc);
    assert_eq!((place(&pages, "wide"), place(&pages, "line8"), place(&pages, "line9")), ((0, 230.0), (0, 210.0), (1, 50.0)));
}

#[test]
fn pages_can_have_a_color() {
    let mut doc = from_word(15, &lines(1));
    let main = doc.main().to_owned();
    let color = Element::new("w:background").with("w:color", "FFCC99");
    doc.package.xml_mut(&main).unwrap().children.insert(0, color.into());
    assert!(count_colored(&doc) > 100_000);
}

// ---- Lines ----

/// The distance from a line of text to the next one, with a picture between them that is 20 points high.
fn picture_line(mode: u32, share: f64, has_letters: bool) -> f64 {
    let extent = r#"<wp:extent cx="381000" cy="254000"/>"#;
    let shape = r#"<wps:wsp><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="381000" cy="254000"/></a:xfrm><a:prstGeom prst="rect"/></wps:spPr></wps:wsp>"#;
    let picture = format!(r#"<w:r><w:drawing><wp:inline>{extent}<a:graphic><a:graphicData>{shape}</a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#);
    let large = r#"<w:rPr><w:sz w:val="28"/></w:rPr>"#;
    let letters = if has_letters { format!("<w:r>{large}<w:t>x</w:t></w:r>") } else { String::new() };
    let spacing = format!(r#"<w:spacing w:line="{}" w:lineRule="auto"/>"#, share * 240.0);
    let blocks = format!("{}<w:p><w:pPr>{spacing}{large}</w:pPr>{picture}{letters}</w:p>{}", line("above"), line("below"));
    let pages = set(&from_word(mode, &blocks));
    let tops: Vec<f64> = pages.pages[0].lines().map(|line| line.y).collect();
    tops[tops.len() - 1] - tops[0] - 20.0
}

#[test]
fn pictures_do_not_make_the_room_of_wide_lines_wider() {
    let is_near = |a: f64, b: f64| assert!((a - b).abs() < 0.05, "{a} is not {b}");
    // The picture stands on the lower side of its line, and only the letters count for the rest: those
    // of the picture with 10 points, but in older documents the end of the paragraph with 14.
    is_near(picture_line(15, 1.0, false), 20.0);
    let [small, large] = [15, 14].map(|mode| picture_line(mode, 2.0, false) - 20.0);
    is_near(large / small, 1.4);
    is_near(picture_line(15, 1.5, false), 20.0 + small / 2.0);
    // With letters next to it, there is room below them as well.
    let below = picture_line(15, 1.0, true) - 20.0;
    assert!(below > 1.0 && below < large / 3.0, "{below} of {large}");
    is_near(picture_line(15, 2.0, true), 20.0 + below + large);
}

#[test]
fn lines_with_pictures_have_the_room_of_wide_lines() {
    let [one, two] = [1.0, 2.0].map(|share| {
        let mut open = Document::new(new_doc(), None, String::new());
        open.insert("above\n");
        open.add_picture(&common::picture(40, 20));
        open.insert("\nbelow");
        open.select_all();
        open.change_paragraphs(ParagraphChange::LineSpacing(share));
        let line = open.pages().pages[0].lines().next().unwrap().laid.text.height();
        (line, place(open.pages(), "below").1 - place(open.pages(), "above").1)
    });
    // In documents made here, as in Google Docs, both the first line and the picture get it.
    assert!((two.1 - one.1 - 2.0 * (two.0 - one.0)).abs() < 1.5, "{one:?} {two:?}");
}

#[test]
fn tabs_can_be_underlined() {
    let own = |text: &str| {
        let look = r#"<w:rPr><w:color w:val="C81E1E"/><w:u w:val="single"/></w:rPr>"#;
        format!(r#"<w:p><w:pPr><w:tabs><w:tab w:val="right" w:pos="4000"/></w:tabs></w:pPr><w:r>{look}{text}</w:r></w:p>"#)
    };
    let count = |text: &str| count_colored(&from_word(15, &own(text)));
    // Such lines are there to be filled in. Spaces at the end have none.
    assert!(count("<w:tab/>") >= 300);
    assert_eq!(count(r#"<w:t xml:space="preserve">          </w:t>"#), 0);
}

#[test]
fn first_and_last_space_can_be_up_to_word() {
    let own = |text: &str| {
        format!(
            r#"<w:p><w:pPr><w:spacing w:before="280" w:beforeAutospacing="1" w:after="280" w:afterAutospacing="1" w:line="400" w:lineRule="exact"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let pages = set(&from_word(15, &(own("a") + &own("b"))));
    assert_eq!((place(&pages, "a").1, place(&pages, "b").1), (50.0, 84.0));
    let cell = table("", &[("", own("a"))]) + &line("end");
    assert_eq!(place(&set(&from_word(15, &cell)), "end").1, 70.0);
}

#[test]
fn notes_stand_below_a_line() {
    let mut doc = from_word(15, &lines(2));
    let story = doc.add_note(quickdocs::flow::Spot::new(0, 5)).unwrap();
    assert_eq!(doc.text(&Story::Body).chars().filter(|c| *c == '\u{FFFC}').count(), 1);
    let pages = set(&doc);
    assert!(pages.story(&story).is_some());
    let page = &pages.pages[0];
    let edge = page.items.iter().find_map(|item| match item {
        Item::Edge { from, .. } => Some(from.1),
        _ => None,
    });
    let note = page.lines().find(|line| line.story == pages.story(&story)).unwrap();
    assert!(edge.unwrap() < note.y && note.y < page.bottom && edge.unwrap() > 200.0);
}
