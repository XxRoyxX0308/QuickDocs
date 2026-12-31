//! Drives the real window contents with simulated mouse and keyboard, off screen.
//! Set QUICKDOCS_SHOTS to a folder to also save screenshots.

mod common;

use common::{folder, picture, png};
use eframe::egui::{Event, ImeEvent, Key, Modifiers, PointerButton, Pos2, Role, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use quickdocs::app::QuickDocs;
use quickdocs::doc::Story;
use quickdocs::document::Document;
use quickdocs::export::Format;
use quickdocs::lang::Lang;
use quickdocs::store::Store;
use quickdocs::styles::Align;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SIZE: Vec2 = vec2(1360.0, 860.0);
const CTRL: Modifiers = Modifiers::COMMAND;

struct Window {
    harness: Harness<'static, Option<QuickDocs>>,
    dir: PathBuf,
}

impl Window {
    fn open(name: &str) -> Window {
        let dir = folder(name);
        let store_dir = dir.clone();
        let mut harness = Harness::builder().with_size(SIZE).with_render_cursor(false).wgpu().build_ui_state(
            move |ui, app: &mut Option<QuickDocs>| match app {
                Some(app) => app.draw(ui),
                // Fonts take effect on the next frame, so draw nothing on the first one.
                None => *app = Some(QuickDocs::new(ui.ctx(), Some(Store::new(store_dir.clone())))),
            },
            None,
        );
        harness.run_steps(3);
        Window { harness, dir }
    }

    /// A window with a new document in the first design.
    fn with_new(name: &str) -> Window {
        let mut window = Window::open(name);
        window.click("Plain");
        window
    }

    fn app(&mut self) -> &mut QuickDocs {
        self.harness.state_mut().as_mut().unwrap()
    }

    fn document(&mut self) -> &mut Document {
        self.app().document_mut().expect("a document is open")
    }

    fn body(&mut self) -> String {
        self.document().doc.text(&Story::Body)
    }

    fn wait_for(&mut self, what: &str, mut done: impl FnMut(&mut Window) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(start.elapsed() < Duration::from_secs(50), "waited too long: {what}");
            std::thread::sleep(Duration::from_millis(10));
            self.harness.step();
        }
        self.harness.run_steps(2);
    }

    fn settle(&mut self) {
        self.harness.run_steps(2);
        self.wait_for("pictures", |w| w.app().is_idle());
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.run_steps(3);
    }

    fn click(&mut self, name: &str) {
        self.harness.get_by_label(name).click();
        self.harness.run_steps(3);
    }

    /// The same for buttons whose names begin with an icon.
    fn press(&mut self, name: &str) {
        let is_it = |label: String| label == name || label.ends_with(&format!(" {name}"));
        {
            let mut all = self.harness.get_all_by_role(Role::Button);
            let found = all.find(|b| b.accesskit_node().label().is_some_and(is_it));
            found.unwrap_or_else(|| panic!("no button {name}")).click();
        }
        self.harness.run_steps(3);
    }

    /// The first field for a number with this name.
    fn click_field(&mut self, name: &str) {
        {
            let mut all = self.harness.get_all_by_role(Role::SpinButton);
            let found = all.find(|f| f.accesskit_node().label().is_some_and(|label| label == name));
            found.unwrap_or_else(|| panic!("no field {name}")).click();
        }
        self.harness.run_steps(3);
    }

    fn write(&mut self, text: &str) {
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                self.key(Modifiers::NONE, Key::Enter);
            }
            if !line.is_empty() {
                self.harness.event(Event::Text(line.to_owned()));
                self.harness.run_steps(2);
            }
        }
    }

    fn button(&mut self, pos: Pos2, pressed: bool, modifiers: Modifiers) {
        let button = PointerButton::Primary;
        self.harness.event(Event::PointerButton { pos, button, pressed, modifiers });
        self.harness.step();
    }

    /// A place on a page, in points, as a place in the window.
    fn at(&mut self, page: usize, (x, y): (f64, f64)) -> Pos2 {
        let frame = self.app().frame(page).expect("the page is there");
        let width = self.document().pages().pages[page].width;
        frame.min + vec2(x as f32, y as f32) * (frame.width() / width as f32)
    }

    /// The place of the cursor in the window.
    fn cursor(&mut self) -> Pos2 {
        let caret = self.document().caret().expect("there is a cursor");
        self.at(caret.page, (caret.x, caret.top + caret.height / 2.0))
    }

    fn click_pos(&mut self, at: Pos2) {
        // Far enough apart that two clicks in a row are not a double click.
        self.harness.run_steps(30);
        self.harness.hover_at(at);
        self.harness.step();
        self.button(at, true, Modifiers::NONE);
        self.button(at, false, Modifiers::NONE);
        self.harness.run_steps(3);
    }

    fn double_click(&mut self, at: Pos2) {
        // Time goes fast in the tests.
        self.harness.ctx.options_mut(|options| options.input_options.max_double_click_delay = 2.0);
        self.click_pos(at);
        self.button(at, true, Modifiers::NONE);
        self.button(at, false, Modifiers::NONE);
        self.harness.run_steps(3);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.harness.run_steps(30);
        self.harness.hover_at(from);
        self.harness.step();
        self.button(from, true, Modifiers::NONE);
        for share in [0.3, 0.7, 1.0] {
            self.harness.hover_at(from + (to - from) * share);
            self.harness.step();
        }
        self.button(to, false, Modifiers::NONE);
        self.harness.run_steps(3);
    }

    fn shot(&mut self, name: &str) {
        if let Some(dir) = std::env::var_os("QUICKDOCS_SHOTS") {
            self.settle();
            let image = self.harness.render().expect("the window can be drawn");
            image.save(Path::new(&dir).join(name).with_extension("png")).unwrap();
        }
    }
}

