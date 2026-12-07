use std::path::Path;

fn main() {
    // The UI is a Vite app in ui/, built into ui/dist (`npm run build`),
    // which Tauri embeds. Without a build yet, embed a page that says how
    // to make one, so `cargo check` and clippy work without Node.
    let dist = Path::new("ui/dist");
    if !dist.join("index.html").exists() {
        std::fs::create_dir_all(dist).expect("creating ui/dist");
        std::fs::write(dist.join("index.html"), PLACEHOLDER).expect("writing ui/dist/index.html");
        println!(
            "cargo:warning=ui/dist is missing: run `npm ci && npm run build` in crates/nexti-tauri/ui"
        );
    }
    println!("cargo:rerun-if-changed=ui/dist");
    tauri_build::build()
}

const PLACEHOLDER: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Nexti</title></head>
<body style="font: 15px system-ui, sans-serif; padding: 40px; background: #0F1115; color: #ECEEF2">
<h1>The UI isn't built yet</h1>
<p>Build it, then run the app again:</p>
<pre>cd crates/nexti-tauri/ui
npm ci
npm run build</pre>
</body></html>
"#;
