// Nexti on Tauri: plain JS, no build step. All behaviour lives in Rust
// commands (crates/nexti-tauri/src), which call nexti-core like every other
// surface; this file only draws state and forwards keys.
'use strict';

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const state = {
  screen: 'decks',
  decks: [],
  proposals: [],
  reviewPos: 0, // selected change on the proposals screen
  reviewBack: true, // preview shows the back of the card
  foldedProposals: new Set(),
  dataVersion: 0,
  collapsed: new Set(),
  foldedOnce: false,
  selected: 0,
  notice: null,
  base: 'nexti://localhost',
  collection: '',
  study: null, // { deck, path, card, shown, answered, total, ready }
  pair: null,
  agents: [],
  history: [],
  historyPos: 0,
  tokens: [],
  newSecret: null,
};

// ---------- small DOM helpers ----------
function h(tag, attrs = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null || v === false) continue;
    if (k === 'class') el.className = v;
    else if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
    else if (k === 'html') el.innerHTML = v;
    else el.setAttribute(k, v === true ? '' : v);
  }
  for (const c of children.flat()) {
    if (c == null || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}
const kbd = (k) => h('span', { class: 'kbd' }, k);
function icon(path, extra = '') {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  svg.innerHTML = path + extra;
  return svg;
}
const chevronDown = () => icon('<path d="M6 9l6 6 6-6"></path>');
const chevronRight = () => icon('<path d="M9 6l6 6-6 6"></path>');
const chevronLeft = () => icon('<path d="M15 6l-6 6 6 6"></path>');

function notify(text) {
  state.notice = text;
  renderHints();
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    notify(String(e));
    throw e;
  }
}

// ---------- fonts and theme ----------
function loadFonts(base) {
  const faces = [
    ['Inter', 400, 'Inter-Regular.ttf'],
    ['Inter', 500, 'Inter-Medium.ttf'],
    ['Inter', 600, 'Inter-SemiBold.ttf'],
    ['Inter', 700, 'Inter-Bold.ttf'],
    ['JetBrains Mono', 500, 'JetBrainsMono-Medium.ttf'],
  ];
  for (const [family, weight, file] of faces) {
    const face = new FontFace(family, `url(${base}/fonts/${file})`, { weight: String(weight) });
    face.load().then((f) => document.fonts.add(f)).catch(() => {});
  }
}

function isDark() {
  const forced = document.documentElement.dataset.theme;
  if (forced) return forced === 'dark';
  return !window.matchMedia('(prefers-color-scheme: light)').matches;
}

/// CSS variables handed to the card iframe, so default card styling matches.
function cardVars() {
  const cs = getComputedStyle(document.documentElement);
  const v = (n) => cs.getPropertyValue('--' + n).trim();
  return `:root{--nx-base:${v('base')};--nx-surface:${v('surface')};--nx-raised:${v('raised')};` +
    `--nx-line:${v('line')};--nx-text:${v('text')};--nx-muted:${v('muted')};` +
    `--nx-accent:${v('accent')};--nx-accent-soft:${v('accent-soft')};` +
    `--nx-good:${v('good')};--nx-hard:${v('hard')};--nx-again:${v('again')}}`;
}

// ---------- data ----------
async function refresh() {
  const o = await call('overview');
  state.decks = o.decks;
  state.proposals = o.proposals;
  state.dataVersion = o.data_version;
  if (!state.foldedOnce && state.decks.length) {
    state.foldedOnce = true;
    state.decks.forEach((d, i) => { if (hasChildren(i)) state.collapsed.add(d.id); });
  }
  state.selected = Math.min(state.selected, Math.max(0, state.decks.length - 1));
  revealSelected();
  render();
}

// Pick up writes from other processes (an agent over MCP, the CLI, the GPUI
// app) without hammering SQLite: about every 1.5 s.
async function poll() {
  try {
    const v = await invoke('data_version');
    if (v !== state.dataVersion) {
      const before = state.proposals.length;
      await refresh();
      if (state.screen === 'history') await loadHistory();
      const after = state.proposals.length;
      if (after > before) {
        const who = state.proposals[after - 1].who;
        notify(`${who} proposed changes: ${after} waiting for review (P)`);
      }
    }
  } catch (_) { /* shown by call() elsewhere */ }
}

// ---------- deck tree ----------
const hasChildren = (i) => i + 1 < state.decks.length && state.decks[i + 1].depth > state.decks[i].depth;
const total = (c) => c.new + c.learning + c.review;
const shortName = (name) => name.split('::').pop();

function visibleDecks() {
  const out = [];
  let hideDeeper = null;
  state.decks.forEach((d, i) => {
    if (hideDeeper !== null) {
      if (d.depth > hideDeeper) return;
      hideDeeper = null;
    }
    out.push(i);
    if (state.collapsed.has(d.id) && hasChildren(i)) hideDeeper = d.depth;
  });
  return out;
}

function parentOf(i) {
  const depth = state.decks[i]?.depth;
  for (let j = i - 1; j >= 0; j--) if (state.decks[j].depth < depth) return j;
  return null;
}

function revealSelected() {
  const vis = visibleDecks();
  while (state.decks.length && !vis.includes(state.selected)) {
    const p = parentOf(state.selected);
    if (p === null) break;
    state.selected = p;
  }
}

function moveSelection(by) {
  const vis = visibleDecks();
  if (!vis.length) return;
  const at = Math.max(0, vis.indexOf(state.selected));
  state.selected = vis[Math.min(vis.length - 1, Math.max(0, at + by))];
  renderDecks();
  document.querySelector('.row.deck.sel')?.scrollIntoView({ block: 'nearest' });
}

