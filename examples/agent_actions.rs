#[cfg(windows)]
fn main() {
    use locmcp_core::agent::{Action, Session, Snapshot};
    fn reference(s: &Snapshot, name: &str, action: &str) -> String {
        s.nodes
            .iter()
            .find(|n| n.name == name && n.actions.contains(&action))
            .unwrap_or_else(|| panic!("Fixture node {name} / {action} not found: {:?}", s.nodes))
            .reference
            .clone()
    }
    fn contains(s: &Snapshot, label: &str) -> bool {
        s.nodes.iter().any(|n| n.name == label)
    }
    let mut session = Session::open_local("locMCP action fixture 6852").expect("fixture window");
    let bmp = session.screenshot_bmp().expect("fixture capture");
    assert_eq!(&bmp[..2], b"BM");
    assert_eq!(
        u32::from_le_bytes(bmp[2..6].try_into().unwrap()) as usize,
        bmp.len()
    );
    assert!(
        bmp[54..]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] > 100 || p[1] > 100 || p[2] > 100)
    );
    println!("Window BMP capture passed: {} bytes", bmp.len());
    let first = session.snapshot(100).unwrap();
    assert!(!contains(&first, "Fixture secret"));
    let invoke = reference(&first, "Fixture invoke", "invoke");
    session.act(&invoke, Action::Invoke).unwrap();
    assert_eq!(
        session.act(&invoke, Action::Invoke).unwrap_err(),
        "STALE_REF"
    );
    std::thread::sleep(std::time::Duration::from_millis(200));
    let second = session.snapshot(100).unwrap();
    assert!(contains(&second, "Fixture invoked"));
    let checkbox = reference(&second, "Fixture check", "check");
    session.act(&checkbox, Action::Check(true)).unwrap();
    let third = session.snapshot(100).unwrap();
    let checked = reference(&third, "Fixture checked", "check");
    session.act(&checked, Action::Check(true)).unwrap();
    let fourth = session.snapshot(100).unwrap();
    assert!(contains(&fourth, "Fixture checked"));
    let edit = reference(&fourth, "Fixture edit", "set_value");
    session
        .act(&edit, Action::SetValue("hello fixture"))
        .unwrap();
    let last = session.snapshot(100).unwrap();
    assert!(contains(&last, "Fixture text: hello fixture"));
    println!(
        "Agent actions passed: invoke, stale ref rejection, check, idempotent check, set value, password exclusion."
    );
}
#[cfg(not(windows))]
fn main() {}
