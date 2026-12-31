//! The bar for finding and replacing words.

use crate::document::{Document, Found};
use crate::lang::Text;
use crate::theme::{self, named, toggle};
use eframe::egui::{self, Align2, Button, Color32, Key, Modifiers, RichText, TextEdit, vec2};
use egui_phosphor::regular as icon;

#[derive(Default)]
pub struct Finder {
    is_open: bool,
    /// Also has a field for other words.
    replaces: bool,
    words: String,
    new_words: String,
    is_exact: bool,
    found: Vec<Found>,
    current: Option<usize>,
    /// What the places were found for: the version of the text, the words, and upper and lower case.
    key: (u64, String, bool),
    wants_focus: bool,
}

impl Finder {
    /// Opens the bar, with what is selected as the words to find.
    pub fn open(&mut self, document: &Document, replaces: bool) {
        let selected = document.selected_text();
        if !selected.trim().is_empty() && !selected.contains('\n') && selected.chars().count() < 80 {
            self.words = selected;
        }
        (self.is_open, self.replaces, self.wants_focus) = (true, replaces, true);
        self.key = Default::default();
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.found.clear();
        self.current = None;
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// The found places on a page. The one that is selected comes with `true`.
    pub fn areas(&self, document: &Document, page: usize) -> Vec<(bool, [f64; 4])> {
        if !self.is_open || self.found.is_empty() {
            return Vec::new();
        }
        // Most places are on other pages.
        let paragraphs = document.pages().pages.get(page).map(|page| {
            let own = page.lines().filter(|line| line.story == Some(0)).map(|line| line.paragraph);
            own.fold((usize::MAX, 0), |(low, high), index| (low.min(index), high.max(index)))
        });
        let (first, last) = paragraphs.unwrap_or_default();
        let is_near = |found: &Found| {
            found.story != crate::doc::Story::Body || (first..=last).contains(&found.from.paragraph)
        };
        let near = self.found.iter().enumerate().filter(|(_, found)| is_near(found));
        near.flat_map(|(index, found)| {
            let areas = document.areas(page, &found.story, found.from, found.to);
            areas.into_iter().map(move |area| (Some(index) == self.current, area))
        })
        .collect()
    }

    /// Looks for the words again if they or the text have changed.
    fn update(&mut self, document: &Document) {
        let key = (document.version(), self.words.clone(), self.is_exact);
        if self.key == key {
            return;
        }
        let is_new = self.key.1 != key.1 || self.key.2 != key.2;
        self.found = document.find(&self.words, self.is_exact);
        self.key = key;
        if is_new {
            self.current = None;
        }
        self.current = self.current.filter(|index| *index < self.found.len());
    }

    /// Goes to the next place, or the one before. The first one is the closest to the cursor.
    pub fn go(&mut self, document: &mut Document, is_back: bool) {
        self.update(document);
        if self.found.is_empty() {
            return;
        }
        let (from, to) = document.typing().range();
        let count = self.found.len();
        let next = match is_back {
            false => self.found.iter().position(|found| found.from >= to || found.from == from && !document.typing().is_selecting()),
            true => self.found.iter().rposition(|found| found.from < from),
        };
        let index = next.unwrap_or(if is_back { count - 1 } else { 0 });
        self.current = Some(index);
        document.select(&self.found[index]);
    }

    /// Returns a message if there is something to say.
    pub fn show(&mut self, ui: &egui::Ui, area: egui::Rect, document: &mut Document, t: &'static Text) -> Option<String> {
        if !self.is_open {
            return None;
        }
        self.update(document);
        let mut message = None;
        let place = area.right_top() + vec2(-22.0, 10.0);
        let window = egui::Area::new(egui::Id::unique("find")).order(egui::Order::Middle).pivot(Align2::RIGHT_TOP).fixed_pos(place);
        window.show(ui.ctx(), |ui| {
            let frame = egui::Frame::new()
                .fill(theme::SHEET)
                .stroke(egui::Stroke::new(1.0, theme::LINE))
                .corner_radius(8)
                .inner_margin(8)
                .shadow(egui::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(35) });
            frame.show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 6.0);
                message = self.rows(ui, document, t);
            });
        });
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.close();
        }
        message
    }

    fn rows(&mut self, ui: &mut egui::Ui, document: &mut Document, t: &'static Text) -> Option<String> {
        let mut message = None;
        let icon_button = |ui: &mut egui::Ui, symbol: &str, name: &str| {
            named(ui.add(Button::new(RichText::new(symbol).size(15.0)).min_size(vec2(30.0, 30.0))), name).clicked()
        };
        ui.horizontal(|ui| {
            let field = TextEdit::singleline(&mut self.words)
                .hint_text(format!("{}  {}", icon::MAGNIFYING_GLASS, t.find))
                .margin(egui::Margin::symmetric(8, 6))
                .desired_width(210.0);
            let field = ui.add(field);
            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, t.find));
            if std::mem::take(&mut self.wants_focus) {
                field.request_focus();
            }
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            if field.lost_focus() && enter {
                self.go(document, ui.input(|i| i.modifiers.shift));
                field.request_focus();
            }
            let count = match (self.words.is_empty(), self.found.len(), self.current) {
                (true, ..) => String::new(),
                (_, 0, _) => t.nothing_found.to_owned(),
                (_, count, Some(index)) => format!("{} / {count}", index + 1),
                (_, count, None) => count.to_string(),
            };
            let size = vec2(76.0, 30.0);
            ui.add_sized(size, egui::Label::new(RichText::new(count).color(theme::INK_SOFT)));
            if theme::named(toggle(ui, self.is_exact, icon::TEXT_AA), t.match_case).clicked() {
                self.is_exact ^= true;
            }
            if icon_button(ui, icon::CARET_UP, t.previous) {
                self.go(document, true);
            }
            if icon_button(ui, icon::CARET_DOWN, t.next) {
                self.go(document, false);
            }
            if icon_button(ui, icon::X, t.close) {
                self.close();
            }
        });
        if !self.replaces || !self.is_open {
            return message;
        }
        ui.horizontal(|ui| {
            let field = TextEdit::singleline(&mut self.new_words)
                .hint_text(t.replace_with)
                .margin(egui::Margin::symmetric(8, 6))
                .desired_width(210.0);
            let field = ui.add(field);
            field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, t.replace_with));
            let has_any = !self.found.is_empty();
            if ui.add_enabled(has_any, Button::new(t.replace).min_size(vec2(0.0, 30.0))).clicked() {
                match self.current {
                    Some(index) => {
                        document.replace(&[self.found[index].clone()], &self.new_words);
                        self.go(document, false);
                    }
                    None => self.go(document, false),
                }
            }
            if ui.add_enabled(has_any, Button::new(t.replace_all).min_size(vec2(0.0, 30.0))).clicked() {
                message = Some(t.replaced.replace("{count}", &self.found.len().to_string()));
                document.replace(&self.found, &self.new_words);
                self.current = None;
            }
        });
        message
    }
}