#[test]
fn a_letter_is_written() {
    let mut w = Window::open("letter");
    w.settle();
    w.shot("welcome");
    w.click("Plain");
    w.shot("blank");
    w.write("A walk in the hills\nWe left the house early in the morning, when the fog was still low.\nThe way up was longer than we thought.");
    assert_eq!(w.body().lines().count(), 3);
    w.key(CTRL, Key::Home);
    w.press("Style");
    w.click("Heading 1");
    assert_eq!(w.document().look().unwrap().name, "heading 1");
    w.key(CTRL, Key::End);
    w.key(CTRL, Key::B);
    w.write(" Bold");
    let look = w.document().look().unwrap();
    assert!(look.style.bold && look.format.align == Align::Left);
    w.press("Center");
    assert_eq!(w.document().look().unwrap().format.align, Align::Center);
    w.shot("letter");
    w.key(CTRL, Key::Z);
    w.key(CTRL, Key::Z);
    assert!(!w.body().contains("Bold"));
    w.key(CTRL, Key::Y);
    assert!(w.body().ends_with(" Bold"));
}

#[test]
fn chinese_is_typed_with_an_input_method() {
    let mut w = Window::with_new("chinese");
    w.app().set_language(Lang::TraditionalChinese);
    w.harness.run_steps(2);
    let ime = |w: &mut Window, event: ImeEvent| {
        w.harness.event(Event::Ime(event));
        w.harness.run_steps(2);
    };
    let preedit = |text: &str| ImeEvent::Preedit { text: text.to_owned(), active_range_chars: None };
    ime(&mut w, preedit("\u{3110}"));
    ime(&mut w, preedit("\u{4E2D}"));
    assert_eq!(w.body(), "\u{4E2D}");
    assert!(w.document().typing().composing.is_some());
    w.shot("composing");
    ime(&mut w, ImeEvent::Commit("\u{4E2D}\u{6587}".to_owned()));
    assert_eq!(w.body(), "\u{4E2D}\u{6587}");
    assert!(w.document().typing().composing.is_none());
    let text = "\u{958B}\u{6703}\u{901A}\u{77E5}\u{FF1A}\u{4E0B}\u{9031}\u{4E09}\u{4E0B}\u{5348}\u{5169}\u{9EDE}\u{FF0C}\u{8ACB}\u{5E36}\u{8CC7}\u{6599}\u{3002}";
    w.write(&format!("\n{}", text.repeat(6)));
    w.shot("chinese");
}

