//! The panel at the right: how the selected text looks, and how the pages do.

use crate::blank::{TABLE_LOOKS, USUAL_LOOKS};
use crate::colors::Color;
use crate::document::{Document, Look, Picked};
use crate::edit::{PageChange, TableChange};
use crate::fonts;
use crate::lang::{Lang, Text};
use crate::styles::{Align, Kind, Script, Spacing, Underline};
use crate::theme::{self, named, toggle};
use crate::typing::{LetterChange, ParagraphChange};
use eframe::egui::{
    self, Button, Color32, DragValue, FontId, PopupCloseBehavior, RichText, ScrollArea, Sense, Stroke, StrokeKind,
    TextEdit, UiBuilder, vec2,
};
use egui_phosphor::regular as icon;
use std::ops::RangeInclusive;

pub const WIDTH: f32 = 292.0;
/// Points in a centimeter.
const CM: f64 = 72.0 / 2.54;
/// The sizes that the buttons next to the size go through.
const SIZES: [f64; 20] = [
    6.0, 7.0, 8.0, 9.0, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 28.0, 32.0, 36.0, 48.0,
    60.0, 72.0,
];
/// Names and sizes of paper in points.
const PAPERS: [(&str, f64, f64); 7] = [
    ("A3", 841.9, 1190.55),
    ("A4", 595.3, 841.9),
    ("A5", 419.55, 595.3),
    ("B4", 728.5, 1031.8),
    ("B5", 515.9, 728.5),
    ("Letter", 612.0, 792.0),
    ("Legal", 612.0, 1008.0),
];
const LABEL: f32 = 92.0;

/// Something that only the window can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Take the look of the text for the next one that is dragged across, or give it up again.
    CopyLook,
    /// Go to the header, or to the footer.
    EnterMargin(bool),
}

#[derive(Default)]
pub struct Inspector {
    shows_page: bool,
    font_filter: String,
    /// The address that is being typed.
    address: String,
    /// Set to open the field for the address.
    pub opens_link: bool,
}

