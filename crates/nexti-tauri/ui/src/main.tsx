// Nexti's desktop UI. All behaviour lives in Rust commands
// (crates/nexti-tauri/src), which call nexti-core like every other surface;
// this app only draws state and forwards keys.
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles/app.css';
import './styles/editor.css';
import './styles/occlusion.css';
import './styles/notetypes.css';
import './styles/chrome.css';
import './styles/heatmap.css';
import './styles/responsive.css';
import { App } from './App';
import { poll, refresh } from './actions/app';
import { startChrome, themeChanged } from './actions/chrome';
import { startLayout } from './actions/layout';
import { pollEditor, sendPreview } from './actions/editor';
import { handleKey } from './actions/keys';
import { sendCard } from './actions/study';
import { startAutoSync } from './actions/sync';
import { getState, setState, subscribe } from './store';
import { call, listen } from './tauri';
import type { AgentChoice, Config, PairView } from './types';
import { loadFonts } from './util';

document.addEventListener('keydown', handleKey);
// No browser context menu or reload in a desktop app.
document.addEventListener('contextmenu', (e) => {
  const t = e.target as Element | null;
  if (!t?.closest?.('textarea,.msg')) e.preventDefault();
});
// Links in agent replies must not navigate the app's own window.
document.addEventListener('click', (e) => {
  const t = e.target as Element | null;
  if (t?.closest?.('a[href]')) e.preventDefault();
});

async function start(): Promise<void> {
  const cfg = await call<Config>('config');
  setState({ base: cfg.resource_base, collection: cfg.collection });
  if (cfg.theme) document.documentElement.dataset.theme = cfg.theme;
  loadFonts(cfg.resource_base);
  startLayout();
  createRoot(document.getElementById('root')!).render(<StrictMode><App /></StrictMode>);

  // Restyle the cards when the theme changes: the system's, or the
  // desktop's (actions/chrome.ts).
  window.matchMedia('(prefers-color-scheme: light)').addEventListener('change', themeChanged);
  let tick = getState().themeTick;
  subscribe(() => {
    const s = getState();
    if (s.themeTick === tick) return;
    tick = s.themeTick;
    sendCard();
    if (s.screen === 'add') sendPreview();
  });
  startChrome(cfg).catch((e) => console.error('window chrome', e));

  setState({ agents: await call<AgentChoice[]>('pair_agents'), pair: await call<PairView>('pair_state') });
  await listen<PairView>('pair', (e) => {
    const before = getState().pair;
    setState({ pair: e.payload });
    // An agent session finishing a turn may have proposed something.
    if (before?.busy && !e.payload.busy) poll();
  });
  await refresh();
  setInterval(poll, 1500);
  setInterval(pollEditor, 1000);
  startAutoSync();
}

start();
