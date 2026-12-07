// Browse: search every card, see them in a table, and act on many at once
// (suspend, move, tag). Rows and actions come from Rust (src/browse.rs).
// Shares app.js's globals (state, h, call, notify, refresh, go).
'use strict';

state.browse = { query: '', rows: [], total: 0, sel: new Set(), focus: -1, anchor: -1, note: null, sort: null, error: null };

async function loadBrowse() {
  const b = state.browse;
  try {
    const r = await invoke('browse', { query: b.query, limit: 2000 });
    b.rows = r.rows;
    b.total = r.total;
    b.error = null;
  } catch (e) {
    b.rows = []; b.total = 0; b.error = String(e);
  }
  const ids = new Set(b.rows.map((r) => r.card));
  b.sel = new Set([...b.sel].filter((id) => ids.has(id)));
  b.focus = Math.min(b.focus, b.rows.length - 1);
  sortRows();
  await loadBrowseNote();
  if (state.screen === 'browse') renderBrowse();
}

async function loadBrowseNote() {
  const b = state.browse;
  const row = b.rows[b.focus];
  b.note = row ? await invoke('browse_note', { note: row.note }).catch(() => null) : null;
}

const COLUMNS = [
  { key: 'sort_field', label: 'Sort field', cls: 'c-sort' },
  { key: 'card_name', label: 'Card', cls: 'c-card' },
  { key: 'deck', label: 'Deck', cls: 'c-deck' },
  { key: 'due', label: 'Due', cls: 'c-due', fmt: (r) => dueText(r) },
  { key: 'interval_days', label: 'Interval', cls: 'c-num', fmt: (r) => (r.state === 'new' ? '' : `${r.interval_days}d`) },
  { key: 'difficulty', label: 'Difficulty', cls: 'c-num', fmt: (r) => (r.difficulty == null ? '' : r.difficulty.toFixed(1)) },
  { key: 'tags', label: 'Tags', cls: 'c-tags', fmt: (r) => r.tags.join(' ') },
];

function dueText(r) {
  if (r.queue === 'suspended') return 'suspended';
  if (r.state === 'new') return 'new';
  if (!r.due) return '';
  const days = Math.round((new Date(r.due) - Date.now()) / 86400000);
  if (days <= 0) return 'today';
  if (days === 1) return 'tomorrow';
  if (days < 60) return `in ${days}d`;
  return new Date(r.due).toLocaleDateString();
}

function sortRows() {
  const b = state.browse;
  if (!b.sort) return;
  const { key, dir } = b.sort;
  const val = (r) => {
    const v = r[key];
    if (key === 'due') return r.state === 'new' ? Infinity : (v ? Date.parse(v) : Infinity);
    if (Array.isArray(v)) return v.join(' ').toLowerCase();
    return typeof v === 'string' ? v.toLowerCase() : (v ?? -Infinity);
  };
  const focused = b.rows[b.focus]?.card;
  b.rows.sort((x, y) => (val(x) < val(y) ? -dir : val(x) > val(y) ? dir : 0));
  b.focus = b.rows.findIndex((r) => r.card === focused);
}

function selectedRows() {
  const b = state.browse;
  if (b.sel.size) return b.rows.filter((r) => b.sel.has(r.card));
  return b.focus >= 0 ? [b.rows[b.focus]] : [];
}

async function clickRow(i, e) {
  const b = state.browse;
  const id = b.rows[i].card;
  if (e.shiftKey && b.anchor >= 0) {
    const [lo, hi] = [Math.min(b.anchor, i), Math.max(b.anchor, i)];
    for (let k = lo; k <= hi; k++) b.sel.add(b.rows[k].card);
  } else if (e.ctrlKey || e.metaKey) {
    if (b.sel.has(id)) b.sel.delete(id); else b.sel.add(id);
    b.anchor = i;
  } else {
    b.sel = new Set([id]);
    b.anchor = i;
  }
  b.focus = i;
  await loadBrowseNote();
  renderBrowse();
}

