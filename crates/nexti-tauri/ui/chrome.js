// Window chrome per desktop (see src/chrome.rs): marks <html> with the
// style and sidebar material, draws the title bar and window buttons where
// the page owns them, and applies the desktop's dark mode, accent and (on
// KDE) colour scheme. The screens themselves keep Quiet focus.
'use strict';

(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const win = window.__TAURI__.window.getCurrentWindow();
  const root = document.documentElement;
  let forcedTheme = null; // NEXTI_THEME wins over the desktop
  let current = null;

  // Icons drawn like each desktop's own: libadwaita's symbolic icons on
  // GNOME, Segoe Fluent's thin chrome glyphs on Windows.
  const ICONS = {
    gnome: {
      close: '<path d="M5 5l6 6M11 5l-6 6"/>',
      maximize: '<rect x="4.5" y="4.5" width="7" height="7" rx="1"/>',
      restore: '<rect x="4.5" y="4.5" width="7" height="7" rx="1"/>',
      minimize: '<path d="M5 11h6"/>',
    },
    windows: {
      close: '<path d="M3 3l10 10M13 3L3 13"/>',
      maximize: '<rect x="3.5" y="3.5" width="9" height="9" rx="1.5"/>',
      restore: '<rect x="3.5" y="5.5" width="7" height="7" rx="1.2"/><path d="M5.5 5.5V4.8c0-.7.6-1.3 1.3-1.3h4.4c.7 0 1.3.6 1.3 1.3v4.4c0 .7-.6 1.3-1.3 1.3h-.7"/>',
      minimize: '<path d="M3 8h10"/>',
    },
  };
  const LABELS = { close: 'Close', maximize: 'Maximize', minimize: 'Minimize' };

  function button(kind) {
    const b = document.createElement('button');
    b.className = 'wb wb-' + kind;
    b.setAttribute('aria-label', LABELS[kind]);
    b.tabIndex = -1;
    const icons = ICONS[current.style] || ICONS.gnome;
    const icon = kind === 'maximize' && root.dataset.maximized === 'true' ? icons.restore : icons[kind];
    b.innerHTML = `<svg viewBox="0 0 16 16" aria-hidden="true">${icon}</svg>`;
    b.addEventListener('click', (e) => {
      e.stopPropagation();
      if (kind === 'close') win.close();
      else if (kind === 'minimize') win.minimize();
      else win.toggleMaximize();
    });
    // Don't let a press on a button start a window drag.
    b.addEventListener('mousedown', (e) => e.stopPropagation());
    return b;
  }

  // Left buttons sit in the sidebar's header bar, or in the content's while
  // studying (the sidebar is hidden then); right buttons always in the
  // content's.
  function placeButtons() {
    if (!current) return;
    const studying = document.body.classList.contains('studying');
    const sideSlot = document.querySelector('.side-head .wbs');
    const leftSlot = document.querySelector('#titlebar .wbs.left');
    const rightSlot = document.querySelector('#titlebar .wbs.right');
    for (const slot of [sideSlot, leftSlot, rightSlot]) slot.replaceChildren();
    if (!current.title_bar) return;
    for (const k of current.buttons_left) (studying ? leftSlot : sideSlot).append(button(k));
    for (const k of current.buttons_right) rightSlot.append(button(k));
  }

  function luminance(hex) {
    const n = parseInt(hex.slice(1), 16);
    const lin = (c) => { c /= 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
    return 0.2126 * lin(n >> 16) + 0.7152 * lin((n >> 8) & 255) + 0.0722 * lin(n & 255);
  }

  // See chrome_repaint in src/chrome.rs: a see-through window can come up
  // blank until something forces a full repaint.
  function repaint() {
    requestAnimationFrame(() => setTimeout(() => invoke('chrome_repaint').catch(() => {}), 120));
  }

  function apply(c) {
    const materialChanged = !current || current.material !== c.material;
    current = c;
    root.dataset.chrome = c.style;
    root.dataset.material = c.material;
    root.toggleAttribute('data-title-bar', c.title_bar);

    const theme = forcedTheme || c.scheme;
    const before = root.dataset.theme;
    if (theme) root.dataset.theme = theme;
    else delete root.dataset.theme;

    const s = root.style;
    if (c.accent) {
      s.setProperty('--accent', c.accent);
      s.setProperty('--accent-soft', `color-mix(in srgb, ${c.accent} 16%, transparent)`);
      s.setProperty('--accent-text', `color-mix(in srgb, ${c.accent} 80%, var(--text))`);
      s.setProperty('--on-accent', luminance(c.accent) > 0.4 ? '#0F1115' : '#FFFFFF');
    } else {
      for (const v of ['--accent', '--accent-soft', '--accent-text', '--on-accent']) s.removeProperty(v);
    }
    for (const role of ['window', 'view', 'header', 'text', 'muted', 'selection']) {
      const value = c.palette && c.palette[role];
      if (value) s.setProperty('--kde-' + role, value);
      else s.removeProperty('--kde-' + role);
    }
    // KDE's scheme decides dark or light itself, by its window colour.
    if (c.style === 'kde' && c.palette && c.palette.window && !forcedTheme) {
      root.dataset.theme = luminance(c.palette.window) < 0.2 ? 'dark' : 'light';
    }
    placeButtons();
    if (materialChanged) repaint();
    if (root.dataset.theme !== before) window.dispatchEvent(new Event('nexti-theme'));
  }

  async function start() {
    const cfg = await invoke('config');
    forcedTheme = cfg.theme;
    apply(await invoke('chrome'));
    await listen('chrome', (e) => apply(e.payload));
    const syncMaximized = async () => {
      const max = String(await win.isMaximized());
      if (root.dataset.maximized !== max) {
        root.dataset.maximized = max;
        placeButtons();
      }
    };
    await win.onResized(syncMaximized);
    syncMaximized();
    new MutationObserver(placeButtons).observe(document.body, { attributes: true, attributeFilter: ['class'] });
  }

  start();
})();
