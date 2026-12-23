//! Pictures: a gallery, a viewer and an editor in the player's window (not in Vivi).
//!
//! * [`file`] reads, lists and writes picture files, [`edit`] knows the edits and draws them,
//!   `wic` borrows Windows' codecs. This file connects them to the `Photo` global
//!   (ui/state/photo.slint, drawn by ui/photo.slint).
//! * Everything that takes time runs on threads: reading folders, decoding, every preview of an
//!   edit and saving. One picture is decoded at a time; the next one is read ahead.
//! * The player hands its files to [`take`] first, so pictures arrive here from the command line,
//!   Explorer, drag and drop and the Open file dialog alike.

pub mod edit;
pub mod file;
#[cfg(windows)]
mod wic;

use crate::{AppWindow, Photo, PhotoColor, PhotoItem, PhotoLook, PhotoMode, PhotoSlider, PhotoTab};
use edit::{Crop, Edits, Kind, Mark, P};
use image::RgbaImage;
use slint::{ComponentHandle, Image, Model, ModelRc, SharedPixelBuffer, Timer, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Longest side of the picture the screen gets first, and of the editor's preview.
const SMALL: u32 = 2048;
/// Longest side of the full picture: graphics cards take no larger one.
const TEXTURE: u32 = 8192;
/// Decoded pictures kept for going back and forth.
const KEEP_BYTES: usize = 400 << 20;
/// Pictures left and right of the current one in the strip.
const STRIP: usize = 16;
/// Line widths of the drawing tools, as fractions of the picture's longer side.
const WIDTHS: [f32; 4] = [0.0025, 0.005, 0.01, 0.02];
const COLORS: [([u8; 3], &str); 8] = [
    ([0xFF, 0x5C, 0x82], "Red"),
    ([0xFF, 0xB3, 0x47], "Orange"),
    ([0xFF, 0xE4, 0x5C], "Yellow"),
    ([0x7F, 0xE3, 0xC6], "Mint"),
    ([0x5B, 0xB8, 0xFF], "Blue"),
    ([0x8E, 0x7C, 0xFF], "Violet"),
    ([0xFF, 0xFF, 0xFF], "White"),
    ([0x13, 0x0F, 0x28], "Night"),
];
const RATIOS: [&str; 9] = [
    "Free", "Original", "1:1", "4:3", "3:2", "16:9", "3:4", "2:3", "9:16",
];
const SIZES: [&str; 4] = ["Original", "3840", "1920", "1280"];

struct Loaded {
    pic: file::Pic,
    small: Arc<RgbaImage>,
}
type Read = Result<Arc<Loaded>, String>;

struct Editor {
    /// The small picture before any edit.
    base: Arc<RgbaImage>,
    /// Size of the picture in the file.
    full: (u32, u32),
    edits: Edits,
    undo: Vec<Edits>,
    redo: Vec<Edits>,
    /// What the last change was and when: one drag of a slider is one step back.
    group: (String, Option<Instant>),
    drag: Option<(edit::Grip, P, Crop)>,
    drags: u32,
    draft: Option<Mark>,
    rendering: bool,
    again: bool,
}

#[derive(Default)]
struct State {
    dir: PathBuf,
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
    newest: bool,
    /// Counts folder reads; an older one that comes late is dropped.
    listing: u64,
    /// The viewer was opened from the gallery and goes back to it.
    from_grid: bool,

    window: (usize, usize),
    asked: HashSet<usize>,
    in_flight: usize,

    want: Option<PathBuf>,
    shown: Option<(PathBuf, Arc<Loaded>)>,
    cache: VecDeque<(PathBuf, Read)>,
    reading: bool,
    read_ahead: Option<PathBuf>,
    /// Counts pictures shown; animations and full-size pictures of an older one stop.
    view: u64,

    editor: Option<Editor>,
    /// Counts editors, for previews that come back late.
    edits: u64,
}

thread_local! {
    static APP: RefCell<Option<slint::Weak<AppWindow>>> = const { RefCell::new(None) };
    static PLAYER: RefCell<std::rc::Weak<crate::Player>> = const { RefCell::new(std::rc::Weak::new()) };
    static STATE: RefCell<State> = RefCell::new(State::default());
    static LAST_TAKE: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn app() -> Option<AppWindow> {
    APP.with(|a| a.borrow().as_ref()?.upgrade())
}
fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}
/// Run `f` with the window on the UI thread (from a worker).
fn later(f: impl FnOnce(AppWindow) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(a) = app() {
            f(a);
        }
    });
}
fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}
fn image_of(i: &RgbaImage) -> Image {
    Image::from_rgba8(buffer(i))
}
fn buffer(i: &RgbaImage) -> SharedPixelBuffer<slint::Rgba8Pixel> {
    SharedPixelBuffer::clone_from_slice(i.as_raw(), i.width(), i.height())
}
fn shrink(i: &RgbaImage, longest: u32) -> RgbaImage {
    let (w, h) = i.dimensions();
    let l = w.max(h);
    if l <= longest {
        return i.clone();
    }
    let side = |v: u32| (v as u64 * longest as u64 / l as u64).max(1) as u32;
    image::imageops::thumbnail(i, side(w), side(h))
}
fn name_of(p: &Path) -> String {
    p.file_name()
        .map_or_else(|| p.to_string_lossy(), |n| n.to_string_lossy())
        .into_owned()
}

/// The user's Pictures folder (OneDrive may have moved it).
fn pictures_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(d) = wic::pictures_dir() {
        return d;
    }
    let home = crate::store::home();
    let d = home.join("Pictures");
    if d.is_dir() {
        d
    } else {
        home
    }
}

// ---------- opening ----------

/// A file the player was asked to play: true when it is a picture and opens here instead.
pub fn take(path: &str) -> bool {
    let p = Path::new(path);
    if !file::is_picture(p) || !p.is_file() {
        return false;
    }
    let Some(a) = app() else { return false };
    // Several at once (a selection, a drop): the first one shows, the rest is one key away.
    let now = Instant::now();
    let last = LAST_TAKE.with(|l| l.replace(Some(now)));
    if last.is_some_and(|l| now - l < Duration::from_millis(700)) {
        return true;
    }
    let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    unless_changed(&a, move |a| {
        with(|s| {
            s.from_grid = false;
            // It may have changed since it was last shown.
            s.cache.retain(|(q, _)| *q != p);
        });
        if a.get_mini() {
            a.global::<crate::Playback>().invoke_toggle_mini();
        }
        open(&a, p);
    });
    true
}

