use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    Security::{GetTokenInformation, TOKEN_QUERY, TokenElevation, TokenUIAccess},
    System::{
        StationsAndDesktops::{CloseDesktop, DESKTOP_READOBJECTS, OpenInputDesktop},
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

pub(crate) fn permissions() -> Value {
    let mut token = std::ptr::null_mut();
    let (elevated, ui_access) = unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            (None, None)
        } else {
            let query = |class| {
                let mut value = 0u32;
                let mut size = 0;
                let bytes = size_of::<u32>() as u32;
                let ok =
                    GetTokenInformation(token, class, (&raw mut value).cast(), bytes, &mut size);
                (ok != 0 && size == bytes).then_some(value != 0)
            };
            let result = (query(TokenElevation), query(TokenUIAccess));
            CloseHandle(token);
            result
        }
    };
    let readable = unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            false
        } else {
            CloseDesktop(desktop);
            true
        }
    };
    json!({
        "process_elevated": elevated, "process_ui_access": ui_access,
        "input_desktop_readable": readable,
        "scope":"Server process only. Null means unknown. Desktop read access does not imply input, capture or permission to control a particular window."
    })
}
