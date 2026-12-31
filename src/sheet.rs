//! The pages in the middle of the window, with the cursor in them.

use crate::canvas::{LinkPlace, Links};
use crate::document::{Document, Picked};
use crate::doc::Story;
use crate::edit::TableChange;
use crate::find::Finder;
use crate::lang::Text;
use crate::pages::Page;
use crate::pictures::{Pictures, Place};
use crate::render;
use crate::styles::Style;
use crate::text::Step;
use crate::theme;
use crate::typing::LetterChange;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Event, ImeEvent, Key, Modifiers, OpenUrl, PointerButton, Pos2, Rect,
    ScrollArea, Sense, Stroke, StrokeKind, Vec2, pos2, vec2,
};
use egui_phosphor::regular as icon;
use std::ops::RangeInclusive;
use std::sync::Arc;

/// Pixels in a point when paper has its real size on the screen.
const REAL: f32 = 96.0 / 72.0;
/// The space between two pages, and around them.
const GAP: f32 = 20.0;
/// How close the mouse has to be to something, in pixels.
const REACH: f32 = 6.0;
/// While keys follow each other this fast, in seconds, they are one undo step.
const BURST: f64 = 1.2;
/// The places of the handles around a picture.
const HANDLES: [(i8, i8); 8] = [(-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0)];

type Point = (f64, f64);

/// What only the window can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Cut,
    Copy,
    Paste,
}

/// What is under the mouse.
#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Nothing,
    Text,
    Picture(Box<Picked>),
    Handle((i8, i8)),
    /// The line between two columns of a table: a paragraph in it, and the number of the line.
    Column((usize, usize)),
}

/// What the mouse does while its button is down.
enum Drag {
    Text,
    Size { from: Point, handle: (i8, i8), area: [f64; 4] },
    Column { edge: (usize, usize), from: f64 },
    /// A picture goes to another place in the text. It begins to move after a short way.
    Move { from: Pos2, is_moving: bool },
}

pub struct Sheet {
    /// As a share of the real size. `None` for the real size, or less if the window is narrow.
    zoom: Option<f32>,
    /// Pixels per point.
    scale: f32,
    /// Where the pages are on the screen, or would be if they were not out of sight.
    frames: Vec<Rect>,
    area: Rect,
    offset: Vec2,
    /// A point of a page that stays where it is on the screen while the size changes.
    anchor: Option<(usize, Point, Pos2)>,
    drag: Option<Drag>,
    hot: Hit,
    /// The look for the next text that is dragged across.
    pub brush: Option<Box<Style>>,
    /// The links of a page, and the one under the mouse with its page.
    links: Option<(Arc<Page>, Links)>,
    link: Option<(usize, LinkPlace)>,
    last_key: f64,
    /// When the cursor has moved. It blinks after that.
    since: f64,
}

impl Default for Sheet {
    fn default() -> Sheet {
        Sheet {
            zoom: None,
            scale: REAL,
            frames: Vec::new(),
            area: Rect::NOTHING,
            offset: Vec2::ZERO,
            anchor: None,
            drag: None,
            hot: Hit::Nothing,
            brush: None,
            links: None,
            link: None,
            last_key: f64::MIN,
            since: 0.0,
        }
    }
}

impl Sheet {
    /// True shortly after a key that changed something, while more may come.
    pub fn is_in_burst(&self, now: f64) -> bool {
        now - self.last_key < BURST
    }

    /// In percent of the real size.
    pub fn percent(&self) -> i32 {
        (self.scale / REAL * 100.0).round() as i32
    }

    pub fn is_usual(&self) -> bool {
        self.zoom.is_none()
    }

    pub fn show_usual(&mut self) {
        self.keep(self.area.center());
        self.zoom = None;
    }

    /// Zooms around the middle.
    pub fn zoom_by(&mut self, factor: f32) {
        self.zoom_at(self.area.center(), factor);
    }

    fn zoom_at(&mut self, at: Pos2, factor: f32) {
        self.keep(at);
        self.zoom = Some((self.scale / REAL * factor).clamp(0.25, 5.0));
    }

    fn keep(&mut self, at: Pos2) {
        self.anchor = self.to_page(at).map(|(page, point)| (page, point, at));
    }