impl Inspector {
    /// The page is the one that somebody looks at.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        document: &mut Document,
        page: usize,
        lang: Lang,
        has_look: bool,
    ) -> Option<Request> {
        let t = lang.text();
        let mut request = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let size = vec2((ui.available_width() - 4.0) / 2.0, 32.0);
            for (is_page, name) in [(false, t.text), (true, t.page)] {
                let is_on = self.shows_page == is_page;
                if ui.add_sized(size, |ui: &mut egui::Ui| toggle(ui, is_on, wide(name, is_on))).clicked() {
                    self.shows_page = is_page;
                }
            }
        });
        ui.add_space(4.0);
        // The shortcut for links also works while the other part is shown.
        self.shows_page &= !self.opens_link;
        ScrollArea::vertical().id_salt(("panel", self.shows_page)).auto_shrink(false).show(ui, |ui| {
            // Room for the scroll bar.
            ui.set_max_width(WIDTH - 38.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            if self.shows_page {
                request = pages(ui, document, page, t);
                return;
            }
            if let Some(picked) = document.picked() {
                picture(ui, document, &picked, t);
            }
            if self.text(ui, document, lang, has_look) {
                request = Some(Request::CopyLook);
            }
            table(ui, document, t);
        });
        self.opens_link = false;
        request
    }

    // ---- Text ----

    /// Returns whether the button for copying the look was clicked.
    fn text(&mut self, ui: &mut egui::Ui, document: &mut Document, lang: Lang, has_look: bool) -> bool {
        let t = lang.text();
        let Some(look) = document.look() else { return false };
        let (style, format) = (&look.style, &look.format);
        let mut copies_look = false;
        looks(ui, document, &look, t);
        // Chinese letters have a font of their own.
        let is_asian = look.is_asian && style.asian.is_some();
        let font = if is_asian { style.asian.clone() } else { style.latin.clone() };
        self.font(ui, document, &font.unwrap_or_default(), lang);

        let palette = palette(document);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let smaller = SIZES.iter().rev().find(|s| **s < style.size - 0.01).copied();
            let larger = SIZES.iter().find(|s| **s > style.size + 0.01).copied();
            let minus = ui.add(Button::new(icon::MINUS).min_size(vec2(30.0, 30.0)));
            if named(minus, t.smaller).clicked() {
                document.change_letters(LetterChange::Size(smaller.unwrap_or((style.size - 1.0).max(1.0))));
            }
            let mut size = style.size;
            let field = number(ui, t.size, 58.0, &mut size, 1.0..=1000.0, 1, |edit| edit.speed(0.2));
            if field.changed() {
                document.change_letters(LetterChange::Size(size));
            }
            let plus = ui.add(Button::new(icon::PLUS).min_size(vec2(30.0, 30.0)));
            if named(plus, t.larger).clicked() {
                document.change_letters(LetterChange::Size(larger.unwrap_or(style.size + 12.0)));
            }
            ui.add_space(8.0);
            let button = ColorButton { icon: icon::TEXT_A_UNDERLINE, name: t.text_color, none: Some(t.usual_color) };
            if let Some(color) = button.show(ui, Some(style.color.unwrap_or(Color::BLACK)), &palette, t) {
                document.change_letters(LetterChange::Color(color));
            }
            let button = ColorButton { icon: icon::HIGHLIGHTER, name: t.highlight, none: Some(t.no_color) };
            if let Some(color) = button.show(ui, style.highlight.or(style.fill), &MARKERS, t) {
                document.change_letters(LetterChange::Highlight(color));
            }
        });

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let has_line = style.underline != Underline::None;
            let script = |script: Script| if style.script == script { Script::Normal } else { script };
            let letters = [
                (icon::TEXT_B, t.bold, "Ctrl+B", style.bold, LetterChange::Bold(!style.bold)),
                (icon::TEXT_ITALIC, t.italic, "Ctrl+I", style.italic, LetterChange::Italic(!style.italic)),
                (icon::TEXT_UNDERLINE, t.underline, "Ctrl+U", has_line, LetterChange::Underline(!has_line)),
                (icon::TEXT_STRIKETHROUGH, t.strike, "", style.strike, LetterChange::Strike(!style.strike)),
                (icon::TEXT_SUPERSCRIPT, t.raised, "", style.script == Script::Raised, LetterChange::Script(script(Script::Raised))),
                (icon::TEXT_SUBSCRIPT, t.lowered, "", style.script == Script::Lowered, LetterChange::Script(script(Script::Lowered))),
            ];
            for (symbol, name, keys, is_on, change) in letters {
                let hint = if keys.is_empty() { name.to_owned() } else { format!("{name}  ({keys})") };
                if theme::named_with(toggle(ui, is_on, symbol), name, &hint).clicked() {
                    document.change_letters(change);
                }
            }
        });

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            self.link(ui, document, style.link.as_deref(), t);
            let brush = toggle(ui, has_look, icon::PAINT_BRUSH);
            copies_look = theme::named_with(brush, t.copy_look, t.copy_look_hint).clicked();
            if named(toggle(ui, false, icon::ERASER), t.plain).clicked() {
                document.change_letters(LetterChange::Plain);
            }
        });
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (symbol, name, keys, align) in [
                (icon::TEXT_ALIGN_LEFT, t.align_left, "Ctrl+L", Align::Left),
                (icon::TEXT_ALIGN_CENTER, t.align_center, "Ctrl+E", Align::Center),
                (icon::TEXT_ALIGN_RIGHT, t.align_right, "Ctrl+R", Align::Right),
                (icon::TEXT_ALIGN_JUSTIFY, t.align_both, "Ctrl+J", Align::Justify),
            ] {
                let button = toggle(ui, format.align == align, symbol);
                if theme::named_with(button, name, &format!("{name}  ({keys})")).clicked() {
                    document.change_paragraphs(ParagraphChange::Align(align));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (symbol, name, has_numbers) in
                [(icon::LIST_BULLETS, t.bullets, false), (icon::LIST_NUMBERS, t.numbers, true)]
            {
                if named(toggle(ui, look.list == Some(has_numbers), symbol), name).clicked() {
                    document.toggle_list(has_numbers);
                }
            }
            for (symbol, name, step) in [(icon::TEXT_OUTDENT, t.indent_less, -1), (icon::TEXT_INDENT, t.indent_more, 1)] {
                let can_go = step > 0 || format.left > 0.0 || format.list.as_ref().is_some_and(|(_, level)| *level > 0);
                let button = ui.add_enabled(can_go, Button::new(symbol).min_size(vec2(30.0, 30.0)));
                if named(button, name).clicked() {
                    document.change_paragraphs(ParagraphChange::Level(step));
                }
            }
            let is_indented = format.first > 0.0 || format.first_letters.is_some_and(|letters| letters > 0.0);
            if named(toggle(ui, is_indented, icon::PARAGRAPH), t.first_line).clicked() {
                document.change_paragraphs(ParagraphChange::FirstLine(!is_indented));
            }
        });
        row(ui, t.line_spacing, |ui| {
            let mut share = match format.line {
                Spacing::Share(share) => share,
                Spacing::AtLeast(points) | Spacing::Exactly(points) => points / (style.size * 1.2).max(1.0),
            };
            if number(ui, t.line_spacing, 84.0, &mut share, 0.5..=5.0, 2, |edit| edit.speed(0.01)).changed() {
                document.change_paragraphs(ParagraphChange::LineSpacing(share));
            }
        });
        for (name, points, change) in [
            (t.space_before, format.before, ParagraphChange::SpaceBefore as fn(f64) -> ParagraphChange),
            (t.space_after, format.after, ParagraphChange::SpaceAfter),
        ] {
            row(ui, name, |ui| {
                let mut points = points;
                let field = number(ui, name, 84.0, &mut points, 0.0..=400.0, 1, |edit| edit.speed(0.2).suffix(" pt"));
                if field.changed() {
                    document.change_paragraphs(change(points));
                }
            });
        }
        copies_look
    }

    /// A button with a field for the address that the letters lead to.
    fn link(&mut self, ui: &mut egui::Ui, document: &mut Document, current: Option<&str>, t: &'static Text) {
        let button = toggle(ui, current.is_some(), icon::LINK);
        let button = theme::named_with(button, t.link, &format!("{}  (Ctrl+K)", t.link));
        if self.opens_link {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&button));
        }
        let is_new = self.opens_link || button.clicked();
        if is_new {
            self.address = current.unwrap_or_default().to_owned();
        }
        let popup = egui::Popup::menu(&button)
            .width(WIDTH - 40.0)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        popup.show(|ui| {
            // Menus leave no room around the words of their buttons.
            ui.spacing_mut().button_padding = vec2(12.0, 5.0);
            let field = TextEdit::singleline(&mut self.address)
                .hint_text(t.address_hint)
                .margin(egui::Margin::symmetric(8, 6))
                .desired_width(f32::INFINITY);
            let field = ui.add(field);
            // The key ends here, as it would go on to the text otherwise.
            let enter = |i: &mut egui::InputState| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            let is_done = field.lost_focus() && ui.input_mut(enter);
            if is_new {
                field.request_focus();
            }
            ui.horizontal(|ui| {
                let has_address = !self.address.trim().is_empty();
                let apply = ui.add_enabled_ui(has_address, |ui| theme::primary_button(ui, t.apply)).inner;
                if has_address && (is_done || apply.clicked()) {
                    document.set_link(Some(&self.address));
                    ui.close();
                }
                if current.is_some() && ui.button(t.remove_link).clicked() {
                    document.set_link(None);
                    ui.close();
                }
            });
        });
    }

    fn font(&mut self, ui: &mut egui::Ui, document: &mut Document, current: &str, lang: Lang) {
        let t = lang.text();
        let is_missing = !current.is_empty() && !fonts::exists(current);
        // Fonts from Taiwan and Hong Kong have a Chinese name as well.
        let shown = |name: &str| match lang {
            Lang::TraditionalChinese => fonts::chinese_names().get(name).cloned().unwrap_or(name.to_owned()),
            Lang::English => name.to_owned(),
        };
        let mut label = RichText::new(shown(current));
        if is_missing {
            label = label.color(theme::ALERT);
        }
        let button = Button::new(label)
            .right_text(icon::CARET_DOWN)
            .truncate()
            .min_size(vec2(ui.available_width(), 32.0));
        let button = theme::named(ui.add(button), t.font);
        let popup = egui::Popup::menu(&button)
            .width(WIDTH - 40.0)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        let was_open = popup.is_open();
        if button.clicked() && !was_open {
            self.font_filter.clear();
        }
        popup.show(|ui| {
            let filter = TextEdit::singleline(&mut self.font_filter)
                .hint_text(format!("{}  {}", icon::MAGNIFYING_GLASS, t.font))
                .desired_width(f32::INFINITY);
            let filter = ui.add(filter);
            if !was_open {
                filter.request_focus();
            }
            let wanted = self.font_filter.to_lowercase();
            let is_it = |name: &&String| {
                let chinese = fonts::chinese_names().get(*name).is_some_and(|own| own.contains(&wanted));
                chinese || name.to_lowercase().contains(&wanted)
            };
            let names: Vec<&String> = fonts::names().iter().filter(is_it).collect();
            let height = ui.spacing().interact_size.y;
            let rows = ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]);
            rows.show_rows(ui, height, names.len(), |ui, range| {
                for name in &names[range] {
                    let shown = shown(name);
                    let label = Button::selectable(*name == current || shown == current, shown.as_str());
                    if ui.add(label.min_size(vec2(ui.available_width(), height))).clicked() {
                        let is_asian = fonts::is_for_asian(name);
                        document.change_letters(LetterChange::Font { name: (*name).clone(), is_asian });
                        ui.close();
                    }
                }
            });
        });
    }
}