/// Do `f`, after asking when an edited picture would be lost.
fn unless_changed(a: &AppWindow, f: impl FnOnce(AppWindow) + 'static) {
    if with(|s| s.editor.as_ref().is_some_and(|e| !e.edits.is_none())) {
        crate::dialogs::confirm_core(
            a,
            "photo-discard",
            "Edit picture",
            "Discard your changes?",
            "This picture has changes that are not saved.",
            "Discard",
            move || {
                if let Some(a) = app() {
                    f(a);
                }
            },
        );
    } else if let Some(a) = app() {
        f(a);
    }
}

fn open(a: &AppWindow, p: PathBuf) {
    let g = a.global::<Photo>();
    let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
    with(|s| {
        s.editor = None;
        s.edits += 1;
        s.shown = None;
        s.want = Some(p.clone());
        s.read_ahead = None;
    });
    if !g.get_open() || g.get_mode() == PhotoMode::Grid {
        clear_view(&g);
    }
    g.set_save_open(false);
    g.set_mode(PhotoMode::View);
    g.set_open(true);
    g.set_name(name_of(&p).into());
    a.invoke_focus_main();
    // A film would go on unseen; music may.
    let film = PLAYER.with(|p| {
        let p = p.borrow().upgrade();
        p.filter(|_| a.global::<crate::Playback>().get_has_media())
            .filter(|_| !a.global::<crate::Viz>().get_audio())
    });
    if let Some(p) = film {
        p.set("pause", "yes");
    }
    place(a);
    read(a, dir);
    show_or_read(a);
}

fn clear_view(g: &Photo) {
    g.set_small(Image::default());
    g.set_full(Image::default());
    g.set_has_full(false);
    g.set_pw(0);
    g.set_ph(0);
    g.set_info("".into());
    g.set_error("".into());
}

/// Show the wanted picture when it is decoded, and keep the reader busy.
fn show_or_read(a: &AppWindow) {
    let ready = with(|s| {
        let want = s.want.clone()?;
        let r = s.cache.iter().find(|(p, _)| *p == want)?.1.clone();
        Some((want, r))
    });
    match ready {
        Some((p, r)) if with(|s| s.shown.as_ref().is_none_or(|(q, _)| *q != p)) => {
            show(a, p, r);
        }
        Some(_) => {}
        None => {
            let g = a.global::<Photo>();
            g.set_loading(g.get_pw() == 0);
            g.set_error("".into());
        }
    }
    pump();
}

fn show(a: &AppWindow, p: PathBuf, r: Read) {
    let g = a.global::<Photo>();
    g.set_loading(false);
    clear_view(&g);
    g.set_view_tick(g.get_view_tick() + 1);
    g.set_name(name_of(&p).into());
    let view = with(|s| {
        s.view += 1;
        s.shown = r.as_ref().ok().map(|l| (p, l.clone()));
        s.view
    });
    match r {
        Ok(l) => {
            let (w, h) = l.pic.image.dimensions();
            g.set_small(image_of(&l.small));
            g.set_pw(w as i32);
            g.set_ph(h as i32);
            g.set_info(info(w, h, Some(l.pic.bytes)).into());
            if !l.pic.frames.is_empty() {
                animate(l, view, 0);
            }
        }
        Err(e) => g.set_error(e.into()),
    }
}

fn info(w: u32, h: u32, bytes: Option<u64>) -> String {
    let size = bytes.map_or(String::new(), |b| {
        format!("  ·  {}", crate::util::human_size(b))
    });
    format!("{w} × {h}{size}")
}

fn animate(l: Arc<Loaded>, view: u64, i: usize) {
    let Some(a) = app() else { return };
    let g = a.global::<Photo>();
    if with(|s| s.view) != view || !g.get_open() {
        return;
    }
    let f = &l.pic.frames[i % l.pic.frames.len()];
    // The editor works on the first picture; the animation goes on after it.
    if g.get_mode() == PhotoMode::View {
        g.set_small(image_of(&f.image));
    }
    let time = f.time;
    Timer::single_shot(time, move || animate(l, view, i + 1));
}

/// Read the wanted picture, else the one after it.
fn pump() {
    let job = with(|s| {
        if s.reading {
            return None;
        }
        let want = s.want.clone()?;
        let has = |s: &State, p: &Path| s.cache.iter().any(|(q, _)| q == p);
        let job = if has(s, &want) {
            let i = s.files.iter().position(|f| *f == want)?;
            let next = s.files.get(i + 1)?.clone();
            let big = s
                .shown
                .as_ref()
                .is_some_and(|(_, l)| l.pic.image.len() > KEEP_BYTES / 3);
            if big
                || has(s, &next)
                || s.read_ahead.as_ref() == Some(&next)
                || file::online_only(&next)
            {
                return None;
            }
            s.read_ahead = Some(next.clone());
            next
        } else {
            want
        };
        s.reading = true;
        Some(job)
    });
    let Some(p) = job else { return };
    std::thread::spawn(move || {
        let r: Read = file::load(&p).map(|pic| {
            let small = Arc::new(shrink(&pic.image, SMALL));
            Arc::new(Loaded { pic, small })
        });
        later(move |a| {
            with(|s| {
                s.reading = false;
                keep(s, p, r);
            });
            if a.global::<Photo>().get_open() {
                show_or_read(&a);
            }
        });
    });
}

/// Put a decoded picture into the cache; the oldest go first, the wanted one never.
fn keep(s: &mut State, p: PathBuf, r: Read) {
    s.cache.retain(|(q, _)| *q != p);
    s.cache.push_back((p, r));
    let size = |r: &Read| {
        r.as_ref().map_or(0, |l| {
            let frames: usize = l.pic.frames.iter().map(|f| f.image.len()).sum();
            l.pic.image.len() + l.small.len() + frames
        })
    };
    while s.cache.iter().map(|(_, r)| size(r)).sum::<usize>() > KEEP_BYTES || s.cache.len() > 5 {
        let Some(i) = s.cache.iter().position(|(q, _)| Some(q) != s.want.as_ref()) else {
            break;
        };
        s.cache.remove(i);
    }
}

fn want_full(a: &AppWindow) {
    let Some((l, view)) = with(|s| {
        let l = s.shown.as_ref()?.1.clone();
        Some((l, s.view))
    }) else {
        return;
    };
    if l.pic.image.width() <= l.small.width() || a.global::<Photo>().get_has_full() {
        return;
    }
    std::thread::spawn(move || {
        let b = if l.pic.image.width().max(l.pic.image.height()) > TEXTURE {
            buffer(&shrink(&l.pic.image, TEXTURE))
        } else {
            buffer(&l.pic.image)
        };
        later(move |a| {
            if with(|s| s.view) == view {
                let g = a.global::<Photo>();
                g.set_full(Image::from_rgba8(b));
                g.set_has_full(true);
            }
        });
    });
}

