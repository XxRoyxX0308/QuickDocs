//! The main window: puts the parts together and carries out what the user asks for.

use crate::blank::{self, DESIGNS};
use crate::clipboard::{self, Copied, Wish};
use crate::doc::Doc;
use crate::document::{Clip, Document};
use crate::export::{self, Format};
use crate::find::Finder;
use crate::flow::Spot;
use crate::fonts;
use crate::images;
use crate::inspector::{self, Inspector, Request};
use crate::job::{Failure, Job};
use crate::lang::{Lang, Text};
use crate::open::{self, Opened};
use crate::outline;
use crate::package::Problem;
use crate::pages::{Pages, Setter};
use crate::pictures::{Pictures, Place};
use crate::render;
use crate::sheet::{self, Sheet};
use crate::store::{Settings, Store};
use crate::styles::{Align as TextAlign, Kind, Style, Underline};
use crate::theme::{self, named, named_with};
use crate::typing::{self, LetterChange, ParagraphChange};
use eframe::egui::{
    self, Align, Align2, Button, Color32, Event, Key, Layout, Modifiers, Rect, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, UiBuilder, Vec2, ViewportCommand, pos2, vec2,
};
use egui_phosphor::regular as icon;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const PICTURE_TYPES: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "webp"];
/// The largest table in the menu.
const TABLE: (usize, usize) = (8, 6);

/// What comes after the open document is saved or given up.
#[derive(Clone, Debug, PartialEq)]
enum Next {
    Nothing,
    Close,
    PickFile,
    Open(PathBuf),
    /// Start a new document with this design.
    New(usize),
    /// Back to the first screen.
    Welcome,
}

/// Results from background threads.
enum Message {
    PickedFile(Option<PathBuf>),
    Opened(PathBuf, Result<Opened, Problem>),
    PickedPicture(Option<PathBuf>),
    SaveTo(Option<PathBuf>, Next),
    ExportTo(Format, Option<PathBuf>),
}

enum Dialog {
    None,
    Unsaved(Next),
    ExportSetup(Format),
    Exporting(Job<PathBuf>),
    ExportDone(PathBuf),
    ExportFailed(String),
}

struct Toast {
    text: String,
    is_alert: bool,
    until: Instant,
}

pub struct QuickDocs {
    ctx: egui::Context,
    store: Option<Store>,
    settings: Settings,
    document: Option<Document>,
    pictures: Pictures,
    /// Examples for the first screen.
    designs: Vec<(Doc, Pages)>,
    sheet: Sheet,
    inspector: Inspector,
    finder: Finder,
    /// Copied text with its look. Outside of this window, only its letters stand for it.
    clip: Option<Clip>,
    /// Files that were copied in the Explorer and are about to be pasted.
    copied_files: Vec<PathBuf>,
    /// The copied look of text.
    look: Option<Style>,
    dialog: Dialog,
    toast: Option<Toast>,
    is_file_dialog_open: bool,
    is_opening: bool,
    may_close: bool,
    title: String,
    messages: (Sender<Message>, Receiver<Message>),
}

impl QuickDocs {
    pub fn new(ctx: &egui::Context, store: Option<Store>) -> QuickDocs {
        theme::apply(ctx);
        // Finding all names takes a moment, and the panel needs them.
        std::thread::spawn(fonts::chinese_names);
        let settings = store.as_ref().map(Store::load).unwrap_or_default();
        QuickDocs {
            ctx: ctx.clone(),
            store,
            settings,
            document: None,
            pictures: Pictures::new(ctx),
            designs: Vec::new(),
            sheet: Sheet::default(),
            inspector: Inspector::default(),
            finder: Finder::default(),
            clip: None,
            copied_files: Vec::new(),
            look: None,
            dialog: Dialog::None,
            toast: None,
            is_file_dialog_open: false,
            is_opening: false,
            may_close: false,
            title: String::new(),
            messages: channel(),
        }
    }

    pub fn document(&self) -> Option<&Document> {
        self.document.as_ref()
    }

    pub fn document_mut(&mut self) -> Option<&mut Document> {
        self.document.as_mut()
    }

    /// Where a page is on the screen.
    pub fn frame(&self, page: usize) -> Option<Rect> {
        self.sheet.frame(page)
    }

    /// True when nothing is going on in the background. Used by tests.
    pub fn is_idle(&mut self) -> bool {
        !self.is_opening && self.pictures.is_idle()
    }