/// The name of one of the two parts, in the middle of its button.
fn wide(name: &str, is_on: bool) -> RichText {
    let font = if is_on { theme::bold(14.5) } else { theme::regular(14.5) };
    RichText::new(name).font(font)
}

/// The colors that a highlighter usually has.
const MARKERS: [Color; 6] = [
    Color::rgb(255, 255, 0),
    Color::rgb(0, 255, 0),
    Color::rgb(0, 255, 255),
    Color::rgb(255, 0, 255),
    Color::rgb(255, 178, 102),
    Color::rgb(192, 192, 192),
];

/// The colors that the document has names for: black and white first, and then the bright ones.
fn palette(document: &Document) -> Vec<Color> {
    let palette = &document.pages().looks.theme.palette;
    let names = ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6"];
    names.iter().filter_map(|name| palette.named(name)).collect()
}

/// The choice of looks for the paragraph, each shown as it looks.
fn looks(ui: &mut egui::Ui, document: &mut Document, current: &Look, t: &'static Text) {
    let button = Button::new(RichText::new(t.look_name(&current.name)).font(theme::bold(14.5)))
        .right_text(icon::CARET_DOWN)
        .truncate()
        .min_size(vec2(ui.available_width(), 34.0));
    let mut chosen = None;
    egui::Popup::menu(&named(ui.add(button), t.look)).width(WIDTH - 40.0).show(|ui| {
        let looks = document.pages().looks.clone();
        let is_usual = |name: &str| USUAL_LOOKS.iter().any(|(known, _)| known.eq_ignore_ascii_case(name));
        let mut names: Vec<String> = USUAL_LOOKS.iter().map(|(name, _)| (*name).to_owned()).collect();
        let own = looks.all().iter().filter(|look| look.kind == Kind::Paragraph && look.is_offered && !is_usual(&look.name));
        names.extend(own.map(|look| look.name.clone()));
        ScrollArea::vertical().max_height(430.0).auto_shrink([false, true]).show(ui, |ui| {
            for name in names {
                // What the file does not have yet looks like in new documents.
                let known = looks.named(&name, Kind::Paragraph).map(|look| looks.of(Some(&look.id), &[]).0);
                let (size, is_bold) = match &known {
                    Some(style) => (style.size as f32, style.bold),
                    None => (if name.starts_with("heading") || name == "Title" { 18.0 } else { 12.0 }, name.starts_with("heading")),
                };
                let size = (size * 1.15).clamp(12.0, 24.0);
                let font = if is_bold { theme::bold(size) } else { FontId::proportional(size) };
                let mut text = RichText::new(t.look_name(&name)).font(font);
                if let Some(color) = known.as_ref().and_then(|style| style.color).filter(|color| !color.is_light()) {
                    text = text.color(to_screen(color));
                }
                if known.as_ref().is_some_and(|style| style.italic) {
                    text = text.italics();
                }
                let is_current = name.eq_ignore_ascii_case(&current.name);
                let button = Button::selectable(is_current, text).truncate().min_size(vec2(ui.available_width(), size + 14.0));
                if ui.add(button).clicked() {
                    chosen = Some(name);
                    ui.close();
                }
            }
        });
    });
    if let Some(name) = chosen {
        document.set_look(&name);
    }
}

