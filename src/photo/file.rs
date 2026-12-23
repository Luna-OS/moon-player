//! Reading, listing and writing picture files (not in Vivi).

use image::{
    codecs, AnimationDecoder, ColorType, DynamicImage, ImageDecoder, ImageEncoder, ImageError,
    ImageFormat, ImageReader, ImageResult, RgbaImage,
};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Read by the app itself, on every PC.
const OWN: &[&str] = &[
    "jpg", "jpeg", "jfif", "png", "webp", "gif", "bmp", "tif", "tiff", "ico",
];
/// Read through Windows, when it has the codec (the free HEIF / AV1 / JPEG XL extensions).
const SYSTEM: &[&str] = &["heic", "heif", "avif", "jxl"];

/// Every picture extension, lower case.
pub fn extensions() -> impl Iterator<Item = &'static str> {
    let system: &[&str] = if cfg!(windows) { SYSTEM } else { &[] };
    OWN.iter().chain(system).copied()
}

pub fn ext(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn is_picture(p: &Path) -> bool {
    let e = ext(p);
    extensions().any(|x| x == e)
}

/// One picture of an animation.
pub struct Frame {
    pub image: RgbaImage,
    pub time: Duration,
}

pub struct Pic {
    /// Upright: the camera's rotation is already applied. The first picture of an animation.
    pub image: RgbaImage,
    /// Two or more, or empty.
    pub frames: Vec<Frame>,
    /// Colour profile, for the saved file.
    pub icc: Option<Vec<u8>>,
    /// Date, camera, place: the EXIF block without its rotation.
    pub exif: Option<Vec<u8>>,
    /// Size of the file in bytes.
    pub bytes: u64,
    /// Saving in place loses nothing: one picture of 8 bits in a format the app writes.
    pub replaceable: bool,
}

/// All pictures of an animation together may take this much memory; the rest is left out.
const ANIMATION_BYTES: usize = 400 << 20;

/// The picture in `p` without rotation, colour profile and so on (thumbnails).
pub fn decode(p: &Path) -> ImageResult<DynamicImage> {
    Ok(read(p)?.0)
}

struct Meta {
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
    format: Option<ImageFormat>,
    eight_bit: bool,
}

fn read(p: &Path) -> ImageResult<(DynamicImage, Meta)> {
    let own = read_own(p);
    if own.is_err() {
        if let Some(img) = system(p) {
            let meta = Meta {
                icc: None,
                exif: None,
                format: None,
                eight_bit: true,
            };
            return Ok((img.into(), meta));
        }
    }
    own
}

fn read_own(p: &Path) -> ImageResult<(DynamicImage, Meta)> {
    let reader = ImageReader::open(p)?.with_guessed_format()?;
    let format = reader.format();
    let mut d = reader.into_decoder()?;
    let orientation = d.orientation()?;
    let mut exif = d.exif_metadata().ok().flatten();
    if let Some(e) = &mut exif {
        let _ = image::metadata::Orientation::remove_from_exif_chunk(e);
        drop_preview(e);
    }
    // Saved files are RGB; a grey or CMYK profile would break them.
    let icc = d.icc_profile().ok().flatten();
    let icc = icc.filter(|i| i.get(16..20) == Some(b"RGB "));
    let eight_bit = matches!(
        d.color_type(),
        ColorType::L8 | ColorType::La8 | ColorType::Rgb8 | ColorType::Rgba8
    );
    let mut img = DynamicImage::from_decoder(d)?;
    img.apply_orientation(orientation);
    let meta = Meta {
        icc,
        exif,
        format,
        eight_bit,
    };
    Ok((img, meta))
}

#[cfg(windows)]
fn system(p: &Path) -> Option<RgbaImage> {
    super::wic::decode(p)
}
#[cfg(not(windows))]
fn system(_: &Path) -> Option<RgbaImage> {
    None
}

pub fn load(p: &Path) -> Result<Pic, String> {
    let bytes = std::fs::metadata(p)
        .map_err(|_| "This file is not there any more".to_string())?
        .len();
    let (img, meta) = read(p).map_err(|e| match e {
        ImageError::Limits(_) => "This picture is too large to open".to_string(),
        _ if SYSTEM.contains(&ext(p).as_str()) => format!(
            "Windows has no codec for .{} yet. Install it from the Microsoft Store.",
            ext(p)
        ),
        e => {
            eprintln!("moon: picture {}: {e}", p.display());
            "This file is damaged or not a picture".to_string()
        }
    })?;
    let frames = meta.format.map(|f| frames(p, f)).unwrap_or_default();
    let writable = matches!(
        meta.format,
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Bmp)
    );
    Ok(Pic {
        image: img.into_rgba8(),
        replaceable: writable && meta.eight_bit && frames.is_empty(),
        frames,
        icc: meta.icc,
        exif: meta.exif,
        bytes,
    })
}

