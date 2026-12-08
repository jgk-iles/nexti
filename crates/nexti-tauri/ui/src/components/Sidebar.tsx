// The sidebar: screens, the proposal count and the paired agent's status.
import type { ReactNode } from 'react';
import { go, openAdd } from '../actions/app';
import { reviewItems } from '../actions/proposals';
import { useStore, type Screen } from '../store';
import { WindowButtons } from './Chrome';

const NAV: [Screen, string, ReactNode][] = [
  ['decks', 'Decks', <><rect x="3" y="4" width="18" height="16" rx="3" /><path d="M3 10h18" /></>],
  ['add', 'Add', <path d="M12 5v14M5 12h14" />],
  ['browse', 'Browse', <><circle cx="11" cy="11" r="6" /><path d="M20 20l-4.5-4.5" /></>],
  ['notetypes', 'Note types', <><rect x="4" y="4" width="16" height="16" rx="2" /><path d="M8 9h8M8 13h8M8 17h5" /></>],
  ['proposals', 'Proposals', <path d="M12 3l2.5 5.5L20 9l-4 4 1 6-5-3-5 3 1-6-4-4 5.5-.5z" />],
  ['history', 'History', <><path d="M3 12a9 9 0 1 0 3-6.7L3 8" /><path d="M3 3v5h5" /><path d="M12 7v5l3 2" /></>],
  ['tokens', 'API tokens', <><circle cx="8" cy="15" r="4" /><path d="M11 12l9-9M16 7l3 3" /></>],
  ['sync', 'Sync', <><path d="M20 11a8 8 0 0 0-14.5-4.5L4 8" /><path d="M4 3v5h5" /><path d="M4 13a8 8 0 0 0 14.5 4.5L20 16" /><path d="M20 21v-5h-5" /></>],
  ['pair', 'Pair with agent', <><path d="M8 10h8M8 14h5" /><path d="M21 12a9 9 0 1 1-4-7.5L21 3v6h-6" /></>],
];

function AgentStatus() {
  const p = useStore((s) => s.pair);
  const on = !!(p && p.active && p.ready);
  return (
    <div className={'agent-status' + (on ? ' on' : '')} id="agent-status">
      <div className="agent-line">
        <span className="dot" />
        <span id="agent-name">{p && p.active ? `${p.agent} ${p.ready ? 'connected' : 'starting…'}` : 'No agent paired'}</span>
      </div>
      <div>Agents propose; nothing changes until you accept</div>
    </div>
  );
}

export function Sidebar() {
  const screen = useStore((s) => s.screen);
  const changes = useStore((s) => reviewItems(s.proposals).length);
  return (
    <nav id="sidebar" aria-label="Main">
      <div className="side-head" data-tauri-drag-region>
        <WindowButtons slot="side" className="wbs" />
        <span className="side-title" data-tauri-drag-region><span className="logo" aria-hidden="true">N</span>Nexti</span>
      </div>
      <div className="brand"><div className="logo" aria-hidden="true">N</div><div>Nexti</div></div>
      {NAV.map(([id, label, path]) => {
        const icon = <svg viewBox="0 0 24 24" aria-hidden="true">{path}</svg>;
        return (
          <button key={id} className={'nav' + (screen === id ? ' active' : '')} data-screen={id}
            onClick={() => (id === 'add' ? openAdd() : go(id))}>
            {id === 'proposals'
              ? <>
                <span className="nav-label">{icon}{label}</span>
                <span className="pill" id="proposal-count" hidden={changes === 0}>{changes}</span>
              </>
              : <>{icon}{label}</>}
          </button>
        );
      })}
      <div className="grow" />
      <AgentStatus />
      <div className="build-tag">Tauri spike</div>
    </nav>
  );
}
