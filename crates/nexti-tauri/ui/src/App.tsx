// The window: sidebar, title bar, the current screen and the hints bar.
// Every screen keeps its <section id="screen-…">, as the stylesheets expect;
// only the current one has content, except Study, which stays mounted so its
// card frame stays loaded.
import { useEffect, type ReactNode } from 'react';
import { Hints } from './components/Hints';
import { AppBar, MoreSheet, Sidebar, TabBar } from './components/Sidebar';
import { Titlebar } from './components/Chrome';
import { Add } from './screens/Add';
import { Agents } from './screens/Agents';
import { Browse } from './screens/Browse';
import { Decks } from './screens/Decks';
import { History } from './screens/History';
import { NoteTypes } from './screens/NoteTypes';
import { Pair } from './screens/Pair';
import { Proposals } from './screens/Proposals';
import { Study } from './screens/Study';
import { Sync } from './screens/Sync';
import { Tokens } from './screens/Tokens';
import { useStore, type Screen } from './store';

const SCREENS: [Screen, string, () => ReactNode][] = [
  ['decks', '', Decks],
  ['study', 'study', Study],
  ['add', 'add', Add],
  ['browse', 'browse', Browse],
  ['proposals', '', Proposals],
  ['history', '', History],
  ['notetypes', 'notetypes', NoteTypes],
  ['tokens', '', Tokens],
  ['sync', '', Sync],
  ['agents', '', Agents],
  ['pair', 'pair', Pair],
];

export function App() {
  const screen = useStore((s) => s.screen);
  const layout = useStore((s) => s.layout);
  const detail = useStore((s) => s.detail);
  useEffect(() => { document.body.classList.toggle('studying', screen === 'study'); }, [screen]);
  return (
    <div id="app" className={'layout-' + layout + (detail ? ' show-detail' : '')}>
      <Sidebar />
      <main id="main">
        <Titlebar />
        <AppBar />
        {SCREENS.map(([id, cls, View]) => (
          <section key={id} id={'screen-' + id} className={'screen' + (cls ? ' ' + cls : '') + (screen === id ? ' on' : '')}>
            {screen === id || id === 'study' ? <View /> : null}
          </section>
        ))}
        <Hints />
        <TabBar />
        <MoreSheet />
      </main>
    </div>
  );
}