function toggleFold(id) {
  if (state.collapsed.has(id)) state.collapsed.delete(id);
  else state.collapsed.add(id);
  revealSelected();
  renderDecks();
}

function studyTarget() {
  const sel = state.decks[state.selected];
  if (sel && total(sel.counts) > 0) return sel;
  const first = visibleDecks().map((i) => state.decks[i]).find((d) => total(d.counts) > 0);
  return first || sel;
}

// ---------- rendering ----------
function render() {
  document.body.classList.toggle('studying', state.screen === 'study');
  for (const s of ['decks', 'study', 'add', 'browse', 'proposals', 'history', 'tokens', 'sync', 'agents', 'pair']) {
    document.getElementById('screen-' + s).classList.toggle('on', state.screen === s);
  }
  for (const b of document.querySelectorAll('.nav[data-screen]')) {
    b.classList.toggle('active', b.dataset.screen === state.screen);
  }
  const pc = document.getElementById('proposal-count');
  const changes = reviewItems().length;
  pc.hidden = changes === 0;
  pc.textContent = changes;
  if (state.screen === 'decks') renderDecks();
  if (state.screen === 'proposals') renderProposals();
  if (state.screen === 'pair') renderPair();
  if (state.screen === 'add') renderAdd();
  if (state.screen === 'history') renderHistory();
  if (state.screen === 'tokens') renderTokens();
  if (state.screen === 'sync') renderSync();
  if (state.screen === 'browse') renderBrowse();
  if (state.screen === 'agents') renderAgents();
  renderHints();
}

function renderHints() {
  const hints = {
    decks: [['J K', 'move'], ['← →', 'fold'], ['Enter', 'study'], ['A', 'add'], ['B', 'browse'], ['P', 'proposals'], ['C', 'pair'], ['Y', 'history'], ['I', 'import'], ['E', 'export'], ['S', 'sync']],
    add: [['Ctrl Enter', 'add'], ['Tab', 'accept suggestion'], ['Esc', 'dismiss / back']],
    proposals: [['J K', 'move'], ['Enter', 'accept'], ['X', 'reject'], ['Space', 'flip'], ['A', 'accept all'], ['Esc', 'back']],
    history: [['J K', 'move'], ['Z', 'undo'], ['Esc', 'back']],
    tokens: [['Esc', 'back']],
    sync: [['Esc', 'back']],
    agents: [['Esc', 'back']],
    browse: [['J K', 'move'], ['Shift', 'extend'], ['/', 'search'], ['S', 'suspend'], ['M', 'move'], ['T', 'tag'], ['Esc', 'back']],
    pair: [['Enter', 'send'], ['Shift Enter', 'new line'], ['Esc', 'stop / back']],
    study: [],
  }[state.screen];
  const el = document.getElementById('hints');
  el.replaceChildren(
    ...hints.map(([k, label]) => h('span', {}, ...k.split(' ').flatMap((p, i) => (i ? [' ', kbd(p)] : [kbd(p)])), ' ', label)),
    h('span', { class: 'note' }, state.notice || state.collection),
  );
}

function renderDecks() {
  const root = document.getElementById('screen-decks');
  const sum = state.decks.filter((d) => d.depth === 0).reduce(
    (a, d) => ({ new: a.new + d.counts.new, learning: a.learning + d.counts.learning, review: a.review + d.counts.review }),
    { new: 0, learning: 0, review: 0 },
  );
  const due = total(sum);
  const target = studyTarget();
  const toolbar = h('div', { class: 'toolbar' },
    h('div', { class: 'title' }, 'Decks'),
    h('div', { class: 'grow' }),
    h('button', { class: 'btn', onclick: exportPackage }, 'Export', kbd('E')),
    h('button', { class: 'btn', onclick: importPackage }, 'Import', kbd('I')),
  );
  if (!state.decks.length) {
    root.replaceChildren(toolbar, h('div', { class: 'empty' },
      h('h2', {}, 'No decks yet'),
      h('div', {}, 'Import an Anki package (.apkg) to start, or pair with an agent and ask it for cards.'),
      h('button', { class: 'btn primary', onclick: importPackage }, 'Import a deck', kbd('I')),
    ));
    return;
  }
  const minutes = Math.max(1, Math.round((sum.review * 8 + sum.learning * 10 + sum.new * 20) / 60));
  const pending = reviewItems().length;
  const today = h('section', { class: 'today' },
    h('div', { class: 'lede' },
      h('div', { class: 'label' }, 'Today'),
      h('div', { class: 'big' }, due ? `${due} cards · about ${minutes} min` : 'All done for today'),
      h('div', { class: 'sub' }, pending
        ? `${pending} proposed change${pending === 1 ? '' : 's'} waiting for review`
        : 'No agent proposals waiting'),
    ),
    h('div', { class: 'stats' },
      h('div', { class: 'stat' }, h('b', { style: 'color:var(--new)' }, sum.new), 'new'),
      h('div', { class: 'stat' }, h('b', { style: 'color:var(--learning)' }, sum.learning), 'learning'),
      h('div', { class: 'stat' }, h('b', { style: 'color:var(--due)' }, sum.review), 'due'),
    ),
    h('button', {
      class: 'btn primary', disabled: !due || !target,
      onclick: () => target && openDeck(target.id),
    }, due && target ? `Study ${shortName(target.name)}` : 'Study', kbd('Enter')),
  );
  const num = (n, cls) => h('span', { class: 'n ' + (n ? cls : 'zero') }, n);
  const rows = visibleDecks().map((i) => {
    const d = state.decks[i];
    const parent = hasChildren(i);
    const folded = state.collapsed.has(d.id);
    const done = total(d.counts) === 0;
    const fold = parent
      ? h('button', {
        class: 'fold', 'aria-label': folded ? 'Show subdecks' : 'Hide subdecks',
        onclick: (e) => { e.stopPropagation(); toggleFold(d.id); },
      }, folded ? chevronRight() : chevronDown())
      : h('span', { class: 'fold-spacer' });
    return h('div', {
      class: 'row deck' + (i === state.selected ? ' sel' : ''),
      onclick: () => { state.selected = i; renderDecks(); },
      ondblclick: () => openDeck(d.id),
    },
    h('span', { class: 'name', style: `padding-left:${d.depth * 28}px` },
      fold,
      h('span', { class: 'text' + (parent ? ' parent' : '') + (done ? ' done' : '') }, shortName(d.name))),
    num(d.counts.new, 'new'), num(d.counts.learning, 'learning'), num(d.counts.review, 'due'),
    h('span', { class: 'go' }, 'Study', kbd('Enter')));
  });
  root.replaceChildren(toolbar, today, h('section', { class: 'decks' },
    h('div', { class: 'row head' }, h('span', {}, 'Deck'), h('span', { class: 'n' }, 'New'),
      h('span', { class: 'n' }, 'Learn'), h('span', { class: 'n' }, 'Due'), h('span')),
    rows));
}