async function moveFocus(delta, extend) {
  const b = state.browse;
  if (!b.rows.length) return;
  const i = Math.max(0, Math.min(b.rows.length - 1, (b.focus < 0 ? -1 : b.focus) + delta));
  if (extend) b.sel.add(b.rows[i].card); else { b.sel = new Set([b.rows[i].card]); b.anchor = i; }
  b.focus = i;
  await loadBrowseNote();
  renderBrowse();
  document.querySelector('#screen-browse .brow.focus')?.scrollIntoView({ block: 'nearest' });
}

async function browseAction(command, args, message) {
  try { await call(command, args); } catch (_) { return; }
  notify(message);
  await loadBrowse();
  refresh();
}

function toggleSuspend() {
  const rows = selectedRows();
  if (!rows.length) return;
  const suspend = rows.some((r) => r.queue !== 'suspended');
  browseAction('browse_suspend', { cards: rows.map((r) => r.card), suspend },
    `${suspend ? 'Suspended' : 'Unsuspended'} ${rows.length} card${rows.length === 1 ? '' : 's'} (undo it from History)`);
}

function promptBar(label, placeholder, onDone, list) {
  const bar = document.getElementById('browse-prompt');
  const input = h('input', { type: 'text', placeholder, list: list ? 'browse-decks' : null });
  const done = (ok) => { bar.replaceChildren(); bar.hidden = true; if (ok && input.value.trim()) onDone(input.value.trim()); };
  input.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') { e.preventDefault(); done(true); }
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); done(false); }
  });
  bar.replaceChildren(h('span', {}, label), input,
    list ? h('datalist', { id: 'browse-decks' }, ...state.decks.map((d) => h('option', { value: d.name }))) : null,
    h('button', { class: 'btn primary', onclick: () => done(true) }, 'OK'),
    h('button', { class: 'btn', onclick: () => done(false) }, 'Cancel'));
  bar.hidden = false;
  input.focus();
}

function moveCardsPrompt() {
  const rows = selectedRows();
  if (!rows.length) return;
  promptBar(`Move ${rows.length} card${rows.length === 1 ? '' : 's'} to`, 'Deck name', (deck) =>
    browseAction('browse_move', { cards: rows.map((r) => r.card), deck }, `Moved ${rows.length} to ${deck}`), true);
}

function tagsPrompt(remove) {
  const rows = selectedRows();
  if (!rows.length) return;
  const notes = [...new Set(rows.map((r) => r.note))];
  promptBar(remove ? `Remove tags from ${notes.length} note${notes.length === 1 ? '' : 's'}` : `Add tags to ${notes.length} note${notes.length === 1 ? '' : 's'}`,
    'Tags, separated by spaces', (text) => {
      const tags = text.split(/\s+/).filter(Boolean);
      browseAction('browse_tags', { notes, add: remove ? [] : tags, remove: remove ? tags : [] },
        `${remove ? 'Removed' : 'Added'} tags on ${notes.length} note${notes.length === 1 ? '' : 's'}`);
    });
}