fn frames(p: &Path, format: ImageFormat) -> Vec<Frame> {
    let open = || Some(std::io::BufReader::new(std::fs::File::open(p).ok()?));
    let decoded = (|| {
        let file = open()?;
        Some(match format {
            ImageFormat::Gif => codecs::gif::GifDecoder::new(file).ok()?.into_frames(),
            ImageFormat::WebP => {
                let d = codecs::webp::WebPDecoder::new(file).ok()?;
                if !d.has_animation() {
                    return None;
                }
                d.into_frames()
            }
            ImageFormat::Png => {
                let d = codecs::png::PngDecoder::new(file).ok()?;
                if !d.is_apng().ok()? {
                    return None;
                }
                d.apng().ok()?.into_frames()
            }
            _ => return None,
        })
    })();
    let (mut out, mut bytes) = (Vec::new(), 0);
    for f in decoded.into_iter().flatten().map_while(Result::ok) {
        let time = Duration::from(f.delay());
        let image = f.into_buffer();
        bytes += image.len();
        if bytes > ANIMATION_BYTES {
            break;
        }
        // Browsers read "no time" as a tenth of a second too.
        let time = if time < Duration::from_millis(20) {
            Duration::from_millis(100)
        } else {
            time
        };
        out.push(Frame { image, time });
    }
    if out.len() < 2 {
        out.clear();
    }
    out
}

/// Take the small preview picture out of an EXIF block: it shows the picture before the edit,
/// also what was cropped away or hidden.
fn drop_preview(exif: &mut [u8]) {
    let little = exif.starts_with(b"II");
    let u16_at = |e: &[u8], at: usize| {
        let b: [u8; 2] = e.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        } as usize)
    };
    let u32_at = |e: &[u8], at: usize| {
        let b: [u8; 4] = e.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        } as usize)
    };
    let mut cut = || {
        let first = u32_at(exif, 4)?;
        let link = first.checked_add(2 + 12 * u16_at(exif, first)?)?;
        let second = u32_at(exif, link)?;
        if second == 0 {
            return None;
        }
        let (mut start, mut len) = (0, 0);
        for i in 0..u16_at(exif, second)? {
            let at = second + 2 + 12 * i;
            match u16_at(exif, at)? {
                0x0201 => start = u32_at(exif, at + 8)?,
                0x0202 => len = u32_at(exif, at + 8)?,
                _ => {}
            }
        }
        exif.get_mut(link..link + 4)?.fill(0);
        let end = start.saturating_add(len).min(exif.len());
        exif.get_mut(start..end)?.fill(0);
        Some(())
    };
    let _ = cut();
}

/// How a picture is written.
#[derive(Clone, Copy)]
pub struct Options {
    /// JPEG only, 1..100.
    pub quality: u8,
    /// Longest side in pixels (0 = as it is).
    pub longest: u32,
    /// Keep date, camera and place.
    pub details: bool,
}

/// Formats [`save`] writes: extension and name in the file dialog.
pub const WRITE: [(&str, &[&str]); 5] = [
    ("JPEG", &["jpg", "jpeg", "jfif"]),
    ("PNG", &["png"]),
    ("WebP, lossless", &["webp"]),
    ("TIFF", &["tif", "tiff"]),
    ("BMP", &["bmp"]),
];

pub fn can_write(ext: &str) -> bool {
    WRITE.iter().any(|(_, e)| e.contains(&ext))
}