#[test]
fn text_is_selected_with_the_mouse() {
    let mut w = Window::with_new("mouse");
    w.write("One two three\nFour five six");
    let end = w.cursor();
    w.key(CTRL, Key::Home);
    let start = w.cursor();
    w.drag(start, end);
    assert_eq!(w.document().selected_text(), "One two three\nFour five six");
    w.double_click(start + vec2(4.0, 0.0));
    assert_eq!(w.document().selected_text(), "One");
    w.write("Six");
    assert_eq!(w.body(), "Six two three\nFour five six");
    w.click_pos(pos2(end.x + 200.0, end.y));
    w.write("!");
    assert!(w.body().ends_with("six!"));
}

#[test]
fn a_table_and_a_picture_are_added() {
    let mut w = Window::with_new("things");
    w.write("Before\n");
    w.document().add_table(3, 3);
    w.harness.run_steps(2);
    for text in ["Name", "Price", "Place", "Tea"] {
        w.write(text);
        w.key(Modifiers::NONE, Key::Tab);
    }
    assert_eq!(w.body().lines().nth(4), Some("Tea"));
    w.click("Lines");
    assert_eq!(w.document().table().unwrap().look.as_deref(), Some("QuickDocs Lines"));
    w.click("Colors");
    w.press("Row: Add one after");
    assert_eq!(w.document().table().unwrap().rows, 4);
    // The line between the first two columns follows the mouse.
    let cells: Vec<[f64; 4]> = {
        let page = w.document().pages().pages[0].clone();
        page.items
            .iter()
            .filter_map(|item| match item {
                quickdocs::pages::Item::Cell { area, .. } => Some(*area),
                _ => None,
            })
            .collect()
    };
    let [x, y, width, height] = cells[0];
    let edge = w.at(0, (x + width, y + height / 2.0));
    w.drag(edge, edge + vec2(-60.0, 0.0));
    w.shot("table");
    let new = w.document().pages().pages[0].items.iter().find_map(|item| match item {
        quickdocs::pages::Item::Cell { area, .. } => Some(area[2]),
        _ => None,
    });
    let scale = w.app().frame(0).unwrap().width() as f64 / w.document().pages().pages[0].width;
    assert!((new.unwrap() - (width - 60.0 / scale)).abs() < 1.5);

    w.key(CTRL, Key::End);
    w.document().add_picture(&picture(300, 200));
    w.harness.run_steps(2);
    let cursor = w.cursor();
    w.click_pos(cursor - vec2(40.0, 20.0));
    let picked = w.document().picked().expect("a click selects the picture");
    let [x, y, width, height] = picked.area;
    let corner = w.at(picked.page, (x + width, y + height));
    w.drag(corner, corner + vec2(80.0, 10.0));
    let new = w.document().picked().unwrap().area;
    assert!((new[2] - width - 60.0).abs() < 2.0 && (new[2] / new[3] - 1.5).abs() < 0.01);
    w.shot("picture");
    w.key(Modifiers::NONE, Key::Delete);
    assert!(w.document().picked().is_none());
}

#[test]
fn words_are_found_and_replaced() {
    let mut w = Window::with_new("find");
    w.write("tea and more tea\nTea again");
    w.key(CTRL, Key::H);
    w.write("tea");
    w.harness.run_steps(2);
    w.key(Modifiers::NONE, Key::Enter);
    w.shot("find");
    assert_eq!(w.document().selected_text(), "tea");
    w.press("Next");
    assert_eq!(w.document().typing().cursor.at, 16);
    w.click("Replace with");
    w.write("coffee");
    w.press("Replace all");
    assert_eq!(w.body(), "coffee and more coffee\ncoffee again");
    w.key(Modifiers::NONE, Key::Escape);
    w.key(CTRL, Key::Z);
    assert_eq!(w.body(), "tea and more tea\nTea again");
}