// ---------- study ----------
let frame = null; // the card iframe, created once and reused

function cardFrame() {
  if (!frame) {
    frame = h('iframe', {
      title: 'Card',
      sandbox: 'allow-scripts',
      src: `${state.base}/card.html`,
    });
  }
  return frame;
}

function sendCard() {
  const s = state.study;
  if (!s || !s.card || !s.ready || !frame) return;
  frame.contentWindow.postMessage({
    type: 'show',
    css: s.card.css,
    html: s.shown ? (s.marked || s.card.answer) : s.card.question,
    ord: s.card.ord,
    nexti: s.card.nexti_style,
    dark: isDark(),
    vars: cardVars(),
    answer: s.shown,
    autoplay: s.card.autoplay && !audioMuted(),
    replayQuestion: s.card.replay_question,
  }, '*');
}

// Audio: the deck's options decide autoplay; the speaker button mutes it for
// this app (a local preference, not collection data).
const audioMuted = () => localStorage.getItem('nexti.muteAutoplay') === '1';
const hasMedia = (c) => /data-sound=|data-tts-text=|class="nx-video"/.test(c.question + c.answer);

function replay() {
  frame?.contentWindow?.postMessage({ type: 'replay' }, '*');
}

function toggleMute() {
  const muted = !audioMuted();
  localStorage.setItem('nexti.muteAutoplay', muted ? '1' : '0');
  if (muted) frame?.contentWindow?.postMessage({ type: 'stop' }, '*');
  notify(muted ? 'Audio will not play automatically' : 'Audio plays automatically');
  renderStudy();
}

async function openDeck(id) {
  const deck = state.decks.find((d) => d.id === id);
  if (!deck) return;
  const path = deck.name.split('::');
  state.study = {
    deck: id, path, card: null, shown: false, answered: 0,
    total: total(deck.counts), ready: state.study?.ready || false,
  };
  state.screen = 'study';
  state.notice = null;
  render();
  await loadNext();
}

async function loadNext() {
  const s = state.study;
  s.card = await call('next_card', { deck: s.deck });
  s.shown = false;
  s.typed = '';
  s.marked = null;
  s.suggested = null;
  renderStudy();
  sendCard();
}

async function reveal() {
  const s = state.study;
  if (!s?.card || s.shown || s.marking) return;
  if (s.card.typed && s.typed.trim()) {
    // Mark the typed answer first, so the back appears once, already marked.
    s.marking = true;
    try {
      const card = s.card;
      const r = await call('mark_typed', { card: card.id, typed: s.typed });
      if (s.card !== card) return;
      s.marked = r.answer;
      s.suggested = r.suggested_rating;
    } finally {
      s.marking = false;
    }
  }
  s.shown = true;
  renderStudy();
  sendCard();
}

async function rate(n) {
  const s = state.study;
  if (!s?.card || !s.shown) return;
  await call('answer', { card: s.card.id, rating: n });
  s.answered += 1;
  await loadNext();
}

async function undo() {
  const had = await call('undo');
  notify(had ? 'Undid the last answer' : 'Nothing to undo');
  if (state.screen === 'study' && had) {
    state.study.answered = Math.max(0, state.study.answered - 1);
    await loadNext();
  } else {
    await refresh();
  }
}

function backToDecks() {
  state.screen = 'decks';
  frame?.contentWindow?.postMessage({ type: 'clear' }, '*');
  refresh();
}

// The study screen's parts are built once and then updated in place. An
// iframe that is detached from the document unloads, so moving it (even
// back into the same parent) reloads the card shell and flashes blank.
let studyParts = null;

function studyLayout(root) {
  if (!studyParts) {
    const holder = h('div', { class: 'card-frame' }, cardFrame());
    const finished = h('div', { class: 'finished' });
    studyParts = {
      header: h('header'),
      bar: h('div', { class: 'progress' }, h('div')),
      stage: h('div', { class: 'stage' }, holder, finished),
      holder,
      finished,
      footer: h('footer'),
    };
    const p = studyParts;
    root.replaceChildren(p.header, p.bar, p.stage, p.footer);
  }
  return studyParts;
}