    /// Where a page is on the screen.
    pub fn frame(&self, page: usize) -> Option<Rect> {
        self.frames.get(page).copied()
    }

    /// The page in the middle of the screen.
    pub fn page(&self) -> usize {
        let middle = self.area.center().y;
        self.frames.iter().position(|frame| frame.bottom() + GAP / 2.0 >= middle).unwrap_or(self.frames.len().max(1) - 1)
    }

    /// The closest page to a place on the screen, and the point on it.
    pub fn to_page(&self, at: Pos2) -> Option<(usize, Point)> {
        let index = self.frames.partition_point(|frame| frame.bottom() + GAP / 2.0 < at.y);
        let index = index.min(self.frames.len().checked_sub(1)?);
        let v = (at - self.frames[index].min) / self.scale;
        Some((index, (v.x as f64, v.y as f64)))
    }

    fn to_screen(&self, page: usize, (x, y): Point) -> Pos2 {
        let corner = self.frames.get(page).map_or(Pos2::ZERO, |frame| frame.min);
        corner + vec2(x as f32, y as f32) * self.scale
    }

    fn area_on_screen(&self, page: usize, [x, y, w, h]: [f64; 4]) -> Rect {
        Rect::from_min_max(self.to_screen(page, (x, y)), self.to_screen(page, (x + w, y + h)))
    }

