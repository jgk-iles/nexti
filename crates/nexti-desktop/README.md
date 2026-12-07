# nexti-desktop (GPUI, frozen)

The first desktop app, on [GPUI](https://www.gpui.rs) with a WebKitGTK/wry webview for the card area. It is frozen while the Tauri app (`crates/nexti-tauri`) is evaluated: new desktop features go there. It still builds and opens the same collection.

GPUI comes from a pinned Zed commit (the crates.io `gpui` 0.2.2 no longer builds), which is why the workspace pins Rust 1.100. The crate is left out of the default workspace members so headless builds don't need windowing libraries.

```sh
cargo run --release -p nexti-desktop                         # your usual collection
cargo run --release -p nexti-desktop -- path/to/collection.nexti
cargo check -p nexti-desktop
```

Linux packages, Wayland (it runs through XWayland) and troubleshooting: [docs/linux.md](../../docs/linux.md). macOS needs Xcode and the Metal toolchain.