function renderStudy() {
  const root = document.getElementById('screen-study');
  const s = state.study;
  const c = s.card;
  const parts = studyLayout(root);
  const crumbs = s.path.slice(0, -1).flatMap((p) => [p, h('span', { class: 'sep' }, ' / ')]);
  parts.header.replaceChildren(
    h('button', { class: 'ghost', onclick: backToDecks }, chevronLeft(), 'Decks', kbd('Esc')),
    h('div', { class: 'crumb' }, ...crumbs, h('b', {}, s.path[s.path.length - 1])),
    h('div', { class: 'grow' }),
    c ? h('div', { class: 'counts' },
      h('span', { class: 'new' }, c.new), h('span', { class: 'learning' }, c.learning), h('span', { class: 'due' }, c.review)) : '',
    c && hasMedia(c) ? h('button', { class: 'ghost', onclick: replay, title: 'Replay audio' }, 'Replay', kbd('R')) : '',
    c && hasMedia(c) ? h('button', {
      class: 'ghost', onclick: toggleMute,
      title: audioMuted() ? 'Audio is muted: click to play it automatically' : 'Click to stop playing audio automatically',
    }, audioMuted() ? 'Autoplay off' : 'Autoplay on') : '',
    h('button', { class: 'ghost', onclick: undo }, 'Undo', kbd('U')),
  );
  const left = c ? c.new + c.learning + c.review : 0;
  const pct = s.answered + left ? (100 * s.answered) / (s.answered + left) : 100;
  parts.bar.firstChild.style.width = `${pct}%`;
  // Hide rather than remove the card, so the iframe stays loaded.
  parts.holder.style.display = c ? '' : 'none';
  parts.finished.style.display = c ? 'none' : '';
  if (!c) {
    parts.finished.replaceChildren(
      h('h2', {}, 'Done for now'),
      h('div', {}, s.answered ? `You reviewed ${s.answered} card${s.answered === 1 ? '' : 's'} in this deck.` : 'Nothing is due in this deck.'),
      h('button', { class: 'btn', onclick: backToDecks }, 'Back to decks', kbd('Esc')));
    parts.footer.replaceChildren();
  } else {
    // The preselected button: the typed answer's suggestion, else Good.
    const pick = s.suggested || 3;
    parts.footer.replaceChildren(s.shown
      ? h('div', { class: 'rates' }, c.buttons.map((b) => h('button', {
        class: 'rate r' + b.rating + (b.rating === pick ? ' pick' : ''), onclick: () => rate(b.rating),
      }, h('span', { class: 'iv' }, b.interval), h('span', { class: 'lbl' }, b.label),
      kbd(b.rating === pick ? `${b.rating} · Space` : String(b.rating)))))
      : h('button', { class: 'btn reveal', onclick: reveal }, 'Show answer', kbd('Space')));
  }
}

window.addEventListener('message', (e) => {
  if (previewFrame && e.source === previewFrame.contentWindow && e.data) {
    if (e.data.type === 'ready') { previewReady = true; sendPreview(); }
    else if (e.data.type === 'key') handleKey({ key: e.data.key, ctrlKey: e.data.ctrl, metaKey: false, shiftKey: false, preventDefault() {} });
    return;
  }
  if (!frame || e.source !== frame.contentWindow || !e.data) return;
  if (e.data.type === 'ready') {
    if (state.study) state.study.ready = true;
    sendCard();
  } else if (e.data.type === 'typed') {
    if (state.study && !state.study.shown) state.study.typed = String(e.data.value || '');
  } else if (e.data.type === 'key') {
    handleKey({ key: e.data.key, ctrlKey: e.data.ctrl, metaKey: false, shiftKey: false, preventDefault() {} });
  }
});

// ---------- proposals ----------
// Each proposal lists every change in it (one per card or edit). The
// selected change is shown in full beside the list: its card rendered in a
// sandboxed iframe, then every field, with the old value struck through for
// edits. Each change, each proposal, or everything can be accepted or
// rejected.
const KIND_LABEL = {
  add_note: 'New card', update_note: 'Edit', set_tags: 'Tags', create_deck: 'New deck',
  move_cards: 'Move', suspend: 'Suspend', unsuspend: 'Unsuspend',
};
const kindLabel = (item) => KIND_LABEL[item.kind] || 'Change';
const reviewItems = () => state.proposals.flatMap((p) => p.items.map((item) => ({ p, item })));
const plural = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

/// Plain text of a field's HTML, for lists (never inserted as HTML).
function plainText(html) {
  const doc = new DOMParser().parseFromString(`<body>${html}`, 'text/html');
  for (const br of doc.querySelectorAll('br,div,p,li')) br.append(' ');
  return doc.body.textContent.replace(/\s+/g, ' ').trim();
}

function headline(item) {
  const filled = item.fields.map((f) => plainText(f.value)).filter((v) => v).slice(0, 2);
  return filled.length ? filled.join('  ·  ') : item.summary;
}

/// Position of the selected change in the flat list, kept valid.
function reviewPos() {
  const all = reviewItems();
  if (!all.length) return -1;
  state.reviewPos = Math.min(Math.max(0, state.reviewPos || 0), all.length - 1);
  return state.reviewPos;
}

function selectReview(pos) {
  state.reviewPos = pos;
  state.reviewBack = true;
  renderProposals();
  document.querySelector('.item.sel')?.scrollIntoView({ block: 'nearest' });
}

async function decide(id, accept) {
  const n = await call('decide', { id, accept });
  notify(`${accept ? 'Accepted' : 'Rejected'} ${plural(n, 'proposal')}`);
  await afterDecision();
}

/// Accept or reject one change; the rest of its proposal keeps waiting.
async function decideItem(id, index, accept) {
  // Remember the change after this one: indices shift once part of a
  // proposal is decided (and accepting a card can take its new deck along).
  const all = reviewItems();
  const at = all.findIndex(({ p, item }) => p.id === id && item.index === index);
  const next = all[at + 1] || all[at - 1];
  await call('decide_items', { id, items: [index], accept });
  notify(`${accept ? 'Accepted' : 'Rejected'} 1 change`);
  await afterDecision();
  const found = next ? reviewItems().findIndex(({ p, item }) => p.id === next.p.id && item.summary === next.item.summary) : -1;
  if (found >= 0 && state.screen === 'proposals') selectReview(found);
}