// ---- Building blocks ----

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::bold(15.0)).color(theme::INK));
}

fn soft(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(theme::INK_SOFT)).wrap());
}

/// The space between two parts of the panel.
fn gap(ui: &mut egui::Ui) {
    ui.add_space(6.0);
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, theme::LINE));
    ui.add_space(6.0);
}

/// A label at the left, and what belongs to it at the right.
fn row<T>(ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut egui::Ui) -> T) -> T {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (rect, _) = ui.allocate_exact_size(vec2(LABEL, 30.0), Sense::hover());
        let mut label = ui.new_child(
            UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        label.add(egui::Label::new(RichText::new(name).color(theme::INK_SOFT)).truncate());
        add(ui)
    })
    .inner
}

/// A field for a number. What the file says stays as it is until somebody changes it, even if it is
/// more or less than this program offers.
fn number(
    ui: &mut egui::Ui,
    name: &str,
    width: f32,
    value: &mut f64,
    range: RangeInclusive<f64>,
    decimals: usize,
    set_up: impl for<'a> FnOnce(DragValue<'a>) -> DragValue<'a>,
) -> egui::Response {
    let parts = 10f64.powi(decimals as i32);
    let mut shown = (*value * parts).round() / parts;
    let range = range.start().min(shown)..=range.end().max(shown);
    let edit = set_up(DragValue::new(&mut shown).range(range).max_decimals(decimals));
    let response = ui.add_sized(vec2(width, 30.0), edit);
    if response.changed() {
        *value = shown;
    }
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
    response.on_hover_text(name)
}

