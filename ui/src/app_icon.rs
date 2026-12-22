use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ptr;
use windows_sys::Win32::{
    Foundation::HWND,
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        DestroyIcon, GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsWindow,
        LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_GETICON,
        WM_SETICON,
    },
};

const APP_ICON_ID: u16 = 101;

fn resource_id(id: u16) -> *const u16 {
    usize::from(id) as *const u16
}

struct Icon {
    kind: usize,
    handle: HICON,
    previous: HICON,
}

pub struct WindowIcons {
    window: HWND,
    small: Option<Icon>,
    large: Option<Icon>,
}

impl WindowIcons {
    pub fn install(window: &gpui::Window) -> Option<Self> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::Win32(raw) = handle.as_raw() else {
            return None;
        };
        let window = raw.hwnd.get() as HWND;
        let module = unsafe { GetModuleHandleW(ptr::null()) };
        let attach = |kind, width, height| unsafe {
            let handle = LoadImageW(
                module,
                resource_id(APP_ICON_ID),
                IMAGE_ICON,
                GetSystemMetrics(width),
                GetSystemMetrics(height),
                0,
            ) as HICON;
            if handle.is_null() {
                return None;
            }
            let previous = SendMessageW(window, WM_SETICON, kind, handle as isize) as HICON;
            Some(Icon {
                kind,
                handle,
                previous,
            })
        };
        Some(Self {
            window,
            small: attach(ICON_SMALL as usize, SM_CXSMICON, SM_CYSMICON),
            large: attach(ICON_BIG as usize, SM_CXICON, SM_CYICON),
        })
    }

    pub fn small(&self) -> Option<HICON> {
        self.small.as_ref().map(|icon| icon.handle)
    }
}

impl Drop for WindowIcons {
    fn drop(&mut self) {
        for icon in [&self.small, &self.large].into_iter().flatten() {
            unsafe {
                if IsWindow(self.window) != 0
                    && SendMessageW(self.window, WM_GETICON, icon.kind, 0) as HICON == icon.handle
                {
                    SendMessageW(self.window, WM_SETICON, icon.kind, icon.previous as isize);
                }
                DestroyIcon(icon.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::{
        FindResourceW, LoadResource, LockResource, SizeofResource,
    };

    #[test]
    fn embedded_icon_frames_match_user_asset() {
        const SOURCE: &[u8] = include_bytes!("../../Image/locMCP.ico");
        const RT_ICON: u16 = 3;
        const RT_GROUP_ICON: u16 = 14;
        let module = unsafe { GetModuleHandleW(ptr::null()) };
        let resource = |kind, id| unsafe {
            let info = FindResourceW(module, resource_id(id), resource_id(kind));
            assert!(!info.is_null(), "Missing icon resource {kind}/{id}");
            let len = SizeofResource(module, info) as usize;
            let handle = LoadResource(module, info);
            assert!(!handle.is_null());
            let bytes = LockResource(handle) as *const u8;
            assert!(!bytes.is_null() && len > 0);
            std::slice::from_raw_parts(bytes, len)
        };
        let le16 = |bytes: &[u8]| u16::from_le_bytes(bytes.try_into().unwrap()) as usize;
        let le32 = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap()) as usize;
        let group = resource(RT_GROUP_ICON, APP_ICON_ID);
        assert_eq!(&group[..6], &SOURCE[..6]);
        let count = le16(&SOURCE[4..6]);
        assert!(count > 0);
        assert_eq!(group.len(), 6 + count * 14);
        for i in 0..count {
            let original = &SOURCE[6 + i * 16..6 + (i + 1) * 16];
            let embedded = &group[6 + i * 14..6 + (i + 1) * 14];
            assert_eq!(&embedded[..12], &original[..12]);
            let id = le16(&embedded[12..14]) as u16;
            let len = le32(&original[8..12]);
            let offset = le32(&original[12..16]);
            assert_eq!(resource(RT_ICON, id), &SOURCE[offset..offset + len]);
        }
    }
}
