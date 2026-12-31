//! The headings at the left, to see where one is and to go somewhere else.

use crate::document::Document;
use crate::lang::Text;
use crate::theme;
use eframe::egui::{self, Align, Color32, Label, RichText, ScrollArea, Sense, vec2};

pub const WIDTH: f32 = 214.0;

/// Shows the headings. The current one is that of the page or, on the same page, of the cursor.
pub fn show(ui: &mut egui::Ui, document: &mut Document, page: usize, t: &'static Text) {
    ui.label(RichText::new(t.outline).font(theme::bold(15.0)).color(theme::INK));
    let headings = document.pages().headings.clone();
    if headings.is_empty() {
        ui.add(Label::new(RichText::new(t.outline_hint).color(theme::INK_SOFT)).wrap());
        return;
    }
    let cursor = document.typing().cursor.paragraph;
    let is_near = document.pages().page_of(cursor) == page;
    let is_before = |paragraph: usize| match is_near {
        true => paragraph <= cursor,
        false => document.pages().page_of(paragraph) <= page,
    };
    let current = headings.iter().rposition(|heading| is_before(heading.paragraph));
    let mut chosen = None;
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        for (index, heading) in headings.iter().enumerate() {
            let indent = 12.0 * heading.level.min(5) as f32;
            let width = ui.available_width() - 10.0;
            let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
            let response = theme::named(response, &heading.text);
            let is_current = current == Some(index);
            let fill = match () {
                _ if is_current => theme::SHEET,
                _ if response.hovered() => theme::HOVER,
                _ => Color32::TRANSPARENT,
            };
            ui.painter().rect_filled(rect, 5, fill);
            if is_current {
                let mark = egui::Rect::from_min_size(rect.min + vec2(0.0, 6.0), vec2(3.0, 16.0));
                ui.painter().rect_filled(mark, 1, theme::GREEN);
            }
            let font = if heading.level == 0 { theme::bold(14.0) } else { theme::regular(13.5) };
            let text = RichText::new(&heading.text).font(font).color(theme::INK);
            let inner = egui::Rect::from_min_max(rect.min + vec2(10.0 + indent, 0.0), rect.max - vec2(4.0, 0.0));
            let layout = egui::Layout::left_to_right(Align::Center);
            ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(layout)).add(Label::new(text).truncate());
            if response.clicked() {
                chosen = Some(heading.paragraph);
            }
        }
    });
    if let Some(paragraph) = chosen {
        document.go_to(paragraph);
    }
}
