// Navigation: the sidebar (full, or an icon rail) on tablets and desktops,
// and a top app bar, bottom tab bar and More sheet on phones. The size class
// comes from actions/layout.ts; styles/responsive.css lays them out.
import type { ReactNode } from 'react';
import { exportPackage, go, importPackage, openAdd } from '../actions/app';
import { setPanel } from '../actions/editor';
import { setMore, sidebarMode, toggleSidebar } from '../actions/layout';
import { reviewItems } from '../actions/proposals';
import { syncNow } from '../actions/sync';
import { useStore, type Screen } from '../store';
import { WindowButtons } from './Chrome';
import { Icon, Kbd } from './common';

const ICONS: Record<string, ReactNode> = {
  decks: <><rect x="3" y="4" width="18" height="16" rx="3" /><path d="M3 10h18" /></>,
  add: <path d="M12 5v14M5 12h14" />,
  browse: <><circle cx="11" cy="11" r="6" /><path d="M20 20l-4.5-4.5" /></>,
  notetypes: <><rect x="4" y="4" width="16" height="16" rx="2" /><path d="M8 9h8M8 13h8M8 17h5" /></>,
  proposals: <path d="M12 3l2.5 5.5L20 9l-4 4 1 6-5-3-5 3 1-6-4-4 5.5-.5z" />,
  history: <><path d="M3 12a9 9 0 1 0 3-6.7L3 8" /><path d="M3 3v5h5" /><path d="M12 7v5l3 2" /></>,
  tokens: <><circle cx="8" cy="15" r="4" /><path d="M11 12l9-9M16 7l3 3" /></>,
  sync: <><path d="M20 11a8 8 0 0 0-14.5-4.5L4 8" /><path d="M4 3v5h5" /><path d="M4 13a8 8 0 0 0 14.5 4.5L20 16" /><path d="M20 21v-5h-5" /></>,
  pair: <><path d="M8 10h8M8 14h5" /><path d="M21 12a9 9 0 1 1-4-7.5L21 3v6h-6" /></>,
  more: <><circle cx="5" cy="12" r="1.5" /><circle cx="12" cy="12" r="1.5" /><circle cx="19" cy="12" r="1.5" /></>,
  import: <><path d="M12 4v11M7 10l5 5 5-5" /><path d="M5 20h14" /></>,
  export: <><path d="M12 15V4M7 9l5-5 5 5" /><path d="M5 20h14" /></>,
  sidebar: <><rect x="3" y="4" width="18" height="16" rx="3" /><path d="M9 4v16" /></>,
  agent: <><path d="M12 3v3M12 18v3M3 12h3M18 12h3M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M18.4 5.6l-2.1 2.1M7.7 16.3l-2.1 2.1" /></>,
};
const icon = (k: string) => <Icon>{ICONS[k]}</Icon>;

const NAV: [Screen, string][] = [
  ['decks', 'Decks'], ['add', 'Add'], ['browse', 'Browse'], ['notetypes', 'Note types'], ['proposals', 'Proposals'],
  ['history', 'History'], ['tokens', 'API tokens'], ['sync', 'Sync'], ['pair', 'Pair with agent'],
];
/** The phone's tab bar; the rest of NAV goes in the More sheet. */
const TABS: [Screen, string][] = [['decks', 'Decks'], ['browse', 'Browse'], ['add', 'Add'], ['proposals', 'Review']];
const MORE: [Screen, string][] = NAV.filter(([id]) => !TABS.some(([t]) => t === id));

const open = (id: Screen) => (id === 'add' ? openAdd() : go(id));

function AgentStatus() {
  const p = useStore((s) => s.pair);
  const on = !!(p && p.active && p.ready);
  const name = p && p.active ? `${p.agent} ${p.ready ? 'connected' : 'starting…'}` : 'No agent paired';
  return (
    <div className={'agent-status' + (on ? ' on' : '')} id="agent-status" title={name}>
      <div className="agent-line">
        <span className="dot" />
        <span id="agent-name">{name}</span>
      </div>
      <div className="agent-note">Agents propose; nothing changes until you accept</div>
    </div>
  );
}

function SidebarToggle({ className }: { className: string }) {
  const mode = useStore((s) => sidebarMode(s.layout, s.sidebarPref));
  const label = mode === 'full' ? 'Collapse sidebar' : 'Expand sidebar';
  return (
    <button className={'side-toggle ' + className} aria-label={label} title={`${label} (Ctrl \\)`} aria-expanded={mode === 'full'}
      onClick={toggleSidebar} onMouseDown={(e) => e.stopPropagation()}>
      {icon('sidebar')}
    </button>
  );
}