/// Position in the folder, and the strip around it.
fn place(a: &AppWindow) {
    let g = a.global::<Photo>();
    let (i, n, part, first) = with(|s| {
        let i = s
            .want
            .as_ref()
            .and_then(|w| s.files.iter().position(|f| f == w));
        let first = i.unwrap_or(0).saturating_sub(STRIP);
        let end = (first + 2 * STRIP + 1).min(s.files.len());
        let part = if i.is_some() {
            s.files[first..end].to_vec()
        } else {
            vec![]
        };
        (i, s.files.len(), part, first)
    });
    g.set_position(
        i.map_or(String::new(), |i| format!("{} / {n}", i + 1))
            .into(),
    );
    g.set_can_prev(i.is_some_and(|i| i > 0));
    g.set_can_next(i.is_some_and(|i| i + 1 < n));
    let rows = Rc::new(VecModel::from(
        part.iter().map(|p| item(p, false)).collect::<Vec<_>>(),
    ));
    for (k, p) in part.iter().enumerate() {
        if file::online_only(p) {
            continue;
        }
        let weak = Rc::downgrade(&rows);
        let set = move |img: Image| {
            if let Some(m) = weak.upgrade() {
                set_thumb(&m, k, Some(img));
            }
        };
        if let Some(img) = crate::images::get(p, crate::images::TILE, set.clone()) {
            set(img);
        }
    }
    g.set_strip(rows.into());
    g.set_strip_current(i.unwrap_or(0) as i32 - first as i32);
}

fn item(p: &Path, folder: bool) -> PhotoItem {
    PhotoItem {
        name: name_of(p).into(),
        folder,
        thumb: Image::default(),
        has_thumb: false,
    }
}

fn set_thumb(m: &VecModel<PhotoItem>, i: usize, img: Option<Image>) {
    if let Some(mut r) = m.row_data(i) {
        r.has_thumb = img.is_some();
        r.thumb = img.unwrap_or_default();
        m.set_row_data(i, r);
    }
}

fn step(a: &AppWindow, by: i32) {
    let next = with(|s| {
        let want = s.want.as_ref()?;
        let i = s.files.iter().position(|f| f == want)? as i64 + by as i64;
        s.files
            .get(i.clamp(0, s.files.len() as i64 - 1) as usize)
            .filter(|f| *f != want)
            .cloned()
    });
    if let Some(p) = next {
        go_to(a, p);
    }
}

fn go_to(a: &AppWindow, p: PathBuf) {
    with(|s| {
        s.want = Some(p);
        s.read_ahead = None;
    });
    place(a);
    show_or_read(a);
}

// ---------- gallery ----------

/// Read `dir` on a thread, then fill the gallery and the strip.
fn read(a: &AppWindow, dir: PathBuf) {
    let g = a.global::<Photo>();
    let (n, newest) = with(|s| {
        if s.dir != dir {
            s.dirs.clear();
            s.files.clear();
        }
        s.dir = dir.clone();
        s.listing += 1;
        (s.listing, s.newest)
    });
    g.set_listing(true);
    std::thread::spawn(move || {
        let (dirs, files) = file::list(&dir, newest);
        later(move |a| {
            if with(|s| s.listing) != n {
                return;
            }
            let (d, f) = (dirs.len(), files.len());
            with(|s| {
                s.dirs = dirs;
                s.files = files;
            });
            let g = a.global::<Photo>();
            g.set_listing(false);
            let many = |n: usize, one: &str, more: &str| match n {
                0 => None,
                1 => Some(format!("1 {one}")),
                n => Some(format!("{n} {more}")),
            };
            let parts: Vec<String> = [many(d, "folder", "folders"), many(f, "picture", "pictures")]
                .into_iter()
                .flatten()
                .collect();
            g.set_summary(parts.join(", ").into());
            if g.get_mode() == PhotoMode::Grid {
                fill(&a);
            } else {
                place(&a);
                pump();
            }
        });
    });
}

/// The gallery's tiles from the state: folders, then pictures.
fn fill(a: &AppWindow) {
    let g = a.global::<Photo>();
    let (items, sel, up) = with(|s| {
        s.asked.clear();
        s.window = (0, 0);
        let mut v: Vec<PhotoItem> = s.dirs.iter().map(|p| item(p, true)).collect();
        v.extend(s.files.iter().map(|p| item(p, false)));
        let sel = s
            .want
            .as_ref()
            .and_then(|w| s.files.iter().position(|f| f == w))
            .map_or(0, |i| i + s.dirs.len());
        (v, sel, s.dir.parent().is_some())
    });
    g.set_folder(with(|s| name_of(&s.dir)).into());
    g.set_can_up(up);
    g.set_items(model(items));
    g.set_list_tick(g.get_list_tick() + 1);
    g.set_selected(-1);
    // Once the list has its new height.
    let w = a.as_weak();
    Timer::single_shot(Duration::from_millis(30), move || {
        if let Some(a) = w.upgrade() {
            a.global::<Photo>().set_selected(sel as i32);
        }
    });
}

/// Tiles `from..to` are in view: load their pictures, let go of the ones far away.
fn window(from: i32, to: i32) {
    with(|s| s.window = (from.max(0) as usize, to.max(0) as usize));
    let Some(m) = tiles() else { return };
    let far = with(|s| {
        let (a, b) = s.window;
        let (a, b) = (a.saturating_sub(200), b + 200);
        let far: Vec<usize> = s
            .asked
            .iter()
            .copied()
            .filter(|i| *i < a || *i >= b)
            .collect();
        far.iter().for_each(|i| {
            s.asked.remove(i);
        });
        far
    });
    if let Some(v) = m.as_any().downcast_ref::<VecModel<PhotoItem>>() {
        for i in far {
            set_thumb(v, i, None);
        }
    }
    feed();
}

fn tiles() -> Option<ModelRc<PhotoItem>> {
    Some(app()?.global::<Photo>().get_items())
}

/// Counts down when a requested tile picture is there, or could not be read.
struct Ticket;
impl Drop for Ticket {
    fn drop(&mut self) {
        // Later: the picture cache may still be in use right now.
        Timer::single_shot(Duration::ZERO, || {
            with(|s| s.in_flight = s.in_flight.saturating_sub(1));
            feed();
        });
    }
}