    /// Finds the size and the places of all pages, seen from the top left corner of all of them.
    fn arrange(&mut self, area: Rect, document: &Document) -> (Vec<Rect>, Vec2) {
        let pages = &document.pages().pages;
        let widest = pages.iter().map(|page| page.width).fold(1.0, f64::max) as f32;
        let room = (area.width() - 2.0 * GAP - 8.0).max(60.0);
        self.scale = REAL * self.zoom.unwrap_or((room / widest / REAL).clamp(0.25, 1.0));
        let width = (widest * self.scale + 2.0 * GAP).max(area.width());
        let mut y = GAP;
        let frame = |page: &Arc<Page>| {
            let size = vec2(page.width as f32, page.height as f32) * self.scale;
            let frame = Rect::from_min_size(pos2(((width - size.x) / 2.0).round(), y), size);
            y = (frame.bottom() + GAP).round();
            frame
        };
        let frames = pages.iter().map(frame).collect();
        (frames, vec2(width, y))
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        document: &mut Document,
        pictures: &mut Pictures,
        finder: &Finder,
        t: &'static Text,
        is_active: bool,
    ) -> Vec<Action> {
        let area = ui.max_rect();
        self.area = area;
        let id = egui::Id::unique("sheet");
        let is_popup = egui::Popup::is_any_open(ui.ctx());
        if is_active && !is_popup {
            // Keys belong to the text, unless something else has asked for them.
            let is_pressed = ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|at| area.contains(at)));
            if ui.memory(|m| m.focused().is_none()) || is_pressed && ui.rect_contains_pointer(area) {
                ui.memory_mut(|m| m.request_focus(id));
            }
            let filter = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
            if ui.memory(|m| m.has_focus(id)) {
                self.keys(ui, document);
            }
            if let Some(at) = ui.input(|i| i.pointer.hover_pos()).filter(|_| ui.rect_contains_pointer(area)) {
                let zoom = ui.input(|i| i.zoom_delta());
                if zoom != 1.0 {
                    self.zoom_at(at, zoom);
                }
            }
        }

        let (frames, size) = self.arrange(area, document);
        let mut offset = None;
        if let Some((page, point, at)) = self.anchor.take()
            && let Some(frame) = frames.get(page)
        {
            let place = frame.min + vec2(point.0 as f32, point.1 as f32) * self.scale;
            offset = Some(place - pos2(0.0, 0.0) - (at - area.min));
        }
        if document.take_moved() {
            self.since = ui.input(|i| i.time);
            offset = self.towards_cursor(document, &frames, area.size(), offset).or(offset);
        }
        if let Some(wanted) = &mut offset {
            *wanted = wanted.clamp(Vec2::ZERO, (size - area.size()).max(Vec2::ZERO));
        }

        let source = egui::scroll_area::ScrollSource { drag: egui::scroll_area::DragScroll::Never, ..Default::default() };
        let mut scroll = ScrollArea::both().id_salt("pages").auto_shrink(false).scroll_source(source).animated(false);
        if let Some(offset) = offset {
            scroll = scroll.scroll_offset(offset);
        }
        let mut actions = Vec::new();
        let output = scroll.show_viewport(ui, |ui, _| {
            ui.set_min_size(size);
            let corner = ui.min_rect().min;
            self.frames = frames.iter().map(|frame| frame.translate(corner.to_vec2())).collect();
            let response = ui.interact(area, id, Sense::click_and_drag());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Canvas, true, t.documents));
            if is_active {
                self.mouse(ui, &response, document);
            } else {
                self.hot = Hit::Nothing;
            }
            if !is_active || is_popup {
                self.link = None;
            }
            self.paint(ui, document, pictures, finder, t);
            self.paint_link(ui, t);
            if is_active && (response.contains_pointer() || self.drag.is_some()) {
                self.paint_brush(ui);
            }
            if is_active && ui.memory(|m| m.has_focus(id)) {
                self.tell_input_method(ui, document);
            }
            if is_active {
                context_menu(&response, document, t, &mut actions);
            }
        });
        self.offset = output.state.clamped_offset();
        actions
    }

    /// How far to scroll so that the cursor can be seen. `None` if it can be seen already.
    fn towards_cursor(&self, document: &Document, frames: &[Rect], room: Vec2, offset: Option<Vec2>) -> Option<Vec2> {
        let caret = document.caret()?;
        let frame = frames.get(caret.page)?;
        let top = frame.min + vec2(caret.x as f32, caret.top as f32) * self.scale;
        let bottom = top.y + caret.height as f32 * self.scale;
        let mut offset = offset.unwrap_or(self.offset);
        let old = offset;
        const EDGE: f32 = 30.0;
        if top.y < offset.y + EDGE || bottom > offset.y + room.y - EDGE {
            let is_far = bottom < offset.y - room.y * 0.5 || top.y > offset.y + room.y * 1.5;
            offset.y = match top.y < offset.y + EDGE {
                _ if is_far => top.y - room.y * 0.3,
                true => top.y - EDGE * 2.0,
                false => bottom + EDGE * 2.0 - room.y,
            };
        }
        if top.x < offset.x + EDGE || top.x > offset.x + room.x - EDGE {
            offset.x = top.x - room.x / 2.0;
        }
        (offset != old).then_some(offset)
    }

    // ---- Mouse ----

    fn hit(&self, document: &Document, at: Pos2) -> Hit {
        let Some((page, point)) = self.to_page(at) else { return Hit::Nothing };
        if let Some(picked) = document.picked() {
            let area = self.area_on_screen(picked.page, picked.area);
            let near = HANDLES.into_iter().find(|handle| (handle_place(area, *handle) - at).length() < REACH + 2.0);
            if let Some(handle) = near {
                return Hit::Handle(handle);
            }
        }
        if !self.frames[page].contains(at) {
            return Hit::Nothing;
        }
        if document.typing().story == Story::Body
            && let Some(edge) = document.column_edge_at(page, point, (REACH / 2.0 / self.scale) as f64)
        {
            return Hit::Column(edge);
        }
        document.drawing_at(page, point).map_or(Hit::Text, |picked| Hit::Picture(Box::new(picked)))
    }

    fn mouse(&mut self, ui: &egui::Ui, response: &egui::Response, document: &mut Document) {
        let modifiers = ui.input(|i| i.modifiers);
        let is_pressed = response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
        if response.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed()) {
            // A click elsewhere ends what an input method has begun.
            ui.memory_mut(|m| m.interrupt_ime());
        }
        let at = response.interact_pointer_pos();
        let opens = modifiers.command && self.link.is_some();
        if is_pressed
            && !opens
            && let Some(at) = at
        {
            self.press(document, at, modifiers);
        }
        if ui.input(|i| i.pointer.primary_down())
            && !is_pressed
            && self.drag.is_some()
            && let Some(at) = ui.input(|i| i.pointer.interact_pos())
        {
            self.drag_to(ui, document, at);
        }
        if ui.input(|i| i.pointer.primary_released()) {
            self.release(ui, document);
        }
        if response.clicked()
            && opens
            && let Some((_, link)) = self.link.clone()
        {
            match link.address.strip_prefix('#') {
                Some(place) => {
                    document.go_to_place(place);
                }
                None if link.is_safe() => ui.ctx().open_url(OpenUrl::new_tab(&link.address)),
                None => {}
            }
        } else if let Some(at) = at.filter(|_| self.brush.is_none())
            && let Some((page, point)) = self.to_page(at)
        {
            let in_margin = document.is_in_margin(page, point.1);
            let is_typing_there = matches!(document.typing().story, Story::Margin(_));
            if response.triple_clicked() {
                document.select_paragraph();
            } else if response.double_clicked() && in_margin && !is_typing_there {
                let is_below = document.pages().pages.get(page).is_some_and(|page| point.1 > page.height / 2.0);
                document.enter_margin(page, is_below);
            } else if response.double_clicked() && document.picked().is_none() {
                document.select_word();
            }
        }
        if response.secondary_clicked()
            && let Some(at) = at
            && let Some((page, point)) = self.to_page(at)
        {
            // The menu is about what was clicked.
            let is_inside = |[x, y, w, h]: [f64; 4]| (x..=x + w).contains(&point.0) && (y..=y + h).contains(&point.1);
            if !document.selection(page).into_iter().any(is_inside) {
                match self.hit(document, at) {
                    Hit::Picture(picked) => document.pick(&picked),
                    _ => document.click(page, point, false),
                }
            }
        }
        self.find_link(ui, response, document);
        if self.drag.is_none() {
            self.hot = response.hover_pos().map_or(Hit::Nothing, |at| self.hit(document, at));
        }
        if response.hovered() || self.drag.is_some() {
            let opens = modifiers.command && self.link.is_some();
            let icon = match (&self.drag, &self.hot) {
                (Some(Drag::Move { is_moving: true, .. }), _) => CursorIcon::Grabbing,
                _ if self.brush.is_some() => CursorIcon::Text,
                _ if opens => CursorIcon::PointingHand,
                (_, Hit::Nothing) => CursorIcon::Default,
                (_, Hit::Text) => CursorIcon::Text,
                (_, Hit::Picture(_)) => CursorIcon::Move,
                (_, Hit::Column(_)) => CursorIcon::ResizeHorizontal,
                (_, Hit::Handle((0, _))) => CursorIcon::ResizeVertical,
                (_, Hit::Handle((_, 0))) => CursorIcon::ResizeHorizontal,
                (_, Hit::Handle((x, y))) if x == y => CursorIcon::ResizeNwSe,
                (_, Hit::Handle(_)) => CursorIcon::ResizeNeSw,
            };
            ui.ctx().set_cursor_icon(icon);
        }
    }

    fn press(&mut self, document: &mut Document, at: Pos2, modifiers: Modifiers) {
        let Some((page, point)) = self.to_page(at) else { return };
        document.finish_change();
        self.hot = self.hit(document, at);
        self.drag = match &self.hot {
            Hit::Handle(handle) if self.brush.is_none() => {
                let area = document.picked().map_or([0.0; 4], |picked| picked.area);
                Some(Drag::Size { from: point, handle: *handle, area })
            }
            Hit::Column(edge) if self.brush.is_none() => Some(Drag::Column { edge: *edge, from: point.0 }),
            Hit::Picture(picked) if self.brush.is_none() && !modifiers.shift => {
                document.pick(picked);
                Some(Drag::Move { from: at, is_moving: false })
            }
            _ => {
                document.click(page, point, modifiers.shift);
                Some(Drag::Text)
            }
        };
    }

    fn drag_to(&mut self, ui: &egui::Ui, document: &mut Document, at: Pos2) {
        let Some((page, point)) = self.to_page(at) else { return };
        match &mut self.drag {
            Some(Drag::Text) => {
                document.click(page, point, true);
                // The cursor itself scrolls the pages, which goes on while the mouse stays there.
                if !self.area.contains(at) {
                    ui.ctx().request_repaint();
                } else {
                    document.take_moved();
                }
            }
            Some(Drag::Size { from, handle, area }) => {
                let [_, _, w, h] = *area;
                let (dx, dy) = ((point.0 - from.0) * handle.0 as f64, (point.1 - from.1) * handle.1 as f64);
                let (mut width, mut height) = ((w + dx).max(8.0), (h + dy).max(8.0));
                if handle.0 != 0 && handle.1 != 0 {
                    // Pictures keep their shape at the corners.
                    let share = (width / w).max(height / h);
                    (width, height) = (w * share, h * share);
                }
                document.resize(width, height);
            }
            Some(Drag::Column { edge, from }) => document.drag_column_edge(*edge, point.0 - *from),
            Some(Drag::Move { from, is_moving }) => *is_moving |= (at - *from).length() > REACH,
            None => {}
        }
    }

    fn release(&mut self, ui: &egui::Ui, document: &mut Document) {
        let drag = self.drag.take();
        if let Some(Drag::Move { is_moving: true, .. }) = drag
            && let Some((page, point)) = ui.input(|i| i.pointer.interact_pos()).and_then(|at| self.to_page(at))
            && let Some((spot, _)) = document.place_at(page, point)
        {
            document.move_selection(spot);
        }
        if drag.is_some() {
            document.finish_change();
        }
        if document.typing().is_selecting()
            && drag.is_some()
            && let Some(look) = self.brush.take()
        {
            document.change_letters(LetterChange::Look(look));
            document.finish_change();
        }
    }

    /// Looks for a link under the mouse.
    fn find_link(&mut self, ui: &egui::Ui, response: &egui::Response, document: &Document) {
        // Typing hides it until the mouse moves again, as it could cover what is typed.
        let moved = ui.input(|i| i.time - f64::from(i.pointer.time_since_last_movement()));
        let is_free = self.drag.is_none() && moved > self.last_key;
        self.link = response.hover_pos().filter(|_| is_free).and_then(|at| {
            let (index, (x, y)) = self.to_page(at)?;
            let page = document.pages().pages.get(index)?;
            if self.links.as_ref().is_none_or(|(known, _)| !Arc::ptr_eq(known, page)) {
                self.links = Some((page.clone(), render::links(page)));
            }
            let link = self.links.as_ref()?.1.at(x as f32, y as f32)?.clone();
            let leads_somewhere = match link.address.strip_prefix('#') {
                Some(place) => document.pages().places.contains_key(place),
                None => true,
            };
            leads_somewhere.then_some((index, link))
        });
    }

    // ---- Keys ----

    fn keys(&mut self, ui: &egui::Ui, document: &mut Document) {
        let (events, now) = ui.input(|i| (i.events.clone(), i.time));
        for event in events {
            if let Event::Key { key: Key::Escape, pressed: true, .. } = event {
                if self.drag.take().is_some() {
                    document.cancel_change();
                } else if self.brush.take().is_none() {
                    document.leave_margin();
                }
                continue;
            }
            if self.type_event(document, &event) {
                self.last_key = now;
            }
        }
    }

    /// Returns whether the key may have changed something.
    fn type_event(&self, document: &mut Document, event: &Event) -> bool {
        match event {
            Event::Ime(ImeEvent::Preedit { text, .. }) if text != "\n" && text != "\r" => {
                document.compose(text);
                true
            }
            Event::Ime(ImeEvent::Commit(text)) if text != "\n" && text != "\r" => {
                document.commit(text);
                true
            }
            // While an input method is at work, all other keys belong to it.
            _ if document.typing().composing.is_some() => false,
            Event::Text(text) if text != "\n" && text != "\r" => {
                document.insert(text);
                true
            }
            Event::Key { key, pressed: true, modifiers, .. } => self.type_key(document, *key, *modifiers),
            _ => false,
        }
    }

    fn type_key(&self, document: &mut Document, key: Key, modifiers: Modifiers) -> bool {
        let keeps = modifiers.shift;
        let by_word = modifiers.ctrl || modifiers.alt;
        let screen = || {
            let height = document.caret().map_or(16.0, |caret| caret.height * 1.4) as f32 * self.scale;
            ((self.area.height() * 0.85 / height.max(4.0)) as i32).max(1)
        };
        match key {
            Key::ArrowLeft => document.step(if by_word { Step::WordLeft } else { Step::Left }, keeps),
            Key::ArrowRight => document.step(if by_word { Step::WordRight } else { Step::Right }, keeps),
            Key::ArrowUp => document.go_down(-1, keeps),
            Key::ArrowDown => document.go_down(1, keeps),
            Key::PageUp => {
                let lines = screen();
                document.go_down(-lines, keeps);
            }
            Key::PageDown => {
                let lines = screen();
                document.go_down(lines, keeps);
            }
            Key::Home if modifiers.command => document.go_to_end(true, keeps),
            Key::End if modifiers.command => document.go_to_end(false, keeps),
            Key::Home => document.step(Step::LineStart, keeps),
            Key::End => document.step(Step::LineEnd, keeps),
            Key::A if modifiers.command => document.select_all(),
            Key::Backspace => {
                document.erase(if modifiers.command { Step::WordLeft } else { Step::Left });
                return true;
            }
            Key::Delete => {
                document.erase(if modifiers.command { Step::WordRight } else { Step::Right });
                return true;
            }
            Key::Enter if modifiers.command => {
                document.break_page();
                return true;
            }
            Key::Enter => {
                document.insert(if modifiers.shift { "\u{b}" } else { "\n" });
                return true;
            }
            Key::Tab if !modifiers.command && !modifiers.alt => {
                document.tab(modifiers.shift);
                return true;
            }
            _ => {}
        }
        false
    }

    /// Tells the system where letters appear, so that the window of an input method opens there.
    fn tell_input_method(&self, ui: &egui::Ui, document: &Document) {
        let Some(caret) = document.caret() else { return };
        let cursor = self.area_on_screen(caret.page, [caret.x, caret.top, 1.0, caret.height]);
        ui.output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: cursor.expand(4.0),
                cursor_rect: cursor,
                should_interrupt_composition: false,
            });
        });
    }

    // ---- Painting ----

    /// The pages that can be seen.
    fn visible(&self) -> RangeInclusive<usize> {
        let first = self.frames.partition_point(|frame| frame.bottom() < self.area.top());
        let last = self.frames.partition_point(|frame| frame.top() < self.area.bottom());
        first..=last.max(first + 1) - 1
    }

    fn paint(&self, ui: &egui::Ui, document: &Document, pictures: &mut Pictures, finder: &Finder, t: &'static Text) {
        let painter = ui.painter();
        let visible = self.visible();
        pictures.keep(visible.start().saturating_sub(2)..=visible.end() + 2);
        for index in visible {
            let (Some(page), Some(&frame)) = (document.pages().pages.get(index), self.frames.get(index)) else { break };
            theme::paint_sheet(painter, frame);
            let pixels = (frame.width() * ui.pixels_per_point()).round() as u32;
            if let Some(texture) = pictures.get(Place::Page(index), page, &document.doc.package, pixels) {
                let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                painter.image(texture, frame, all, Color32::WHITE);
            }
            self.paint_margins(painter, document, index, frame, t);
            for (is_current, area) in finder.areas(document, index) {
                let color = if is_current { Color32::from_rgb(0xFF, 0xA5, 0x2B) } else { Color32::from_rgb(0xFF, 0xDF, 0x6B) };
                painter.rect_filled(self.area_on_screen(index, area), 1, color.gamma_multiply(0.5));
            }
            for area in document.selection(index) {
                painter.rect_filled(self.area_on_screen(index, area), 0, theme::GREEN.gamma_multiply(0.24));
            }
        }
        self.paint_composing(painter, document);
        match document.picked() {
            Some(picked) => self.paint_handles(ui, document, &picked),
            None => self.paint_cursor(ui, document, t),
        }
    }

    /// While somebody types into a header, the text of the page steps back.
    fn paint_margins(&self, painter: &egui::Painter, document: &Document, index: usize, frame: Rect, t: &'static Text) {
        let Story::Margin(_) = document.typing().story else { return };
        let page = &document.pages().pages[index];
        let (top, bottom) = (self.to_screen(index, (0.0, page.top)).y, self.to_screen(index, (0.0, page.bottom)).y);
        let inside = Rect::from_min_max(pos2(frame.left(), top), pos2(frame.right(), bottom));
        painter.rect_filled(inside, 0, Color32::from_white_alpha(165));
        let stroke = Stroke::new(1.0, theme::GREEN);
        for (y, name, align, away) in [(top, t.header, Align2::RIGHT_BOTTOM, -3.0), (bottom, t.footer, Align2::RIGHT_TOP, 3.0)] {
            let line = [pos2(frame.left(), y), pos2(frame.right(), y)];
            painter.extend(egui::Shape::dashed_line(&line, stroke, 5.0, 4.0));
            let place = pos2(frame.right() - 8.0, y + away);
            painter.text(place, align, format!("{name}  \u{2013}  {}", t.leave_margin_hint), theme::regular(12.0), theme::GREEN);
        }
    }

    fn paint_composing(&self, painter: &egui::Painter, document: &Document) {
        let typing = document.typing();
        let (Some((from, to)), Some(caret)) = (typing.composing, document.caret()) else { return };
        for area in document.areas(caret.page, &typing.story, from, to) {
            let area = self.area_on_screen(caret.page, area);
            painter.line_segment([area.left_bottom(), area.right_bottom()], Stroke::new(1.5, theme::GREEN));
        }
    }

    fn paint_cursor(&self, ui: &egui::Ui, document: &Document, t: &'static Text) {
        let painter = ui.painter();
        if let Some(Drag::Move { is_moving: true, .. }) = self.drag {
            return;
        }
        let Some(caret) = document.caret() else { return };
        let area = self.area_on_screen(caret.page, [caret.x, caret.top, 0.0, caret.height]);
        if document.is_blank() {
            let font = theme::regular((area.height() * 0.72).clamp(9.0, 60.0));
            painter.text(area.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, t.typing_hint, font, theme::LINE);
        }
        // Steady while typing, and blinking after that.
        let blink = ui.input(|i| i.time) - self.since;
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        if (blink * 2.0) as i64 % 2 == 0 {
            // White around it keeps it visible on every color.
            let line = [area.left_top(), area.left_bottom()];
            painter.line_segment(line, Stroke::new(3.5, Color32::from_white_alpha(180)));
            painter.line_segment(line, Stroke::new(1.75, theme::GREEN_HOVER));
        }
    }

    fn paint_handles(&self, ui: &egui::Ui, document: &Document, picked: &Picked) {
        let painter = ui.painter();
        let area = self.area_on_screen(picked.page, picked.area);
        painter.rect_stroke(area, 0, Stroke::new(1.5, theme::GREEN), StrokeKind::Middle);
        for handle in HANDLES {
            let is_hot = self.hot == Hit::Handle(handle);
            let fill = if is_hot { theme::GREEN } else { Color32::WHITE };
            painter.circle(handle_place(area, handle), 5.0, fill, Stroke::new(1.5, theme::GREEN));
        }
        // Where the picture would go.
        if let Some(Drag::Move { is_moving: true, .. }) = self.drag
            && let Some((page, point)) = ui.input(|i| i.pointer.interact_pos()).and_then(|at| self.to_page(at))
            && let Some((_, caret)) = document.place_at(page, point)
        {
            let line = self.area_on_screen(caret.page, [caret.x, caret.top, 0.0, caret.height]);
            painter.line_segment([line.left_top(), line.left_bottom()], Stroke::new(2.5, theme::GREEN));
        }
    }

    /// Links can look like any other text, so show where one is and where it leads.
    fn paint_link(&self, ui: &egui::Ui, t: &'static Text) {
        let (Some((page, link)), Some((_, links))) = (&self.link, &self.links) else { return };
        let on_screen = |place: &LinkPlace| place.corners().map(|(x, y)| self.to_screen(*page, (x.into(), y.into()))).to_vec();
        // One link can go over several lines.
        for place in links.places.iter().filter(|place| place.address == link.address) {
            let color = theme::GREEN.gamma_multiply(0.18);
            ui.painter().add(egui::Shape::convex_polygon(on_screen(place), color, Stroke::NONE));
        }
        let area = Rect::from_points(&on_screen(link));
        let bubble = egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::unique("link"), area);
        bubble.show(|ui| {
            let is_inside = link.address.starts_with('#');
            if !is_inside {
                ui.label(format!("{}  {}", icon::LINK, link.readable()));
            }
            if link.is_safe() || is_inside {
                ui.label(egui::RichText::new(t.open_link_hint).color(theme::INK_SOFT).size(12.0));
            }
        });
    }

    /// The brush goes with the mouse pointer, as systems have none for this.
    fn paint_brush(&self, ui: &egui::Ui) {
        let Some(at) = ui.input(|i| i.pointer.latest_pos()).filter(|_| self.brush.is_some()) else { return };
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("pointer"));
        let painter = ui.ctx().layer_painter(layer);
        let write = |moved: Vec2, color| {
            let at = at + vec2(15.0, 13.0) + moved;
            painter.text(at, Align2::CENTER_CENTER, icon::PAINT_BRUSH, theme::regular(23.0), color);
        };
        // White around it keeps it visible on every color.
        for step in 0..8 {
            write(Vec2::angled(step as f32 * std::f32::consts::FRAC_PI_4) * 1.5, Color32::WHITE);
        }
        write(Vec2::ZERO, theme::INK);
    }
}