async function afterDecision() {
  await refresh();
  if (!state.proposals.length && state.screen === 'proposals') {
    state.screen = 'decks';
    render();
  }
}

let previewFrame = null; // the proposal preview iframe, created once
let previewReady = false;

function sendPreview() {
  const all = reviewItems();
  const sel = all[reviewPos()];
  if (!previewFrame || !previewReady || !sel?.item.preview) return;
  const c = sel.item.preview;
  previewFrame.contentWindow.postMessage({
    type: 'show', css: c.css, html: state.reviewBack ? c.answer : c.question, ord: 0,
    nexti: c.nexti_style, dark: isDark(), vars: cardVars(),
  }, '*');
}

function itemButtons(p, item, labels = false) {
  return h('div', { class: 'decide' },
    h('button', {
      class: labels ? 'btn' : 'icon-btn reject', title: 'Reject this change',
      onclick: (e) => { e.stopPropagation(); decideItem(p.id, item.index, false); },
    }, labels ? ['Reject', kbd('X')] : '✕'),
    h('button', {
      class: labels ? 'btn primary' : 'icon-btn accept', title: 'Accept this change',
      onclick: (e) => { e.stopPropagation(); decideItem(p.id, item.index, true); },
    }, labels ? ['Accept', kbd('Enter')] : '✓'));
}

function fieldRows(item) {
  const rows = item.fields
    .filter((f) => f.value.trim() || f.old != null)
    .map((f) => h('div', { class: 'field' },
      h('div', { class: 'name' }, f.name),
      h('div', { class: 'value' },
        f.old != null ? h('div', { class: 'old' }, plainText(f.old) || '(empty)') : null,
        h('div', { class: f.old != null ? 'new' : '' }, plainText(f.value) || '(empty)'))));
  if (item.tags.length || item.old_tags) {
    rows.push(h('div', { class: 'field' },
      h('div', { class: 'name' }, 'Tags'),
      h('div', { class: 'value' },
        item.old_tags ? h('div', { class: 'old' }, item.old_tags.join(' ') || '(none)') : null,
        h('div', { class: item.old_tags ? 'new tags' : 'tags' }, item.tags.join(' ') || '(none)'))));
  }
  return rows;
}

async function setAutoMode(actor, who, on) {
  try { await call('set_auto_mode', { actor, on }); } catch (_) { return; }
  notify(on ? `${who}'s changes will apply without review (undo them in History)` : `${who}'s changes will wait for your review`);
  await refresh();
}

function renderProposals() {
  const root = document.getElementById('screen-proposals');
  const all = reviewItems();
  const waiting = all.length;
  const toolbar = h('div', { class: 'toolbar' },
    h('div', { class: 'heading' },
      h('div', { class: 'title' }, 'Proposals'),
      h('div', { class: 'sub' }, waiting
        ? `${plural(waiting, 'change')} waiting. Nothing changes until you accept.`
        : 'Changes your agents suggest wait here for your OK.')),
    h('div', { class: 'grow' }),
    waiting ? h('button', { class: 'btn', onclick: () => decide(null, false) }, 'Reject all') : null,
    waiting ? h('button', { class: 'btn primary', onclick: () => decide(null, true) },
      `Accept all ${waiting}`, kbd('A')) : null,
  );
  if (!waiting) {
    root.replaceChildren(toolbar, h('div', { class: 'empty' },
      h('h2', {}, 'Nothing to review'),
      h('div', {}, 'When an agent proposes cards or edits, they wait here until you accept them.')));
    return;
  }
  const pos = reviewPos();
  const selected = all[pos];
  let flat = 0;
  const list = h('div', { class: 'proposals' }, state.proposals.map((p) => {
    const folded = state.foldedProposals.has(p.id);
    const rows = p.items.map((item) => {
      const at = flat++;
      return h('div', {
        class: 'item' + (at === pos ? ' sel' : ''), onclick: () => selectReview(at),
      },
      h('span', { class: 'badge kind ' + item.kind }, kindLabel(item)),
      h('div', { class: 'what' },
        h('div', { class: 'line' }, headline(item)),
        item.deck ? h('div', { class: 'deck' }, item.deck.split('::').join(' / ')) : null),
      itemButtons(p, item));
    });
    return h('article', { class: 'proposal' + (folded ? ' folded' : '') },
      h('div', { class: 'meta' },
        h('button', {
          class: 'fold', title: folded ? 'Show changes' : 'Hide changes',
          onclick: () => {
            if (!state.foldedProposals.delete(p.id)) state.foldedProposals.add(p.id);
            renderProposals();
          },
        }, folded ? chevronRight() : chevronDown()),
        h('span', { class: 'avatar' }, (p.who[0] || '?').toUpperCase()),
        h('b', {}, p.who),
        h('span', {}, `${plural(p.items.length, 'change')} · ${p.when}`),
        h('div', { class: 'grow' }),
        h('button', { class: 'btn', onclick: () => decide(p.id, false) }, 'Reject all'),
        h('button', { class: 'btn primary', onclick: () => decide(p.id, true) }, 'Accept all')),
      h('label', { class: 'auto-toggle', title: 'Everything still shows in History and can be undone.' },
        h('input', { type: 'checkbox', checked: p.auto, onchange: (e) => setAutoMode(p.actor, p.who, e.target.checked) }),
        `Apply ${p.who}'s future changes without review`),
      folded ? null : h('div', { class: 'items' }, rows));
  }));

  const { p, item } = selected;
  if (!previewFrame) {
    previewFrame = h('iframe', { title: 'Card preview', sandbox: 'allow-scripts', src: `${state.base}/card.html` });
  }
  const cards = item.cards > 1 ? ` · ${plural(item.cards, 'card')}, first shown` : '';
  const detail = h('aside', { class: 'detail' },
    h('div', { class: 'detail-head' },
      h('div', {},
        h('div', { class: 'kind-line' }, kindLabel(item) + cards),
        item.deck ? h('div', { class: 'deck' }, item.deck.split('::').join(' / ') +
          (item.note_type ? ` · ${item.note_type}` : '')) : null),
      h('div', { class: 'grow' }),
      itemButtons(p, item, true)),
    item.preview ? h('div', { class: 'preview' },
      h('div', { class: 'card-frame' }, previewFrame),
      h('div', { class: 'sides' },
        h('button', { class: state.reviewBack ? '' : 'on', onclick: () => { state.reviewBack = false; renderProposals(); } }, 'Front'),
        h('button', { class: state.reviewBack ? 'on' : '', onclick: () => { state.reviewBack = true; renderProposals(); } }, 'Back'),
        h('span', { class: 'hint' }, kbd('Space'), ' flip'))) : null,
    h('div', { class: 'fields' }, item.fields.length || item.tags.length ? fieldRows(item) : h('div', {}, item.summary)));

  // Keep the list's scroll position across re-renders.
  const oldList = root.querySelector('.proposals');
  const top = oldList ? oldList.scrollTop : 0;
  root.replaceChildren(toolbar, h('div', { class: 'review' }, list, detail));
  list.scrollTop = top;
  sendPreview();
}