/// Ask for the pictures of the tiles in view, a few at a time, so that scrolling on does not
/// have to wait for the ones passed by.
fn feed() {
    let Some(m) = tiles() else { return };
    loop {
        let job = with(|s| {
            if s.in_flight >= 8 {
                return None;
            }
            let (from, to) = s.window;
            let d = s.dirs.len();
            let i = (from.max(d)..to.min(d + s.files.len())).find(|i| !s.asked.contains(i))?;
            s.asked.insert(i);
            Some((i, s.files[i - d].clone(), s.listing))
        });
        let Some((i, p, n)) = job else { return };
        if file::online_only(&p) {
            // It keeps its icon; opening it downloads it.
            continue;
        }
        let set = {
            let m = m.clone();
            move |img: Image| {
                let current = with(|s| s.listing == n && s.asked.contains(&i));
                if let (true, Some(v)) = (current, m.as_any().downcast_ref::<VecModel<PhotoItem>>())
                {
                    set_thumb(v, i, Some(img));
                }
            }
        };
        let ticket = Ticket;
        with(|s| s.in_flight += 1);
        let late = set.clone();
        let ready = crate::images::get(&p, crate::images::TILE, move |img| {
            let _ticket = ticket;
            late(img);
        });
        if let Some(img) = ready {
            set(img);
        }
    }
}

/// Show the gallery: the folder of the picture on screen, else the Pictures folder.
pub fn gallery(a: &AppWindow) {
    let g = a.global::<Photo>();
    let dir = with(|s| {
        s.editor = None;
        s.view += 1;
        if g.get_open() && !s.dir.as_os_str().is_empty() {
            Some(s.dir.clone())
        } else {
            s.want = None;
            None
        }
    });
    let dir = dir.unwrap_or_else(pictures_dir);
    g.set_items(model(vec![]));
    g.set_mode(PhotoMode::Grid);
    g.set_open(true);
    a.invoke_focus_main();
    enter(a, dir);
}

fn enter(a: &AppWindow, dir: PathBuf) {
    a.global::<Photo>().set_folder(name_of(&dir).into());
    read(a, dir);
}

fn open_item(a: &AppWindow, i: i32) {
    let Ok(i) = usize::try_from(i) else { return };
    let (dir, pic) = with(|s| {
        let d = s.dirs.len();
        (
            s.dirs.get(i).cloned(),
            s.files.get(i.wrapping_sub(d)).cloned(),
        )
    });
    if let Some(d) = dir {
        enter(a, d);
    } else if let Some(p) = pic {
        with(|s| s.from_grid = true);
        open(a, p);
    }
}

fn up(a: &AppWindow) {
    if let Some(d) = with(|s| s.dir.parent().map(Path::to_path_buf)) {
        enter(a, d);
    }
}

/// The back arrow and Esc: one step out.
pub fn back(a: &AppWindow) {
    let g = a.global::<Photo>();
    if g.get_save_open() {
        if !g.get_saving() {
            g.set_save_open(false);
        }
    } else if g.get_mode() == PhotoMode::Edit {
        cancel(a);
    } else if g.get_mode() == PhotoMode::View && a.window().is_fullscreen() {
        a.window().set_fullscreen(false);
        a.set_fullscreen(false);
    } else if g.get_mode() == PhotoMode::View && with(|s| s.from_grid) {
        gallery(a);
    } else {
        g.set_open(false);
        clear_view(&g);
        g.set_items(model(vec![]));
        g.set_strip(model(vec![]));
        with(|s| {
            // Decoded pictures are large; nothing of them is needed now.
            *s = State {
                newest: s.newest,
                listing: s.listing + 1,
                view: s.view + 1,
                edits: s.edits + 1,
                in_flight: s.in_flight,
                reading: s.reading,
                ..Default::default()
            };
        });
    }
    a.invoke_focus_main();
}

fn copy(a: &AppWindow) {
    let Some(l) = with(|s| Some(s.shown.as_ref()?.1.clone())) else {
        return;
    };
    let _ = a;
    std::thread::spawn(move || {
        let i = &l.pic.image;
        let done = arboard::Clipboard::new().and_then(|mut c| {
            c.set_image(arboard::ImageData {
                width: i.width() as usize,
                height: i.height() as usize,
                bytes: i.as_raw().into(),
            })
        });
        later(move |a| match done {
            Ok(()) => toast(&a, "Picture copied"),
            Err(e) => toast(&a, &format!("Could not copy the picture: {e}")),
        });
    });
}

fn toast(a: &AppWindow, text: &str) {
    crate::plugins::toast(a, text);
}

// ---------- editor ----------

fn begin(a: &AppWindow) -> bool {
    let g = a.global::<Photo>();
    let started = with(|s| {
        let l = s.shown.as_ref()?.1.clone();
        // The picture on its way is not the one on screen.
        if s.shown.as_ref().map(|x| &x.0) != s.want.as_ref() {
            return None;
        }
        s.edits += 1;
        s.editor = Some(Editor {
            base: l.small.clone(),
            full: l.pic.image.dimensions(),
            edits: Edits::default(),
            undo: vec![],
            redo: vec![],
            group: Default::default(),
            drag: None,
            drags: 0,
            draft: None,
            rendering: false,
            again: false,
        });
        Some(l)
    });
    let Some(l) = started else { return false };
    if a.window().is_fullscreen() {
        a.window().set_fullscreen(false);
        a.set_fullscreen(false);
    }
    g.set_small(image_of(&l.small));
    g.set_comparing(false);
    g.set_ratio("Free".into());
    g.set_draft("".into());
    g.set_tab(PhotoTab::Crop);
    g.set_mode(PhotoMode::Edit);
    g.set_view_tick(g.get_view_tick() + 1);
    let looks = edit::LOOKS.iter().map(|l| PhotoLook {
        label: l.label.into(),
        thumb: Image::default(),
    });
    g.set_looks(model(looks.collect()));
    sync(a);
    true
}

fn end(a: &AppWindow) {
    let g = a.global::<Photo>();
    g.set_save_open(false);
    g.set_mode(PhotoMode::View);
    let shown = with(|s| {
        s.editor = None;
        s.edits += 1;
        s.shown.take()
    });
    if let Some((p, l)) = shown {
        show(a, p, Ok(l));
    }
    a.invoke_focus_main();
}

fn cancel(a: &AppWindow) {
    unless_changed(a, |a| end(&a));
}

fn editor<T>(f: impl FnOnce(&mut Editor) -> T) -> Option<T> {
    with(|s| s.editor.as_mut().map(f))
}

/// Change the edits. Changes with the same `group` shortly after each other are one undo step.
fn change(a: &AppWindow, group: &str, f: impl FnOnce(&mut Edits)) {
    let done = editor(|e| {
        let before = e.edits.clone();
        f(&mut e.edits);
        if e.edits == before {
            return false;
        }
        let now = Instant::now();
        let same = !group.is_empty()
            && e.group.0 == group
            && e.group.1.is_some_and(|t| now - t < Duration::from_secs(2));
        if !same {
            e.undo.push(before);
            if e.undo.len() > 200 {
                e.undo.remove(0);
            }
        }
        e.group = (group.into(), Some(now));
        e.redo.clear();
        true
    });
    if done == Some(true) {
        a.global::<Photo>().set_comparing(false);
        sync(a);
        render(a);
    }
}