function renderBrowse() {
  const root = document.getElementById('screen-browse');
  const b = state.browse;
  let search = root.querySelector('.bsearch');
  if (!search) {
    search = h('input', { class: 'bsearch', type: 'search', placeholder: 'Search: deck:Spanish tag:verb is:due "exact phrase"', value: b.query });
    let timer;
    search.addEventListener('input', () => {
      clearTimeout(timer);
      timer = setTimeout(() => { b.query = search.value; b.focus = -1; b.sel.clear(); loadBrowse(); }, 200);
    });
    search.addEventListener('keydown', (e) => {
      if (e.key === 'ArrowDown' || e.key === 'Enter') { e.preventDefault(); search.blur(); moveFocus(1); }
    });
  }
  const n = b.sel.size || (b.focus >= 0 ? 1 : 0);
  const head = h('div', { class: 'brow bhead' }, ...COLUMNS.map((c) => {
    const on = b.sort?.key === c.key;
    return h('div', { class: c.cls + (on ? ' sorted' : ''), onclick: () => {
      b.sort = on ? (b.sort.dir === 1 ? { key: c.key, dir: -1 } : null) : { key: c.key, dir: 1 };
      if (!b.sort) loadBrowse(); else { sortRows(); renderBrowse(); }
    } }, c.label, on ? (b.sort.dir === 1 ? ' ↑' : ' ↓') : '');
  }));
  const rows = b.rows.map((r, i) => h('div', {
    class: 'brow' + (b.sel.has(r.card) ? ' sel' : '') + (i === b.focus ? ' focus' : '') + (r.queue === 'suspended' ? ' suspended' : '') + (r.queue.startsWith('buried') ? ' buried' : ''),
    onclick: (e) => clickRow(i, e),
  }, ...COLUMNS.map((c) => h('div', { class: c.cls, title: c.key === 'sort_field' ? r.sort_field : null }, c.fmt ? c.fmt(r) : String(r[c.key] ?? '')))));
  const note = b.note && h('div', { class: 'bnote' },
    h('div', { class: 'muted' }, `${b.note.note_type} · ${b.note.decks.join(', ')}`),
    ...b.note.fields.map(([k, v]) => h('div', { class: 'bfield' }, h('div', { class: 'muted' }, k), h('div', { class: 'bvalue' }, v.replace(/<[^>]*>/g, ' ').replace(/&nbsp;/g, ' ')))),
    h('div', { class: 'bfield' }, h('div', { class: 'muted' }, 'Tags'), h('div', {}, b.note.tags.join(' ') || '—')));
  const status = b.error
    ? h('span', { class: 'berror' }, b.error)
    : h('span', { class: 'muted' }, `${b.total} card${b.total === 1 ? '' : 's'}${b.total > b.rows.length ? `, showing ${b.rows.length}` : ''}${n ? ` · ${n} selected` : ''}`);
  root.replaceChildren(
    h('div', { class: 'toolbar' }, h('div', { class: 'title' }, 'Browse'),
      h('div', { class: 'bactions' },
        h('button', { class: 'btn', disabled: !n, onclick: toggleSuspend }, 'Suspend ', kbd('S')),
        h('button', { class: 'btn', disabled: !n, onclick: moveCardsPrompt }, 'Move ', kbd('M')),
        h('button', { class: 'btn', disabled: !n, onclick: () => tagsPrompt(false) }, 'Add tags ', kbd('T')),
        h('button', { class: 'btn', disabled: !n, onclick: () => tagsPrompt(true) }, 'Remove tags'))),
    h('div', { class: 'bbar' }, search, status),
    h('div', { id: 'browse-prompt', class: 'bprompt', hidden: true }),
    h('div', { class: 'bbody' },
      h('div', { class: 'btable' }, head, h('div', { class: 'brows' }, ...rows)),
      note || h('div', { class: 'bnote muted' }, b.rows.length ? 'Select a card to see its note.' : 'No cards match.')),
  );
}

// Keys on the browse screen (app.js forwards them when not typing).
function browseKey(e) {
  const key = e.key;
  if (key === 'j' || key === 'ArrowDown') { e.preventDefault(); moveFocus(1, e.shiftKey); return true; }
  if (key === 'k' || key === 'ArrowUp') { e.preventDefault(); moveFocus(-1, e.shiftKey); return true; }
  if (key === '/') { e.preventDefault(); document.querySelector('#screen-browse .bsearch')?.focus(); return true; }
  if (key === 's') { toggleSuspend(); return true; }
  if (key === 'm') { e.preventDefault(); moveCardsPrompt(); return true; }
  if (key === 't') { e.preventDefault(); tagsPrompt(false); return true; }
  if ((e.ctrlKey || e.metaKey) && key === 'a') {
    e.preventDefault();
    state.browse.sel = new Set(state.browse.rows.map((r) => r.card));
    renderBrowse();
    return true;
  }
  return false;
}
