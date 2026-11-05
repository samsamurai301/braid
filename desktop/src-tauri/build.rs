fn main() {
    // The loading page uses the same design tokens as the UI.
    let tokens = "../../ui/src/styles/tokens.css";
    println!("cargo:rerun-if-changed={tokens}");
    if let Ok(css) = std::fs::read_to_string(tokens) {
        let _ = std::fs::write("../dist/tokens.css", css);
    }
    tauri_build::build();
}