fn travel(a: &AppWindow, back: bool) {
    let moved = editor(|e| {
        let from = if back { &mut e.undo } else { &mut e.redo };
        let Some(old) = from.pop() else { return false };
        let now = std::mem::replace(&mut e.edits, old);
        if back { &mut e.redo } else { &mut e.undo }.push(now);
        e.group = Default::default();
        true
    });
    if moved == Some(true) {
        let g = a.global::<Photo>();
        g.set_comparing(false);
        g.set_ratio("Free".into());
        sync(a);
        render(a);
        looks(a);
    }
}

/// Put the edits into the panel.
fn sync(a: &AppWindow) {
    let g = a.global::<Photo>();
    let Some((mut e, undo, redo, full)) = editor(|e| {
        (
            e.edits.clone(),
            !e.undo.is_empty(),
            !e.redo.is_empty(),
            e.full,
        )
    }) else {
        return;
    };
    g.set_can_undo(undo);
    g.set_can_redo(redo);
    g.set_changed_any(!e.is_none());
    g.set_angle(e.angle);
    g.set_look(e.look as i32);
    let c = e.crop.unwrap_or(Crop::ALL);
    g.set_crop_x(c.x);
    g.set_crop_y(c.y);
    g.set_crop_w(c.w);
    g.set_crop_h(c.h);
    let (w, h) = e.size(full.0, full.1);
    g.set_info(info(w, h, None).into());
    let rows: Vec<PhotoSlider> = edit::SLIDERS
        .iter()
        .map(|(id, label, negative)| PhotoSlider {
            id: (*id).into(),
            label: (*label).into(),
            value: e.tune.get_mut(id).map_or(0.0, |v| *v),
            minimum: if *negative { -1.0 } else { 0.0 },
        })
        .collect();
    let m = g.get_sliders();
    if m.row_count() == rows.len() {
        // In place: the slider under the pointer has to stay the same one.
        for (i, r) in rows.into_iter().enumerate() {
            if m.row_data(i).as_ref() != Some(&r) {
                m.set_row_data(i, r);
            }
        }
    } else {
        g.set_sliders(model(rows));
    }
}

/// Draw the preview on a thread; while one is on its way, only the newest state follows.
fn render(a: &AppWindow) {
    let g = a.global::<Photo>();
    let crop = g.get_tab() != PhotoTab::Crop;
    let comparing = g.get_comparing();
    let Some((base, e, full, n)) = with(|s| {
        let n = s.edits;
        let e = s.editor.as_mut()?;
        if e.rendering {
            e.again = true;
            return None;
        }
        e.rendering = true;
        let edits = if comparing {
            Edits::default()
        } else {
            e.edits.clone()
        };
        Some((e.base.clone(), edits, e.full, n))
    }) else {
        return;
    };
    std::thread::spawn(move || {
        let b = buffer(&edit::render(&base, &e, crop));
        let (w, h) = if crop {
            e.size(full.0, full.1)
        } else {
            e.turned_size(full.0, full.1)
        };
        later(move |a| {
            if with(|s| s.edits) != n {
                return;
            }
            let (again, drawing) = editor(|e| {
                e.rendering = false;
                (std::mem::take(&mut e.again), e.draft.is_some())
            })
            .unwrap_or_default();
            let g = a.global::<Photo>();
            g.set_small(Image::from_rgba8(b));
            g.set_pw(w as i32);
            g.set_ph(h as i32);
            if again {
                render(&a);
            } else if !drawing {
                g.set_draft("".into());
            }
        });
    });
}

/// The filter tiles show the picture as it is now with each filter.
fn looks(a: &AppWindow) {
    if a.global::<Photo>().get_tab() != PhotoTab::Looks {
        return;
    }
    let Some((base, e, n)) = with(|s| {
        let n = s.edits;
        let e = s.editor.as_ref()?;
        Some((e.base.clone(), e.edits.clone(), n))
    }) else {
        return;
    };
    std::thread::spawn(move || {
        let base = shrink(&base, 320);
        for i in 0..edit::LOOKS.len() {
            let mut e = e.clone();
            e.look = i;
            let b = buffer(&edit::render(&base, &e, true));
            later(move |a| {
                let m = a.global::<Photo>().get_looks();
                if let (true, Some(mut r)) = (with(|s| s.edits) == n, m.row_data(i)) {
                    r.thumb = Image::from_rgba8(b);
                    m.set_row_data(i, r);
                }
            });
        }
    });
}

fn set_tab(a: &AppWindow, t: PhotoTab) {
    let g = a.global::<Photo>();
    let whole = |t| t == PhotoTab::Crop;
    let other_view = whole(g.get_tab()) != whole(t);
    g.set_tab(t);
    if other_view {
        g.set_view_tick(g.get_view_tick() + 1);
        render(a);
    }
    looks(a);
}

/// The chosen shape as width : height in fractions of the picture.
fn ratio(a: &AppWindow) -> Option<f32> {
    let r = a.global::<Photo>().get_ratio();
    let (w, h) = editor(|e| e.edits.turned_size(e.full.0, e.full.1))?;
    let px = if r == "Original" {
        w as f32 / h as f32
    } else {
        let (x, y) = r.split_once(':')?;
        x.parse::<f32>().ok()? / y.parse::<f32>().ok()?
    };
    Some(px * h as f32 / w as f32)
}

fn whole_is_none(c: Crop) -> Option<Crop> {
    (c.w < 0.999 || c.h < 0.999).then_some(c)
}

/// Pointer on the picture, at `x`, `y` of its `w`×`h` px on screen.
fn pointer(a: &AppWindow, what: &str, x: f32, y: f32, w: f32, h: f32) {
    if w < 1.0 || h < 1.0 {
        return;
    }
    let p = P { x: x / w, y: y / h };
    if what == "down" {
        // Out of the text field, so the keys reach the editor again.
        a.invoke_focus_main();
    }
    match a.global::<Photo>().get_tab() {
        PhotoTab::Crop => crop_pointer(a, what, p, w, h),
        PhotoTab::Draw => draw_pointer(a, what, p, w, h),
        _ => {}
    }
}

fn crop_pointer(a: &AppWindow, what: &str, p: P, w: f32, h: f32) {
    match what {
        "down" => {
            editor(|e| {
                let c = e.edits.crop.unwrap_or(Crop::ALL);
                e.drags += 1;
                e.drag = edit::grip(c, p, 16.0 / w, 16.0 / h).map(|g| (g, p, c));
            });
        }
        "move" => {
            let r = ratio(a);
            if let Some((Some((grip, from, c)), n)) = editor(|e| (e.drag, e.drags)) {
                let c = edit::drag(c, grip, p.x - from.x, p.y - from.y, r);
                editor(|e| e.group.1 = Some(Instant::now()));
                change(a, &format!("crop {n}"), |e| e.crop = whole_is_none(c));
            }
        }
        _ => {
            editor(|e| e.drag = None);
        }
    }
}

