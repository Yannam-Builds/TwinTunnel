fn main() {
    // Refuse to embed a stale frontend from the other distribution.
    println!("cargo:rerun-if-changed=../dist");
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        let expected = "tt-ui-public-v1";
        let mut matched = false;
        for entry in std::fs::read_dir("../dist/assets").expect("Build the frontend first") {
            let path = entry.expect("frontend asset").path();
            if path.extension().is_some_and(|ext| ext == "js") {
                let js = std::fs::read_to_string(path).expect("read frontend bundle");
                for marker in ["tt-ui-public-v1", "tt-ui-personal-v1"] {
                    if js.contains(marker) {
                        assert_eq!(marker, expected, "Rebuild the frontend for this checkout");
                        matched = true;
                    }
                }
            }
        }
        assert!(matched, "Rebuild the frontend before packaging");
    }
    tauri_build::build()
}