#[test]
fn a_document_is_saved_and_opened() {
    let mut w = Window::with_new("save");
    w.write("Saved text");
    let bytes = w.document().doc.write().unwrap();
    let path = w.dir.join("text.docx");
    std::fs::write(&path, bytes).unwrap();
    w.app().open(path.clone());
    w.wait_for("the file", |w| w.app().document().is_some_and(|d| d.path.is_some()));
    assert_eq!(w.body(), "Saved text");
    assert!(!w.document().is_changed());
    w.key(CTRL, Key::End);
    w.write("!");
    w.harness.run_steps(100);
    w.key(CTRL, Key::S);
    assert!(!w.document().is_changed());
    let again = quickdocs::open::read(&path).ok().unwrap().doc;
    assert_eq!(again.text(&Story::Body), "Saved text!");
    // Closing with changes asks first.
    w.write("?");
    w.key(CTRL, Key::N);
    w.shot("unsaved");
    w.press("Don't save");
    assert!(w.app().document().is_none());
    w.shot("recent");
}

#[test]
fn other_files_are_converted_and_exported() {
    let mut w = Window::open("convert");
    let path = w.dir.join("notes.md");
    std::fs::write(&path, "# Notes\n\n- one\n- two\n\n![A picture](red.png)\n\n| a | b |\n| - | - |\n| 1 | 2 |\n").unwrap();
    std::fs::write(w.dir.join("red.png"), png(120, 60)).unwrap();
    w.app().open(path);
    w.wait_for("the file", |w| w.app().document().is_some());
    w.shot("markdown");
    assert!(w.document().path.is_none());
    for format in Format::ALL {
        let target = w.dir.join(format!("out.{}", format.ending()));
        w.app().export_to(format, target.clone());
        w.wait_for("the export", |w| w.harness.query_by_label("Show in folder").is_some());
        assert!(std::fs::metadata(&target).unwrap().len() > 10);
        w.click("Close");
    }
}

#[test]
fn pages_have_headers_and_numbers() {
    let mut w = Window::with_new("pages");
    w.write("Text on the first page");
    w.key(CTRL, Key::Enter);
    w.write("Text on the second page");
    assert_eq!(w.document().pages().pages.len(), 2);
    w.click("Page");
    w.click("Page numbers");
    assert!(w.document().doc.has_page_numbers());
    w.press("Header");
    w.write("My header");
    w.shot("header");
    assert!(matches!(w.document().typing().story, Story::Margin(_)));
    w.key(Modifiers::NONE, Key::Escape);
    assert_eq!(w.document().typing().story, Story::Body);
    w.click("Sideways");
    let page = w.document().pages().pages[0].clone();
    assert!(page.width > page.height);
    // A double-click goes to the header as well.
    let at = w.at(0, (300.0, 40.0));
    let visible = w.app().frame(0).unwrap().top() > 0.0;
    if visible {
        w.double_click(at);
        assert!(matches!(w.document().typing().story, Story::Margin(_)));
    }
    w.shot("page");
}

#[test]
fn numbers_are_typed_into_fields() {
    let mut w = Window::with_new("fields");
    w.write("Text");
    w.key(CTRL, Key::A);
    w.click_field("Size");
    w.key(CTRL, Key::A);
    w.write("30");
    w.key(Modifiers::NONE, Key::Enter);
    assert_eq!(w.document().look().unwrap().style.size, 30.0);
    // Only looking at a file never changes it.
    w.harness.run_steps(100);
    let doc = w.document().doc.clone();
    w.click("Page");
    w.click("Text");
    w.key(CTRL, Key::Home);
    w.key(CTRL, Key::A);
    w.harness.run_steps(5);
    assert!(w.document().doc == doc);
}