fn draw_pointer(a: &AppWindow, what: &str, p: P, w: f32, h: f32) {
    let g = a.global::<Photo>();
    let Some(kind) = Kind::parse(&g.get_tool()) else {
        return;
    };
    let Some((crop, size)) = editor(|e| {
        (
            e.edits.crop.unwrap_or(Crop::ALL),
            e.edits.turned_size(e.full.0, e.full.1),
        )
    }) else {
        return;
    };
    // On screen is the cropped picture; marks are kept in places of the whole one.
    let at = P {
        x: crop.x + p.x * crop.w,
        y: crop.y + p.y * crop.h,
    };
    match what {
        "down" => {
            let text = g.get_text().trim().to_string();
            let mark = Mark {
                kind,
                points: vec![at],
                color: COLORS[(g.get_color().max(0) as usize).min(COLORS.len() - 1)].0,
                width: WIDTHS[(g.get_width().max(0) as usize).min(WIDTHS.len() - 1)],
                text,
                turns: 0,
            };
            if kind != Kind::Text {
                editor(|e| e.draft = Some(mark));
            } else if mark.text.is_empty() {
                toast(a, "Type your text first, then click on the picture");
                return;
            } else {
                change(a, "", |e| e.marks.push(mark));
                return;
            }
        }
        "move" => {
            editor(|e| {
                if let Some(d) = &mut e.draft {
                    if kind.two_points() {
                        d.points.truncate(1);
                        d.points.push(at);
                    } else {
                        let l = d.points[d.points.len() - 1];
                        let (dx, dy) = ((at.x - l.x) / crop.w * w, (at.y - l.y) / crop.h * h);
                        if dx.hypot(dy) > 2.0 {
                            d.points.push(at);
                        }
                    }
                }
            });
        }
        _ => {
            let Some(d) = editor(|e| e.draft.take()).flatten() else {
                return;
            };
            if kind.two_points() && d.points.len() < 2 {
                g.set_draft("".into());
                return;
            }
            // The draft stays on screen until the preview has the mark.
            change(a, "", |e| e.marks.push(d));
            return;
        }
    }
    let Some(d) = editor(|e| e.draft.clone()).flatten() else {
        return;
    };
    let thick = if kind == Kind::Marker { 4.0 } else { 1.0 };
    let scale = w / (crop.w * size.0 as f32);
    let px = d.width * thick * size.0.max(size.1) as f32 * scale;
    let places: Vec<(f32, f32)> = d
        .points
        .iter()
        .map(|p| ((p.x - crop.x) / crop.w * w, (p.y - crop.y) / crop.h * h))
        .collect();
    g.set_draft_width(if kind == Kind::Hide { 1.0 } else { px });
    g.set_draft_filled(kind == Kind::Hide);
    g.set_draft(outline(kind, &places, px).into());
}

/// SVG path of a mark being drawn.
fn outline(kind: Kind, p: &[(f32, f32)], width: f32) -> String {
    let (&(ax, ay), &(bx, by)) = match (p.first(), p.last()) {
        (Some(a), Some(b)) => (a, b),
        _ => return String::new(),
    };
    match kind {
        Kind::Box | Kind::Hide => format!("M{ax} {ay}L{bx} {ay}L{bx} {by}L{ax} {by}Z"),
        Kind::Ellipse => {
            let (rx, ry) = ((bx - ax).abs() / 2.0, (by - ay).abs() / 2.0);
            let (l, r, y) = (ax.min(bx), ax.max(bx), (ay + by) / 2.0);
            format!("M{l} {y}A{rx} {ry} 0 1 0 {r} {y}A{rx} {ry} 0 1 0 {l} {y}Z")
        }
        Kind::Arrow => {
            let len = (bx - ax).hypot(by - ay).max(0.1);
            let (ux, uy) = ((bx - ax) / len, (by - ay) / len);
            let s = (width * 4.0).min(len);
            let (nx, ny) = (bx - ux * s, by - uy * s);
            let (sx, sy) = (uy * s * 0.5, ux * s * 0.5);
            format!(
                "M{ax} {ay}L{bx} {by}M{} {}L{bx} {by}L{} {}",
                nx - sx,
                ny + sy,
                nx + sx,
                ny - sy
            )
        }
        _ => {
            let mut s = format!("M{ax} {ay}");
            for q in p.windows(2) {
                let (mx, my) = ((q[0].0 + q[1].0) / 2.0, (q[0].1 + q[1].1) / 2.0);
                s += &format!("Q{} {} {mx} {my}", q[0].0, q[0].1);
            }
            s + &format!("L{} {by}", bx + if p.len() == 1 { 0.1 } else { 0.0 })
        }
    }
}

// ---------- saving ----------

fn open_sheet(a: &AppWindow) {
    let g = a.global::<Photo>();
    let Some((p, l)) = with(|s| s.shown.clone()) else {
        return;
    };
    if !g.get_changed_any() {
        return;
    }
    g.set_replaceable(l.pic.replaceable);
    let copy = file::ext(Path::new(&file::copy_name(&p)));
    g.set_quality_used(matches!(copy.as_str(), "jpg" | "jpeg" | "jfif"));
    g.set_has_details(l.pic.exif.is_some());
    g.set_size(SIZES[0].into());
    g.set_saving(false);
    g.set_save_open(true);
}

fn save_copy(a: &AppWindow) {
    let Some((p, _)) = with(|s| s.shown.clone()) else {
        return;
    };
    let name = file::copy_name(&p);
    let own = file::ext(Path::new(&name));
    let mut d = rfd::AsyncFileDialog::new()
        .set_title("Save a copy")
        .set_file_name(&name);
    if let Some(dir) = p.parent() {
        d = d.set_directory(dir);
    }
    // The picture's own format first: it is the one the dialog starts with.
    let (first, rest): (Vec<_>, Vec<_>) = file::WRITE
        .iter()
        .partition(|(_, e)| e.contains(&own.as_str()));
    for (label, exts) in first.into_iter().chain(rest) {
        d = d.add_filter(label.to_string(), exts);
    }
    let _ = a;
    crate::filepick::spawn(
        async move {
            let f = d.save_file().await;
            f.map(|f| f.path().to_path_buf()).into_iter().collect()
        },
        move |v| {
            if let (Some(a), Some(mut to)) = (app(), v.into_iter().next()) {
                if !file::can_write(&file::ext(&to)) {
                    let mut n = to.file_name().unwrap_or_default().to_os_string();
                    n.push(format!(".{own}"));
                    to.set_file_name(n);
                }
                write(&a, to);
            }
        },
    );
}

