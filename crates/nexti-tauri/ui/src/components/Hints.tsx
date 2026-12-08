// The footer: this screen's keys, then the latest notice (or the
// collection's path).
import { useStore, type Screen } from '../store';
import { Keys } from './common';

const HINTS: Record<Screen, [string, string][]> = {
  decks: [['J K', 'move'], ['← →', 'fold'], ['Enter', 'study'], ['A', 'add'], ['B', 'browse'], ['P', 'proposals'], ['C', 'pair'], ['Y', 'history'], ['I', 'import'], ['E', 'export'], ['S', 'sync']],
  add: [['Ctrl Enter', 'add'], ['Tab', 'accept suggestion'], ['Esc', 'dismiss / back']],
  proposals: [['J K', 'move'], ['Enter', 'accept'], ['X', 'reject'], ['Space', 'flip'], ['A', 'accept all'], ['Esc', 'back']],
  history: [['J K', 'move'], ['Z', 'undo'], ['Esc', 'back']],
  notetypes: [['Esc', 'back']],
  tokens: [['Esc', 'back']],
  sync: [['Esc', 'back']],
  agents: [['Esc', 'back']],
  browse: [['J K', 'move'], ['Shift', 'extend'], ['/', 'search'], ['E', 'edit'], ['S', 'suspend'], ['M', 'move'], ['T', 'tag'], ['Esc', 'back']],
  pair: [['Enter', 'send'], ['Shift Enter', 'new line'], ['Esc', 'stop / back']],
  study: [],
};

export function Hints() {
  const screen = useStore((s) => s.screen);
  const note = useStore((s) => s.notice || s.collection);
  return (
    <footer id="hints">
      {HINTS[screen].map(([k, label]) => <span key={k + label}><Keys keys={k} /> {label}</span>)}
      <span className="note">{note}</span>
    </footer>
  );
}
