// Window chrome per desktop (see src/chrome.rs): marks <html> with the
// style and sidebar material, applies the desktop's dark mode, accent and
// (on KDE) colour scheme, and keeps whether the window is maximized. The
// title bar and window buttons are drawn by components/Chrome.tsx. The
// screens themselves keep Quiet focus.
import { getCurrentWindow } from '@tauri-apps/api/window';
import { getState, setState } from '../store';
import { invoke, listen } from '../tauri';
import type { Chrome, Config } from '../types';

let forcedTheme: string | null = null; // NEXTI_THEME wins over the desktop

export function luminance(hex: string): number {
  const n = parseInt(hex.slice(1), 16);
  const lin = (c: number) => { c /= 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * lin(n >> 16) + 0.7152 * lin((n >> 8) & 255) + 0.0722 * lin(n & 255);
}

/** The theme changed: restyle the card frames. */
export function themeChanged(): void {
  setState((s) => ({ themeTick: s.themeTick + 1 }));
}

// See chrome_repaint in src/chrome.rs: a see-through window can come up
// blank until something forces a full repaint.
function repaint(): void {
  requestAnimationFrame(() => setTimeout(() => invoke('chrome_repaint').catch(() => {}), 120));
}

export function applyChrome(c: Chrome): void {
  const root = document.documentElement;
  const prev = getState().chrome;
  const materialChanged = !prev || prev.material !== c.material;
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
  for (const role of ['window', 'view', 'header', 'text', 'muted', 'selection'] as const) {
    const value = c.palette && c.palette[role];
    if (value) s.setProperty('--kde-' + role, value);
    else s.removeProperty('--kde-' + role);
  }
  // KDE's scheme decides dark or light itself, by its window colour.
  if (c.style === 'kde' && c.palette && c.palette.window && !forcedTheme) {
    root.dataset.theme = luminance(c.palette.window) < 0.2 ? 'dark' : 'light';
  }
  setState({ chrome: c });
  if (materialChanged) repaint();
  if (root.dataset.theme !== before) themeChanged();
}

export async function startChrome(cfg: Config): Promise<void> {
  forcedTheme = cfg.theme;
  const win = getCurrentWindow();
  applyChrome(await invoke<Chrome>('chrome'));
  await listen<Chrome>('chrome', (e) => applyChrome(e.payload));
  const syncMaximized = async () => {
    const max = await win.isMaximized();
    document.documentElement.dataset.maximized = String(max);
    if (getState().maximized !== max) setState({ maximized: max });
  };
  await win.onResized(syncMaximized);
  syncMaximized();
}

export function windowAction(kind: string): void {
  const win = getCurrentWindow();
  if (kind === 'close') win.close();
  else if (kind === 'minimize') win.minimize();
  else win.toggleMaximize();
}