    fn text(&self) -> &'static Text {
        self.settings.lang.text()
    }

    pub fn set_language(&mut self, lang: Lang) {
        self.settings.lang = lang;
        self.designs.clear();
        self.save_settings();
    }

    fn save_settings(&self) {
        if let Some(store) = &self.store {
            let _ = store.save(&self.settings);
        }
    }

    // ---- Files ----

    /// Does something that ends the work on the open document, after asking about changes.
    fn leave(&mut self, next: Next) {
        if let Some(document) = &mut self.document {
            document.finish_change();
        }
        if self.document.as_ref().is_some_and(Document::is_changed) {
            self.dialog = Dialog::Unsaved(next);
        } else {
            self.go_on(next);
        }
    }

    fn go_on(&mut self, next: Next) {
        match next {
            Next::Nothing => {}
            Next::Close => {
                self.may_close = true;
                self.ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Next::PickFile => self.pick_file(),
            Next::Open(path) => self.open(path),
            Next::New(design) => {
                let name = self.text().untitled.to_owned();
                self.start(Document::new(blank::new(&DESIGNS[design]), None, name));
            }
            Next::Welcome => {
                self.document = None;
                self.pictures.clear();
            }
        }
    }

    /// Runs a file dialog without stopping the window.
    fn dialog_thread(&mut self, ask: impl FnOnce(rfd::FileDialog) -> Message + Send + 'static) {
        if std::mem::replace(&mut self.is_file_dialog_open, true) {
            return;
        }
        let (sender, ctx) = (self.messages.0.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = sender.send(ask(rfd::FileDialog::new()));
            ctx.request_repaint();
        });
    }

    fn pick_file(&mut self) {
        let t = self.text();
        self.dialog_thread(|dialog| {
            let dialog = dialog.add_filter(t.documents, &open::ENDINGS);
            Message::PickedFile(dialog.pick_file())
        });
    }

    fn pick_picture(&mut self) {
        let t = self.text();
        self.dialog_thread(move |dialog| {
            let dialog = dialog.add_filter(t.pictures, PICTURE_TYPES);
            Message::PickedPicture(dialog.pick_file())
        });
    }

    /// Opens a file in the background.
    pub fn open(&mut self, path: PathBuf) {
        self.is_opening = true;
        let (sender, ctx) = (self.messages.0.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            // A strange file must not take the program down.
            let read = std::panic::AssertUnwindSafe(|| open::read(&path));
            let result = std::panic::catch_unwind(read).unwrap_or(Err(Problem::Unknown));
            let _ = sender.send(Message::Opened(path, result));
            ctx.request_repaint();
        });
    }

    fn start(&mut self, document: Document) {
        self.pictures.clear();
        self.sheet = Sheet::default();
        self.finder.close();
        self.document = Some(document);
    }

    fn finish_open(&mut self, path: PathBuf, result: Result<Opened, Problem>) {
        self.is_opening = false;
        let t = self.text();
        let name = file_name(&path);
        match result {
            Ok(Opened { doc, is_converted }) => {
                self.settings.remember(&path);
                self.save_settings();
                let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let document = Document::new(doc, (!is_converted).then_some(path), stem);
                let missing = render::missing_fonts(&document.pages().paragraphs);
                self.start(document);
                if is_converted {
                    self.notify(t.is_converted.to_owned());
                } else if !missing.is_empty() {
                    self.notify(t.missing_fonts.replace("{fonts}", &missing.join(", ")));
                }
            }
            Err(problem) => {
                self.settings.recent.retain(|known| *known != path || path.exists());
                let text = match problem {
                    Problem::Locked => t.is_locked.replace("{name}", &name),
                    Problem::Old => t.is_old.replace("{name}", &name),
                    Problem::Unknown => t.is_unknown.replace("{name}", &name),
                    Problem::Damaged(error) => {
                        t.cannot_open.replace("{name}", &name).replace("{error}", &error)
                    }
                };
                self.alert(text);
            }
        }
    }

    /// Saves in the same place, or asks for one.
    fn save_then(&mut self, next: Next) {
        match self.document.as_ref().map(|document| document.path.clone()) {
            Some(Some(path)) => self.save_to(path, next),
            Some(None) => self.save_as(next),
            None => {}
        }
    }

    fn save_as(&mut self, next: Next) {
        let Some(document) = &self.document else { return };
        let (t, path) = (self.text(), document.path.clone());
        let ending = path.as_ref().and_then(|p| p.extension()).map(|e| e.to_string_lossy().to_lowercase());
        // A file with macros must keep its kind, or Word does not open it.
        let ending = ending.filter(|e| e.ends_with('m')).unwrap_or("docx".to_owned());
        let name = format!("{}.{ending}", document.name);
        self.dialog_thread(move |dialog| {
            let mut dialog = dialog.add_filter(t.documents, &[ending]).set_file_name(name);
            if let Some(folder) = path.as_ref().and_then(|p| p.parent()) {
                dialog = dialog.set_directory(folder);
            }
            Message::SaveTo(dialog.save_file(), next)
        });
    }

    fn save_to(&mut self, path: PathBuf, next: Next) {
        let t = self.text();
        let Some(document) = &mut self.document else { return };
        document.finish_change();
        let mut doc = document.doc.clone();
        if let Some(ending) = path.extension() {
            doc.set_ending(&ending.to_string_lossy().to_lowercase());
        }
        let saved = doc
            .write()
            .and_then(|bytes| export::save(&path, &bytes).map_err(|error| error.to_string()));
        match saved {
            Ok(()) => {
                let kept = document.doc.clone();
                document.mark_saved(kept);
                document.name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                document.path = Some(path.clone());
                self.settings.remember(&path);
                self.save_settings();
                self.notify(t.saved.to_owned());
                self.go_on(next);
            }
            Err(error) => self.alert(t.cannot_save.replace("{error}", &error)),
        }
    }

    fn export(&mut self, format: Format) {
        let Some(document) = &self.document else { return };
        let (t, name) = (self.text(), document.name.clone());
        let folder = document.path.as_ref().and_then(|p| p.parent()).map(Path::to_owned);
        self.dialog_thread(move |mut dialog| {
            if let Some(folder) = folder {
                dialog = dialog.set_directory(folder);
            }
            let kind = Format::ALL.into_iter().zip(t.format_names).find(|(own, _)| *own == format);
            let ending = format.ending();
            let dialog = dialog.add_filter(kind.map_or(ending, |(_, name)| name), &[ending]);
            Message::ExportTo(format, dialog.set_file_name(format!("{name}.{ending}")).save_file())
        });
    }

    pub fn export_to(&mut self, format: Format, path: PathBuf) {
        let Some(document) = &self.document else { return };
        let doc = document.doc.clone();
        self.dialog = Dialog::Exporting(Job::start(move |shared| export::write(&doc, format, &path, shared)));
    }

    // ---- Pictures and the clipboard ----

    fn add_picture_file(&mut self, path: &Path) {
        let import = std::fs::read(path).ok().and_then(images::import);
        match (import, &mut self.document) {
            (Some(import), Some(document)) => document.add_picture(&import),
            (None, _) => {
                let text = self.text().not_a_picture.replace("{name}", &file_name(path));
                self.alert(text);
            }
            _ => {}
        }
    }

    fn copy(&mut self) {
        let Some(mut clip) = self.document.as_ref().and_then(Document::copy) else { return };
        // Other programs get the text. It also tells whether this was copied last.
        if clip.text.is_empty() {
            clip.text = "QuickDocs".to_owned();
        }
        self.ctx.copy_text(clip.text.clone());
        self.clip = Some(clip);
    }

    fn cut(&mut self) {
        self.copy();
        if let Some(document) = self.document.as_mut().filter(|d| d.typing().is_selecting()) {
            document.erase(crate::text::Step::Right);
            document.finish_change();
        }
    }

    /// Pastes text, with its look if it was copied here.
    fn paste(&mut self, text: &str, is_plain: bool) {
        let Some(document) = &mut self.document else { return };
        // Windows may have changed the line breaks.
        let clean = |text: &str| text.replace("\r\n", "\n");
        let clip = self.clip.as_ref().filter(|clip| !is_plain && clean(&clip.text) == clean(text));
        match clip {
            Some(clip) => document.paste(clip),
            None => {
                document.finish_change();
                document.insert(text);
                document.finish_change();
            }
        }
    }

    fn paste_picture(&mut self, picture: &egui::ColorImage) {
        let [width, height] = picture.resolution();
        let pixels: Vec<u8> = picture.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
        let image = image::RgbaImage::from_raw(width as u32, height as u32, pixels);
        let mut bytes = Vec::new();
        let written = image.map(|image| {
            image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        });
        if let Some(Ok(())) = written
            && let Some(import) = images::import(bytes)
            && let Some(document) = &mut self.document
        {
            document.add_picture(&import);
        }
    }

    /// Puts something into the text that another program has copied.
    fn paste_copied(&mut self, copied: Copied) {
        match copied {
            Copied::Text(text) => self.paste(&text, false),
            Copied::Picture(picture) => self.paste_picture(&picture),
            Copied::Files(files) => files.iter().for_each(|file| self.add_picture_file(file)),
        }
    }

    fn clipboard(&mut self, ui: &egui::Ui) {
        let (events, is_plain) = ui.input(|i| (i.events.clone(), i.modifiers.shift && i.modifiers.command));
        for event in events {
            match event {
                Event::Copy => self.copy(),
                Event::Cut => self.cut(),
                Event::Paste(text) => self.paste(&text, is_plain),
                Event::PasteImage(picture) => self.paste_picture(&picture),
                _ => {}
            }
        }
        for file in std::mem::take(&mut self.copied_files) {
            self.add_picture_file(&file);
        }
    }

    // ---- Messages ----

    fn receive_messages(&mut self) {
        while let Ok(message) = self.messages.1.try_recv() {
            if !matches!(message, Message::Opened(..)) {
                self.is_file_dialog_open = false;
            }
            match message {
                Message::PickedFile(path) => path.into_iter().for_each(|path| self.open(path)),
                Message::Opened(path, result) => self.finish_open(path, result),
                Message::PickedPicture(path) => path.iter().for_each(|path| self.add_picture_file(path)),
                Message::SaveTo(path, next) => {
                    if let Some(path) = path {
                        self.save_to(path, next);
                    }
                }
                Message::ExportTo(format, path) => {
                    self.dialog = Dialog::None;
                    if let Some(path) = path {
                        self.export_to(format, path);
                    }
                }
            }
        }
    }

    fn notify(&mut self, text: String) {
        // Long messages take longer to read.
        let time = Duration::from_millis(2500 + 45 * text.chars().count() as u64);
        self.toast = Some(Toast { text, is_alert: false, until: Instant::now() + time });
    }

    fn alert(&mut self, text: String) {
        let time = Duration::from_millis(6000 + 45 * text.chars().count() as u64);
        self.toast = Some(Toast { text, is_alert: true, until: Instant::now() + time });
    }

    // ---- The window ----

    pub fn draw(&mut self, ui: &mut egui::Ui) {
        self.receive_messages();
        self.set_title();
        if matches!(self.dialog, Dialog::None) {
            self.shortcuts(ui);
            self.dropped_files(ui);
        }
        if self.document.is_some() {
            self.editor(ui);
        } else {
            self.welcome_screen(ui);
        }
        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            self.drop_overlay(ui);
        }
        self.dialogs(ui);
        self.show_toast(ui);
        self.finish_change(ui);
        self.guard_close(ui);
    }

    /// Letting go of the mouse or a pause in typing completes a change.
    fn finish_change(&mut self, ui: &egui::Ui) {
        let (is_down, now) = ui.input(|i| (i.pointer.any_down(), i.time));
        let is_busy = is_down || ui.ctx().text_edit_focused() || self.sheet.is_in_burst(now);
        if let Some(document) = &mut self.document
            && !is_busy
            && document.typing().composing.is_none()
        {
            document.finish_change();
        }
    }

    fn set_title(&mut self) {
        let title = match &self.document {
            Some(document) => {
                let mark = if document.is_changed() { "*" } else { "" };
                format!("{}{mark} - QuickDocs", document.name)
            }
            None => "QuickDocs".to_owned(),
        };
        if title != self.title {
            self.ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn dropped_files(&mut self, ui: &egui::Ui) {
        let dropped: Vec<PathBuf> =
            ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        let at = ui.input(|i| i.pointer.latest_pos()).and_then(|at| self.sheet.to_page(at));
        for path in dropped {
            let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            if PICTURE_TYPES.contains(&ending.as_str()) && self.document.is_some() {
                // The picture goes where it was dropped.
                if let (Some(document), Some((page, point))) = (&mut self.document, at) {
                    document.click(page, point, false);
                }
                self.add_picture_file(&path);
            } else {
                self.leave(Next::Open(path));
                return;
            }
        }
    }

    fn shortcuts(&mut self, ui: &egui::Ui) {
        const SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        const ALT: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);
        const CTRL: Modifiers = Modifiers::COMMAND;
        let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(CTRL, Key::O) {
            self.leave(Next::PickFile);
        }
        if self.document.is_none() {
            return;
        }
        if pressed(SHIFT, Key::S) {
            self.save_as(Next::Nothing);
        }
        if pressed(CTRL, Key::S) {
            self.save_then(Next::Nothing);
        }
        if pressed(CTRL, Key::N) {
            self.leave(Next::Welcome);
        }
        if pressed(CTRL, Key::P) {
            self.open_export();
        }
        let Some(document) = &mut self.document else { return };
        for (key, replaces) in [(Key::F, false), (Key::H, true)] {
            if pressed(CTRL, key) {
                self.finder.open(document, replaces);
            }
        }
        // Shift comes first, as the key alone counts with Shift, too.
        for (modifiers, is_back) in [(Modifiers::SHIFT, true), (Modifiers::NONE, false)] {
            if pressed(modifiers, Key::F3) {
                self.finder.go(document, is_back);
            }
        }
        // Text boxes have their own undo and clipboard.
        if ui.ctx().text_edit_focused() {
            return;
        }
        self.clipboard(ui);
        let Some(document) = &mut self.document else { return };
        if pressed(SHIFT, Key::C) {
            self.look = document.look().map(|look| look.style).or(self.look.take());
        }
        if pressed(SHIFT, Key::V)
            && let Some(look) = &self.look
        {
            document.change_letters(LetterChange::Look(Box::new(look.clone())));
        }
        if pressed(CTRL, Key::K) {
            self.inspector.opens_link = true;
        }
        if pressed(SHIFT, Key::Z) || pressed(CTRL, Key::Y) {
            document.redo();
        }
        if pressed(CTRL, Key::Z) {
            document.undo();
        }
        for (key, name) in [(Key::Num0, "Normal"), (Key::Num1, "heading 1"), (Key::Num2, "heading 2"), (Key::Num3, "heading 3")] {
            if pressed(ALT, key) {
                document.set_look(name);
            }
        }
        for (key, align) in
            [(Key::L, TextAlign::Left), (Key::E, TextAlign::Center), (Key::R, TextAlign::Right), (Key::J, TextAlign::Justify)]
        {
            if pressed(CTRL, key) {
                document.change_paragraphs(ParagraphChange::Align(align));
            }
        }
        let keys = [Key::B, Key::I, Key::U].map(|key| pressed(CTRL, key));
        if keys.contains(&true)
            && let Some(look) = document.look()
        {
            let style = look.style;
            let has_line = style.underline != Underline::None;
            let changes = [
                LetterChange::Bold(!style.bold),
                LetterChange::Italic(!style.italic),
                LetterChange::Underline(!has_line),
            ];
            changes.into_iter().zip(keys).filter(|(_, is_on)| *is_on).for_each(|(change, _)| document.change_letters(change));
        }
    }

    fn open_export(&mut self) {
        if let Some(document) = &mut self.document {
            document.finish_change();
            self.dialog = Dialog::ExportSetup(Format::Pdf);
        }
    }

    // ---- First screen ----

    fn welcome_screen(&mut self, ui: &mut egui::Ui) {
        let t = self.text();
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0, theme::DESK);
        let corner = UiBuilder::new().max_rect(area.shrink(14.0)).layout(Layout::right_to_left(Align::Min));
        self.language_menu(&mut ui.new_child(corner));
        if self.designs.is_empty() {
            self.designs = examples(t);
        }
        let recent: Vec<PathBuf> =
            self.settings.recent.iter().filter(|path| path.exists()).take(5).cloned().collect();
        let width = 760.0_f32.min(area.width() - 60.0);
        let height = 460.0 + if recent.is_empty() { 0.0 } else { 40.0 + 34.0 * recent.len() as f32 };
        let top = (area.center().y - height / 2.0).max(area.top() + 50.0);
        let sheet = Rect::from_min_max(
            pos2(area.center().x - width / 2.0, top),
            pos2(area.center().x + width / 2.0, area.bottom()),
        );
        let mut next = None;
        let mut ui = ui.new_child(UiBuilder::new().max_rect(sheet).layout(Layout::top_down(Align::Min)));
        ScrollArea::vertical().auto_shrink(false).show(&mut ui, |ui| {
            theme::squared_heading(ui, t.welcome, 42.0);
            ui.add_space(4.0);
            ui.label(RichText::new(t.welcome_hint).color(theme::INK_SOFT));
            ui.add_space(8.0);
            if self.is_opening {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t.reading);
                });
            } else {
                let button = theme::primary_button(ui, format!("{}  {}", icon::FOLDER_OPEN, t.choose_file));
                if button.on_hover_text("Ctrl+O").clicked() {
                    next = Some(Next::PickFile);
                }
            }
            if !recent.is_empty() {
                ui.add_space(16.0);
                ui.label(RichText::new(t.recent).font(theme::bold(15.0)).color(theme::INK));
                for path in &recent {
                    if recent_file(ui, path) {
                        next = Some(Next::Open(path.clone()));
                    }
                }
            }
            ui.add_space(20.0);
            ui.label(RichText::new(t.start_new).font(theme::bold(15.0)).color(theme::INK));
            ui.add_space(2.0);
            if let Some(design) = self.design_cards(ui) {
                next = Some(Next::New(design));
            }
            ui.add_space(20.0);
        });
        if let Some(next) = next.filter(|_| !self.is_opening) {
            self.go_on(next);
        }
    }

    /// The designs for new documents, each as a page.
    fn design_cards(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        const SPACE: f32 = 16.0;
        let t = self.text();
        let mut chosen = None;
        let count = DESIGNS.len();
        let width = ((ui.available_width() - 14.0 - SPACE * (count - 1) as f32) / count as f32).floor();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = SPACE;
            for (index, (doc, pages)) in self.designs.iter().enumerate() {
                let page = &pages.pages[0];
                let height = (width * (page.height / page.width) as f32).round();
                let (rect, response) = ui.allocate_exact_size(vec2(width, height + 26.0), Sense::click());
                let response = named(response, t.design_names[index]);
                let area = Rect::from_min_size(rect.min.round(), vec2(width, height));
                theme::paint_sheet(ui.painter(), area);
                let pixels = (width * ui.pixels_per_point()).round() as u32;
                if let Some(texture) = self.pictures.get(Place::Design(index), page, &doc.package, pixels) {
                    let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    ui.painter().image(texture, area, all, Color32::WHITE);
                }
                let name = rect.center_bottom() - vec2(0.0, 9.0);
                ui.painter().text(name, Align2::CENTER_CENTER, t.design_names[index], theme::regular(14.0), theme::INK);
                if response.hovered() || response.has_focus() {
                    let stroke = Stroke::new(2.5, theme::GREEN);
                    ui.painter().rect_stroke(area, 1, stroke, StrokeKind::Outside);
                }
                if response.clicked() {
                    chosen = Some(index);
                }
            }
        });
        chosen
    }

    fn language_menu(&mut self, ui: &mut egui::Ui) {
        let label = format!("{}  {}", icon::GLOBE, self.settings.lang.name());
        let mut chosen = self.settings.lang;
        let menu = egui::ComboBox::from_id_salt("language").selected_text(label).width(60.0);
        let menu = menu.show_ui(ui, |ui| {
            for lang in Lang::ALL {
                ui.selectable_value(&mut chosen, lang, lang.name());
            }
        });
        menu.response.on_hover_text(self.text().language);
        if chosen != self.settings.lang {
            self.set_language(chosen);
        }
    }

    // ---- Editor ----

    fn editor(&mut self, ui: &mut egui::Ui) {
        let bar = |x, y| egui::Frame::new().fill(theme::SHEET).inner_margin(egui::Margin::symmetric(x, y));
        egui::Panel::top("top").frame(bar(12, 8)).show(ui, |ui| self.top_bar(ui));
        egui::Panel::right("inspector")
            .frame(bar(14, 12))
            .resizable(false)
            .exact_size(inspector::WIDTH)
            .show(ui, |ui| self.inspector(ui));
        egui::Panel::bottom("controls").frame(bar(12, 6)).show(ui, |ui| self.controls(ui));
        if self.settings.shows_outline {
            let shade = egui::Frame::new().fill(theme::DESK).inner_margin(egui::Margin::symmetric(12, 12));
            egui::Panel::left("outline")
                .frame(shade)
                .resizable(false)
                .exact_size(outline::WIDTH)
                .show(ui, |ui| {
                    if let Some(document) = &mut self.document {
                        outline::show(ui, document, self.sheet.page(), self.settings.lang.text());
                    }
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::DESK))
            .show(ui, |ui| self.sheet(ui));
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let t = self.text();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            self.file_menu(ui);
            let Some(document) = &self.document else { return };
            let (is_changed, can_undo, can_redo) =
                (document.is_changed() || document.path.is_none(), document.can_undo(), document.can_redo());
            let button = |symbol| Button::new(RichText::new(symbol).size(17.0)).min_size(vec2(34.0, 32.0));
            let save = ui.add_enabled(is_changed, button(icon::FLOPPY_DISK));
            if named_with(save, t.save, &format!("{}  (Ctrl+S)", t.save)).clicked() {
                self.save_then(Next::Nothing);
            }
            let undo = ui.add_enabled(can_undo, button(icon::ARROW_U_UP_LEFT));
            if named_with(undo, t.undo, &format!("{}  (Ctrl+Z)", t.undo)).clicked()
                && let Some(document) = &mut self.document
            {
                document.undo();
            }
            let redo = ui.add_enabled(can_redo, button(icon::ARROW_U_UP_RIGHT));
            if named_with(redo, t.redo, &format!("{}  (Ctrl+Y)", t.redo)).clicked()
                && let Some(document) = &mut self.document
            {
                document.redo();
            }
            ui.separator();
            self.add_buttons(ui);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let export = theme::primary_button(ui, format!("{}  {}", icon::EXPORT, t.export));
                if export.on_hover_text("Ctrl+P").clicked() {
                    self.open_export();
                }
                self.language_menu(ui);
                let find = ui.add(button(icon::MAGNIFYING_GLASS));
                if named_with(find, t.find, &format!("{}  (Ctrl+F)", t.find)).clicked()
                    && let Some(document) = &self.document
                {
                    self.finder.open(document, true);
                }
                if self.is_opening {
                    ui.spinner().on_hover_text(t.reading);
                }
            });
        });
    }

    fn file_menu(&mut self, ui: &mut egui::Ui) {
        let t = self.text();
        let button = Button::new(format!("{}  {}", t.file, icon::CARET_DOWN)).min_size(vec2(0.0, 32.0));
        let mut next = None;
        let (mut save, mut save_as, mut export) = (false, false, false);
        egui::Popup::menu(&ui.add(button)).show(|ui| {
            ui.set_min_width(230.0);
            let item = |ui: &mut egui::Ui, symbol: &str, name: &str, keys: &str| {
                let text = format!("{symbol}   {name}");
                ui.add(Button::new(text).shortcut_text(keys).frame(false)).clicked()
            };
            if item(ui, icon::FILE_PLUS, t.new, "Ctrl+N") {
                next = Some(Next::Welcome);
            }
            if item(ui, icon::FOLDER_OPEN, t.open, "Ctrl+O") {
                next = Some(Next::PickFile);
            }
            save = item(ui, icon::FLOPPY_DISK, t.save, "Ctrl+S");
            save_as = item(ui, icon::FLOPPY_DISK_BACK, t.save_as, "Ctrl+Shift+S");
            export = item(ui, icon::EXPORT, t.export, "Ctrl+P");
            let own = self.document.as_ref().and_then(|d| d.path.as_ref());
            let recent: Vec<&PathBuf> =
                self.settings.recent.iter().filter(|p| Some(*p) != own && p.exists()).take(5).collect();
            if !recent.is_empty() {
                ui.separator();
                ui.label(RichText::new(t.recent).small().color(theme::INK_SOFT));
                for path in recent {
                    let button = Button::new(file_name(path)).frame(false).truncate();
                    if ui.add(button).on_hover_text(path.to_string_lossy()).clicked() {
                        next = Some(Next::Open(path.clone()));
                    }
                }
            }
        });
        if save {
            self.save_then(Next::Nothing);
        }
        if save_as {
            self.save_as(Next::Nothing);
        }
        if export {
            self.open_export();
        }
        if let Some(next) = next {
            self.leave(next);
        }
    }

    fn add_buttons(&mut self, ui: &mut egui::Ui) {
        let t = self.text();
        let button = |symbol: &str, name: &str| {
            Button::new(format!("{symbol}  {name}")).min_size(vec2(0.0, 32.0))
        };
        if ui.add(button(icon::IMAGE, t.picture)).clicked() {
            self.pick_picture();
        }
        let Some(document) = &mut self.document else { return };
        let table = ui.add(button(icon::TABLE, t.table));
        egui::Popup::menu(&table).show(|ui| {
            if let Some((columns, rows)) = table_menu(ui, t) {
                document.add_table(rows, columns);
                ui.close();
            }
        });
        let more = ui.add(button(icon::PLUS, t.insert));
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(230.0);
            let item = |ui: &mut egui::Ui, is_on: bool, symbol: &str, name: &str, keys: &str| {
                let button = Button::new(format!("{symbol}   {name}")).shortcut_text(keys).frame(false);
                ui.add_enabled(is_on, button).clicked()
            };
            let is_body = document.typing().story == crate::doc::Story::Body;
            if item(ui, is_body && document.table().is_none(), icon::SPLIT_VERTICAL, t.page_break, "Ctrl+Enter") {
                document.break_page();
            }
            if item(ui, true, icon::LINK, t.link, "Ctrl+K") {
                self.inspector.opens_link = true;
            }
            if item(ui, is_body, icon::ASTERISK, t.note, "") {
                document.add_note();
            }
            let has_headings = document.pages().headings.iter().any(|heading| heading.level < 3);
            let name = if document.has_contents() { t.update_contents } else { t.contents };
            if item(ui, has_headings, icon::LIST_DASHES, name, "").to_owned() {
                document.write_contents();
            }
        });
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let Some(document) = &mut self.document else { return };
        let page = self.sheet.page();
        match self.inspector.show(ui, document, page, self.settings.lang, self.sheet.brush.is_some()) {
            Some(Request::CopyLook) if self.sheet.brush.take().is_none() => {
                self.look = document.look().map(|look| look.style).or(self.look.take());
                self.sheet.brush = self.look.clone().map(Box::new);
            }
            Some(Request::EnterMargin(is_footer)) => document.enter_margin(page, is_footer),
            Some(Request::CopyLook) | None => {}
        }
    }

    fn sheet(&mut self, ui: &mut egui::Ui) {
        let t = self.text();
        let is_active = matches!(self.dialog, Dialog::None);
        let area = ui.max_rect();
        let Some(document) = &mut self.document else { return };
        let actions = self.sheet.show(ui, document, &mut self.pictures, &self.finder, t, is_active);
        let message = self.finder.show(ui, area, document, t);
        for action in actions {
            match action {
                sheet::Action::Cut => self.cut(),
                sheet::Action::Copy => self.copy(),
                sheet::Action::Paste => clipboard::read().into_iter().for_each(|c| self.paste_copied(c)),
            }
        }
        if let Some(message) = message {
            self.notify(message);
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        let t = self.text();
        ui.horizontal(|ui| {
            let outline = format!("{}  {}", icon::LIST_DASHES, t.outline);
            if theme::toggle(ui, self.settings.shows_outline, outline).clicked() {
                self.settings.shows_outline ^= true;
                self.save_settings();
            }
            if let Some(document) = &self.document {
                let (page, count) = (self.sheet.page() + 1, document.pages().pages.len());
                let page = t.page_of.replace("{page}", &page.to_string()).replace("{count}", &count.to_string());
                let words = t.words.replace("{count}", &grouped(document.count_words()));
                ui.add_space(6.0);
                ui.label(RichText::new(format!("{page}      {words}")).color(theme::INK_SOFT));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let larger = ui.button(RichText::new(icon::MAGNIFYING_GLASS_PLUS).size(16.0));
                if named(larger, t.larger).clicked() {
                    self.sheet.zoom_by(1.2);
                }
                let percent = format!("{}%", self.sheet.percent());
                let usual = theme::toggle(ui, self.sheet.is_usual(), percent);
                if named(usual, t.usual_zoom).clicked() {
                    self.sheet.show_usual();
                }
                let smaller = ui.button(RichText::new(icon::MAGNIFYING_GLASS_MINUS).size(16.0));
                if named(smaller, t.smaller).clicked() {
                    self.sheet.zoom_by(1.0 / 1.2);
                }
            });
        });
    }

    // ---- Above everything else ----

    fn drop_overlay(&self, ui: &egui::Ui) {
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop overlay"));
        let painter = ui.ctx().layer_painter(layer);
        let area = ui.max_rect();
        painter.rect_filled(area, 0, theme::SHEET.gamma_multiply(0.9));
        painter.rect_stroke(area.shrink(10.0), 10, Stroke::new(3.0, theme::GREEN), StrokeKind::Inside);
        let text = self.text().drop_to_open;
        painter.text(area.center(), Align2::CENTER_CENTER, text, theme::bold(28.0), theme::GREEN);
    }

    fn show_toast(&mut self, ui: &egui::Ui) {
        let Some(toast) = &self.toast else { return };
        let left = toast.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            self.toast = None;
            return;
        }
        ui.ctx().request_repaint_after(left);
        let (symbol, ink, fill) = match toast.is_alert {
            true => (icon::WARNING, theme::ALERT, theme::ALERT_FILL),
            false => (icon::INFO, theme::INK, theme::SHEET),
        };
        let response = egui::Area::new(egui::Id::unique("toast"))
            .order(egui::Order::Tooltip)
            .sense(Sense::click())
            .anchor(Align2::CENTER_TOP, vec2(0.0, 60.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(1.0, ink.gamma_multiply(0.5)))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(16, 11))
                    .shadow(egui::Shadow { offset: [0, 3], blur: 14, spread: 0, color: Color32::from_black_alpha(40) })
                    .show(ui, |ui| {
                        ui.set_max_width(620.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(symbol).size(18.0).color(ink));
                            ui.add(egui::Label::new(RichText::new(&toast.text).color(theme::INK)).wrap());
                        });
                    });
            })
            .response;
        if response.clicked() {
            self.toast = None;
        }
    }

    fn dialogs(&mut self, ui: &egui::Ui) {
        if let Dialog::Exporting(job) = &self.dialog {
            match job.take_outcome() {
                Some(Ok(path)) => self.dialog = Dialog::ExportDone(path),
                Some(Err(Failure::Cancelled)) => self.dialog = Dialog::None,
                Some(Err(Failure::Other(error))) => self.dialog = Dialog::ExportFailed(error),
                None => ui.ctx().request_repaint_after(Duration::from_millis(100)),
            }
        }
        if matches!(self.dialog, Dialog::None) {
            return;
        }
        let t = self.text();
        let frame = egui::Frame::new()
            .fill(theme::SHEET)
            .stroke(Stroke::new(1.0, theme::LINE))
            .corner_radius(12)
            .inner_margin(24);
        let modal = egui::Modal::new(egui::Id::unique("dialog"))
            .frame(frame)
            .backdrop_color(Color32::from_black_alpha(90));
        let mut dialog = std::mem::replace(&mut self.dialog, Dialog::None);
        let mut is_closed = false;
        let (mut save, mut give_up, mut place) = (None, None, None);
        let response = modal.show(ui.ctx(), |ui| {
            ui.set_width(400.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            match &mut dialog {
                Dialog::None => {}
                Dialog::Unsaved(next) => {
                    ui.heading(t.unsaved_title);
                    let name = self.document.as_ref().map(|d| d.name.as_str()).unwrap_or_default();
                    let text = RichText::new(t.unsaved_body.replace("{name}", name));
                    ui.add(egui::Label::new(text.color(theme::INK_SOFT)).wrap());
                    ui.add_space(4.0);
                    theme::buttons(ui, |ui| {
                        if theme::primary_button(ui, t.save).clicked() {
                            save = Some(next.clone());
                        }
                        if ui.button(t.dont_save).clicked() {
                            give_up = Some(next.clone());
                        }
                        is_closed |= ui.button(t.cancel).clicked();
                    });
                }
                Dialog::ExportSetup(format) => {
                    ui.heading(t.export_title);
                    for (option, name) in Format::ALL.into_iter().zip(t.format_names) {
                        let is_chosen = *format == option;
                        let mark = if is_chosen { icon::RADIO_BUTTON } else { icon::CIRCLE };
                        let edge = if is_chosen { theme::GREEN } else { theme::LINE };
                        let row = Button::new(format!("{mark}  {name}"))
                            .stroke(Stroke::new(1.5, edge))
                            .right_text("")
                            .min_size(vec2(ui.available_width(), 42.0));
                        if ui.add(row).clicked() {
                            *format = option;
                        }
                    }
                    ui.add_space(4.0);
                    theme::buttons(ui, |ui| {
                        if theme::primary_button(ui, t.choose_place).clicked() {
                            place = Some(*format);
                        }
                        is_closed |= ui.button(t.cancel).clicked();
                    });
                }
                Dialog::Exporting(job) => {
                    ui.heading(t.exporting);
                    theme::progress_bar(ui, job.progress(), |_| {});
                    theme::buttons(ui, |ui| {
                        if ui.button(t.cancel).clicked() {
                            job.cancel();
                        }
                    });
                }
                Dialog::ExportDone(path) => {
                    ui.heading(format!("{}  {}", icon::CHECK_CIRCLE, t.export_done));
                    let text = RichText::new(path.to_string_lossy()).color(theme::INK_SOFT);
                    ui.add(egui::Label::new(text).wrap());
                    theme::buttons(ui, |ui| {
                        if theme::primary_button(ui, t.open_result).clicked() {
                            let _ = opener::open(&*path);
                        }
                        if ui.button(t.open_folder).clicked() {
                            let _ = opener::reveal(&*path);
                        }
                        is_closed |= ui.button(t.close).clicked();
                    });
                }
                Dialog::ExportFailed(error) => {
                    ui.heading(RichText::new(t.export_failed).color(theme::ALERT));
                    ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        ui.add(egui::Label::new(error.as_str()).selectable(true).wrap());
                    });
                    theme::buttons(ui, |ui| is_closed |= theme::primary_button(ui, t.back).clicked());
                }
            }
        });
        is_closed |= response.should_close() && !matches!(dialog, Dialog::Exporting(_));
        if !is_closed && save.is_none() && give_up.is_none() {
            self.dialog = dialog;
        }
        if let Some(next) = save {
            self.save_then(next);
        }
        if let Some(next) = give_up {
            self.go_on(next);
        }
        if let Some(format) = place {
            self.export(format);
        }
    }

    fn guard_close(&mut self, ui: &egui::Ui) {
        let is_closing = ui.input(|i| i.viewport().close_requested());
        if is_closing && !self.may_close {
            let is_changed = self.document.as_mut().is_some_and(|document| {
                document.finish_change();
                document.is_changed()
            });
            if is_changed || matches!(self.dialog, Dialog::Exporting(_)) {
                ui.ctx().send_viewport_cmd(ViewportCommand::CancelClose);
                if matches!(self.dialog, Dialog::None) {
                    self.dialog = Dialog::Unsaved(Next::Close);
                }
            }
        }
    }
}