fn to_screen(color: Color) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r, color.g, color.b, (color.a * 255.0).round() as u8)
}

/// A button that shows a color, and opens a choice of colors.
struct ColorButton {
    icon: &'static str,
    name: &'static str,
    /// The name for no color of its own, if that is possible.
    none: Option<&'static str>,
}

impl ColorButton {
    /// Returns the new color if there is one, which can also be no color.
    fn show(
        &self,
        ui: &mut egui::Ui,
        current: Option<Color>,
        palette: &[Color],
        t: &'static Text,
    ) -> Option<Option<Color>> {
        let size = vec2(if self.icon.is_empty() { 58.0 } else { 38.0 }, 30.0);
        let button = named(ui.add(Button::new("").min_size(size)), self.name);
        let area = button.rect.shrink(6.0);
        let painter = ui.painter();
        // With an icon, the color is a bar below it.
        let swatch = if self.icon.is_empty() { area } else { area.with_min_y(area.bottom() - 4.0) };
        match current {
            Some(color) => {
                painter.rect_filled(swatch, 2, to_screen(Color { a: 1.0, ..color }));
            }
            None => {
                painter.rect_filled(swatch, 2, Color32::WHITE);
                if self.icon.is_empty() {
                    let line = [area.left_bottom(), area.right_top()];
                    painter.line_segment(line, Stroke::new(1.5, theme::GREEN));
                }
            }
        }
        painter.rect_stroke(swatch, 2, Stroke::new(1.0, theme::LINE), StrokeKind::Middle);
        if !self.icon.is_empty() {
            let at = area.center_top() + vec2(0.0, 5.0);
            painter.text(at, egui::Align2::CENTER_CENTER, self.icon, theme::regular(15.0), theme::INK);
        }
        let mut chosen = None;
        egui::Popup::menu(&button).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            chosen = choice(ui, current, palette, self.none, t);
        });
        chosen
    }
}

fn choice(
    ui: &mut egui::Ui,
    current: Option<Color>,
    palette: &[Color],
    none: Option<&'static str>,
    t: &'static Text,
) -> Option<Option<Color>> {
    let mut chosen = None;
    ui.set_width(252.0);
    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
    if let Some(name) = none
        && ui.add(Button::new(name).min_size(vec2(252.0, 28.0))).clicked()
    {
        chosen = Some(None);
        ui.close();
    }
    ui.label(RichText::new(t.design_colors).small().color(theme::INK_SOFT));
    let white = |color: Color, share| color.mix(Color::WHITE, share);
    let black = |color: Color, share| color.mix(Color::BLACK, share);
    let shades: [&dyn Fn(Color) -> Color; 4] =
        [&|c| c, &|c| white(c, 0.65), &|c| white(c, 0.35), &|c| black(c, 0.3)];
    for shade in shades {
        ui.horizontal(|ui| {
            for color in palette {
                let color = Color { a: 1.0, ..shade(*color) };
                let (rect, response) = ui.allocate_exact_size(vec2(21.0, 21.0), Sense::click());
                let name = format!("#{}", color.hex());
                let response = named(response, &name);
                let is_current = current.is_some_and(|c| c.hex() == color.hex());
                let edge = if is_current || response.hovered() {
                    Stroke::new(2.0, theme::GREEN)
                } else {
                    Stroke::new(1.0, theme::LINE)
                };
                ui.painter().rect(rect, 3, to_screen(color), edge, StrokeKind::Inside);
                if response.clicked() {
                    chosen = Some(Some(color));
                    ui.close();
                }
            }
        });
    }
    ui.add_space(4.0);
    ui.label(RichText::new(t.other_colors).small().color(theme::INK_SOFT));
    ui.spacing_mut().slider_width = 250.0;
    let mut color = to_screen(current.unwrap_or(Color::WHITE)).to_opaque();
    if egui::color_picker::color_picker_color32(ui, &mut color, egui::color_picker::Alpha::Opaque) {
        chosen = Some(Some(Color::rgb(color.r(), color.g(), color.b())));
    }
    chosen
}