/// Write `img` to `to`. The old file stays untouched until the new one is complete.
pub fn save(img: RgbaImage, from: &Pic, to: &Path, o: Options) -> Result<(), String> {
    let mut img = img;
    let longest = img.width().max(img.height());
    if o.longest > 0 && longest > o.longest {
        let side = |v: u32| ((v as f64 * o.longest as f64 / longest as f64).round() as u32).max(1);
        img = image::imageops::resize(
            &img,
            side(img.width()),
            side(img.height()),
            image::imageops::FilterType::Lanczos3,
        );
    }
    let mut name = std::ffi::OsString::from(".");
    name.push(to.file_name().unwrap_or_default());
    name.push(".part");
    let part = to.with_file_name(name);
    let done = encode(img, from, &part, &ext(to), o)
        .and_then(|()| std::fs::rename(&part, to).map_err(ImageError::IoError));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map_err(|e| match e {
        ImageError::IoError(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            "Windows does not allow writing here".into()
        }
        e => format!("Could not save: {e}"),
    })
}

fn encode(img: RgbaImage, from: &Pic, part: &Path, ext: &str, o: Options) -> ImageResult<()> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(part)?);
    let clear = img.pixels().any(|p| p[3] < 255);
    let jpeg = matches!(ext, "jpg" | "jpeg" | "jfif");
    let img = if clear && !jpeg {
        DynamicImage::ImageRgba8(img)
    } else {
        // JPEG knows no transparency: put it on white.
        let mut rgb = image::RgbImage::new(img.width(), img.height());
        for (to, p) in rgb.pixels_mut().zip(img.pixels()) {
            let a = p[3] as u32;
            to.0 = std::array::from_fn(|i| ((p[i] as u32 * a + 255 * (255 - a)) / 255) as u8);
        }
        DynamicImage::ImageRgb8(rgb)
    };
    fn write<E: ImageEncoder>(
        mut e: E,
        img: &DynamicImage,
        from: &Pic,
        details: bool,
    ) -> ImageResult<()> {
        // Not every format takes them.
        if let Some(icc) = &from.icc {
            let _ = e.set_icc_profile(icc.clone());
        }
        if let (Some(exif), true) = (&from.exif, details) {
            let _ = e.set_exif_metadata(exif.clone());
        }
        img.write_with_encoder(e)
    }
    let f = &mut file;
    match ext {
        "png" => write(codecs::png::PngEncoder::new(f), &img, from, o.details)?,
        "webp" => write(
            codecs::webp::WebPEncoder::new_lossless(f),
            &img,
            from,
            o.details,
        )?,
        "tif" | "tiff" => write(codecs::tiff::TiffEncoder::new(f), &img, from, o.details)?,
        "bmp" => write(codecs::bmp::BmpEncoder::new(f), &img, from, o.details)?,
        _ => write(
            codecs::jpeg::JpegEncoder::new_with_quality(f, o.quality.clamp(1, 100)),
            &img,
            from,
            o.details,
        )?,
    }
    let file = file.into_inner().map_err(|e| e.into_error())?;
    file.sync_all()?;
    Ok(())
}

// ---------- folders ----------

/// Folders and pictures in `dir` (nothing hidden), by name as Explorer sorts them, or newest first.
pub fn list(dir: &Path, newest: bool) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let Ok(m) = std::fs::metadata(&p) else {
            continue;
        };
        if hidden(&p, &m) {
            continue;
        }
        let time = m.modified().unwrap_or(std::time::UNIX_EPOCH);
        if m.is_dir() {
            dirs.push((time, p));
        } else if is_picture(&p) {
            files.push((time, p));
        }
    }
    let name = |p: &Path| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    for v in [&mut dirs, &mut files] {
        v.sort_by_cached_key(|(_, p)| Natural(name(p)));
        if newest {
            v.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
        }
    }
    let paths = |v: Vec<(_, PathBuf)>| v.into_iter().map(|(_, p)| p).collect();
    (paths(dirs), paths(files))
}

fn hidden(p: &Path, m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 2;
        if m.file_attributes() & HIDDEN != 0 {
            return true;
        }
    }
    let _ = m;
    p.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

/// Only a placeholder of a file in OneDrive: reading it would download it.
pub fn online_only(p: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const RECALL_ON_OPEN: u32 = 0x4_0000;
        const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
        std::fs::metadata(p)
            .is_ok_and(|m| m.file_attributes() & (RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0)
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        false
    }
}

/// A name that sorts "2.jpg" before "10.jpg" and ignores case.
#[derive(PartialEq, Eq)]
pub struct Natural(pub String);

