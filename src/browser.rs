use std::path::PathBuf;
#[derive(Clone, Debug)]
pub struct Browser {
    pub name: &'static str,
    pub path: PathBuf,
}
pub fn discover() -> Vec<Browser> {
    let mut found = Vec::new();
    for (name, relative) in [
        ("Microsoft Edge", "Microsoft/Edge/Application/msedge.exe"),
        ("Google Chrome", "Google/Chrome/Application/chrome.exe"),
        ("Chromium", "Chromium/Application/chrome.exe"),
        ("Brave", "BraveSoftware/Brave-Browser/Application/brave.exe"),
        ("Firefox", "Mozilla Firefox/firefox.exe"),
    ] {
        for env in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(root) = std::env::var_os(env) {
                let path = PathBuf::from(root).join(relative);
                if path.is_file() {
                    found.push(Browser { name, path });
                    break;
                }
            }
        }
    }
    found
}
