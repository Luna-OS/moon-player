//! Pictures Windows can read and the app cannot: HEIC of an iPhone, AVIF, JPEG XL. The codecs are
//! Windows' own (Windows Imaging Component), so nothing of them is in the app. Also the place of
//! the user's Pictures folder, which only Windows knows.

use std::path::{Path, PathBuf};
use windows::core::HSTRING;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Shell::{FOLDERID_Pictures, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

/// The first picture in `p`; None when Windows has no codec for it. Call it on a worker thread.
pub fn decode(p: &Path) -> Option<image::RgbaImage> {
    // Windows asks for a path without the `\\?\` that std::fs::canonicalize adds.
    let path = p.to_string_lossy();
    let path = HSTRING::from(path.strip_prefix(r"\\?\").unwrap_or(&path));
    // SAFETY: plain COM calls; every object is released when it goes out of scope, and the
    // buffer passed to CopyPixels has the size that belongs to the stride.
    unsafe {
        // Already done on this thread is fine too.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromFilename(&path, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let rgba = factory.CreateFormatConverter().ok()?;
        rgba.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        let (mut w, mut h) = (0, 0);
        rgba.GetSize(&mut w, &mut h).ok()?;
        // The same limit as for the app's own formats.
        let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        if len == 0 || len > 512 << 20 {
            return None;
        }
        let mut px = vec![0; len];
        rgba.CopyPixels(std::ptr::null(), w * 4, &mut px).ok()?;
        image::RgbaImage::from_raw(w, h, px)
    }
}

/// The Pictures folder, also when OneDrive or the user moved it.
pub fn pictures_dir() -> Option<PathBuf> {
    // SAFETY: the returned string is ours to read and to free.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?;
        let dir = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        dir.map(PathBuf::from).filter(|d| d.is_dir())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_reads_a_picture() {
        let p = std::env::temp_dir().join(format!("moon-wic-{}.png", std::process::id()));
        let img = image::RgbaImage::from_fn(30, 20, |x, y| {
            image::Rgba([x as u8 * 8, y as u8 * 12, 77, 255])
        });
        img.save(&p).unwrap();
        assert_eq!(super::decode(&p), Some(img));
        std::fs::write(&p, "no picture").unwrap();
        assert_eq!(super::decode(&p), None);
        std::fs::remove_file(p).unwrap();
    }
}
