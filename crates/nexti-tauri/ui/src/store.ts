// One app-wide store: plain state, replaced (never mutated) on each change,
// read by components through useStore(). Behaviour lives in Rust commands;
// the actions in this folder only fetch state, keep it here and forward keys.
import { useSyncExternalStore } from 'react';
import type {
  AgentChoice, BrowseNote, BrowseRow, CardView, Chrome, Choices, DeckSummary, EditorView, HistoryEntry,
  PairView, PreviewCard, Proposal, RegistryListing, RememberedView, AgentSpec, SyncStatus, TokenView,
} from './types';

export type Screen =
  | 'decks' | 'study' | 'add' | 'browse' | 'proposals' | 'history' | 'tokens' | 'sync' | 'agents' | 'pair'
  | 'notetypes';

/** What the card iframe is told to show (see the nexti:// card.html shell). */
export interface CardMessage {
  type: 'show';
  css: string;
  html: string;
  ord: number;
  nexti: boolean;
  dark: boolean;
  vars: string;
  answer?: boolean;
  autoplay?: boolean;
  replayQuestion?: boolean;
}

export interface Study {
  deck: number;
  path: string[];
  card: CardView | null;
  shown: boolean;
  answered: number;
  total: number;
  typed: string;
  marked: string | null;
  suggested: number | null;
  marking: boolean;
  /** Set only when the card should be (re)sent to the frame. */
  message: CardMessage | null;
}

export interface BrowseState {
  query: string;
  rows: BrowseRow[];
  total: number;
  sel: Set<number>;
  focus: number;
  anchor: number;
  note: BrowseNote | null;
  sort: { key: string; dir: 1 | -1 } | null;
  error: string | null;
}

export interface Prompt {
  label: string;
  placeholder: string;
  decks: boolean;
  onDone: (value: string) => void;
}

export interface EditorState {
  view: EditorView | null;
  choices: Choices;
  /** Bumped when field editors should take their values from `view`. */
  sync: number;
  /** With `sync`: leave the field being typed in alone. */
  keepFocused: boolean;
  card: number;
  back: boolean;
  panelOpen: boolean;
  focused: string | null;
  previews: PreviewCard[];
  message: CardMessage | null;
}

export interface AgentsScreen {
  registry: RegistryListing[] | null;
  added: string[];
  saved: AgentSpec[];
  permissions: RememberedView[];
  loading: boolean;
  error: string | null;
  filter: string;
}

export interface State {
  screen: Screen;
  decks: DeckSummary[];
  proposals: Proposal[];
  reviewPos: number;
  reviewBack: boolean;
  foldedProposals: Set<string>;
  dataVersion: number;
  collapsed: Set<number>;
  foldedOnce: boolean;
  selected: number;
  notice: string | null;
  base: string;
  collection: string;
  /** Bumped when the theme changes, so card frames restyle. */
  themeTick: number;
  study: Study | null;
  pair: PairView | null;
  agents: AgentChoice[];
  history: HistoryEntry[];
  historyPos: number;
  tokens: TokenView[];
  newSecret: string | null;
  browse: BrowseState;
  prompt: Prompt | null;
  sync: { status: SyncStatus | null; busy: boolean; error: string | null };
  agentsScreen: AgentsScreen;
  editor: EditorState;
  chrome: Chrome | null;
  maximized: boolean;
  /** The window's size class (actions/layout.ts). */
  layout: Layout;
  /** Wide enough for the Add screen's agent panel to sit beside the form. */
  dock: boolean;
  /** The sidebar the person chose (full or icon rail); null follows the width. */
  sidebarPref: 'full' | 'rail' | null;
  /** Below the wide layout: the selected item's detail is shown over its list. */
  detail: boolean;
  /** On phones: the More sheet with the screens the tab bar has no room for. */
  moreOpen: boolean;
}

/** compact < 640px (phones), medium 640-1023 (tablets, narrow windows), expanded >= 1024. */
export type Layout = 'compact' | 'medium' | 'expanded';

export const initialState = (): State => ({
  screen: 'decks',
  decks: [],
  proposals: [],
  reviewPos: 0,
  reviewBack: true,
  foldedProposals: new Set(),
  dataVersion: 0,
  collapsed: new Set(),
  foldedOnce: false,
  selected: 0,
  notice: null,
  base: 'nexti://localhost',
  collection: '',
  themeTick: 0,
  study: null,
  pair: null,
  agents: [],
  history: [],
  historyPos: 0,
  tokens: [],
  newSecret: null,
  browse: { query: '', rows: [], total: 0, sel: new Set(), focus: -1, anchor: -1, note: null, sort: null, error: null },
  prompt: null,
  sync: { status: null, busy: false, error: null },
  agentsScreen: { registry: null, added: [], saved: [], permissions: [], loading: false, error: null, filter: '' },
  editor: {
    view: null,
    choices: { note_types: [], decks: [] },
    sync: 0,
    keepFocused: false,
    card: 0,
    back: false,
    panelOpen: localStorage.getItem('nexti.addPanel') !== 'closed',
    focused: null,
    previews: [],
    message: null,
  },
  chrome: null,
  maximized: false,
  layout: 'expanded',
  dock: true,
  sidebarPref: readSidebarPref(),
  detail: false,
  moreOpen: false,
});

function readSidebarPref(): 'full' | 'rail' | null {
  const v = typeof localStorage === 'undefined' ? null : localStorage.getItem('nexti.sidebar');
  return v === 'full' || v === 'rail' ? v : null;
}

let state: State = initialState();
const listeners = new Set<() => void>();

export const getState = (): State => state;

/** Shallow-merge a patch (or the result of a function of the state). */
export function setState(patch: Partial<State> | ((s: State) => Partial<State>)): void {
  const p = typeof patch === 'function' ? patch(state) : patch;
  state = { ...state, ...p };
  for (const l of listeners) l();
}

/** Update one nested part of the state. */
export function update<K extends 'study' | 'browse' | 'sync' | 'agentsScreen' | 'editor'>(
  key: K,
  patch: Partial<NonNullable<State[K]>>,
): void {
  const cur = state[key];
  if (cur == null) return;
  setState({ [key]: { ...cur, ...patch } } as Partial<State>);
}

export function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

export function useStore<T>(select: (s: State) => T): T {
  return useSyncExternalStore(subscribe, () => select(state));
}

/** Start again from scratch (tests). */
export function resetState(): void {
  state = initialState();
}
