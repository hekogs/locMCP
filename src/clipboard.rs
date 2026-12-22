#![cfg(windows)]
#[path = "clipboard_image.rs"]
mod image;
use base64::{Engine, engine::general_purpose::STANDARD};
use image::Image;
use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HGLOBAL, HWND},
    System::{
        DataExchange::*,
        Memory::*,
        Ole::{CF_DIB, CF_UNICODETEXT},
    },
    UI::WindowsAndMessaging::*,
};
const LIMIT: usize = 16 * 1024;
struct Owner(HWND);
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
struct Open;
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
struct Allocation(HGLOBAL);
impl Drop for Allocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                GlobalFree(self.0);
            }
        }
    }
}
fn encode(value: &str) -> Result<Vec<u16>, String> {
    if value.contains('\0') || value.len() > LIMIT {
        return Err("Clipboard text exceeds limit or contains NUL".into());
    }
    Ok(value.encode_utf16().chain(Some(0)).collect())
}
fn owner() -> Result<Owner, String> {
    let class: [u16; 7] = [83, 84, 65, 84, 73, 67, 0];
    let owner = Owner(unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    });
    if owner.0.is_null() {
        return Err("Clipboard owner window creation failed".into());
    }
    Ok(owner)
}
impl Open {
    fn new(hwnd: HWND) -> Result<Self, String> {
        if unsafe { OpenClipboard(hwnd) } == 0 {
            return Err("Clipboard busy".into());
        }
        Ok(Self)
    }
    fn bytes(&self, fmt: u32, max: usize) -> Result<Vec<u8>, String> {
        unsafe {
            let h = GetClipboardData(fmt);
            copy_block(h, max)
        }
    }
}

unsafe fn copy_block(h: HGLOBAL, max: usize) -> Result<Vec<u8>, String> {
    unsafe {
        if h.is_null() {
            return Err("Clipboard format unavailable".into());
        }
        let n = GlobalSize(h);
        if n == 0 || n > max {
            return Err("Clipboard data exceeds limit".into());
        }
        let p = GlobalLock(h).cast::<u8>();
        if p.is_null() {
            return Err("Clipboard lock failed".into());
        }
        let bytes = std::slice::from_raw_parts(p, n).to_vec();
        GlobalUnlock(h);
        Ok(bytes)
    }
}
impl Allocation {
    fn from_bytes(data: &[u8]) -> Result<Self, String> {
        unsafe {
            let m = Self(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len()));
            if m.0.is_null() {
                return Err("Clipboard allocation failed".into());
            }
            let p = GlobalLock(m.0).cast::<u8>();
            if p.is_null() {
                return Err("Clipboard memory lock failed".into());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            GlobalUnlock(m.0);
            Ok(m)
        }
    }
}
fn png_format() -> u32 {
    unsafe { RegisterClipboardFormatW([80u16, 78, 71, 0].as_ptr()) }
}
fn decode_text(bytes: &[u8]) -> Result<String, String> {
    let mut wide = Vec::new();
    for &p in bytes.as_chunks::<2>().0 {
        let c = u16::from_le_bytes(p);
        if c == 0 {
            let text = String::from_utf16(&wide).map_err(|_| "Invalid Unicode text")?;
            if text.len() > LIMIT {
                return Err("Clipboard text exceeds limit".into());
            }
            return Ok(text);
        }
        wide.push(c);
    }
    Err("Clipboard text missing terminator".into())
}
fn read(image: bool, check: &impl Fn() -> Result<(), String>) -> Result<Value, String> {
    let clip = Open::new(std::ptr::null_mut())?;
    check()?;
    if !image {
        let bytes = clip.bytes(CF_UNICODETEXT as u32, LIMIT * 2 + 2)?;
        return Ok(json!({"text":decode_text(&bytes)?}));
    }
    let fmt = png_format();
    let native = fmt != 0 && unsafe { IsClipboardFormatAvailable(fmt) } != 0;
    let bytes = if native {
        clip.bytes(fmt, image::PNG_LIMIT + 4096)?
    } else {
        clip.bytes(CF_DIB as u32, image::DIB_LIMIT)?
    };
    drop(clip);
    let pixels = if native {
        Image::from_png(&bytes)?
    } else {
        Image::from_dib(&bytes)?
    };
    Ok(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(pixels.png()?)}))
}

