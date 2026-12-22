#![cfg(windows)]
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    Storage::Xps::PrintWindow,
    UI::WindowsAndMessaging::{GetWindowRect, IsIconic},
};
struct WindowDc(HWND, HDC);
impl Drop for WindowDc {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(self.0, self.1);
        }
    }
}
struct MemDc(HDC);
impl Drop for MemDc {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.0);
        }
    }
}
struct Bitmap(HBITMAP);
impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}
pub(crate) fn capture_window(hwnd: HWND) -> Result<Vec<u8>, String> {
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        if IsIconic(hwnd) != 0 || GetWindowRect(hwnd, &mut rect) == 0 {
            return Err("WINDOW_NOT_CAPTURABLE".into());
        }
        let w = rect.right.saturating_sub(rect.left);
        let h = rect.bottom.saturating_sub(rect.top);
        capture_region(Some(hwnd), 0, 0, w, h)
    }
}

pub(crate) fn capture_monitor(id: &str) -> Result<Vec<u8>, String> {
    let find = || {
        crate::monitors::list()?
            .into_iter()
            .find(|m| m.monitor_id == id)
            .ok_or_else(|| "Unknown or changed monitor_id".to_string())
    };
    let m = find()?;
    let bmp = capture_region(None, m.x, m.y, m.width, m.height)?;
    find()?;
    Ok(bmp)
}

fn capture_region(window: Option<HWND>, x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>, String> {
    unsafe {
        if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) || (w as u64 * h as u64) > 8_847_360
        {
            return Err("CAPTURE_SIZE_LIMIT".into());
        }
        let dc = match window {
            Some(hwnd) => WindowDc(hwnd, GetWindowDC(hwnd)),
            None => WindowDc(std::ptr::null_mut(), GetDC(std::ptr::null_mut())),
        };
        if dc.1.is_null() {
            return Err("WINDOW_DC_FAILED".into());
        }
        let bitmap = Bitmap(CreateCompatibleBitmap(dc.1, w, h));
        if bitmap.0.is_null() {
            return Err("BITMAP_FAILED".into());
        }
        let mem = MemDc(CreateCompatibleDC(dc.1));
        if mem.0.is_null() {
            return Err("MEMORY_DC_FAILED".into());
        }
        let old = SelectObject(mem.0, bitmap.0);
        if old.is_null() || old as isize == -1 {
            return Err("BITMAP_SELECT_FAILED".into());
        }
        let drawn = match window {
            Some(hwnd) => PrintWindow(hwnd, mem.0, 2),
            None => BitBlt(mem.0, 0, 0, w, h, dc.1, x, y, SRCCOPY | CAPTUREBLT),
        };
        SelectObject(mem.0, old);
        if drawn == 0 {
            return Err(if window.is_some() {
                "PRINT_WINDOW_FAILED"
            } else {
                "MONITOR_CAPTURE_FAILED"
            }
            .into());
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w;
        info.bmiHeader.biHeight = h;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        if GetDIBits(
            mem.0,
            bitmap.0,
            0,
            h as u32,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        ) != h
        {
            return Err("BITMAP_READ_FAILED".into());
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        let size = 54 + pixels.len() as u32;
        let mut out = Vec::with_capacity(size as usize);
        out.extend(b"BM");
        out.extend(size.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(54u32.to_le_bytes());
        out.extend(40u32.to_le_bytes());
        out.extend(w.to_le_bytes());
        out.extend(h.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend((pixels.len() as u32).to_le_bytes());
        out.extend([0u8; 16]);
        out.extend(pixels);
        Ok(out)
    }
}
pub(crate) fn bmp_to_png(bmp: &[u8]) -> Result<Vec<u8>, String> {
    if bmp.len() < 54 || &bmp[..2] != b"BM" {
        return Err("Invalid BMP".into());
    }
    let w = u32::from_le_bytes(bmp[18..22].try_into().unwrap());
    let h = u32::from_le_bytes(bmp[22..26].try_into().unwrap());
    if w == 0
        || h == 0
        || w > 4096
        || h > 4096
        || u64::from(w) * u64::from(h) > 8_847_360
        || bmp.len() != 54 + w as usize * h as usize * 4
    {
        return Err("Invalid BMP dimensions".into());
    }
    let stride = w as usize * 4;
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for row in bmp[54..].chunks_exact(stride).rev() {
        for pixel in row.as_chunks::<4>().0 {
            rgb.extend([pixel[2], pixel[1], pixel[0]]);
        }
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&rgb).map_err(|e| e.to_string())?;
    }
    if out.len() > 4 * 1024 * 1024 {
        return Err("PNG exceeds 4 MiB capture limit".into());
    }
    Ok(out)
}
#[cfg(test)]
mod tests {
    #[test]
    fn png_conversion() {
        let mut bmp = vec![0u8; 58];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&1u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1u32.to_le_bytes());
        bmp[54..58].copy_from_slice(&[20, 40, 60, 255]);
        let png = super::bmp_to_png(&bmp).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(&buf[..info.buffer_size()], &[60, 40, 20]);
    }
}
