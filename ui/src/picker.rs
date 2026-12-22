use crate::i18n::Language;
use std::{path::PathBuf, sync::mpsc};
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Workspace,
    Browser,
}
type Selection = Result<Option<PathBuf>, String>;
fn worker(
    f: impl FnOnce() -> Option<PathBuf> + Send + 'static,
) -> Result<mpsc::Receiver<Selection>, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("locmcp-file-picker".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .map_err(|_| "File dialog unavailable.".to_owned());
            let _ = tx.send(result);
        })
        .map_err(|_| "File dialog unavailable.".to_owned())?;
    Ok(rx)
}
pub(crate) fn open(
    kind: Kind,
    initial: Option<PathBuf>,
    language: Language,
) -> Result<mpsc::Receiver<Selection>, String> {
    worker(move || {
        let mut dialog = rfd::FileDialog::new();
        if let Some(dir) = initial {
            dialog = dialog.set_directory(dir);
        }
        match kind {
            Kind::Workspace => dialog.set_title(language.text("Workspace")).pick_folder(),
            Kind::Browser => dialog
                .set_title(language.text("Choose browser"))
                .add_filter(language.text("Browser executable"), &["exe"])
                .pick_file(),
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_returns_selection_and_cancel_without_blocking_ui() {
        let main = std::thread::current().id();
        let r = worker(move || {
            assert_ne!(std::thread::current().id(), main);
            Some(PathBuf::from("fixture"))
        })
        .unwrap();
        assert_eq!(
            r.recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
                .unwrap(),
            Some(PathBuf::from("fixture"))
        );
        assert_eq!(worker(|| None).unwrap().recv().unwrap().unwrap(), None);
        assert!(
            worker(|| panic!("synthetic picker failure"))
                .unwrap()
                .recv()
                .unwrap()
                .is_err()
        );
    }
}