fn prepare(args: &Value, image: bool) -> Result<Vec<(u32, Allocation)>, String> {
    if !image {
        if args.get("data").is_some() {
            return Err("Use format=image for PNG data".into());
        }
        let wide = encode(args["text"].as_str().ok_or("Missing clipboard text")?)?;
        let bytes: Vec<u8> = wide.into_iter().flat_map(u16::to_le_bytes).collect();
        return Ok(vec![(
            CF_UNICODETEXT as u32,
            Allocation::from_bytes(&bytes)?,
        )]);
    }
    if args.get("text").is_some() {
        return Err("Choose either image or text".into());
    }
    let data = args["data"]
        .as_str()
        .filter(|v| v.len() <= 1_398_104)
        .ok_or("Expected base64 PNG up to 1 MiB")?;
    let raw = STANDARD.decode(data).map_err(|_| "Invalid base64")?;
    if raw.len() > 1024 * 1024 {
        return Err("PNG exceeds 1 MiB".into());
    }
    let pixels = Image::from_png(&raw)?;
    let fmt = png_format();
    if fmt == 0 {
        return Err("PNG clipboard format unavailable".into());
    }
    Ok(vec![
        (fmt, Allocation::from_bytes(&pixels.png()?)?),
        (CF_DIB as u32, Allocation::from_bytes(&pixels.dib())?),
    ])
}