fn save_over(a: &AppWindow) {
    let Some((p, _)) = with(|s| s.shown.clone()) else {
        return;
    };
    crate::dialogs::confirm_core(
        a,
        "photo-replace",
        "Save picture",
        "Replace the original?",
        &format!(
            "{} is overwritten with the edited picture. This cannot be undone.",
            name_of(&p)
        ),
        "Replace",
        move || {
            if let Some(a) = app() {
                write(&a, p);
            }
        },
    );
}

fn write(a: &AppWindow, to: PathBuf) {
    let g = a.global::<Photo>();
    let job = with(|s| {
        let l = s.shown.as_ref()?.1.clone();
        Some((l, s.editor.as_ref()?.edits.clone(), s.edits))
    });
    let Some((l, edits, n)) = job else { return };
    if g.get_saving() {
        return;
    }
    g.set_saving(true);
    let options = file::Options {
        quality: g.get_quality() as u8,
        longest: g.get_size().parse().unwrap_or(0),
        details: g.get_details(),
    };
    std::thread::spawn(move || {
        let img = edit::render(&l.pic.image, &edits, true);
        let done = file::save(img, &l.pic, &to, options);
        later(move |a| saved(&a, to, done, n));
    });
}

fn saved(a: &AppWindow, to: PathBuf, done: Result<(), String>, n: u64) {
    let g = a.global::<Photo>();
    g.set_saving(false);
    if let Err(e) = done {
        toast(a, &e);
        return;
    }
    crate::images::forget(&to);
    let here = with(|s| {
        s.cache.retain(|(p, _)| *p != to);
        s.edits == n && s.editor.is_some()
    });
    toast(a, &format!("Saved {}", name_of(&to)));
    if here && g.get_open() {
        open(a, to);
    }
}

// ---------- keys and set-up ----------

/// Keys while pictures are in front. None: not ours, the player's keymap goes on.
pub fn key(a: &AppWindow, text: &str, shift: bool, ctrl: bool, alt: bool) -> Option<bool> {
    use crate::keymap::Action as A;
    use slint::platform::Key;
    if a.get_top_overlay() != crate::Overlay::Photo {
        return None;
    }
    // What belongs to the window works here too.
    if matches!(
        crate::keymap::lookup(text, shift, ctrl, alt),
        Some(
            A::Escape
                | A::Fullscreen
                | A::Palette
                | A::Settings
                | A::Extensions
                | A::OpenFile
                | A::Shortcuts
                | A::Quit
        )
    ) {
        return None;
    }
    let g = a.global::<Photo>();
    let is = |k: Key| text == slint::SharedString::from(k).as_str();
    let low = text.to_lowercase();
    if g.get_save_open() || alt {
        return Some(true);
    }
    match g.get_mode() {
        PhotoMode::Grid => {
            let (n, cols) = (g.get_items().row_count() as i32, g.get_columns().max(1));
            let sel = g.get_selected();
            let to = if is(Key::LeftArrow) {
                sel - 1
            } else if is(Key::RightArrow) {
                sel + 1
            } else if is(Key::UpArrow) {
                sel - cols
            } else if is(Key::DownArrow) {
                sel + cols
            } else if is(Key::Home) {
                0
            } else if is(Key::End) {
                n - 1
            } else if is(Key::Return) {
                open_item(a, sel);
                return Some(true);
            } else if is(Key::Backspace) {
                up(a);
                return Some(true);
            } else {
                return Some(true);
            };
            if (0..n).contains(&to) {
                g.set_selected(to);
            }
        }
        PhotoMode::View => {
            let zoom = |op: &str| {
                g.set_zoom_op(op.into());
                g.set_zoom_tick(g.get_zoom_tick() + 1);
            };
            if ctrl {
                match low.as_str() {
                    "c" => copy(a),
                    "+" | "=" => zoom("in"),
                    "-" => zoom("out"),
                    "0" => zoom("fit"),
                    _ => {}
                }
            } else if is(Key::LeftArrow) || is(Key::UpArrow) || is(Key::PageUp) {
                step(a, -1);
            } else if is(Key::RightArrow) || is(Key::DownArrow) || is(Key::PageDown) || low == " " {
                step(a, 1);
            } else if is(Key::Home) {
                step(a, i32::MIN / 2);
            } else if is(Key::End) {
                step(a, i32::MAX / 2);
            } else {
                match low.as_str() {
                    "+" | "=" => zoom("in"),
                    "-" => zoom("out"),
                    "0" => zoom("fit"),
                    "1" => zoom("full"),
                    "g" => gallery(a),
                    "e" => {
                        begin(a);
                    }
                    "r" => turn(a, if shift { 3 } else { 1 }),
                    _ => {}
                }
            }
        }
        PhotoMode::Edit if ctrl => match low.as_str() {
            "z" => travel(a, !shift),
            "y" => travel(a, false),
            "s" => open_sheet(a),
            _ => {}
        },
        PhotoMode::Edit => {}
    }
    Some(true)
}

fn turn(a: &AppWindow, quarters: i32) {
    if begin(a) {
        change(a, "", |e| e.rotate(quarters as u8));
    }
}