impl eframe::App for QuickDocs {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    /// Turns keys into what they do with the clipboard. This could happen before they get here, but
    /// not with files.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        self.copied_files.clear();
        let events = std::mem::take(&mut input.events).into_iter();
        let events = events.filter_map(|event| match clipboard::wish(&event) {
            None => Some(event),
            Some(Wish::Cut) => Some(Event::Cut),
            Some(Wish::Copy) => Some(Event::Copy),
            Some(Wish::Paste) => match clipboard::read()? {
                Copied::Text(text) => Some(Event::Paste(text.replace("\r\n", "\n"))),
                Copied::Picture(picture) => Some(Event::PasteImage(picture.into())),
                Copied::Files(files) => {
                    self.copied_files = files;
                    None
                }
            },
        });
        input.events = events.collect();
    }

    /// Opens links with the program that Windows has for them.
    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        output.platform_output.commands.retain(|command| {
            let egui::OutputCommand::OpenUrl(link) = command else { return true };
            let _ = opener::open(&link.url);
            false
        });
    }
}

// ---- Small parts ----

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// A line with a file that was open before. Returns whether it was clicked.
fn recent_file(ui: &mut egui::Ui, path: &Path) -> bool {
    let folder = path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let name = RichText::new(format!("{}  {}", icon::FILE_TEXT, file_name(path))).color(theme::INK);
    let button = Button::new(name)
        .fill(theme::SHEET)
        .right_text(RichText::new(crate::store::short_path(&folder, 48)).color(theme::INK_SOFT).small())
        .truncate()
        .min_size(vec2(ui.available_width() - 14.0, 30.0));
    ui.add(button).on_hover_text(path.to_string_lossy()).clicked()
}