pub(crate) fn execute(
    name: &str,
    args: &Value,
    check: impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    check()?;
    let image = match args.get("format").map(Value::as_str) {
        None | Some(Some("text")) => false,
        Some(Some("image")) => true,
        _ => return Err("Expected format=text or image".into()),
    };
    let formats = match name {
        "agent_clipboard_read" => {
            let value = read(image, &check)?;
            check()?;
            return Ok(value);
        }
        "agent_clipboard_write" => prepare(args, image)?,
        "agent_clipboard_clear"
            if ["text", "data", "format"]
                .iter()
                .all(|k| args.get(k).is_none()) =>
        {
            Vec::new()
        }
        _ => return Err("Invalid clipboard request".into()),
    };
    let owner = owner()?;
    let _clip = Open::new(owner.0)?;
    check()?;
    if unsafe { EmptyClipboard() } == 0 {
        return Err("Clipboard clear failed".into());
    }
    let cleared = formats.is_empty();
    for (fmt, mut memory) in formats {
        if unsafe { SetClipboardData(fmt, memory.0) }.is_null() {
            return Err(
                "Clipboard changed but at least one format failed. Inspect before retrying.".into(),
            );
        }
        memory.0 = std::ptr::null_mut();
    }
    Ok(json!({"ok":true,"cleared":cleared}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prepare_clipboard_formats_without_opening_the_clipboard() {
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 2, 2);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12])
                .unwrap();
        }
        let encoded = STANDARD.encode(&png);
        let items = prepare(&json!({"data":encoded}), true).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].0, png_format());
        assert_eq!(items[1].0, CF_DIB as u32);
        let png = unsafe { copy_block(items[0].1.0, image::PNG_LIMIT) }.unwrap();
        let dib = unsafe { copy_block(items[1].1.0, image::DIB_LIMIT) }.unwrap();
        assert_eq!(
            Image::from_png(&png).unwrap().png().unwrap(),
            Image::from_dib(&dib).unwrap().png().unwrap()
        );
        assert!(unsafe { copy_block(items[1].1.0, 4) }.is_err());
        assert!(prepare(&json!({"data":encoded,"text":"wrong"}), true).is_err());
        assert!(prepare(&json!({"data":encoded}), false).is_err());
        assert!(prepare(&json!({"data":"AA=="}), true).is_err());
        assert!(prepare(&json!({"data":"a".repeat(1_398_105)}), true).is_err());
        assert!(execute("agent_clipboard_clear", &json!({}), || Err("Denied".into())).is_err());
    }
    #[test]
    fn private_text_format_roundtrip() {
        let text = "Привет 🦀";
        let formats = prepare(&json!({"text":text}), false).unwrap();
        assert_eq!(formats[0].0, CF_UNICODETEXT as u32);
        let bytes = unsafe { copy_block(formats[0].1.0, LIMIT * 2 + 2) }.unwrap();
        assert_eq!(decode_text(&bytes).unwrap(), text);
        assert!(decode_text(&[65, 0]).is_err());
        assert!(decode_text(&[0, 216, 0, 0]).is_err());
    }
    #[test]
    #[ignore = "requires permission to create a private noninteractive Windows station"]
    fn isolated_win32_clipboard() {
        use windows_sys::Win32::System::StationsAndDesktops::*;
        const CHILD: &str = "LOCMCP_PRIVATE_CLIPBOARD_TEST";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env(CHILD, "1")
                .args([
                    "--ignored",
                    "--exact",
                    "clipboard::tests::isolated_win32_clipboard",
                    "--nocapture",
                ])
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let name = format!("locmcp_clip_{}", uuid::Uuid::new_v4().simple());
        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
        unsafe {
            let access = WINSTA_ACCESSCLIPBOARD
                | WINSTA_CREATEDESKTOP
                | WINSTA_READATTRIBUTES
                | WINSTA_ACCESSGLOBALATOMS;
            let station = CreateWindowStationW(wide.as_ptr(), 0, access as u32, std::ptr::null());
            assert!(!station.is_null(), "{}", std::io::Error::last_os_error());
            assert_ne!(SetProcessWindowStation(station), 0);
        }
        let desktop = crate::private_desktop::Desktop::create().unwrap();
        desktop.bind().unwrap();
        let check = || -> Result<(), String> {
            let mut buf = [0u16; 96];
            let mut needed = 0;
            let ok = unsafe {
                GetUserObjectInformationW(
                    GetProcessWindowStation(),
                    UOI_NAME,
                    buf.as_mut_ptr().cast(),
                    std::mem::size_of_val(&buf) as u32,
                    &mut needed,
                )
            };
            if ok == 0 || !buf.starts_with(&wide) {
                return Err("Unexpected clipboard station".into());
            }
            Ok(())
        };
        check().unwrap();
        execute("agent_clipboard_write", &json!({"text":"Привет 🦀"}), check).unwrap();
        assert!(
            execute(
                "agent_clipboard_write",
                &json!({"format":"image","data":"not a png"}),
                check
            )
            .is_err()
        );
        assert_eq!(
            execute("agent_clipboard_read", &json!({}), check).unwrap()["text"],
            "Привет 🦀"
        );
        let mut png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[5, 10, 20, 128])
                .unwrap();
        }
        let data = json!({"format":"image","data":STANDARD.encode(&png)});
        execute("agent_clipboard_write", &data, check).unwrap();
        let read = execute("agent_clipboard_read", &json!({"format":"image"}), check).unwrap();
        assert_eq!(read["mimeType"], "image/png");
        let raw = STANDARD.decode(read["data"].as_str().unwrap()).unwrap();
        let mut decoder = png::Decoder::new(raw.as_slice()).read_info().unwrap();
        let mut pixel = [0; 4];
        decoder.next_frame(&mut pixel).unwrap();
        assert_eq!(pixel, [5, 10, 20, 128]);
        assert_ne!(unsafe { IsClipboardFormatAvailable(CF_DIB as u32) }, 0);
        execute("agent_clipboard_clear", &json!({}), check).unwrap();
        assert_eq!(unsafe { CountClipboardFormats() }, 0);
    }

    #[test]
    fn encoding() {
        assert_eq!(super::encode("A🦀").unwrap(), vec![65, 0xd83e, 0xdd80, 0]);
        assert!(super::encode("a\0b").is_err());
        assert!(super::encode(&"a".repeat(16385)).is_err());
    }
}
