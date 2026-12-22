fn main() {
    let title = std::env::args().nth(1).expect("fixture title");
    let tree = locmcp_core::uia::window_snapshot(&title, 80).expect("UIA snapshot");
    assert!(
        tree.iter().any(|e| e.name == "locMCP fixture button"),
        "fixture button missing: {tree:?}"
    );
    assert!(tree.len() <= 80);
    println!("UIA fixture passed: {} semantic elements", tree.len());
}
