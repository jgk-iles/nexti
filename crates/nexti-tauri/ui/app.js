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
  for (const s of ['decks', 'study', 'proposals', 'pair']) {
    document.getElementById('screen-' + s).classList.toggle('on', state.screen === s);
  }
  for (const b of document.querySelectorAll('.nav[data-screen]')) {
    b.classList.toggle('active', b.dataset.screen === state.screen);
  }
  const pc = document.getElementById('proposal-count');
  pc.hidden = state.proposals.length === 0;
  pc.textContent = state.proposals.length;
  if (state.screen === 'decks') renderDecks();
  if (state.screen === 'proposals') renderProposals();
  if (state.screen === 'pair') renderPair();
  renderHints();
}

function renderHints() {
  const hints = {
    decks: [['J K', 'move'], ['← →', 'fold'], ['Enter', 'study'], ['P', 'proposals'], ['C', 'pair'], ['I', 'import']],
    proposals: [['A', 'accept all'], ['Esc', 'back']],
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
  const pending = state.proposals.length;
  const today = h('section', { class: 'today' },
    h('div', { class: 'lede' },
      h('div', { class: 'label' }, 'Today'),
      h('div', { class: 'big' }, due ? `${due} cards · about ${minutes} min` : 'All done for today'),
      h('div', { class: 'sub' }, pending
        ? `${pending} agent proposal${pending === 1 ? '' : 's'} waiting for review`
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
  }, '*');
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
async function decide(id, accept) {
  const n = await call('decide', { id, accept });
  notify(`${accept ? 'Accepted' : 'Rejected'} ${n} proposal${n === 1 ? '' : 's'}`);
  await refresh();
  if (!state.proposals.length && state.screen === 'proposals') {
    state.screen = 'decks';
    render();
  }
}

function renderProposals() {
  const root = document.getElementById('screen-proposals');
  const toolbar = h('div', { class: 'toolbar' },
    h('div', { class: 'title' }, 'Proposals'),
    h('div', { class: 'grow' }),
    state.proposals.length ? h('button', { class: 'btn', onclick: () => decide(null, false) }, 'Reject all') : null,
    state.proposals.length ? h('button', { class: 'btn primary', onclick: () => decide(null, true) }, 'Accept all', kbd('A')) : null,
  );
  if (!state.proposals.length) {
    root.replaceChildren(toolbar, h('div', { class: 'empty' },
      h('h2', {}, 'Nothing to review'),
      h('div', {}, 'When an agent proposes cards or edits, they wait here until you accept them.')));
    return;
  }
  root.replaceChildren(toolbar, h('div', { class: 'proposals' }, state.proposals.map((p) =>
    h('article', { class: 'proposal' },
      h('div', { class: 'meta' }, h('b', {}, p.who), h('span', {}, p.when), h('div', { class: 'grow' }),
        h('button', { class: 'btn', onclick: () => decide(p.id, false) }, 'Reject'),
        h('button', { class: 'btn primary', onclick: () => decide(p.id, true) }, 'Accept')),
      h('ul', {}, p.summary.map((line) => h('li', {}, line)))))));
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
        h('span', { class: 'detail' }, a.detail)))));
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
      return h('div', { class: 'msg tool ' + e.status }, h('span', { class: 'mark' }, mark), e.title);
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

// ---------- keys ----------
function go(screen) {
  state.screen = screen;
  if (screen !== 'study') state.notice = state.notice || null;
  render();
}

function handleKey(e) {
  const typing = e.target && e.target.closest && e.target.closest('textarea,input');
  const key = e.key;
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
    return;
  }
  if (key === 'Escape' && state.screen !== 'decks') { go('decks'); return; }
  if (key === 'p') { go('proposals'); return; }
  if (key === 'c') { go('pair'); return; }
  if (key === 'i') { importPackage(); return; }
  if (state.screen === 'proposals' && key === 'a') { decide(null, true); return; }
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
  window.matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => sendCard());
  for (const b of document.querySelectorAll('.nav[data-screen]')) {
    b.addEventListener('click', () => go(b.dataset.screen));
  }
  state.agents = await call('pair_agents');
  state.pair = await call('pair_state');
  await listen('pair', (e) => {
    const before = state.pair;
    state.pair = e.payload;
    renderAgentStatus();
    if (state.screen === 'pair') renderPair();
    // An agent session finishing a turn may have proposed something.
    if (before?.busy && !e.payload.busy) poll();
  });
  renderAgentStatus();
  await refresh();
  setInterval(poll, 1500);
}

start();
