//! Picture edits (not in Vivi): what was changed ([`Edits`]) and how it is drawn ([`render`]).
//!
//! Nothing here touches the file. The original pixels stay as they are and every change renders
//! again from them, so undo only has to go back to an older [`Edits`]. Places are fractions of the
//! turned and straightened picture before the crop, so they fit the preview and the full size.

use image::{imageops, GrayImage, Luma, Rgba, RgbaImage};
use tiny_skia as sk;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct P {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Crop {
    pub const ALL: Crop = Crop {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
}

/// The sliders, each -1..1 (sharpness and vignette 0..1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tune {
    pub brightness: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub saturation: f32,
    pub warmth: f32,
    pub sharpness: f32,
    pub vignette: f32,
}

/// (id, label, whether it goes below zero), in the order the panel shows them.
pub const SLIDERS: [(&str, &str, bool); 8] = [
    ("brightness", "Brightness", true),
    ("contrast", "Contrast", true),
    ("highlights", "Highlights", true),
    ("shadows", "Shadows", true),
    ("saturation", "Saturation", true),
    ("warmth", "Warmth", true),
    ("sharpness", "Sharpness", false),
    ("vignette", "Vignette", false),
];

impl Tune {
    pub fn get_mut(&mut self, id: &str) -> Option<&mut f32> {
        Some(match id {
            "brightness" => &mut self.brightness,
            "contrast" => &mut self.contrast,
            "highlights" => &mut self.highlights,
            "shadows" => &mut self.shadows,
            "saturation" => &mut self.saturation,
            "warmth" => &mut self.warmth,
            "sharpness" => &mut self.sharpness,
            "vignette" => &mut self.vignette,
            _ => return None,
        })
    }
}

/// A filter: saturation, contrast, then a gain and a lift per colour.
#[derive(Debug)]
pub struct Look {
    pub id: &'static str,
    pub label: &'static str,
    saturation: f32,
    contrast: f32,
    gain: [f32; 3],
    lift: [f32; 3],
}

const fn look(
    id: &'static str,
    label: &'static str,
    saturation: f32,
    contrast: f32,
    gain: [f32; 3],
    lift: [f32; 3],
) -> Look {
    Look {
        id,
        label,
        saturation,
        contrast,
        gain,
        lift,
    }
}

/// The first one changes nothing.
pub const LOOKS: [Look; 9] = [
    look("", "Original", 1.0, 1.0, [1.0; 3], [0.0; 3]),
    look(
        "moonlight",
        "Moonlight",
        0.6,
        1.05,
        [0.86, 0.87, 1.08],
        [0.02, 0.01, 0.07],
    ),
    look(
        "dusk",
        "Dusk",
        0.95,
        1.02,
        [1.06, 0.9, 1.0],
        [0.05, 0.0, 0.09],
    ),
    look(
        "midnight",
        "Midnight",
        0.7,
        1.12,
        [0.62, 0.68, 0.95],
        [0.0, 0.01, 0.05],
    ),
    look(
        "dawn",
        "Dawn",
        1.05,
        0.98,
        [1.08, 1.0, 0.86],
        [0.03, 0.01, 0.0],
    ),
    look("vivid", "Vivid", 1.4, 1.12, [1.0; 3], [0.0; 3]),
    look("faded", "Faded", 0.75, 0.82, [0.97; 3], [0.05; 3]),
    look("silver", "Silver", 0.0, 1.15, [1.0; 3], [0.0; 3]),
    look(
        "sepia",
        "Sepia",
        0.0,
        0.98,
        [1.05, 0.92, 0.72],
        [0.05, 0.03, 0.01],
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pen,
    Marker,
    Arrow,
    Box,
    Ellipse,
    /// Makes an area unreadable (coarse blocks).
    Hide,
    Text,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pen" => Self::Pen,
            "marker" => Self::Marker,
            "arrow" => Self::Arrow,
            "box" => Self::Box,
            "ellipse" => Self::Ellipse,
            "hide" => Self::Hide,
            "text" => Self::Text,
            _ => return None,
        })
    }
    /// Drawn from corner to corner, not along the way.
    pub fn two_points(self) -> bool {
        matches!(self, Self::Arrow | Self::Box | Self::Ellipse | Self::Hide)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub kind: Kind,
    pub points: Vec<P>,
    pub color: [u8; 3],
    /// Line width as a fraction of the picture's longer side.
    pub width: f32,
    /// Text only; `points[0]` is its middle.
    pub text: String,
    /// Quarter turns the text went along with.
    pub turns: u8,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edits {
    /// Quarter turns to the right, before `mirror`.
    turns: u8,
    mirror: bool,
    /// Straightening in degrees; the picture is enlarged so that no corner stays empty.
    pub angle: f32,
    pub crop: Option<Crop>,
    pub tune: Tune,
    /// Index into [`LOOKS`].
    pub look: usize,
    pub marks: Vec<Mark>,
}

impl Edits {
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    fn move_places(&mut self, f: impl Fn(P) -> P) {
        if let Some(c) = &mut self.crop {
            let (a, b) = (
                f(P { x: c.x, y: c.y }),
                f(P {
                    x: c.x + c.w,
                    y: c.y + c.h,
                }),
            );
            *c = Crop {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
                w: (a.x - b.x).abs(),
                h: (a.y - b.y).abs(),
            };
        }
        for p in self.marks.iter_mut().flat_map(|m| m.points.iter_mut()) {
            *p = f(*p);
        }
    }

    /// Quarter turns to the right (3 = one to the left).
    pub fn rotate(&mut self, quarters: u8) {
        for _ in 0..quarters % 4 {
            // Mirrored, a turn to the right is one to the left underneath.
            self.turns = (self.turns + if self.mirror { 3 } else { 1 }) % 4;
            self.move_places(|p| P {
                x: 1.0 - p.y,
                y: p.x,
            });
            for m in &mut self.marks {
                m.turns = (m.turns + 1) % 4;
            }
        }
    }

    pub fn flip_horizontal(&mut self) {
        self.mirror = !self.mirror;
        self.angle = -self.angle;
        self.move_places(|p| P {
            x: 1.0 - p.x,
            y: p.y,
        });
    }

    pub fn flip_vertical(&mut self) {
        self.mirror = !self.mirror;
        self.turns = (self.turns + 2) % 4;
        self.angle = -self.angle;
        self.move_places(|p| P {
            x: p.x,
            y: 1.0 - p.y,
        });
    }

    /// Size of a `w`×`h` picture after the turns, before the crop.
    pub fn turned_size(&self, w: u32, h: u32) -> (u32, u32) {
        if self.turns % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// Size of a `w`×`h` picture after all edits.
    pub fn size(&self, w: u32, h: u32) -> (u32, u32) {
        let (w, h) = self.turned_size(w, h);
        let (_, _, w, h) = crop_px(self.crop.unwrap_or(Crop::ALL), w, h);
        (w, h)
    }
}

/// The crop in whole pixels, at least 1×1 and inside the picture.
fn crop_px(c: Crop, w: u32, h: u32) -> (u32, u32, u32, u32) {
    let x = ((c.x * w as f32).round() as u32).min(w - 1);
    let y = ((c.y * h as f32).round() as u32).min(h - 1);
    let cw = ((c.w * w as f32).round() as u32).clamp(1, w - x);
    let ch = ((c.h * h as f32).round() as u32).clamp(1, h - y);
    (x, y, cw, ch)
}

/// `src` with `e` applied. `crop: false` leaves the crop out (the crop tool shows everything).
pub fn render(src: &RgbaImage, e: &Edits, crop: bool) -> RgbaImage {
    let mut img = match e.turns % 4 {
        1 => imageops::rotate90(src),
        2 => imageops::rotate180(src),
        3 => imageops::rotate270(src),
        _ => src.clone(),
    };
    if e.mirror {
        imageops::flip_horizontal_in_place(&mut img);
    }
    if e.angle.abs() > 0.01 {
        img = straighten(&img, e.angle);
    }
    let area = e.crop.filter(|_| crop).unwrap_or(Crop::ALL);
    color(&mut img, &e.tune, &LOOKS[e.look.min(LOOKS.len() - 1)], area);
    if e.tune.sharpness > 0.0 {
        sharpen(&mut img, e.tune.sharpness);
    }
    if !e.marks.is_empty() {
        draw(&mut img, &e.marks);
    }
    let (x, y, w, h) = crop_px(area, img.width(), img.height());
    if (w, h) == img.dimensions() {
        img
    } else {
        imageops::crop_imm(&img, x, y, w, h).to_image()
    }
}

/// Run `f(y, row)` for every row of pixels, spread over the processor's cores.
fn rows(img: &mut RgbaImage, f: impl Fn(u32, &mut [u8]) + Sync) {
    let (w, h) = img.dimensions();
    let n = std::thread::available_parallelism().map_or(1, |n| n.get()) as u32;
    let per = h.div_ceil(n).max(16);
    let f = &f;
    std::thread::scope(|s| {
        for (i, part) in img.chunks_mut((per * w * 4) as usize).enumerate() {
            s.spawn(move || {
                for (j, row) in part.chunks_exact_mut((w * 4) as usize).enumerate() {
                    f(i as u32 * per + j as u32, row);
                }
            });
        }
    });
}

/// Turn by a few degrees around the middle, enlarged until the corners are filled.
fn straighten(src: &RgbaImage, degrees: f32) -> RgbaImage {
    let (w, h) = src.dimensions();
    let (fw, fh) = (w as f32, h as f32);
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (s, c) = (sin.abs(), cos.abs());
    let zoom = (c + fh / fw * s).max(c + fw / fh * s);
    let mut out = RgbaImage::new(w, h);
    rows(&mut out, |y, row| {
        let dy = (y as f32 + 0.5 - fh / 2.0) / zoom;
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let dx = (x as f32 + 0.5 - fw / 2.0) / zoom;
            let sx = (dx * cos + dy * sin + fw / 2.0 - 0.5).clamp(0.0, fw - 1.0);
            let sy = (dy * cos - dx * sin + fh / 2.0 - 0.5).clamp(0.0, fh - 1.0);
            let (x0, y0) = (sx as u32, sy as u32);
            let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
            let (tx, ty) = (sx.fract(), sy.fract());
            let (a, b) = (src.get_pixel(x0, y0), src.get_pixel(x1, y0));
            let (d, e) = (src.get_pixel(x0, y1), src.get_pixel(x1, y1));
            for i in 0..4 {
                let top = a[i] as f32 + (b[i] as f32 - a[i] as f32) * tx;
                let bottom = d[i] as f32 + (e[i] as f32 - d[i] as f32) * tx;
                px[i] = (top + (bottom - top) * ty).round() as u8;
            }
        }
    });
    out
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// Sliders and filter. `area` is what stays after the crop: the vignette darkens its corners.
fn color(img: &mut RgbaImage, t: &Tune, look: &Look, area: Crop) {
    let plain = Tune {
        sharpness: t.sharpness,
        ..Default::default()
    };
    if *t == plain && look.id.is_empty() {
        return;
    }
    let steep = |v: f32, k: f32| 0.5 + (v - 0.5) * k;
    let contrast = 1.0 + t.contrast * if t.contrast > 0.0 { 0.9 } else { 0.7 };
    let gamma = 2f32.powf(-t.brightness * 1.2);
    let warm = [1.0 + 0.18 * t.warmth, 1.0, 1.0 - 0.18 * t.warmth];
    // Brightness, contrast and warmth depend on one channel value only.
    let table: [Vec<f32>; 3] = std::array::from_fn(|i| {
        (0..256)
            .map(|v| steep((v as f32 / 255.0).powf(gamma), contrast).clamp(0.0, 1.0) * warm[i])
            .collect()
    });
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (cx, cy) = ((area.x + area.w / 2.0) * w, (area.y + area.h / 2.0) * h);
    let (rx, ry) = (area.w * w / 2.0, area.h * h / 2.0);
    rows(img, |y, row| {
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let mut c: [f32; 3] = std::array::from_fn(|i| table[i][px[i] as usize]);
            if t.shadows != 0.0 || t.highlights != 0.0 {
                let l = luma(c).clamp(0.0, 1.0);
                let new = l
                    + t.shadows * 2.0 * l * (1.0 - l).powi(3)
                    + t.highlights * 2.0 * l.powi(3) * (1.0 - l);
                if l > 0.001 {
                    c = c.map(|v| v * new / l);
                }
            }
            let l = luma(c);
            c = c.map(|v| l + (v - l) * (1.0 + t.saturation));
            let l = luma(c);
            for i in 0..3 {
                let v = l + (c[i] - l) * look.saturation;
                c[i] = steep(v, look.contrast) * look.gain[i] + look.lift[i];
            }
            if t.vignette > 0.0 {
                let (dx, dy) = ((x as f32 + 0.5 - cx) / rx, (y as f32 + 0.5 - cy) / ry);
                // 1 in the corners.
                let d = ((dx * dx + dy * dy) / 2.0).sqrt();
                let k = ((d - 0.35) / 0.65).clamp(0.0, 1.0);
                let dark = 1.0 - t.vignette * 0.85 * k * k * (3.0 - 2.0 * k);
                c = c.map(|v| v * dark);
            }
            for i in 0..3 {
                px[i] = (c[i].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    });
}

/// Unsharp mask; its radius grows with the picture, so preview and full size look alike.
fn sharpen(img: &mut RgbaImage, amount: f32) {
    let r = (img.width().max(img.height()) as f32 / 1600.0).max(0.6);
    let soft = imageops::fast_blur(img, r);
    let w = img.width() as usize * 4;
    rows(img, |y, row| {
        let blurred = &soft.as_raw()[y as usize * w..][..w];
        for (px, s) in row.chunks_exact_mut(4).zip(blurred.chunks_exact(4)) {
            for i in 0..3 {
                let d = px[i] as f32 - s[i] as f32;
                px[i] = (px[i] as f32 + d * amount * 2.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    });
}

fn draw(img: &mut RgbaImage, marks: &[Mark]) {
    for m in marks {
        match m.kind {
            Kind::Hide => hide(img, m),
            Kind::Text => text(img, m),
            _ => stroke(img, m),
        }
    }
}

/// The two corners of a mark in pixels: left, top, right, bottom.
fn corners(m: &Mark, w: f32, h: f32) -> Option<(f32, f32, f32, f32)> {
    let (a, b) = (m.points.first()?, m.points.last()?);
    Some((
        a.x.min(b.x) * w,
        a.y.min(b.y) * h,
        a.x.max(b.x) * w,
        a.y.max(b.y) * h,
    ))
}

/// Average the area in blocks so coarse that text in it cannot be guessed back.
fn hide(img: &mut RgbaImage, m: &Mark) {
    let (w, h) = img.dimensions();
    let Some((l, t, r, b)) = corners(m, w as f32, h as f32) else {
        return;
    };
    let (l, t) = (l.max(0.0) as u32, t.max(0.0) as u32);
    let (r, b) = ((r.ceil() as u32).min(w), (b.ceil() as u32).min(h));
    if r <= l || b <= t {
        return;
    }
    let block = (w.max(h) / 50).max((r - l).min(b - t) / 6).max(2);
    for y0 in (t..b).step_by(block as usize) {
        for x0 in (l..r).step_by(block as usize) {
            let (x1, y1) = ((x0 + block).min(r), (y0 + block).min(b));
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = img.get_pixel(x, y);
                    (0..4).for_each(|i| sum[i] += p[i] as u64);
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u64;
            let mean = Rgba(sum.map(|s| (s / n) as u8));
            for y in y0..y1 {
                for x in x0..x1 {
                    img.put_pixel(x, y, mean);
                }
            }
        }
    }
}

/// The line of a mark in pixels, and whether it is filled as well (arrow heads).
fn outline(m: &Mark, w: f32, h: f32, width: f32) -> Option<(sk::Path, Option<sk::Path>)> {
    let at = |p: &P| (p.x * w, p.y * h);
    let mut pb = sk::PathBuilder::new();
    let mut head = None;
    match m.kind {
        Kind::Box | Kind::Ellipse => {
            let (l, t, r, b) = corners(m, w, h)?;
            let rect = sk::Rect::from_ltrb(l, t, r.max(l + 1.0), b.max(t + 1.0))?;
            if m.kind == Kind::Box {
                pb.push_rect(rect);
            } else {
                pb.push_oval(rect);
            }
        }
        Kind::Arrow => {
            let (ax, ay) = at(m.points.first()?);
            let (bx, by) = at(m.points.last()?);
            let len = (bx - ax).hypot(by - ay);
            if len < 1.0 {
                return None;
            }
            let (ux, uy) = ((bx - ax) / len, (by - ay) / len);
            let size = (width * 4.5).min(len);
            let (nx, ny) = (bx - ux * size, by - uy * size);
            pb.move_to(ax, ay);
            pb.line_to(bx - ux * size * 0.8, by - uy * size * 0.8);
            let mut t = sk::PathBuilder::new();
            t.move_to(bx, by);
            t.line_to(nx - uy * size * 0.5, ny + ux * size * 0.5);
            t.line_to(nx + uy * size * 0.5, ny - ux * size * 0.5);
            t.close();
            head = t.finish();
        }
        _ => {
            let (x, y) = at(m.points.first()?);
            pb.move_to(x, y);
            // Through the middles between the points: a smooth line.
            for q in m.points.windows(2) {
                let ((x0, y0), (x1, y1)) = (at(&q[0]), at(&q[1]));
                pb.quad_to(x0, y0, (x0 + x1) / 2.0, (y0 + y1) / 2.0);
            }
            let (x, y) = at(m.points.last()?);
            // A single click is a dot.
            pb.line_to(x + if m.points.len() == 1 { 0.1 } else { 0.0 }, y);
        }
    }
    Some((pb.finish()?, head))
}

fn stroke(img: &mut RgbaImage, m: &Mark) {
    let (w, h) = img.dimensions();
    let marker = m.kind == Kind::Marker;
    let width = (m.width * w.max(h) as f32 * if marker { 4.0 } else { 1.0 }).max(1.0);
    let Some((path, head)) = outline(m, w as f32, h as f32, width) else {
        return;
    };
    let Some(size) = sk::IntSize::from_wh(w, h) else {
        return;
    };
    // tiny-skia wants colours multiplied by alpha; photos have none, so most skip that.
    let clear = img.pixels().any(|p| p[3] < 255);
    if clear {
        for p in img.pixels_mut() {
            let c = sk::ColorU8::from_rgba(p[0], p[1], p[2], p[3]).premultiply();
            p.0 = [c.red(), c.green(), c.blue(), c.alpha()];
        }
    }
    let raw = std::mem::take(img).into_raw();
    let Some(mut map) = sk::Pixmap::from_vec(raw, size) else {
        return;
    };
    let mut paint = sk::Paint {
        anti_alias: true,
        ..Default::default()
    };
    let [r, g, b] = m.color;
    paint.set_color_rgba8(r, g, b, if marker { 110 } else { 255 });
    let line = sk::Stroke {
        width,
        line_cap: sk::LineCap::Round,
        line_join: sk::LineJoin::Round,
        ..Default::default()
    };
    let still = sk::Transform::identity();
    map.stroke_path(&path, &paint, &line, still, None);
    if let Some(head) = head {
        map.fill_path(&head, &paint, sk::FillRule::Winding, still, None);
    }
    let raw = if clear {
        map.take_demultiplied()
    } else {
        map.take()
    };
    if let Some(done) = RgbaImage::from_raw(w, h, raw) {
        *img = done;
    }
}

/// A bold font of the system, read once.
fn font() -> Option<&'static ab_glyph::FontVec> {
    static FONT: std::sync::OnceLock<Option<ab_glyph::FontVec>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        let windows = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        let files = [
            format!(r"{windows}\Fonts\segoeuib.ttf"),
            format!(r"{windows}\Fonts\arialbd.ttf"),
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf".into(),
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf".into(),
        ];
        files
            .iter()
            .find_map(|f| ab_glyph::FontVec::try_from_vec(std::fs::read(f).ok()?).ok())
    })
    .as_ref()
}

fn text(img: &mut RgbaImage, m: &Mark) {
    use ab_glyph::{Font, ScaleFont};
    let (w, h) = img.dimensions();
    let (Some(font), Some(mid)) = (font(), m.points.first()) else {
        return;
    };
    // The width buttons also set the text size.
    let size = (m.width * 9.0 * w.max(h) as f32).max(8.0);
    let f = font.as_scaled(size);
    let (mut glyphs, mut x, mut last) = (Vec::new(), 0.0, None);
    for ch in m.text.chars() {
        let id = f.glyph_id(ch);
        if let Some(l) = last {
            x += f.kern(l, id);
        }
        glyphs.push(id.with_scale_and_position(size, ab_glyph::point(x, f.ascent())));
        x += f.h_advance(id);
        last = Some(id);
    }
    // Much longer than the picture is wide: the rest would be cut off anyway.
    let mask_w = (x.ceil() as u32 + 2).min(w.max(h) * 4);
    let mut mask = GrayImage::new(mask_w, f.height().ceil() as u32 + 2);
    for g in glyphs {
        if let Some(o) = font.outline_glyph(g) {
            let b = o.px_bounds();
            o.draw(|gx, gy, v| {
                let (px, py) = (gx as i32 + b.min.x as i32, gy as i32 + b.min.y as i32);
                if px >= 0 && py >= 0 && (px as u32) < mask.width() && (py as u32) < mask.height() {
                    let p = mask.get_pixel_mut(px as u32, py as u32);
                    *p = Luma([p[0].max((v * 255.0) as u8)]);
                }
            });
        }
    }
    let mask = match m.turns % 4 {
        1 => imageops::rotate90(&mask),
        2 => imageops::rotate180(&mask),
        3 => imageops::rotate270(&mask),
        _ => mask,
    };
    let left = (mid.x * w as f32) as i64 - mask.width() as i64 / 2;
    let top = (mid.y * h as f32) as i64 - mask.height() as i64 / 2;
    for (gx, gy, v) in mask.enumerate_pixels() {
        let (px, py) = (left + gx as i64, top + gy as i64);
        if v[0] > 0 && px >= 0 && py >= 0 && px < w as i64 && py < h as i64 {
            let p = img.get_pixel_mut(px as u32, py as u32);
            let a = v[0] as f32 / 255.0;
            for i in 0..3 {
                p[i] = (p[i] as f32 + (m.color[i] as f32 - p[i] as f32) * a).round() as u8;
            }
            p[3] = p[3].max(v[0]);
        }
    }
}

// ---------- crop tool ----------

/// Smallest side of a crop, as a fraction of the picture.
const MIN: f32 = 0.03;

/// What the pointer holds: which sides move with it (-1 left / top, 1 right / bottom, 0 none);
/// (0, 0) is the inside, which moves the whole frame.
pub type Grip = (i8, i8);

/// The grip at `p`, or None outside the frame. `tx`, `ty`: how far from a side still counts.
pub fn grip(c: Crop, p: P, tx: f32, ty: f32) -> Option<Grip> {
    let side = |v: f32, lo: f32, hi: f32, t: f32| {
        if (v - lo).abs() <= t && (v - lo).abs() <= (v - hi).abs() {
            Some(-1)
        } else if (v - hi).abs() <= t {
            Some(1)
        } else if v > lo && v < hi {
            Some(0)
        } else {
            None
        }
    };
    Some((
        side(p.x, c.x, c.x + c.w, tx)?,
        side(p.y, c.y, c.y + c.h, ty)?,
    ))
}

/// The frame `c` after its `grip` moved by (`dx`, `dy`). `ratio` is the fixed width : height in
/// picture fractions (None = free).
pub fn drag(c: Crop, grip: Grip, dx: f32, dy: f32, ratio: Option<f32>) -> Crop {
    if grip == (0, 0) {
        return Crop {
            x: (c.x + dx).clamp(0.0, 1.0 - c.w),
            y: (c.y + dy).clamp(0.0, 1.0 - c.h),
            ..c
        };
    }
    // One axis: the fixed side, how much room there is, and the new length.
    let axis = |g: i8, pos: f32, len: f32, d: f32| match g {
        -1 => (pos + len, pos + len, (len - d).clamp(MIN, pos + len)),
        1 => (pos, 1.0 - pos, (len + d).clamp(MIN, 1.0 - pos)),
        // Not held: grows around its middle when the ratio asks for it.
        _ => (
            pos + len / 2.0,
            2.0 * (pos + len / 2.0).min(1.0 - pos - len / 2.0),
            len,
        ),
    };
    let (fx, room_x, mut w) = axis(grip.0, c.x, c.w, dx);
    let (fy, room_y, mut h) = axis(grip.1, c.y, c.h, dy);
    if let Some(r) = ratio {
        if grip.0 == 0 || (grip.1 != 0 && h * r > w) {
            w = h * r;
        } else {
            h = w / r;
        }
        let k = (room_x / w).min(room_y / h).min(1.0);
        w *= k;
        h *= k;
    }
    let place = |g: i8, fixed: f32, len: f32| match g {
        -1 => fixed - len,
        1 => fixed,
        _ => fixed - len / 2.0,
    };
    Crop {
        x: place(grip.0, fx, w).max(0.0),
        y: place(grip.1, fy, h).max(0.0),
        w,
        h,
    }
}

/// The largest frame of `ratio` (in picture fractions) around the middle of `c`.
pub fn with_ratio(c: Crop, ratio: f32) -> Crop {
    let (w, h) = if ratio > 1.0 {
        (1.0, 1.0 / ratio)
    } else {
        (ratio, 1.0)
    };
    Crop {
        x: (c.x + c.w / 2.0 - w / 2.0).clamp(0.0, 1.0 - w),
        y: (c.y + c.h / 2.0 - h / 2.0).clamp(0.0, 1.0 - h),
        w,
        h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40×20 with a red top left, green top right, blue bottom left and white bottom right.
    fn quarters() -> RgbaImage {
        RgbaImage::from_fn(40, 20, |x, y| match (x < 20, y < 10) {
            (true, true) => Rgba([255, 0, 0, 255]),
            (false, true) => Rgba([0, 255, 0, 255]),
            (true, false) => Rgba([0, 0, 255, 255]),
            _ => Rgba([255; 4]),
        })
    }
    fn gray(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([120, 120, 120, 255]))
    }
    fn mark(kind: Kind, points: &[(f32, f32)]) -> Mark {
        Mark {
            kind,
            points: points.iter().map(|&(x, y)| P { x, y }).collect(),
            color: [255, 0, 0],
            width: 0.02,
            text: String::new(),
            turns: 0,
        }
    }
    fn near(a: Crop, b: Crop) {
        for (p, q) in [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)] {
            assert!((p - q).abs() < 1e-4, "{a:?} is not {b:?}");
        }
    }

    #[test]
    fn no_edits_change_no_pixel() {
        let e = Edits::default();
        assert!(e.is_none());
        assert_eq!(render(&quarters(), &e, true), quarters());
    }

    #[test]
    fn turns_and_flips_combine_like_on_the_picture() {
        // Every sequence must equal doing the same to the pixels one after another.
        type Op = (fn(&mut Edits), fn(&RgbaImage) -> RgbaImage);
        let ops: [Op; 4] = [
            (|e| e.rotate(1), |i| imageops::rotate90(i)),
            (|e| e.rotate(3), |i| imageops::rotate270(i)),
            (Edits::flip_horizontal, |i| imageops::flip_horizontal(i)),
            (Edits::flip_vertical, |i| imageops::flip_vertical(i)),
        ];
        for n in 0..256usize {
            let (mut e, mut want) = (Edits::default(), quarters());
            for k in 0..4 {
                let (edit, pixels) = &ops[n >> (2 * k) & 3];
                edit(&mut e);
                want = pixels(&want);
            }
            assert_eq!(render(&quarters(), &e, true), want, "sequence {n}");
        }
    }

    #[test]
    fn crop_and_marks_follow_turns() {
        let crop = Crop {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 0.5,
        };
        let mut e = Edits {
            crop: Some(crop),
            ..Default::default()
        };
        for turn in [
            (|e| e.rotate(1)) as fn(&mut Edits),
            Edits::flip_horizontal,
            Edits::flip_vertical,
            |e| e.rotate(3),
        ] {
            turn(&mut e);
            // Still exactly the red quarter.
            let out = render(&quarters(), &e, true);
            assert!(out.pixels().all(|p| p.0 == [255, 0, 0, 255]));
            assert_eq!(e.size(40, 20), out.dimensions());
        }
        near(e.crop.unwrap(), {
            let mut f = Edits {
                crop: Some(crop),
                ..Default::default()
            };
            f.flip_vertical();
            f.flip_horizontal();
            f.crop.unwrap()
        });
    }

    #[test]
    fn straightening_leaves_no_empty_corner() {
        let mut e = Edits::default();
        for (w, h) in [(60, 30), (30, 60)] {
            for a in [-45.0, -7.0, 12.5, 45.0] {
                e.angle = a;
                let out = render(&gray(w, h), &e, true);
                assert_eq!(out.dimensions(), (w, h));
                assert!(out.pixels().all(|p| p[3] == 255 && p[0] == 120));
            }
        }
    }

    #[test]
    fn sliders_go_the_right_way() {
        let mean = |f: fn(&mut Tune)| {
            let mut e = Edits::default();
            f(&mut e.tune);
            render(&gray(8, 8), &e, true).get_pixel(4, 4).0
        };
        assert!(mean(|t| t.brightness = 0.5)[0] > 130);
        assert!(mean(|t| t.brightness = -0.5)[0] < 110);
        assert!(mean(|t| t.shadows = 1.0)[0] > 125);
        assert!(mean(|t| t.highlights = -1.0)[0] < 115);
        let warm = mean(|t| t.warmth = 1.0);
        assert!(warm[0] > warm[2]);
        let mut e = Edits::default();
        e.tune.saturation = -1.0;
        let p = render(&quarters(), &e, true).get_pixel(0, 0).0;
        assert!(p[0] == p[1] && p[1] == p[2], "{p:?}");
        e.tune = Tune {
            vignette: 1.0,
            ..Default::default()
        };
        let out = render(&gray(40, 40), &e, true);
        assert_eq!(out.get_pixel(20, 20)[0], 120);
        assert!(out.get_pixel(0, 0)[0] < 40);
        for (id, _, _) in SLIDERS {
            assert!(Tune::default().get_mut(id).is_some(), "{id}");
        }
    }

    #[test]
    fn marks_are_drawn_where_they_were_put() {
        let red = |i: &RgbaImage, x, y| i.get_pixel(x, y)[0] > 200 && i.get_pixel(x, y)[1] < 60;
        let with = |m: Mark| {
            let e = Edits {
                marks: vec![m],
                ..Default::default()
            };
            render(&gray(200, 100), &e, true)
        };
        let pen = with(mark(Kind::Pen, &[(0.1, 0.5), (0.5, 0.5), (0.9, 0.5)]));
        assert!(red(&pen, 100, 50) && !red(&pen, 100, 20));
        let dot = with(mark(Kind::Pen, &[(0.5, 0.5)]));
        assert!(red(&dot, 100, 50));
        let boxed = with(mark(Kind::Box, &[(0.8, 0.8), (0.2, 0.2)]));
        assert!(red(&boxed, 40, 50) && !red(&boxed, 100, 50));
        let oval = with(mark(Kind::Ellipse, &[(0.2, 0.2), (0.8, 0.8)]));
        assert!(red(&oval, 100, 20) && !red(&oval, 41, 21));
        let arrow = with(mark(Kind::Arrow, &[(0.1, 0.5), (0.9, 0.5)]));
        assert!(red(&arrow, 60, 50) && red(&arrow, 172, 50));
        let marker = with(mark(Kind::Marker, &[(0.1, 0.5), (0.9, 0.5)]));
        let p = marker.get_pixel(100, 50);
        assert!(p[0] > 130 && p[1] > 40, "see-through: {p:?}");
    }

    #[test]
    fn marks_keep_transparency() {
        let clear = RgbaImage::from_pixel(100, 100, Rgba([10, 200, 10, 0]));
        let e = Edits {
            marks: vec![mark(Kind::Box, &[(0.2, 0.2), (0.8, 0.8)])],
            ..Default::default()
        };
        let out = render(&clear, &e, true);
        assert_eq!(out.get_pixel(50, 50)[3], 0);
        assert_eq!(out.get_pixel(20, 50)[3], 255);
    }

    #[test]
    fn hiding_leaves_no_detail() {
        // One pixel stripes, as fine as small text.
        let src = RgbaImage::from_fn(300, 100, |x, _| {
            let v = if x % 2 == 0 { 0 } else { 255 };
            Rgba([v, v, v, 255])
        });
        let e = Edits {
            marks: vec![mark(Kind::Hide, &[(0.2, 0.4), (0.8, 0.6)])],
            ..Default::default()
        };
        let out = render(&src, &e, true);
        for x in 61..239 {
            let v = out.get_pixel(x, 50)[0];
            assert!((110..=145).contains(&v), "{x}: {v}");
        }
        assert_eq!(out.get_pixel(100, 10), src.get_pixel(100, 10));
    }

    #[test]
    fn text_turns_with_the_picture() {
        if font().is_none() {
            return;
        }
        let mut e = Edits::default();
        e.marks.push(Mark {
            text: "Moon".into(),
            ..mark(Kind::Text, &[(0.5, 0.5)])
        });
        let first = render(&gray(300, 200), &e, true);
        let spread = |i: &RgbaImage| {
            let hit: Vec<_> = i.enumerate_pixels().filter(|p| p.2[0] > 200).collect();
            let of = |f: fn(&(u32, u32, &Rgba<u8>)) -> u32| {
                hit.iter().map(f).max().unwrap() - hit.iter().map(f).min().unwrap()
            };
            (of(|p| p.0), of(|p| p.1))
        };
        let (w, h) = spread(&first);
        assert!(w > 2 * h && h > 10, "{w}×{h}");
        e.rotate(1);
        let (w, h) = spread(&render(&gray(300, 200), &e, true));
        assert!(h > 2 * w, "{w}×{h}");
    }

    #[test]
    fn crop_frame_stays_inside_and_keeps_its_ratio() {
        let c = Crop {
            x: 0.2,
            y: 0.2,
            w: 0.4,
            h: 0.4,
        };
        assert_eq!(grip(c, P { x: 0.21, y: 0.19 }, 0.02, 0.02), Some((-1, -1)));
        assert_eq!(grip(c, P { x: 0.6, y: 0.4 }, 0.02, 0.02), Some((1, 0)));
        assert_eq!(grip(c, P { x: 0.4, y: 0.4 }, 0.02, 0.02), Some((0, 0)));
        assert_eq!(grip(c, P { x: 0.9, y: 0.4 }, 0.02, 0.02), None);
        near(
            drag(c, (0, 0), 1.0, -1.0, None),
            Crop {
                x: 0.6,
                y: 0.0,
                ..c
            },
        );
        near(
            drag(c, (1, 1), 0.1, 0.2, None),
            Crop {
                w: 0.5,
                h: 0.6,
                ..c
            },
        );
        for gx in -1..=1 {
            for gy in -1..=1 {
                for (dx, dy) in [(0.9, 0.9), (-0.9, 0.3), (0.2, -0.9), (-0.05, 0.01)] {
                    for ratio in [None, Some(1.0), Some(1.8), Some(0.4)] {
                        let c = ratio.map_or(c, |r| with_ratio(c, r * 0.999));
                        let d = drag(c, (gx, gy), dx, dy, ratio);
                        assert!(
                            d.x >= -1e-4 && d.y >= -1e-4 && d.w > 0.0 && d.h > 0.0,
                            "{d:?}"
                        );
                        assert!(d.x + d.w <= 1.001 && d.y + d.h <= 1.001, "{d:?}");
                        if let (Some(r), true) = (ratio, (gx, gy) != (0, 0)) {
                            assert!((d.w / d.h - r).abs() < 0.01, "{d:?} is not {r}");
                        }
                    }
                }
            }
        }
    }
}