// ---------- pairing ----------
function renderAgentStatus() {
  const p = state.pair;
  const box = document.getElementById('agent-status');
  box.classList.toggle('on', !!(p && p.active && p.ready));
  document.getElementById('agent-name').textContent = p && p.active
    ? `${p.agent} ${p.ready ? 'connected' : 'starting…'}`
    : 'No agent paired';
}

function renderPair() {
  const root = document.getElementById('screen-pair');
  const p = state.pair || { active: false, entries: [] };
  const toolbar = h('div', { class: 'toolbar' },
    h('div', { class: 'title' }, p.active ? `Pairing with ${p.agent}` : 'Pair with an agent'),
    h('div', { class: 'grow' }),
    p.active ? h('button', { class: 'btn', onclick: () => call('pair_stop') }, 'Stop agent') : null,
  );
  if (!p.active && !p.entries.length) {
    root.replaceChildren(toolbar, h('div', { class: 'agents' },
      h('p', { class: 'intro' }, 'Your own agent runs on this computer and talks to Nexti over ACP. ' +
        'It can read your decks and propose cards; nothing changes until you accept.'),
      state.agents.map((a, i) => h('div', { class: 'choice' },
        h('button', { class: i === 0 ? 'btn primary' : 'btn', onclick: () => call('pair_start', { index: i }) }, `Pair with ${a.name}`),
        h('span', { class: 'detail' }, a.detail))),
      h('div', { class: 'choice' }, h('button', { class: 'btn', onclick: () => go('agents') }, 'Find more agents…'))));
    return;
  }
  // Keep the composer (and what is typed in it) across updates.
  let composer = root.querySelector('.composer');
  if (!composer) {
    const ta = h('textarea', {
      rows: 1, placeholder: 'Ask for cards on any topic…',
      oninput: (e) => { e.target.style.height = 'auto'; e.target.style.height = e.target.scrollHeight + 'px'; },
      onkeydown: (e) => {
        if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); send(); }
      },
    });
    composer = h('div', { class: 'composer' }, ta, h('button', { class: 'btn primary', onclick: send }, 'Send'));
  }
  const ta = composer.querySelector('textarea');
  ta.disabled = !p.active || !p.ready;
  composer.querySelector('button').disabled = !p.active || !p.ready || p.busy;

  const chat = root.querySelector('.chat') || h('div', { class: 'chat' });
  const atBottom = chat.scrollHeight - chat.scrollTop - chat.clientHeight < 40;
  chat.replaceChildren(...p.entries.map(entryView), p.permission ? permissionView(p.permission) : '');
  root.replaceChildren(toolbar, chat, composer);
  if (atBottom) chat.scrollTop = chat.scrollHeight;
  if (!ta.disabled && document.activeElement !== ta) ta.focus();
}

function entryView(e) {
  switch (e.kind) {
    case 'user': return h('div', { class: 'msg user' }, e.text);
    case 'agent': return h('div', { class: 'msg agent', html: e.html });
    case 'thought': return h('div', { class: 'msg thought' }, e.text);
    case 'tool': {
      const mark = e.status === 'completed' ? '✓' : e.status === 'failed' ? '✗' : '…';
      const times = e.repeats > 1 ? ` ×${e.repeats}` : '';
      return h('div', { class: 'msg tool ' + e.status }, h('span', { class: 'mark' }, mark), e.title + times);
    }
    case 'plan': return h('div', { class: 'msg plan' }, 'Plan', h('ol', {}, e.steps.map((s) => h('li', {}, s))));
    default: return h('div', { class: 'msg notice' }, e.text);
  }
}

function permissionView(req) {
  return h('div', { class: 'permission' },
    h('div', {}, req.title),
    h('div', { class: 'choices' },
      req.choices.map((c) => h('button', {
        class: c.kind.startsWith('allow') ? 'btn primary' : 'btn',
        onclick: () => call('pair_answer', { option: c.id }),
      }, c.label)),
      h('button', { class: 'btn', onclick: () => call('pair_answer', { option: null }) }, 'Cancel')));
}