export function Sidebar() {
  const screen = useStore((s) => s.screen);
  const changes = useStore((s) => reviewItems(s.proposals).length);
  const mode = useStore((s) => sidebarMode(s.layout, s.sidebarPref));
  return (
    <nav id="sidebar" aria-label="Main" className={mode} hidden={mode === 'none'}>
      <div className="side-head" data-tauri-drag-region>
        <WindowButtons slot="side" className="wbs" />
        <span className="side-title" data-tauri-drag-region><span className="logo" aria-hidden="true">N</span>Nexti</span>
        <SidebarToggle className="in-head" />
      </div>
      <div className="brand"><div className="logo" aria-hidden="true">N</div><div className="brand-name">Nexti</div><SidebarToggle className="in-brand" /></div>
      <SidebarToggle className="in-rail" />
      {NAV.map(([id, label]) => (
        <button key={id} className={'nav' + (screen === id ? ' active' : '')} data-screen={id}
          title={mode === 'rail' ? label : undefined} aria-label={label} onClick={() => open(id)}>
          <span className="nav-label">{icon(id)}<span className="nav-text">{label}</span></span>
          {id === 'proposals' ? <span className="pill" id="proposal-count" hidden={changes === 0}>{changes}</span> : null}
        </button>
      ))}
      <div className="grow" />
      <AgentStatus />
      <div className="build-tag">Tauri spike</div>
    </nav>
  );
}

const TITLES: Partial<Record<Screen, string>> = Object.fromEntries([...NAV, ['agents', 'Agents']]);

/** Phones: the screen's title and its one or two main actions. */
export function AppBar() {
  const screen = useStore((s) => s.screen);
  const editing = useStore((s) => !!s.editor.view?.draft.editing);
  const panelOpen = useStore((s) => s.editor.panelOpen);
  const title = screen === 'add' && editing ? 'Edit note' : TITLES[screen];
  return (
    <div className="appbar">
      <span className="appbar-title">{title}</span>
      {screen === 'decks' ? <button className="icon-btn plain" aria-label="Sync" onClick={() => syncNow()}>{icon('sync')}</button> : null}
      {screen === 'add'
        ? <button className={'icon-btn plain' + (panelOpen ? ' on' : '')} aria-label={panelOpen ? 'Hide agent' : 'Show agent'}
          onClick={() => setPanel(!panelOpen)}>{icon('agent')}</button>
        : null}
    </div>
  );
}

export function TabBar() {
  const screen = useStore((s) => s.screen);
  const moreOpen = useStore((s) => s.moreOpen);
  const changes = useStore((s) => reviewItems(s.proposals).length);
  const inMore = MORE.some(([id]) => id === screen) || screen === 'agents';
  return (
    <nav className="tabbar" aria-label="Main">
      {TABS.map(([id, label]) => (
        <button key={id} className={'tab' + (screen === id && !moreOpen ? ' active' : '')} onClick={() => open(id)}>
          {icon(id)}<span>{label}</span>
          {id === 'proposals' && changes ? <span className="pill">{changes}</span> : null}
        </button>
      ))}
      <button className={'tab' + (inMore || moreOpen ? ' active' : '')} aria-expanded={moreOpen} onClick={() => setMore(!moreOpen)}>
        {icon('more')}<span>More</span>
      </button>
    </nav>
  );
}

export function MoreSheet() {
  const moreOpen = useStore((s) => s.moreOpen);
  if (!moreOpen) return null;
  const act = (f: () => unknown) => () => { setMore(false); f(); };
  return <>
    <div className="scrim" onClick={() => setMore(false)} />
    <div className="sheet more-sheet" role="dialog" aria-label="More">
      <div className="handle" />
      {MORE.map(([id, label]) => (
        <button key={id} className="sheet-item" onClick={() => open(id)}>{icon(id)}{label}</button>
      ))}
      <div className="sheet-sep" />
      <button className="sheet-item" onClick={act(importPackage)}>{icon('import')}Import a deck<Kbd k="I" /></button>
      <button className="sheet-item" onClick={act(exportPackage)}>{icon('export')}Export<Kbd k="E" /></button>
    </div>
  </>;
}