// ---- Pictures ----

fn picture(ui: &mut egui::Ui, document: &mut Document, picked: &Picked, t: &'static Text) {
    heading(ui, t.picture);
    let [_, _, w, h] = picked.area;
    for (name, side, other) in [(t.width, w, h), (t.height, h, w)] {
        row(ui, name, |ui| {
            let mut cm = side / CM;
            let field = number(ui, name, 84.0, &mut cm, 0.1..=100.0, 2, |edit| edit.speed(0.05).suffix(" cm"));
            if field.changed() && side > 0.0 {
                // The other side follows, so that the picture keeps its shape.
                let (new, follows) = (cm * CM, other * cm * CM / side);
                let (w, h) = if name == t.width { (new, follows) } else { (follows, new) };
                document.resize(w, h);
            }
        });
    }
    ui.label(RichText::new(t.description).color(theme::INK_SOFT));
    let mut text = picked.drawing.description.clone();
    let edit = TextEdit::multiline(&mut text)
        .hint_text(t.description_hint)
        .desired_rows(2)
        .desired_width(f32::INFINITY);
    if ui.add(edit).changed() {
        document.describe(&text);
    }
    gap(ui);
}

// ---- Tables ----

fn table(ui: &mut egui::Ui, document: &mut Document, t: &'static Text) {
    let Some(table) = document.table() else { return };
    gap(ui);
    heading(ui, t.table);
    row(ui, t.table_look, |ui| {
        for (index, name) in TABLE_LOOKS.into_iter().enumerate() {
            let is_on = table.look.as_deref().is_some_and(|look| look.eq_ignore_ascii_case(name));
            let button = named(toggle(ui, is_on, "        "), t.table_looks[index]);
            paint_table(ui.painter(), button.rect.shrink2(vec2(9.0, 7.0)), index);
            if button.clicked() {
                document.set_table_look(name);
            }
        }
    });
    let rows = [TableChange::AddRow(false), TableChange::AddRow(true), TableChange::RemoveRow];
    let columns = [TableChange::AddColumn(false), TableChange::AddColumn(true), TableChange::RemoveColumn];
    for (name, symbols, changes, can_delete) in [
        (t.row, [icon::ROWS_PLUS_TOP, icon::ROWS_PLUS_BOTTOM], rows, table.rows > 1),
        (t.column, [icon::COLUMNS_PLUS_LEFT, icon::COLUMNS_PLUS_RIGHT], columns, table.columns > 1),
    ] {
        row(ui, name, |ui| {
            let hints = [t.add_before, t.add_after, t.delete];
            for (index, symbol) in symbols.into_iter().chain([icon::TRASH]).enumerate() {
                let button = Button::new(symbol).min_size(vec2(36.0, 30.0));
                let button = ui.add_enabled(index < 2 || can_delete, button);
                if theme::named_with(button, &format!("{name}: {}", hints[index]), hints[index]).clicked() {
                    document.change_table(changes[index]);
                }
            }
        });
    }
    row(ui, t.cell_color, |ui| {
        let button = ColorButton { icon: "", name: t.cell_color, none: Some(t.no_color) };
        if let Some(color) = button.show(ui, table.fill, &palette(document), t) {
            document.set_cell_fill(color);
        }
    });
    if ui.button(format!("{}  {}", icon::TRASH, t.delete_table)).clicked() {
        document.change_table(TableChange::Remove);
    }
}

