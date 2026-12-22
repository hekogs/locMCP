#![cfg(windows)]

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::HSTRING,
};

const MAX_DIM: u32 = 4096;
const MAX_PIXELS: u64 = 8_000_000;
const MAX_TEXT: usize = 32 * 1024;
const MAX_LINES: u32 = 1024;
const ASYNC_LIMIT: Duration = Duration::from_secs(4);
static RECOGNIZER: Mutex<()> = Mutex::new(());

#[derive(Debug, Copy, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

fn crop(bmp: &[u8], region: Option<Region>) -> Result<(Region, Vec<u8>), String> {
    let invalid = "OCR_CAPTURE_INVALID";
    if bmp.len() < 54 || &bmp[..2] != b"BM" {
        return Err(invalid.into());
    }
    let field = |n| u32::from_le_bytes(bmp[n..n + 4].try_into().expect("header checked"));
    let w = field(18);
    let h = field(22);
    if field(2) as usize != bmp.len()
        || field(10) != 54
        || field(14) != 40
        || &bmp[26..30] != [1, 0, 32, 0].as_slice()
        || field(30) != 0
        || !(1..=MAX_DIM).contains(&w)
        || !(1..=MAX_DIM).contains(&h)
        || u64::from(w) * u64::from(h) > MAX_PIXELS
        || bmp.len() != 54 + (w * h * 4) as usize
    {
        return Err(invalid.into());
    }
    let r = region.unwrap_or(Region {
        x: 0,
        y: 0,
        width: w,
        height: h,
    });
    if r.width == 0
        || r.height == 0
        || r.x >= w
        || r.y >= h
        || r.width > w - r.x
        || r.height > h - r.y
    {
        return Err("OCR_REGION_OUT_OF_BOUNDS".into());
    }
    let mut out = Vec::with_capacity((r.width * r.height * 4) as usize);
    for y in r.y..r.y + r.height {
        let start = 54 + (((h - 1 - y) * w + r.x) * 4) as usize;
        let end = start + (r.width * 4) as usize;
        out.extend_from_slice(&bmp[start..end]);
    }
    Ok((r, out))
}