function send() {
  const ta = document.querySelector('#screen-pair textarea');
  const text = ta?.value.trim();
  if (!text || !state.pair?.ready || state.pair.busy) return;
  ta.value = '';
  ta.style.height = 'auto';
  call('pair_send', { text });
}

// Links in agent replies must not navigate the app's own window.
document.addEventListener('click', (e) => {
  const a = e.target.closest && e.target.closest('a[href]');
  if (a) e.preventDefault();
});

// ---------- import ----------
async function importPackage() {
  const line = await call('import');
  if (line) {
    notify(line);
    await refresh();
  }
}

async function exportPackage() {
  const line = await call('export');
  if (line) notify(line);
}

// ---------- history ----------
async function loadHistory() {
  state.history = await call('history', { limit: 200 });
  state.historyPos = Math.min(state.historyPos, Math.max(0, state.history.length - 1));
  if (state.screen === 'history') renderHistory();
}

function when(iso) {
  const d = new Date(iso);
  const today = new Date();
  const time = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  return d.toDateString() === today.toDateString() ? time : `${d.toLocaleDateString([], { month: 'short', day: 'numeric' })} ${time}`;
}

async function undoChange(id) {
  try {
    const lines = await call('undo_changes', { ids: [id] });
    notify(lines.join('; '));
  } catch (_) { return; }
  await refresh();
  await loadHistory();
}

function renderHistory() {
  const root = document.getElementById('screen-history');
  const toolbar = h('div', { class: 'toolbar' }, h('div', { class: 'title' }, 'History'));
  if (!state.history.length) {
    root.replaceChildren(toolbar, h('div', { class: 'empty' }, h('h2', {}, 'No changes yet'),
      h('div', {}, 'Everything you, your agents and your tokens change shows up here, and most of it can be undone.')));
    return;
  }
  const rows = state.history.map((e, i) => h('div', { class: `hrow ${e.status}${i === state.historyPos ? ' sel' : ''}`, onclick: () => { state.historyPos = i; renderHistory(); } },
    h('div', { class: 'when' }, when(e.at)),
    h('div', { class: 'who' }, e.actor),
    h('div', { class: 'what', title: e.summary }, e.summary),
    h('div', { class: 'status' }, e.status),
    e.undoable ? h('button', { class: 'btn', onclick: (ev) => { ev.stopPropagation(); undoChange(e.id); } }, 'Undo') : h('div'),
  ));
  root.replaceChildren(toolbar, h('div', { class: 'history' }, ...rows));
  root.querySelector('.hrow.sel')?.scrollIntoView({ block: 'nearest' });
}

// ---------- API tokens ----------
async function loadTokens() {
  state.tokens = await call('tokens');
  if (state.screen === 'tokens') renderTokens();
}

async function createToken(form) {
  const scopes = [...form.querySelectorAll('input[name=scope]:checked')].map((i) => i.value);
  try {
    state.newSecret = await call('token_create', {
      name: form.querySelector('[name=name]').value,
      scopes,
      decks: form.querySelector('[name=decks]').value.split(','),
      auto: form.querySelector('[name=auto]').checked,
    });
  } catch (_) { return; }
  await loadTokens();
}

async function revokeToken(id) {
  try { await call('token_revoke', { id }); } catch (_) { return; }
  notify('Token revoked');
  await loadTokens();
}

function renderTokens() {
  const root = document.getElementById('screen-tokens');
  const check = (v, on) => h('label', {}, h('input', { type: 'checkbox', name: 'scope', value: v, checked: on }), v);
  const form = h('form', { class: 'token-form', onsubmit: (e) => { e.preventDefault(); createToken(e.target); } },
    h('label', {}, 'Name', h('input', { type: 'text', name: 'name', placeholder: 'e.g. My script' })),
    h('label', {}, 'Limit to decks (optional, comma-separated)', h('input', { type: 'text', name: 'decks', placeholder: 'All decks' })),
    h('div', { class: 'checks' }, check('read', true), check('add', false), check('edit', false), check('review', false)),
    h('div', { class: 'checks' }, h('label', {}, h('input', { type: 'checkbox', name: 'auto' }), 'Apply its changes without review')),
    h('div', { class: 'actions' }, h('button', { class: 'btn primary', type: 'submit' }, 'Create token')),
  );
  const secret = state.newSecret && h('div', {},
    h('div', { class: 'muted' }, 'Copy this token now. It is not shown again.'),
    h('div', { class: 'secret' }, state.newSecret));
  const rows = state.tokens.map((t) => h('div', { class: 'trow' },
    h('div', { class: 'muted' }, t.id),
    h('div', {}, t.name),
    h('div', { class: 'muted' }, `${t.scopes.join(', ')} · ${t.decks.length ? t.decks.join(', ') : 'all decks'}${t.auto ? ' · no review' : ''}`),
    h('button', { class: 'btn', onclick: () => revokeToken(t.id) }, 'Revoke'),
  ));
  root.replaceChildren(
    h('div', { class: 'toolbar' }, h('div', { class: 'title' }, 'API tokens')),
    h('div', { class: 'tokens' },
      h('div', { class: 'muted' }, 'Tokens let scripts and remote agents use the Nexti API (nexti-server). Their changes arrive as proposals unless you let them apply without review.'),
      form, secret || h('div'),
      ...(rows.length ? rows : [h('div', { class: 'muted' }, 'No tokens yet.')])),
  );
}

// ---------- keys ----------
async function openAdd() {
  state.screen = 'add';
  render();
  await openEditor(); // editor.js
  focusFirstEmpty();
}