/// A small table in one of the looks.
fn paint_table(painter: &egui::Painter, area: egui::Rect, look: usize) {
    let line = Stroke::new(1.0, theme::INK_SOFT);
    let height = area.height() / 3.0;
    if look == 2 {
        painter.rect_filled(area.with_max_y(area.top() + height), 0, theme::GREEN);
        painter.rect_filled(area.with_min_y(area.bottom() - height), 0, theme::PRESSED);
    }
    for index in 0..=3 {
        let y = area.top() + height * index as f32;
        if look < 2 || index % 3 == 0 {
            painter.hline(area.x_range(), y, line);
        }
        if look == 0 {
            painter.vline(area.left() + area.width() / 3.0 * index as f32, area.y_range(), line);
        }
    }
}

// ---- Pages ----

fn pages(ui: &mut egui::Ui, document: &mut Document, page: usize, t: &'static Text) -> Option<Request> {
    let section = document.section_of(page)?.clone();
    let mut request = None;
    let is_turned = section.width > section.height;
    let (short, long) = (section.width.min(section.height), section.width.max(section.height));
    row(ui, t.paper, |ui| {
        let is_it = |(_, w, h): &&(&str, f64, f64)| (w - short).abs() < 2.0 && (h - long).abs() < 2.0;
        let name = match PAPERS.iter().find(is_it) {
            Some((name, ..)) => (*name).to_owned(),
            None => format!("{:.1} \u{D7} {:.1} cm", section.width / CM, section.height / CM),
        };
        let button = Button::new(name).right_text(icon::CARET_DOWN).truncate().min_size(vec2(ui.available_width(), 30.0));
        egui::Popup::menu(&named(ui.add(button), t.paper)).show(|ui| {
            for paper in &PAPERS {
                let size = format!("{:.1} \u{D7} {:.1} cm", paper.1 / CM, paper.2 / CM);
                let button = Button::selectable(is_it(&paper), paper.0).right_text(RichText::new(size).color(theme::INK_SOFT));
                if ui.add(button.min_size(vec2(190.0, 28.0))).clicked() {
                    document.change_pages(PageChange::Paper(paper.1, paper.2));
                    ui.close();
                }
            }
        });
    });
    row(ui, t.direction, |ui| {
        for (turned, name) in [(false, t.upright), (true, t.lying)] {
            let button = named(toggle(ui, is_turned == turned, "      "), name);
            let size = if turned { vec2(17.0, 12.0) } else { vec2(12.0, 17.0) };
            let sheet = egui::Rect::from_center_size(button.rect.center(), size);
            ui.painter().rect(sheet, 1, Color32::WHITE, Stroke::new(1.5, theme::INK), StrokeKind::Inside);
            if button.clicked() && is_turned != turned {
                document.change_pages(PageChange::Turned(turned));
            }
        }
    });
    row(ui, t.margins, |ui| {
        let mut cm = section.left / CM;
        let field = number(ui, t.margins, 84.0, &mut cm, 0.0..=10.0, 2, |edit| edit.speed(0.02).suffix(" cm"));
        if field.changed() {
            document.change_margins(cm * CM);
        }
    });
    row(ui, t.columns, |ui| {
        for count in 1..=3 {
            let button = named(toggle(ui, section.columns.len() == count, "      "), &format!("{}: {count}", t.columns));
            let area = egui::Rect::from_center_size(button.rect.center(), vec2(18.0, 16.0));
            let width = (area.width() - 2.5 * (count - 1) as f32) / count as f32;
            for column in 0..count {
                let left = area.left() + (width + 2.5) * column as f32;
                for line in 0..4 {
                    let y = area.top() + 2.0 + 4.0 * line as f32;
                    ui.painter().hline(left..=left + width, y, Stroke::new(1.5, theme::INK));
                }
            }
            if button.clicked() {
                document.change_pages(PageChange::Columns(count));
            }
        }
    });
    gap(ui);
    let mut has_numbers = document.doc.has_page_numbers();
    if ui.checkbox(&mut has_numbers, t.page_numbers).changed() {
        document.set_page_numbers(has_numbers);
    }
    ui.horizontal(|ui| {
        for (is_footer, symbol, name) in [(false, icon::ALIGN_TOP, t.header), (true, icon::ALIGN_BOTTOM, t.footer)] {
            if ui.add(Button::new(format!("{symbol}  {name}")).min_size(vec2(0.0, 30.0))).clicked() {
                request = Some(Request::EnterMargin(is_footer));
            }
        }
    });
    soft(ui, t.margin_hint);
    request
}