pub fn setup(app: &AppWindow, player: &Rc<crate::Player>) {
    APP.with(|a| *a.borrow_mut() = Some(app.as_weak()));
    PLAYER.with(|p| *p.borrow_mut() = Rc::downgrade(player));
    let g = app.global::<Photo>();
    let colors = COLORS.iter().map(|([r, g, b], label)| PhotoColor {
        value: slint::Color::from_rgb_u8(*r, *g, *b),
        label: (*label).into(),
    });
    g.set_colors(model(colors.collect()));
    g.set_ratios(model(RATIOS.iter().map(|r| (*r).into()).collect()));
    g.set_sizes(model(SIZES.iter().map(|r| (*r).into()).collect()));
    /// Connect a callback to a function that takes the window first.
    macro_rules! on {
        ($($name:ident($($arg:ident),*) => $do:expr;)*) => {$(
            g.$name(move |$($arg),*| {
                if let Some(a) = self::app() {
                    #[allow(clippy::redundant_closure_call)]
                    ($do)(&a);
                }
            });
        )*};
    }
    g.on_window(window);
    on! {
        on_open_item(i) => |a| open_item(a, i);
        on_up() => up;
        on_close() => back;
        on_gallery() => gallery;
        on_step(n) => |a| step(a, n);
        on_want_full() => want_full;
        on_copy() => copy;
        on_turn(n) => |a| turn(a, n);
        on_edit() => begin;
        on_set_tab(t) => |a| set_tab(a, t);
        on_undo() => |a| travel(a, true);
        on_redo() => |a| travel(a, false);
        on_cancel() => cancel;
        on_save() => open_sheet;
        on_save_copy() => save_copy;
        on_save_over() => save_over;
        on_sort() => |a: &AppWindow| {
            let dir = with(|s| {
                s.newest = !s.newest;
                a.global::<Photo>().set_newest(s.newest);
                s.dir.clone()
            });
            read(a, dir);
        };
        on_pick_folder() => |_: &AppWindow| crate::filepick::folder("Open a folder of pictures", |d| {
            if let (Some(a), Some(d)) = (self::app(), d) {
                enter(&a, d);
            }
        });
        on_strip_pick(i) => |a: &AppWindow| {
            let by = i - a.global::<Photo>().get_strip_current();
            step(a, by);
        };
        on_reveal() => |_: &AppWindow| {
            if let Some(p) = with(|s| s.want.clone()) {
                std::thread::spawn(move || crate::libview::reveal(&p.to_string_lossy()));
            }
        };
        on_slide(id, v) => |a: &AppWindow| change(a, &id, |e| {
            if let Some(x) = e.tune.get_mut(&id) {
                *x = v;
            }
        });
        on_set_angle(v) => |a: &AppWindow| change(a, "angle", |e| e.angle = v);
        on_set_look(i) => |a: &AppWindow| change(a, "", |e| {
            e.look = (i.max(0) as usize).min(edit::LOOKS.len() - 1);
        });
        on_set_ratio(r) => |a: &AppWindow| {
            a.global::<Photo>().set_ratio(r.clone());
            if let Some(r) = ratio(a) {
                change(a, "", |e| {
                    e.crop = whole_is_none(edit::with_ratio(e.crop.unwrap_or(Crop::ALL), r));
                });
            }
        };
        on_rotate(n) => |a: &AppWindow| {
            a.global::<Photo>().set_ratio("Free".into());
            change(a, "", |e| e.rotate(n as u8));
        };
        on_flip(h) => |a: &AppWindow| change(a, "", |e| {
            if h { e.flip_horizontal() } else { e.flip_vertical() }
        });
        on_compare(on) => |a: &AppWindow| {
            a.global::<Photo>().set_comparing(on);
            render(a);
        };
        on_reset() => |a: &AppWindow| {
            a.global::<Photo>().set_ratio("Free".into());
            change(a, "", |e| *e = Edits::default());
            looks(a);
        };
        on_clear_marks() => |a: &AppWindow| change(a, "", |e| e.marks.clear());
        on_pointer(what, x, y, w, h) => |a: &AppWindow| pointer(a, &what, x, y, w, h);
    }
}

/// Screenshots and tests (src/app/debug.rs): `VIVI_PHOTO=<picture or folder>`,
/// `VIVI_PHOTO_DO=<step>;…`, one step every 0.7 s, from 2.5 s on:
/// `edit`, `tab:draw`, `slide:warmth=0.5`, `look:3`, `ratio:1:1`, `rotate:1`, `angle:4`,
/// `tool:arrow`, `color:3`, `width:2`, `text:Moon`, `drag:0.1,0.1,0.5,0.6`, `key:g`, `save`,
/// `write:<file>`, `undo`.
pub fn debug(a: &AppWindow, path: &str, steps: Option<String>) {
    let p = std::path::absolute(path).unwrap_or_else(|_| path.into());
    if p.is_dir() {
        gallery(a);
        enter(a, p);
    } else {
        open(a, p);
    }
    for (i, s) in steps.unwrap_or_default().split(';').enumerate() {
        let s = s.trim().to_string();
        Timer::single_shot(Duration::from_millis(2500 + 700 * i as u64), move || {
            if let Some(a) = app() {
                debug_step(&a, &s);
            }
        });
    }
}

fn debug_step(a: &AppWindow, s: &str) {
    let g = a.global::<Photo>();
    let (what, v) = s.split_once(':').unwrap_or((s, ""));
    let n: f32 = v.parse().unwrap_or(0.0);
    match what {
        "edit" => g.invoke_edit(),
        "tab" => g.invoke_set_tab(match v {
            "adjust" => PhotoTab::Adjust,
            "looks" => PhotoTab::Looks,
            "draw" => PhotoTab::Draw,
            _ => PhotoTab::Crop,
        }),
        "slide" => {
            let (id, v) = v.split_once('=').unwrap_or((v, "0"));
            g.invoke_slide(id.into(), v.parse().unwrap_or(0.0));
        }
        "look" => g.invoke_set_look(n as i32),
        "ratio" => g.invoke_set_ratio(v.into()),
        "rotate" => g.invoke_rotate(n as i32),
        "angle" => g.invoke_set_angle(n),
        "tool" => g.set_tool(v.into()),
        "color" => g.set_color(n as i32),
        "width" => g.set_width(n as i32),
        "text" => g.set_text(v.into()),
        "drag" => {
            let v: Vec<f32> = v.split(',').filter_map(|x| x.parse().ok()).collect();
            if let [x0, y0, x1, y1] = v[..] {
                let at = |what: &str, k: f32| {
                    let (x, y) = (x0 + (x1 - x0) * k, y0 + (y1 - y0) * k);
                    g.invoke_pointer(what.into(), x * 1000.0, y * 1000.0, 1000.0, 1000.0);
                };
                at("down", 0.0);
                (1..=20).for_each(|i| at("move", i as f32 / 20.0));
                at("up", 1.0);
            }
        }
        "key" => {
            key(a, v, false, false, false);
        }
        "save" => g.invoke_save(),
        "write" => write(a, v.into()),
        "undo" => g.invoke_undo(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wanted_picture_is_never_dropped() {
        let mut s = State {
            want: Some("a".into()),
            ..Default::default()
        };
        for n in ["a", "b", "c", "d", "e", "f", "g"] {
            keep(&mut s, n.into(), Err(String::new()));
        }
        assert_eq!(s.cache.len(), 5);
        assert_eq!(s.cache[0].0, Path::new("a"));
    }

    #[test]
    fn small_copies_keep_the_shape() {
        let i = RgbaImage::new(3000, 1000);
        assert_eq!(shrink(&i, 300).dimensions(), (300, 100));
        assert_eq!(shrink(&i, 5000).dimensions(), (3000, 1000));
        assert_eq!(shrink(&RgbaImage::new(9000, 1), 100).dimensions(), (100, 1));
    }

    #[test]
    fn drafts_are_svg_paths() {
        let p = [(0.0, 0.0), (10.0, 20.0)];
        assert_eq!(outline(Kind::Box, &p, 1.0), "M0 0L10 0L10 20L0 20Z");
        for k in [Kind::Pen, Kind::Arrow, Kind::Ellipse, Kind::Hide] {
            assert!(outline(k, &p, 2.0).starts_with('M'));
            assert!(!outline(k, &p[..1], 2.0).contains("NaN"));
        }
    }
}