impl Ord for Natural {
    fn cmp(&self, o: &Self) -> Ordering {
        let (mut a, mut b) = (self.0.chars().peekable(), o.0.chars().peekable());
        fn number(c: &mut std::iter::Peekable<std::str::Chars>) -> String {
            let mut n = String::new();
            while let Some(d) = c.next_if(char::is_ascii_digit) {
                n.push(d);
            }
            n.trim_start_matches('0').to_string()
        }
        loop {
            let order = match (a.peek().copied(), b.peek().copied()) {
                (None, None) => return self.0.cmp(&o.0),
                (x, y) if x.is_none() || y.is_none() => return x.cmp(&y),
                (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                    let (m, n) = (number(&mut a), number(&mut b));
                    m.len().cmp(&n.len()).then(m.cmp(&n))
                }
                _ => {
                    let (x, y) = (a.next(), b.next());
                    let low = |c: Option<char>| c.and_then(|c| c.to_lowercase().next());
                    low(x).cmp(&low(y))
                }
            };
            if order != Ordering::Equal {
                return order;
            }
        }
    }
}
impl PartialOrd for Natural {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// A free name for the copy: `Moon edited.jpg`, then `Moon edited 2.jpg` …
pub fn copy_name(p: &Path) -> String {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let e = match ext(p).as_str() {
        e if can_write(e) => e.to_string(),
        "gif" | "ico" => "png".into(),
        _ => "jpg".into(),
    };
    let first = format!("{stem} edited.{e}");
    std::iter::once(first.clone())
        .chain((2..1000).map(|n| format!("{stem} edited {n}.{e}")))
        .find(|n| !p.with_file_name(n).exists())
        .unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("moon-photo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    const BEST: Options = Options {
        quality: 95,
        longest: 0,
        details: true,
    };
    fn pic(image: RgbaImage) -> Pic {
        Pic {
            image,
            frames: vec![],
            icc: None,
            exif: None,
            bytes: 0,
            replaceable: true,
        }
    }
    /// EXIF with rotation 6 (a quarter turn), a camera name and a preview of four bytes.
    fn exif() -> Vec<u8> {
        let mut e = b"II*\0\x08\0\0\0".to_vec();
        let mut dir = |tags: &[(u16, u16, u32, u32)], next: u32| {
            e.extend((tags.len() as u16).to_le_bytes());
            for (tag, kind, n, v) in tags {
                e.extend(tag.to_le_bytes());
                e.extend(kind.to_le_bytes());
                e.extend(n.to_le_bytes());
                e.extend(v.to_le_bytes());
            }
            e.extend(next.to_le_bytes());
        };
        dir(&[(0x010F, 2, 4, 0x006E_6F4D), (0x0112, 3, 1, 6)], 38);
        dir(&[(0x0201, 4, 1, 68), (0x0202, 4, 1, 4)], 0);
        e.extend(b"PREV");
        e
    }

    #[test]
    fn every_format_can_be_read_back() {
        let d = dir("formats");
        let img = RgbaImage::from_fn(64, 48, |x, y| Rgba([x as u8 * 3, y as u8 * 4, 90, 255]));
        for (_, exts) in WRITE {
            for e in exts {
                let p = d.join(format!("a.{e}"));
                save(img.clone(), &pic(img.clone()), &p, BEST).unwrap();
                let back = load(&p).unwrap();
                assert_eq!(back.image.dimensions(), (64, 48), "{e}");
                let (a, b) = (back.image.get_pixel(30, 20), img.get_pixel(30, 20));
                assert!((0..3).all(|i| a[i].abs_diff(b[i]) < 12), "{e}: {a:?} {b:?}");
                assert!(is_picture(&p) && back.bytes > 0);
                assert_eq!(back.replaceable, !e.starts_with("tif"));
            }
        }
        // Nothing half written stays behind.
        assert!(std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .all(|f| !f.file_name().to_string_lossy().ends_with(".part")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn rotation_is_applied_once_and_details_stay() {
        let d = dir("exif");
        let img = RgbaImage::from_pixel(40, 20, Rgba([9, 9, 9, 255]));
        let (a, b, c) = (d.join("a.jpg"), d.join("b.jpg"), d.join("c.jpg"));
        let mut from = pic(img.clone());
        from.exif = Some(exif());
        save(img, &from, &a, BEST).unwrap();
        let p = load(&a).unwrap();
        assert_eq!(p.image.dimensions(), (20, 40));
        assert_eq!(decode(&a).unwrap().height(), 40);
        save(p.image.clone(), &p, &b, BEST).unwrap();
        let q = load(&b).unwrap();
        assert_eq!(q.image.dimensions(), (20, 40));
        let has = |f: &Path, s: &[u8]| {
            let b = std::fs::read(f).unwrap();
            b.windows(s.len()).any(|w| w == s)
        };
        assert!(has(&b, b"Mon\0"), "camera is gone");
        assert!(has(&a, b"PREV") && !has(&b, b"PREV"), "old preview stayed");
        let plain = Options {
            details: false,
            ..BEST
        };
        save(p.image.clone(), &p, &c, plain).unwrap();
        assert!(!has(&c, b"Mon\0"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn damaged_exif_is_left_alone() {
        let whole = exif();
        for n in 0..whole.len() {
            drop_preview(&mut whole[..n].to_vec());
        }
        let mut wild = whole;
        wild[4..8].fill(0xFF);
        drop_preview(&mut wild);
    }

    #[test]
    fn transparent_becomes_white_in_jpeg_and_size_is_limited() {
        let d = dir("size");
        let img = RgbaImage::from_pixel(300, 100, Rgba([0, 0, 0, 0]));
        let small = Options {
            longest: 150,
            ..BEST
        };
        save(img.clone(), &pic(img.clone()), &d.join("a.jpg"), small).unwrap();
        let p = load(&d.join("a.jpg")).unwrap().image;
        assert_eq!(p.dimensions(), (150, 50));
        assert!(p.get_pixel(5, 5)[0] > 250);
        save(img.clone(), &pic(img), &d.join("a.png"), BEST).unwrap();
        assert_eq!(load(&d.join("a.png")).unwrap().image.get_pixel(5, 5)[3], 0);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_failed_save_keeps_the_old_file() {
        let d = dir("fail");
        let to = d.join("a.png");
        // A folder in the way: the rename at the end fails.
        std::fs::create_dir(&to).unwrap();
        std::fs::write(to.join("x"), "x").unwrap();
        let img = RgbaImage::new(4, 4);
        assert!(save(img.clone(), &pic(img), &to, BEST).is_err());
        assert!(to.join("x").exists());
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn animations_have_all_their_pictures() {
        let d = dir("gif");
        let p = d.join("a.gif");
        {
            let mut e = codecs::gif::GifEncoder::new(std::fs::File::create(&p).unwrap());
            for v in [0, 120, 250] {
                let f = image::Frame::from_parts(
                    RgbaImage::from_pixel(8, 8, Rgba([v, v, v, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(200, 1),
                );
                e.encode_frame(f).unwrap();
            }
        }
        let a = load(&p).unwrap();
        assert_eq!(a.frames.len(), 3);
        assert_eq!(a.frames[1].time, Duration::from_millis(200));
        assert!(!a.replaceable);
        assert_eq!(copy_name(&p), "a edited.png");
        std::fs::write(d.join("b.jpg"), "no picture").unwrap();
        assert!(load(&d.join("b.jpg")).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn folders_are_sorted_like_in_explorer() {
        let d = dir("list");
        for n in [
            "10.png",
            "2.PNG",
            "1.jpg",
            "b.webp",
            "A.gif",
            "notes.txt",
            ".x.png",
        ] {
            std::fs::write(d.join(n), "").unwrap();
        }
        for n in ["Trip 12", "Trip 3"] {
            std::fs::create_dir(d.join(n)).unwrap();
        }
        let names = |v: Vec<PathBuf>| {
            v.iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let (dirs, files) = list(&d, false);
        assert_eq!(names(dirs), ["Trip 3", "Trip 12"]);
        assert_eq!(
            names(files),
            ["1.jpg", "2.PNG", "10.png", "A.gif", "b.webp"]
        );
        let old = std::time::SystemTime::now() - Duration::from_secs(900);
        let f = std::fs::File::options()
            .append(true)
            .open(d.join("1.jpg"))
            .unwrap();
        f.set_modified(old).unwrap();
        assert_eq!(names(list(&d, true).1).last().unwrap(), "1.jpg");
        std::fs::write(d.join("1 edited.jpg"), "").unwrap();
        assert_eq!(copy_name(&d.join("1.jpg")), "1 edited 2.jpg");
        std::fs::remove_dir_all(d).unwrap();
    }
}
