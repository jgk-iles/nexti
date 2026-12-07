# Running Nexti on Linux

There are two desktop apps for now (see the README). New features go into the Tauri app, so start there.

## The Tauri app (`nexti-tauri`)

```sh
# Arch / CachyOS
sudo pacman -S --needed base-devel git rustup webkit2gtk-4.1 gtk3 libsoup3 librsvg
# Debian / Ubuntu
sudo apt install build-essential git libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev

rustup default stable        # rust-toolchain.toml pins 1.100; rustup fetches it on first build
git clone https://github.com/jgk-iles/nexti && cd nexti
cargo install --path crates/nexti-cli        # the `nexti` command (agent pairing needs it)
cargo run --release -p nexti-tauri
```

It runs natively on Wayland and on X11. WebKit's DMA-BUF renderer is turned off by default because it fails on NVIDIA (set `WEBKIT_DISABLE_DMABUF_RENDERER=0` to try it). If an NVIDIA Wayland session still shows a blank window or `Error 71 (Protocol error)`, start it with `__NV_DISABLE_EXPLICIT_SYNC=1`:

```sh
__NV_DISABLE_EXPLICIT_SYNC=1 cargo run --release -p nexti-tauri
```

## The GPUI app (`nexti-desktop`)

The GPUI app is frozen while the Tauri app is evaluated. It needs more system libraries. Checked on Ubuntu (X11, and a Wayland-style environment via XWayland). The Arch package list below is the equivalent set; tell us if anything is missing.

### Arch / CachyOS

```sh
# Build tools, GPUI's windowing/rendering libraries, and WebKitGTK for the card view
sudo pacman -S --needed base-devel clang cmake pkgconf git rustup \
  fontconfig freetype2 libxcb libx11 libxkbcommon-x11 wayland \
  vulkan-icd-loader webkit2gtk-4.1 gtk3 xorg-xwayland \
  xdg-desktop-portal
# A Vulkan driver for your GPU, one of:
sudo pacman -S --needed vulkan-radeon        # AMD
sudo pacman -S --needed vulkan-intel         # Intel
#   NVIDIA: nvidia-utils (already installed with the proprietary driver)
```

On KDE, the file picker for "Import Anki deck…" also needs `xdg-desktop-portal-kde`
(GNOME: `xdg-desktop-portal-gnome`); both are usually installed already.

### Ubuntu / Debian

```sh
sudo apt install build-essential clang cmake pkg-config git \
  libfontconfig-dev libfreetype-dev libxcb1-dev libx11-xcb-dev libxkbcommon-x11-dev \
  libwayland-dev libvulkan1 mesa-vulkan-drivers libwebkit2gtk-4.1-dev libgtk-3-dev
```

### Build and run

```sh
rustup default stable        # rust-toolchain.toml pins 1.100; rustup fetches it on first build
                             # (if pacman says rustup conflicts with rust: sudo pacman -R rust first)
git clone https://github.com/jgk-iles/nexti && cd nexti
cargo install --path crates/nexti-cli        # the `nexti` command
nexti import ~/Downloads/some-deck.apkg
cargo run --release -p nexti-desktop
```

The first desktop build compiles GPUI and takes a few minutes.

### Wayland

The card area is a WebKitGTK webview, which can only be embedded in an X11 window. On a
Wayland session Nexti therefore runs through XWayland automatically (it hides
`WAYLAND_DISPLAY` from itself and sets `GDK_BACKEND=x11`). You need `xorg-xwayland`, which KDE
Plasma and GNOME install by default. Set `NEXTI_NATIVE_WAYLAND=1` to skip this (the deck list
works, but cards won't show yet).

On fractional scaling the XWayland window may look slightly soft; in KDE, System Settings →
Display → Legacy applications (X11) → "Apply scaling themselves" makes it sharp.

### If something goes wrong

- Blank or black window: check Vulkan with `vulkaninfo --summary` (package `vulkan-tools`).
- `card webview unavailable` in the terminal: WebKitGTK 4.1 is missing.
- Black card area with `Failed to create GBM buffer` in the terminal: WebKitGTK's DMA-BUF
  renderer and the GPU driver (often NVIDIA) disagree. Nexti sets
  `WEBKIT_DISABLE_DMABUF_RENDERER=1` itself unless you set it; if cards are still blank, try
  `WEBKIT_DISABLE_COMPOSITING_MODE=1` as well.
- Run from a terminal to see errors: `cargo run -p nexti-desktop`.
