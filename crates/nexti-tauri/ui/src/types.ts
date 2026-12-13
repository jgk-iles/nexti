// Shapes of what the Rust commands (crates/nexti-tauri/src) return. Kept by
// hand: serde field names, snake_case as serialized.

export interface Config {
  theme: 'dark' | 'light' | null;
  resource_base: string;
  collection: string;
}

export interface Counts { new: number; learning: number; review: number }

export interface DeckSummary {
  id: number;
  name: string;
  depth: number;
  counts: Counts;
}

export interface ProposalField { name: string; value: string; old?: string | null }

export interface CardPreview {
  question: string;
  answer: string;
  css: string;
  nexti_style: boolean;
}

export interface ProposalItem {
  index: number;
  kind: string;
  summary: string;
  deck?: string | null;
  note_type?: string | null;
  fields: ProposalField[];
  tags: string[];
  old_tags?: string[] | null;
  cards: number;
  preview: CardPreview | null;
}

/** nexti_core::Actor as serialized; passed back unchanged. */
export type Actor = unknown;

export interface Proposal {
  id: string;
  who: string;
  when: string;
  summary: string[];
  items: ProposalItem[];
  actor: Actor;
  auto: boolean;
}

export interface Overview {
  decks: DeckSummary[];
  proposals: Proposal[];
  data_version: number;
}

export interface RateButton { rating: number; label: string; interval: string }

export interface CardView {
  id: number;
  question: string;
  answer: string;
  css: string;
  ord: number;
  nexti_style: boolean;
  typed: boolean;
  autoplay: boolean;
  replay_question: boolean;
  buttons: RateButton[];
  new: number;
  learning: number;
  review: number;
}

export interface MarkedView {
  answer: string;
  accepted: boolean;
  suggested_rating: number | null;
}

export interface HistoryEntry {
  id: string;
  at: string;
  actor: string;
  summary: string;
  status: string;
  undoable: boolean;
}

export interface TokenView {
  id: string;
  name: string;
  scopes: string[];
  decks: string[];
  auto: boolean;
}

// ---------- pairing ----------
export type Entry =
  | { kind: 'user'; text: string }
  | { kind: 'agent'; html: string }
  | { kind: 'thought'; text: string }
  | { kind: 'tool'; title: string; status: string; repeats: number }
  | { kind: 'plan'; steps: string[] }
  | { kind: 'notice'; text: string };

export interface PermissionChoice { id: string; label: string; kind: string }
export interface PermissionView { title: string; choices: PermissionChoice[] }

export interface PairView {
  active: boolean;
  agent: string;
  ready: boolean;
  busy: boolean;
  permission: PermissionView | null;
  entries: Entry[];
}

export interface AgentChoice { name: string; detail: string }

// ---------- Add screen ----------
export interface Draft {
  note_type: string;
  deck: string;
  fields: Record<string, string>;
  tags: string[];
  /** The saved note being edited (its id), or null when adding a new one. */
  editing?: string | null;
  [key: string]: unknown;
}

export interface DraftField {
  name: string;
  value: string;
  sticky?: boolean;
  description?: string;
}

export interface Suggestion {
  id: string;
  who: string;
  comment: string;
  fields: Record<string, string>;
  tags: string[] | null;
}

export interface EditorView {
  draft: Draft;
  fields: DraftField[];
  cloze: boolean;
  occlusion: boolean;
  cards: number;
  duplicates: number;
  suggestions: Suggestion[];
}

export interface NoteTypeChoice { name: string; cloze: boolean; occlusion: boolean; fields: string[] }
export interface Choices { note_types: NoteTypeChoice[]; decks: string[] }

export interface PreviewCard {
  question: string;
  answer: string;
  css: string;
  nexti_style: boolean;
  ord: number;
}

export interface Added { line: string; view: EditorView | null }

// ---------- image occlusion ----------
export type Shape =
  | { kind: 'rect'; width: number; height: number }
  | { kind: 'ellipse'; rx: number; ry: number }
  | { kind: 'polygon'; points: [number, number][] }
  | { kind: string; [k: string]: unknown };

export interface Mask {
  ordinal: number;
  left: number;
  top: number;
  angle: number;
  shape: Shape;
  occlude_inactive: boolean;
  fill: string | null;
}

// ---------- browse ----------
export interface BrowseRow {
  card: number;
  note: string;
  sort_field: string;
  card_name: string;
  deck: string;
  due: string | null;
  state: string;
  queue: string;
  interval_days: number;
  difficulty: number | null;
  tags: string[];
  [key: string]: unknown;
}

export interface BrowseResult { rows: BrowseRow[]; total: number }

export interface BrowseNote {
  note_type: string;
  decks: string[];
  fields: [string, string][];
  tags: string[];
}

// ---------- sync ----------
export interface SyncStatus { server: string; last_sync_ms: number | null; pending: number }
export interface SyncReport { pushed: number; pulled: number; media_up: number; media_down: number }

// ---------- agents ----------
export interface AgentSpec { name: string; command: string; args: string[]; [k: string]: unknown }
export interface RegistryListing {
  name: string;
  version: string;
  description: string;
  runs_with: string;
  spec: AgentSpec | null;
}
export interface RegistryView { agents: RegistryListing[]; added: string[] }
export interface RememberedView { agent: string; answers: [string, string][] }

// ---------- window chrome ----------
export interface Chrome {
  style: string;
  material: string;
  title_bar: boolean;
  buttons_left: string[];
  buttons_right: string[];
  scheme: 'dark' | 'light' | null;
  accent: string | null;
  palette: Partial<Record<'window' | 'view' | 'header' | 'text' | 'muted' | 'selection', string | null>> | null;
}

// ---------- note types ----------
export interface NoteTypeRow { name: string; cloze: boolean; notes: number }
export interface NoteTypeView {
  name: string;
  cloze: boolean;
  notes: number;
  fields: { name: string; description: string; sticky: boolean }[];
  templates: { name: string; front: string; back: string; cards: number }[];
  css: string;
}
/** What the editor sends: fields and templates whole, each naming the one it continues. */
export interface NoteTypeEdit {
  name: string;
  fields: { name: string; from: string | null; description: string; sticky: boolean }[];
  templates: { name: string; from: string | null; front: string; back: string }[];
  css: string;
}
export interface NoteTypePreview { cards: PreviewCard[]; summary: string; ok: boolean }

/** Answers per study day for one year (nexti-core calendar.rs). */
export interface ReviewCalendar {
  year: number;
  first_year: number;
  this_year: number;
  /** 1 January, YYYY-MM-DD. */
  start: string;
  /** Weekday of 1 January, 0 = Monday. */
  start_weekday: number;
  days: number[];
  today: number | null;
  year_stats: { reviews: number; days_studied: number; days_elapsed: number; daily_average: number; studied_share: number };
  longest_streak: number;
  current_streak: number;
  today_reviews: number;
  today_ms: number;
}
