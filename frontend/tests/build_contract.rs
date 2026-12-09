#[test]
fn trunk_preserves_embed_contract() {
    let root = env!("CARGO_MANIFEST_DIR");
    let config = std::fs::read_to_string(format!("{root}/Trunk.toml")).expect("Trunk.toml");
    assert!(config.contains("trunk-version = \"0.22.2\""));
    assert!(config.contains("preserve = [\".gitkeep\"]"));
    assert!(config.contains("http://127.0.0.1:8080/api/"));
    let html = std::fs::read_to_string(format!("{root}/index.html")).expect("index.html");
    assert!(html.contains("data-trunk"));
    assert!(html.contains("data-target-path=\"static\""));
    assert!(html.contains("nubeshelf:theme"));
}
