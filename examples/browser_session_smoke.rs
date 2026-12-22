#[cfg(windows)]
fn main() {
    use locmcp_core::{browser, browser_session::BrowserSession};
    let selected = browser::discover()
        .into_iter()
        .next()
        .expect("installed browser");
    let session = BrowserSession::launch_local(&selected.path).expect("start owned browser");
    assert!(session.profile().is_dir());
    std::thread::sleep(std::time::Duration::from_secs(3));
    let active = session.active_processes().unwrap();
    assert!(active > 0, "browser process tree exited");
    session.stop().expect("stop owned browser");
    for _ in 0..40 {
        if session.active_processes().unwrap() == 0 {
            println!(
                "Isolated browser launch and stop passed: {} ({} processes)",
                selected.name, active
            );
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("Browser job did not stop");
}
#[cfg(not(windows))]
fn main() {}