function go(screen) {
  if (screen === 'tokens') { state.newSecret = null; loadTokens(); }
  if (screen === 'sync') loadSync();
  if (screen === 'browse') loadBrowse();
  if (screen === 'agents') loadAgents();
  state.screen = screen;
  if (screen === 'history') loadHistory();
  if (screen !== 'study') state.notice = state.notice || null;
  render();
}

function handleKey(e) {
  const typing = e.target && e.target.closest && e.target.closest('textarea,input');
  const key = e.key;
  if (state.screen === 'add') {
    editorKey(e);
    return;
  }
  if (state.screen === 'pair') {
    if (key === 'Escape') {
      if (state.pair?.busy) call('pair_cancel');
      else go('decks');
    }
    return;
  }
  if (typing) return;
  const ctrl = e.ctrlKey || e.metaKey;
  if (ctrl && key === 'z') { undo(); return; }
  if (state.screen === 'study') {
    const s = state.study;
    if (key === 'Escape') backToDecks();
    else if (key === ' ' || key === 'Enter') { e.preventDefault(); s?.shown ? rate(s.suggested || 3) : reveal(); }
    else if (['1', '2', '3', '4'].includes(key)) rate(Number(key));
    else if (key === 'u') undo();
    else if (key === 'r' || key === 'R') { e.preventDefault(); replay(); }
    return;
  }
  if (state.screen === 'browse' && browseKey(e)) return;
  if (key === 'Escape' && state.screen !== 'decks') { go('decks'); return; }
  if (key === 'b' && state.screen !== 'browse') { go('browse'); return; }
  if (key === 'p') { go('proposals'); return; }
  if (key === 'a' && state.screen !== 'proposals') { e.preventDefault(); openAdd(); return; }
  if (key === 'c') { go('pair'); return; }
  if (key === 'i') { importPackage(); return; }
  if (key === 'e' && state.screen === 'decks') { exportPackage(); return; }
  if (key === 's' && state.screen === 'decks') { syncNow(); return; }
  if (key === 'y' && state.screen !== 'history') { go('history'); return; }
  if (state.screen === 'history') {
    const sel = state.history[state.historyPos];
    if (key === 'j' || key === 'ArrowDown') { e.preventDefault(); state.historyPos = Math.min(state.history.length - 1, state.historyPos + 1); renderHistory(); }
    else if (key === 'k' || key === 'ArrowUp') { e.preventDefault(); state.historyPos = Math.max(0, state.historyPos - 1); renderHistory(); }
    else if (key === 'z' && sel?.undoable) undoChange(sel.id);
    return;
  }
  if (state.screen === 'proposals') {
    const all = reviewItems();
    const sel = all[reviewPos()];
    if (key === 'a') decide(null, true);
    else if (!sel) return;
    else if (key === 'j' || key === 'ArrowDown') { e.preventDefault(); selectReview(Math.min(all.length - 1, state.reviewPos + 1)); }
    else if (key === 'k' || key === 'ArrowUp') { e.preventDefault(); selectReview(Math.max(0, state.reviewPos - 1)); }
    else if (key === 'Enter') { e.preventDefault(); decideItem(sel.p.id, sel.item.index, true); }
    else if (key === 'x' || key === 'Delete' || key === 'Backspace') { e.preventDefault(); decideItem(sel.p.id, sel.item.index, false); }
    else if (key === ' ') { e.preventDefault(); state.reviewBack = !state.reviewBack; renderProposals(); }
    return;
  }
  if (state.screen !== 'decks') return;
  const sel = state.decks[state.selected];
  if (key === 'j' || key === 'ArrowDown') { e.preventDefault(); moveSelection(1); }
  else if (key === 'k' || key === 'ArrowUp') { e.preventDefault(); moveSelection(-1); }
  else if ((key === 'l' || key === 'ArrowRight') && sel && hasChildren(state.selected)) {
    if (state.collapsed.has(sel.id)) toggleFold(sel.id);
    else moveSelection(1);
  } else if (key === 'h' || key === 'ArrowLeft') {
    if (sel && hasChildren(state.selected) && !state.collapsed.has(sel.id)) toggleFold(sel.id);
    else {
      const p = parentOf(state.selected);
      if (p !== null) { state.selected = p; renderDecks(); }
    }
  } else if (key === 'Enter') {
    const t = studyTarget();
    if (t) openDeck(t.id);
  }
}

document.addEventListener('keydown', handleKey);
// No browser context menu or reload in a desktop app.
document.addEventListener('contextmenu', (e) => {
  if (!(e.target.closest && e.target.closest('textarea,.msg'))) e.preventDefault();
});

// ---------- start ----------
async function start() {
  const cfg = await call('config');
  state.base = cfg.resource_base;
  state.collection = cfg.collection;
  if (cfg.theme) document.documentElement.dataset.theme = cfg.theme;
  loadFonts(cfg.resource_base);
  window.matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => { sendCard(); sendPreview(); });
  // The desktop's dark mode changed (ui/chrome.js): restyle the card too.
  window.addEventListener('nexti-theme', () => { sendCard(); sendPreview(); });
  for (const b of document.querySelectorAll('.nav[data-screen]')) {
    b.addEventListener('click', () => (b.dataset.screen === 'add' ? openAdd() : go(b.dataset.screen)));
  }
  state.agents = await call('pair_agents');
  state.pair = await call('pair_state');
  await listen('pair', (e) => {
    const before = state.pair;
    state.pair = e.payload;
    renderAgentStatus();
    if (state.screen === 'pair') renderPair();
    if (state.screen === 'add') renderAddPanel();
    // An agent session finishing a turn may have proposed something.
    if (before?.busy && !e.payload.busy) poll();
  });
  renderAgentStatus();
  await refresh();
  setInterval(poll, 1500);
}

start();