/// A number with commas, such as `12,345`.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A page in each design that says its name.
fn examples(t: &Text) -> Vec<(Doc, Pages)> {
    let designs = DESIGNS.iter().zip(t.design_names);
    let all = designs.map(|(design, name)| {
        let mut doc = blank::new(design);
        let [heading, text] = t.example;
        let looks = ["Title", "heading 1"].map(|look| doc.need_look(look, Kind::Paragraph));
        let known = crate::styles::Looks::new(&doc.package, doc.main());
        if let Some(body) = doc.body_mut() {
            typing::insert(body, Spot::default(), &format!("{name}\n{heading}\n{text}\n{text}"));
            for (index, look) in looks.into_iter().enumerate() {
                typing::change_paragraphs(body, index, index, &ParagraphChange::Look(look), &known);
            }
        }
        // Small margins, as the card is small as well.
        doc.change_pages(crate::edit::PageChange::Paper(330.0, 456.0));
        doc.change_pages(crate::edit::PageChange::Margins(30.0));
        let pages = Setter::default().set(&doc, None);
        (doc, pages)
    });
    all.collect()
}

/// A grid to choose the size of a new table from. Returns columns and rows after a click.
fn table_menu(ui: &mut egui::Ui, t: &'static Text) -> Option<(usize, usize)> {
    const CELL: f32 = 24.0;
    let size = vec2(TABLE.0 as f32, TABLE.1 as f32) * CELL;
    let (area, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t.table));
    let at = response.hover_pos().or(response.interact_pointer_pos());
    let chosen = at.map(|at| {
        let place = (at - area.min) / CELL;
        let count = |v: f32, most: usize| (v.floor().max(0.0) as usize + 1).min(most);
        (count(place.x, TABLE.0), count(place.y, TABLE.1))
    });
    for x in 0..TABLE.0 {
        for y in 0..TABLE.1 {
            let corner = area.min + vec2(x as f32, y as f32) * CELL;
            let rect = Rect::from_min_size(corner, Vec2::splat(CELL)).shrink(1.5);
            let is_in = chosen.is_some_and(|(columns, rows)| x < columns && y < rows);
            let (fill, edge) = match is_in {
                true => (theme::GREEN_WASH, theme::GREEN),
                false => (Color32::WHITE, theme::LINE),
            };
            ui.painter().rect(rect, 2, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        }
    }
    let (columns, rows) = chosen.unwrap_or((0, 0));
    let size = t.table_size.replace("{columns}", &columns.to_string()).replace("{rows}", &rows.to_string());
    ui.label(RichText::new(if chosen.is_some() { size } else { t.table.to_owned() }).color(theme::INK_SOFT));
    chosen.filter(|_| response.clicked())
}

/// The picture for the title bar and the taskbar.
pub fn icon(size: u32) -> egui::IconData {
    let pixels = crate::icon::draw(size);
    egui::IconData { rgba: pixels, width: size, height: size }
}