fn handle_place(area: Rect, (x, y): (i8, i8)) -> Pos2 {
    area.center() + vec2(x as f32 * area.width(), y as f32 * area.height()) / 2.0
}

fn context_menu(response: &egui::Response, document: &mut Document, t: &Text, actions: &mut Vec<Action>) {
    // The right button is for the menu alone.
    if response.dragged_by(PointerButton::Secondary) {
        return;
    }
    response.context_menu(|ui| {
        ui.set_min_width(200.0);
        let has_selection = document.typing().is_selecting();
        let item = |ui: &mut egui::Ui, on: bool, symbol: &str, name: &str, keys: &str| {
            let button = egui::Button::new(format!("{symbol}   {name}")).shortcut_text(keys).frame(false);
            ui.add_enabled(on, button).clicked()
        };
        for (is_on, symbol, name, keys, action) in [
            (has_selection, icon::SCISSORS, t.cut, "Ctrl+X", Action::Cut),
            (has_selection, icon::COPY, t.copy, "Ctrl+C", Action::Copy),
            (true, icon::CLIPBOARD, t.paste, "Ctrl+V", Action::Paste),
        ] {
            if item(ui, is_on, symbol, name, keys) {
                actions.push(action);
            }
        }
        if item(ui, true, icon::SELECTION_ALL, t.select_all, "Ctrl+A") {
            document.select_all();
        }
        let look = document.look();
        if look.as_ref().is_some_and(|look| look.list == Some(true)) {
            ui.separator();
            if item(ui, true, icon::LIST_NUMBERS, t.restart_list, "") {
                document.restart_list();
            }
        }
        if look.is_some_and(|look| look.style.link.is_some()) {
            ui.separator();
            if item(ui, true, icon::LINK_BREAK, t.remove_link, "") {
                document.set_link(None);
            }
        }
        let Some(table) = document.table() else { return };
        ui.separator();
        for (symbol, name, hint, is_on, change) in [
            (icon::ROWS_PLUS_TOP, t.row, t.add_before, true, TableChange::AddRow(false)),
            (icon::ROWS_PLUS_BOTTOM, t.row, t.add_after, true, TableChange::AddRow(true)),
            (icon::COLUMNS_PLUS_LEFT, t.column, t.add_before, true, TableChange::AddColumn(false)),
            (icon::COLUMNS_PLUS_RIGHT, t.column, t.add_after, true, TableChange::AddColumn(true)),
            (icon::TRASH, t.row, t.delete, table.rows > 1, TableChange::RemoveRow),
            (icon::TRASH, t.column, t.delete, table.columns > 1, TableChange::RemoveColumn),
        ] {
            if item(ui, is_on, symbol, &format!("{name}: {hint}"), "") {
                document.change_table(change);
            }
        }
        if item(ui, true, icon::TRASH, t.delete_table, "") {
            document.change_table(TableChange::Remove);
        }
    });
}
