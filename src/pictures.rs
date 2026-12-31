//! Draws pages in the background, so that the window never waits for them.

use crate::package::Package;
use crate::pages::Page;
use crate::render;
use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

const WORKERS: usize = 3;

/// What a picture is for. Each place keeps its last picture until there is a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// A page of the open document.
    Page(usize),
    /// An example of a design for new documents.
    Design(usize),
}

/// Two pictures of a page are the same if all of this is. Holding on to the page means that its
/// address stays its own.
#[derive(Clone)]
struct Key {
    page: Arc<Page>,
    width: u32,
}

impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        Arc::ptr_eq(&self.page, &other.page) && self.width == other.width
    }
}

struct Work {
    place: Place,
    key: Key,
    package: Package,
}

#[derive(Default)]
struct Queue {
    work: Vec<Work>,
    is_closed: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

struct Entry {
    /// What is shown, or being drawn.
    key: Key,
    texture: Option<TextureHandle>,
    is_done: bool,
}

pub struct Pictures {
    ctx: egui::Context,
    queue: Shared,
    results: Receiver<(Place, Key, ColorImage)>,
    entries: HashMap<Place, Entry>,
}

impl Pictures {
    pub fn new(ctx: &egui::Context) -> Pictures {
        let queue = Shared::default();
        let (sender, results) = channel();
        for _ in 0..WORKERS {
            let (queue, sender, ctx) = (queue.clone(), sender.clone(), ctx.clone());
            std::thread::spawn(move || draw_all(&queue, &sender, &ctx));
        }
        Pictures { ctx: ctx.clone(), queue, results, entries: HashMap::new() }
    }

    /// The best picture there is right now. If it is not the right one, that is made next.
    pub fn get(&mut self, place: Place, page: &Arc<Page>, package: &Package, width: u32) -> Option<egui::TextureId> {
        self.receive();
        let key = Key { page: page.clone(), width: width.clamp(16, 6000) };
        if self.entries.get(&place).is_none_or(|entry| entry.key != key) {
            let new = || Entry { key: key.clone(), texture: None, is_done: false };
            let entry = self.entries.entry(place).or_insert_with(new);
            (entry.key, entry.is_done) = (key.clone(), false);
            let (queue, bell) = &*self.queue;
            let mut queue = queue.lock().unwrap();
            // Nobody needs the older version any more.
            queue.work.retain(|work| work.place != place);
            queue.work.push(Work { place, key, package: package.clone() });
            bell.notify_one();
        }
        self.entries.get(&place)?.texture.as_ref().map(TextureHandle::id)
    }

    fn receive(&mut self) {
        while let Ok((place, key, image)) = self.results.try_recv() {
            let Some(entry) = self.entries.get_mut(&place) else { continue };
            let is_current = entry.key == key;
            // An older version is still better than nothing while the new one is on its way.
            if !is_current && entry.is_done {
                continue;
            }
            entry.is_done |= is_current;
            match &mut entry.texture {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => {
                    let name = format!("{place:?}");
                    entry.texture = Some(self.ctx.load_texture(name, image, TextureOptions::LINEAR));
                }
            }
        }
    }

    /// Forgets all pages except for these, which are near to what is on screen.
    pub fn keep(&mut self, pages: RangeInclusive<usize>) {
        let is_kept = |place: &Place| !matches!(place, Place::Page(index) if !pages.contains(index));
        self.queue.0.lock().unwrap().work.retain(|work| is_kept(&work.place));
        self.entries.retain(|place, _| is_kept(place));
    }

    /// Forgets all pictures, for another file.
    pub fn clear(&mut self) {
        self.queue.0.lock().unwrap().work.clear();
        self.entries.clear();
    }

    /// True when all pictures on screen are ready. Used by tests.
    pub fn is_idle(&mut self) -> bool {
        self.receive();
        self.entries.values().all(|entry| entry.is_done)
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let (queue, bell) = &*self.queue;
        let mut queue = queue.lock().unwrap();
        queue.work.clear();
        queue.is_closed = true;
        bell.notify_all();
    }
}

fn draw_all(shared: &Shared, sender: &Sender<(Place, Key, ColorImage)>, ctx: &egui::Context) {
    let (queue, bell) = &**shared;
    loop {
        let work = {
            let mut queue = queue.lock().unwrap();
            loop {
                if queue.is_closed {
                    return;
                }
                // The one that was asked for last is what somebody looks at now.
                if let Some(work) = queue.work.pop() {
                    break work;
                }
                queue = bell.wait(queue).unwrap();
            }
        };
        let Work { place, key, package } = work;
        // A page that cannot be drawn must not take the whole program down.
        let draw = std::panic::AssertUnwindSafe(|| render::picture(&key.page, &package, key.width));
        let image = match std::panic::catch_unwind(draw) {
            Ok(pixels) => {
                let size = [pixels.width() as usize, pixels.height() as usize];
                ColorImage::from_rgba_premultiplied(size, pixels.data())
            }
            Err(_) => ColorImage::filled([16, 16], Color32::WHITE),
        };
        if sender.send((place, key, image)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}