fn valid_language(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 85
        && tag.split('-').all(|part| {
            !part.is_empty() && part.len() <= 8 && part.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

fn append_line(out: &mut String, units: &[u16], limit: usize) -> bool {
    if !out.is_empty() {
        if out.len() >= limit {
            return false;
        }
        out.push('\n');
    }
    for ch in char::decode_utf16(units.iter().copied()) {
        let ch = ch.unwrap_or(char::REPLACEMENT_CHARACTER);
        if out.len() + ch.len_utf8() > limit {
            return false;
        }
        out.push(ch);
    }
    true
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub(crate) fn recognize_bmp(
    bmp: &[u8],
    region: Option<Region>,
    language: Option<&str>,
) -> Result<Value, String> {
    if language.is_some_and(|tag| !valid_language(tag)) {
        return Err("OCR_INVALID_LANGUAGE".into());
    }
    let _one_at_a_time = RECOGNIZER.try_lock().map_err(|_| "OCR_BUSY")?;
    let (region, pixels) = crop(bmp, region)?;
    thread::scope(|scope| {
        thread::Builder::new()
            .name("locmcp-window-ocr".into())
            .spawn_scoped(scope, move || recognize(region, pixels, language))
            .map_err(|_| "OCR_WORKER_UNAVAILABLE")?
            .join()
            .map_err(|_| "OCR_WORKER_FAILED")?
    })
}

fn recognize(region: Region, pixels: Vec<u8>, language: Option<&str>) -> Result<Value, String> {
    const NATIVE: &str = "OCR_RUNTIME_UNAVAILABLE";
    const FAILED: &str = "OCR_RECOGNITION_FAILED";
    const LANG: &str = "OCR_LANGUAGE_UNAVAILABLE";
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| NATIVE)?;
    let _apartment = Apartment;
    let max = OcrEngine::MaxImageDimension().map_err(|_| NATIVE)?;
    if region.width > max || region.height > max {
        return Err("OCR_ENGINE_SIZE_LIMIT".into());
    }
    let engine = if let Some(tag) = language {
        let h = HSTRING::from(tag);
        if !Language::IsWellFormed(&h).map_err(|_| NATIVE)? {
            return Err("OCR_INVALID_LANGUAGE".into());
        }
        let lang = Language::CreateLanguage(&h).map_err(|_| "OCR_INVALID_LANGUAGE")?;
        if !OcrEngine::IsLanguageSupported(&lang).map_err(|_| NATIVE)? {
            return Err(LANG.into());
        }
        OcrEngine::TryCreateFromLanguage(&lang).map_err(|_| LANG)?
    } else if let Ok(preferred) = OcrEngine::TryCreateFromUserProfileLanguages() {
        preferred
    } else {
        let installed = OcrEngine::AvailableRecognizerLanguages().map_err(|_| NATIVE)?;
        if installed.Size().map_err(|_| NATIVE)? == 0 {
            return Err(LANG.into());
        }
        OcrEngine::TryCreateFromLanguage(&installed.GetAt(0).map_err(|_| LANG)?)
            .map_err(|_| LANG)?
    };
    let actual = engine
        .RecognizerLanguage()
        .and_then(|lang| lang.LanguageTag())
        .map_err(|_| NATIVE)?;
    let writer = DataWriter::new().map_err(|_| NATIVE)?;
    writer.WriteBytes(&pixels).map_err(|_| FAILED)?;
    drop(pixels);
    let buffer = writer.DetachBuffer().map_err(|_| FAILED)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        region.width as i32,
        region.height as i32,
    )
    .map_err(|_| FAILED)?;
    drop(buffer);
    let operation = engine.RecognizeAsync(&bitmap).map_err(|_| FAILED)?;
    let deadline = Instant::now() + ASYNC_LIMIT;
    loop {
        match operation.Status().map_err(|_| FAILED)?.0 {
            0 if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            0 => {
                let _ = operation.Cancel();
                return Err("OCR_TIMEOUT".into());
            }
            1 => break,
            _ => return Err(FAILED.into()),
        }
    }
    let lines = operation
        .GetResults()
        .and_then(|r| r.Lines())
        .map_err(|_| FAILED)?;
    let n = lines.Size().map_err(|_| FAILED)?;
    let mut text = String::new();
    let mut truncated = n > MAX_LINES;
    for i in 0..n.min(MAX_LINES) {
        let line = lines.GetAt(i).and_then(|l| l.Text()).map_err(|_| FAILED)?;
        if !append_line(&mut text, &line, MAX_TEXT) {
            truncated = true;
            break;
        }
    }
    Ok(
        json!({"text": text, "truncated": truncated, "language": actual.to_string_lossy(), "region":region}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bmp(w: u32, h: u32) -> Vec<u8> {
        let size = 54 + (w * h * 4) as usize;
        let mut data = vec![0u8; size];
        data[..2].copy_from_slice(b"BM");
        for (pos, v) in [(2, size as u32), (10, 54), (14, 40), (18, w), (22, h)] {
            data[pos..pos + 4].copy_from_slice(&v.to_le_bytes());
        }
        data[26..30].copy_from_slice(&[1, 0, 32, 0]);
        for (i, pixel) in data[54..].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            pixel.copy_from_slice(&[i as u8, 1, 2, 255]);
        }
        data
    }

    #[test]
    fn crop_uses_top_left_and_does_not_include_neighbors() {
        let data = bmp(3, 2);
        let r = Region {
            x: 1,
            y: 0,
            width: 1,
            height: 2,
        };
        let (actual, out) = crop(&data, Some(r)).unwrap();
        assert_eq!(actual, r);
        assert_eq!(out, [4, 1, 2, 255, 1, 1, 2, 255]);
        assert_eq!(crop(&data, None).unwrap().1.len(), 24);
    }

    #[test]
    fn fail_closed_for_invalid_region_and_capture() {
        let data = bmp(2, 2);
        for (x, y, width, height) in [
            (0, 0, 0, 1),
            (0, 0, 2, 3),
            (u32::MAX, 0, 1, 1),
            (1, 1, u32::MAX, 1),
        ] {
            assert_eq!(
                crop(
                    &data,
                    Some(Region {
                        x,
                        y,
                        width,
                        height
                    })
                )
                .unwrap_err(),
                "OCR_REGION_OUT_OF_BOUNDS"
            );
        }
        assert!(crop(&data[..53], None).is_err());
        let mut malformed = data.clone();
        malformed[10] = 55;
        assert!(crop(&malformed, None).is_err());
        malformed = data.clone();
        malformed[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(crop(&malformed, None).is_err());
    }

    #[test]
    fn language_and_unicode_output_are_bounded() {
        for tag in ["", "en_US", "en--US", "ru?", "123456789"] {
            assert!(!valid_language(tag));
        }
        for tag in ["en-US", "ru", "zh-Hans-CN"] {
            assert!(valid_language(tag));
        }
        let mut text = String::new();
        assert!(append_line(&mut text, &[65], 6));
        assert!(append_line(&mut text, &[0xD83D, 0xDE00], 6));
        assert!(!append_line(&mut text, &[98], 6));
        assert_eq!(text, "A\n😀");
    }
}
