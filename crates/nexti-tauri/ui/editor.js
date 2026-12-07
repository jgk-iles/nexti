// The Add screen: write a note with your agent beside you. The note is a
// draft kept in the collection (crates/nexti-store/src/draft.rs), so the
// pairing agent's MCP server reads it and suggests edits; suggestions show
// on the fields until you accept (Tab) or dismiss (Esc) them.
//
// Loaded after app.js and uses its helpers (h, kbd, call, notify, state,
// entryView, permissionView, cardVars, isDark).
'use strict';

const ed = {
  view: null, // EditorView from Rust, or null when nothing can be added yet
  choices: { note_types: [], decks: [] },
  built: null, // DOM parts, built once (the preview iframe must never move)
  builtFor: '', // note type the field editors were built for
  saveTimer: null,
  dataVersion: null,
  card: 0, // preview card index
  back: false, // preview shows the answer side
  frameReady: false,
  panelOpen: localStorage.getItem('nexti.addPanel') !== 'closed',
  focused: null, // name of the field being edited
};

const AGENT_CONTEXT =
  '[Nexti: the user is writing a note in the Add screen. Read it with get_editor_note and ' +
  'make changes with suggest_editor_edit; they show on the note for the user to accept. ' +
  'Only use add_notes if they ask for more notes.]';

const QUICK_ACTIONS = [
  ['Fill the back', 'Fill in the empty fields of this note.'],
  ['Make it a cloze', 'Rewrite this as a cloze deletion if that would work better, and tell me which note type to switch to.'],
  ['Tighten it', 'Make this note shorter and clearer: one fact, minimum words, unambiguous question.'],
  ['Check the facts', 'Check this note for factual errors and suggest corrections.'],
  ['3 more like this', 'Propose 3 more notes like this one, in the same deck and note type.'],
];

// ---------- safe HTML for the editor ----------
// Field HTML can come from imported decks or an agent. The app window has
// IPC, so only plain formatting goes into it (the CSP also blocks inline
// scripts); cards themselves render in the sandboxed preview frame.
const ALLOWED = new Set(['B', 'I', 'U', 'EM', 'STRONG', 'BR', 'DIV', 'P', 'SPAN', 'SUB', 'SUP', 'UL', 'OL',
  'LI', 'CODE', 'PRE', 'RUBY', 'RT', 'RP', 'HR', 'IMG', 'FONT', 'S', 'STRIKE', 'BLOCKQUOTE', 'TABLE', 'TBODY',
  'THEAD', 'TR', 'TD', 'TH', 'H1', 'H2', 'H3', 'A', 'MARK', 'SMALL']);

function cleanInto(target, html) {
  const doc = new DOMParser().parseFromString(`<body>${html}</body>`, 'text/html');
  const walk = (from, to) => {
    for (const n of from.childNodes) {
      if (n.nodeType === Node.TEXT_NODE) { to.append(n.textContent); continue; }
      if (n.nodeType !== Node.ELEMENT_NODE) continue;
      if (!ALLOWED.has(n.tagName)) { walk(n, to); continue; }
      const el = document.createElement(n.tagName);
      for (const a of n.attributes) {
        const name = a.name.toLowerCase();
        if (name === 'class' || name === 'color') el.setAttribute(name, a.value);
        else if (name === 'style' && !/url\s*\(/i.test(a.value)) el.setAttribute('style', a.value);
        else if (name === 'src' && n.tagName === 'IMG' && /^[^:/\\]+$/.test(a.value)) {
          el.setAttribute('src', `${state.base}/media/${encodeURIComponent(a.value)}`);
          el.dataset.name = a.value;
        }
      }
      walk(n, el);
      to.append(el);
    }
  };
  target.replaceChildren();
  walk(doc.body, target);
}

/// Field HTML from an editor element (media back to bare file names).
function fieldHtml(el) {
  const copy = el.cloneNode(true);
  for (const img of copy.querySelectorAll('img[data-name]')) {
    img.setAttribute('src', img.dataset.name);
    img.removeAttribute('data-name');
  }
  let html = copy.innerHTML;
  if (html === '<br>') html = '';
  return html;
}

function edPlainText(html) {
  return new DOMParser().parseFromString(`<body>${html}</body>`, 'text/html').body.textContent.trim();
}

// ---------- data ----------
async function openEditor() {
  const sel = state.decks[state.selected];
  ed.choices = await call('editor_choices');
  setView(await call('editor_open', { deck: sel ? sel.name : null }));
  ed.dataVersion = await call('data_version');
}

function setView(v) {
  ed.view = v;
  renderAdd();
}

/// The draft as the editor shows it right now.
function currentDraft() {
  const v = ed.view;
  const d = { ...v.draft, fields: { ...v.draft.fields } };
  if (ed.built) {
    for (const el of ed.built.fieldsBox.querySelectorAll('.ed-input')) {
      d.fields[el.dataset.field] = fieldHtml(el);
    }
    d.tags = ed.built.tags.value.split(/\s+/).filter(Boolean);
  }
  return d;
}

function scheduleSave() {
  clearTimeout(ed.saveTimer);
  ed.saveTimer = setTimeout(saveNow, 350);
}

async function saveNow() {
  clearTimeout(ed.saveTimer);
  ed.saveTimer = null;
  if (!ed.view) return;
  const v = await call('editor_save', { draft: currentDraft() });
  // Keep what's typed; take everything else (card count, duplicates).
  ed.view = v;
  renderAdd({ keepInputs: true });
}

async function changeChoice(key, value) {
  const d = currentDraft();
  d[key] = value;
  setView(await call('editor_save', { draft: d }));
}

async function addNote() {
  if (!ed.view || !ed.view.cards) {
    notify(ed.view?.cloze ? 'Add a cloze like {{c1::answer}} first (Ctrl Shift C)' : 'Fill in the first field first');
    return;
  }
  await saveNow();
  const r = await call('editor_add');
  notify(r.line);
  ed.card = 0;
  ed.back = false;
  setView(r.view);
  focusFirstEmpty();
  refresh();
}

async function clearNote() {
  setView(await call('editor_clear'));
  focusFirstEmpty();
}

async function resolveSuggestion(id, fields, tags, accept) {
  if (ed.saveTimer) await saveNow();
  setView(await call('editor_resolve', { id, fields, tags, accept }));
}

/// Accept or dismiss what is suggested for one field (from every agent).
async function resolveField(name, accept) {
  for (const s of ed.view.suggestions) {
    if (name === '#tags' ? s.tags : name in s.fields) {
      await resolveSuggestion(s.id, name === '#tags' ? [] : [name], name === '#tags', accept);
    }
  }
}

async function resolveAll(accept) {
  for (const s of [...ed.view.suggestions]) await resolveSuggestion(s.id, [], false, accept);
}

// Writes by the agent's MCP server (another process) bump data_version.
async function pollEditor() {
  if (state.screen !== 'add' || !ed.view) return;
  try {
    const v = await invoke('data_version');
    if (v === ed.dataVersion) return;
    ed.dataVersion = v;
    const next = await invoke('editor_state');
    if (!next) return;
    const before = ed.view.suggestions.length;
    ed.view = next;
    renderAdd({ keepFocused: true });
    if (next.suggestions.length > before) notify(`${next.suggestions[0].who} suggested changes: Tab to accept, Esc to dismiss`);
  } catch (_) { /* reported elsewhere */ }
}
setInterval(pollEditor, 1000);

// ---------- rendering ----------
function suggestionFor(name) {
  return ed.view.suggestions.find((s) => (name === '#tags' ? s.tags : name in s.fields));
}

function suggestionBox(name, current, proposed, s) {
  const was = edPlainText(current);
  const now = name === '#tags' ? proposed.join(' ') : edPlainText(proposed);
  return h('div', { class: 'ed-suggest' },
    h('div', { class: 'ed-diff' },
      was ? h('div', { class: 'ed-was' }, was) : null,
      h('div', { class: 'ed-now' }, now || '(empty)')),
    h('div', { class: 'ed-suggest-bar' },
      h('span', { class: 'ed-reason' }, s.comment ? `${s.who}: “${s.comment}”` : `Suggested by ${s.who}`),
      h('button', { class: 'btn small', onclick: () => resolveField(name, false) }, 'Dismiss', kbd('Esc')),
      h('button', { class: 'btn small primary', onclick: () => resolveField(name, true) }, 'Accept', kbd('Tab'))));
}

function build(root) {
  const fieldsBox = h('div', { class: 'ed-fields' });
  const tags = h('input', {
    class: 'ed-tags', type: 'text', spellcheck: 'false', placeholder: 'Tags, separated by spaces',
    oninput: scheduleSave, onfocus: () => { ed.focused = '#tags'; }, onblur: () => { ed.focused = null; },
  });
  const typeSel = h('select', { class: 'ed-select', 'aria-label': 'Note type', onchange: (e) => edPickType(e.target.value) });
  const deckSel = h('select', { class: 'ed-select', 'aria-label': 'Deck', onchange: (e) => changeChoice('deck', e.target.value) });
  const frame = h('iframe', { title: 'Card preview', sandbox: 'allow-scripts', src: `${state.base}/card.html` });
  const panel = h('aside', { class: 'ed-panel' });
  const parts = {
    fieldsBox, tags, typeSel, deckSel, frame, panel,
    tagsSuggest: h('div'),
    dup: h('div', { class: 'ed-dup', hidden: true }),
    cardTabs: h('div', { class: 'ed-tabs' }),
    previewNote: h('div', { class: 'ed-note' }),
    addBtn: h('button', { class: 'btn primary', onclick: addNote }),
    status: h('span', { class: 'ed-status' }),
    panelToggle: h('button', { class: 'ghost', onclick: togglePanel }),
  };
  const editor = h('section', { class: 'ed-main' },
    h('div', { class: 'toolbar' },
      h('div', { class: 'title' }, 'Add'),
      h('label', { class: 'ed-label' }, 'Type', typeSel),
      h('label', { class: 'ed-label' }, 'Deck', deckSel),
      h('div', { class: 'grow' }),
      parts.status,
      parts.panelToggle),
    h('div', { class: 'ed-body' },
      h('div', { class: 'ed-col' },
        fieldsBox,
        h('div', { class: 'ed-field' }, h('div', { class: 'ed-name' }, 'Tags'), tags, parts.tagsSuggest),
        parts.dup),
      h('div', { class: 'ed-preview' },
        h('div', { class: 'ed-preview-head' }, h('div', { class: 'ed-name grow' }, 'Preview'), parts.cardTabs),
        h('div', { class: 'ed-card' }, frame),
        parts.previewNote)),
    h('div', { class: 'ed-actions' },
      h('span', { class: 'ed-keys' }, kbd('Ctrl'), ' ', kbd('B'), ' bold · ', kbd('Ctrl'), ' ', kbd('Shift'), ' ', kbd('C'), ' cloze · ', kbd('Ctrl'), ' ', kbd('P'), ' flip preview'),
      h('div', { class: 'grow' }),
      h('button', { class: 'btn', onclick: clearNote }, 'Clear'),
      parts.addBtn));
  root.replaceChildren(editor, panel);
  return parts;
}

// ---------- image occlusion ----------
// For image occlusion note types, the first two fields (Occlusion, Image)
// are edited with the mask editor (occlusion.js). Hidden .ed-input holders
// keep their values, so currentDraft() and saving work as for any field.
function edOcclusionBlock(occField, imgField) {
  const occ = h('div', { class: 'ed-input', hidden: true, 'data-field': occField.name });
  const img = h('div', { class: 'ed-input', hidden: true, 'data-field': imgField.name });
  cleanInto(occ, occField.value);
  cleanInto(img, imgField.value);
  const host = h('div', { class: 'ed-io' });
  const imageSrc = () => img.querySelector('img')?.getAttribute('src') || '';
  const io = window.openOcclusionEditor(host, {
    imageSrc: imageSrc(),
    occlusionText: fieldHtml(occ),
    onChange: (text) => { cleanInto(occ, text); scheduleSave(); },
    onImage: (name) => {
      cleanInto(img, `<img src="${name.replaceAll('"', '&quot;')}">`);
      io.setImage(imageSrc());
      scheduleSave();
    },
  });
  // Re-read the holders when values change elsewhere (added, cleared,
  // accepted suggestion).
  ed.io = {
    sync() {
      if (io.lastImage !== imageSrc()) { io.lastImage = imageSrc(); io.setImage(imageSrc()); }
      const text = fieldHtml(occ);
      if (io.lastText !== text) { io.lastText = text; io.setOcclusionText(text); }
    },
  };
  io.lastImage = imageSrc();
  io.lastText = fieldHtml(occ);
  return [
    h('div', { class: 'ed-field', 'data-field': occField.name },
      h('div', { class: 'ed-name' }, 'Image and masks',
        h('span', { class: 'ed-hint' }, 'each mask, or group of masks, is one card')),
      host, occ, h('div', { class: 'ed-slot' })),
    h('div', { class: 'ed-field', 'data-field': imgField.name, hidden: true }, img, h('div', { class: 'ed-slot' })),
  ];
}

/// The note type picker: "#io" adds Anki's image occlusion type first.
async function edPickType(value) {
  if (value === '#io') {
    value = await call('occlusion_note_type');
    ed.choices = await call('editor_choices');
  }
  changeChoice('note_type', value);
}

function buildFields() {
  const b = ed.built;
  ed.io = null;
  const io = ed.view.occlusion && ed.view.fields.length >= 2 && window.openOcclusionEditor;
  const fields = io ? ed.view.fields.slice(2) : ed.view.fields;
  b.fieldsBox.replaceChildren(...(io ? edOcclusionBlock(ed.view.fields[0], ed.view.fields[1]) : []), ...fields.map((f) => {
    const input = h('div', {
      class: 'ed-input', contenteditable: 'true', spellcheck: 'true', 'data-field': f.name,
      role: 'textbox', 'aria-multiline': 'true', 'aria-label': f.name,
      oninput: scheduleSave,
      onfocus: () => { ed.focused = f.name; },
      onblur: () => { ed.focused = null; },
      onpaste: (e) => {
        // Paste as plain text: no foreign styles or scripts into the note.
        e.preventDefault();
        document.execCommand('insertText', false, e.clipboardData.getData('text/plain'));
      },
    });
    cleanInto(input, f.value);
    return h('div', { class: 'ed-field', 'data-field': f.name },
      h('div', { class: 'ed-name' }, f.name, f.sticky ? h('span', { class: 'ed-hint' }, 'sticky') : null,
        f.description ? h('span', { class: 'ed-hint' }, f.description) : null),
      input,
      h('div', { class: 'ed-slot' }));
  }));
  ed.builtFor = ed.view.draft.note_type;
}

function renderAdd(opts = {}) {
  const root = document.getElementById('screen-add');
  if (state.screen !== 'add') return;
  if (!ed.view) {
    ed.built = null;
    root.replaceChildren(h('div', { class: 'ed-main' }, h('div', { class: 'empty' },
      h('h2', {}, 'Nothing to add to yet'),
      h('div', {}, 'Import an Anki package first: its decks and note types are what new notes use.'),
      h('button', { class: 'btn primary', onclick: importPackage }, 'Import a deck', kbd('I')))));
    return;
  }
  if (!ed.built || !root.contains(ed.built.fieldsBox)) {
    ed.built = build(root);
    ed.frameReady = false;
    ed.builtFor = '';
  }
  const b = ed.built;
  const v = ed.view;
  if (ed.builtFor !== v.draft.note_type) {
    buildFields();
  } else if (!opts.keepInputs) {
    // Values changed elsewhere (accepted suggestion, Auto mode, add):
    // update fields, leaving the one being typed in alone.
    for (const f of v.fields) {
      const el = b.fieldsBox.querySelector(`.ed-input[data-field="${CSS.escape(f.name)}"]`);
      if (!el || (opts.keepFocused && ed.focused === f.name)) continue;
      if (fieldHtml(el) !== f.value) cleanInto(el, f.value);
    }
  }
  if (!opts.keepInputs && !(opts.keepFocused && ed.focused === '#tags')) b.tags.value = v.draft.tags.join(' ');

  // Choosers
  const opt = (value, label, selected) => h('option', { value, selected }, label);
  b.typeSel.replaceChildren(...ed.choices.note_types.map((t) => opt(t.name, t.name, t.name === v.draft.note_type)),
    ...(ed.choices.note_types.some((t) => t.occlusion) ? [] : [opt('#io', 'Image Occlusion (add)', false)]));
  ed.io?.sync();
  b.deckSel.replaceChildren(...ed.choices.decks.map((d) => opt(d, d.replaceAll('::', ' / '), d === v.draft.deck)));

  // Suggestions under their fields
  for (const f of v.fields) {
    const slot = b.fieldsBox.querySelector(`.ed-field[data-field="${CSS.escape(f.name)}"] .ed-slot`);
    const s = suggestionFor(f.name);
    slot.closest('.ed-field').classList.toggle('suggested', !!s);
    slot.replaceChildren(s ? suggestionBox(f.name, f.value, s.fields[f.name], s) : '');
  }
  const ts = suggestionFor('#tags');
  b.tagsSuggest.replaceChildren(ts ? suggestionBox('#tags', v.draft.tags.join(' '), ts.tags, ts) : '');
  b.tags.closest('.ed-field').classList.toggle('suggested', !!ts);

  b.dup.hidden = !v.duplicates;
  b.dup.textContent = v.duplicates
    ? `A ${v.draft.note_type} note with the same ${v.fields[0]?.name || 'first field'} already exists.`
    : '';
  b.addBtn.replaceChildren(v.draft.editing ? 'Save' : (v.cards > 1 ? `Add ${v.cards} cards` : 'Add'), kbd('Ctrl Enter'));
  b.addBtn.disabled = !v.cards;
  const n = v.suggestions.length;
  b.status.textContent = n ? `${n === 1 ? v.suggestions[0].who : n + ' agents'} suggested changes` : (state.pair?.ready ? `${state.pair.agent} can see this note` : 'Draft saved');
  b.panelToggle.replaceChildren(ed.panelOpen ? 'Hide agent' : 'Show agent', kbd('Ctrl J'));
  b.panel.hidden = !ed.panelOpen;
  renderAddPanel();
  edUpdatePreview();
}

// ---------- preview ----------
let previewSeq = 0;

async function edUpdatePreview() {
  const b = ed.built;
  if (!b) return;
  const seq = ++previewSeq;
  const cards = await call('editor_preview', { suggested: true });
  if (seq !== previewSeq || !ed.built) return;
  ed.card = Math.min(ed.card, Math.max(0, cards.length - 1));
  b.cardTabs.replaceChildren(
    ...cards.map((c, i) => h('button', {
      class: 'chip' + (i === ed.card ? ' on' : ''), onclick: () => { ed.card = i; edUpdatePreview(); },
    }, ed.view.cloze ? `c${i + 1}` : `Card ${i + 1}`)),
    cards.length ? h('button', {
      class: 'chip', onclick: () => { ed.back = !ed.back; edUpdatePreview(); },
    }, ed.back ? 'Back' : 'Front') : '');
  b.previewNote.replaceChildren(
    cards.length
      ? (ed.view.suggestions.length ? 'Shows suggestions as if accepted. ' : '')
      : 'Fill in the fields to see the card.',
    '');
  ed.lastPreview = cards[ed.card] || null;
  edSendPreview();
}

function edSendPreview() {
  const b = ed.built;
  if (!b || !ed.frameReady) return;
  const c = ed.lastPreview;
  // An empty card still gets the theme, so the frame isn't left white.
  b.frame.contentWindow.postMessage({
    type: 'show', css: c ? c.css : '', html: c ? (ed.back ? c.answer : c.question) : '', ord: c ? c.ord : 1,
    nexti: c ? c.nexti_style : true, dark: isDark(), vars: cardVars(),
  }, '*');
}

window.addEventListener('message', (e) => {
  if (!ed.built || e.source !== ed.built.frame.contentWindow || !e.data) return;
  if (e.data.type === 'ready') { ed.frameReady = true; edSendPreview(); }
});

// ---------- agent panel ----------
function togglePanel() {
  ed.panelOpen = !ed.panelOpen;
  localStorage.setItem('nexti.addPanel', ed.panelOpen ? 'open' : 'closed');
  renderAdd({ keepInputs: true });
  if (ed.panelOpen) ed.built?.panel.querySelector('textarea')?.focus();
}

function renderAddPanel() {
  const b = ed.built;
  if (!b || !ed.panelOpen) return;
  const p = state.pair || { active: false, entries: [] };
  const panel = b.panel;
  let head = panel.querySelector('.ed-panel-head');
  if (!head) {
    head = h('div', { class: 'ed-panel-head' });
    const chat = h('div', { class: 'chat ed-chat' });
    const ta = h('textarea', {
      rows: 1, placeholder: 'Ask about this note…',
      oninput: (e) => { e.target.style.height = 'auto'; e.target.style.height = e.target.scrollHeight + 'px'; },
      onkeydown: (e) => {
        if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); sendFromPanel(); }
      },
    });
    const quick = h('div', { class: 'ed-quick' });
    const composer = h('div', { class: 'composer' }, ta, h('button', { class: 'btn primary', onclick: () => sendFromPanel() }, 'Send'));
    panel.replaceChildren(head, chat, quick, composer);
  }
  const chat = panel.querySelector('.ed-chat');
  const ta = panel.querySelector('textarea');
  const quick = panel.querySelector('.ed-quick');
  const ready = p.active && p.ready;
  head.replaceChildren(
    h('span', { class: 'dot' + (ready ? ' on' : '') }),
    h('b', { class: 'grow' }, p.active ? p.agent : 'Agent'),
    p.busy ? h('button', { class: 'btn small', onclick: () => call('pair_cancel') }, 'Stop') : '');
  if (!p.active && !p.entries.length) {
    chat.replaceChildren(h('div', { class: 'ed-intro' },
      h('p', {}, 'Pair with your own agent and it can see this note as you write it. ' +
        'Its edits appear on the fields for you to accept.'),
      ...state.agents.map((a, i) => h('button', {
        class: i === 0 ? 'btn primary' : 'btn', onclick: () => call('pair_start', { index: i }),
      }, `Pair with ${a.name}`))));
  } else {
    const atBottom = chat.scrollHeight - chat.scrollTop - chat.clientHeight < 40;
    chat.replaceChildren(...p.entries.map(entryView), p.permission ? permissionView(p.permission) : '');
    if (atBottom) chat.scrollTop = chat.scrollHeight;
  }
  quick.replaceChildren(...(ready ? QUICK_ACTIONS : []).map(([label, prompt]) => h('button', {
    class: 'chip', disabled: p.busy, onclick: () => sendFromPanel(prompt),
  }, label)));
  ta.disabled = !ready;
  panel.querySelector('.composer .btn').disabled = !ready || p.busy;
}

async function sendFromPanel(preset) {
  const ta = ed.built?.panel.querySelector('textarea');
  const text = (preset || ta?.value || '').trim();
  if (!text || !state.pair?.ready || state.pair.busy) return;
  if (!preset) { ta.value = ''; ta.style.height = 'auto'; }
  if (ed.saveTimer) await saveNow();
  call('pair_send', { text, context: AGENT_CONTEXT });
}

// ---------- keys ----------
function insertCloze(sameNumber) {
  const el = document.activeElement;
  if (!el || !el.classList.contains('ed-input')) return;
  const all = ed.built.fieldsBox.innerText.match(/\{\{c(\d+)::/g) || [];
  const max = all.reduce((m, s) => Math.max(m, Number(s.slice(3, -2))), 0);
  const n = sameNumber ? Math.max(1, max) : max + 1;
  const sel = window.getSelection().toString();
  document.execCommand('insertText', false, `{{c${n}::${sel}}}`);
  if (!sel) {
    // Put the caret inside the braces, ready to type the answer.
    const s = window.getSelection();
    s.modify('move', 'backward', 'character');
    s.modify('move', 'backward', 'character');
  }
  if (!ed.view.cloze) {
    // Clozes only work in a cloze note type: switch, carrying fields over,
    // and put the caret back where it was.
    const cloze = ed.choices.note_types.find((t) => t.cloze);
    if (cloze) {
      const index = [...ed.built.fieldsBox.querySelectorAll('.ed-input')].indexOf(el);
      changeChoice('note_type', cloze.name).then(() => {
        notify(`Switched to ${cloze.name} for the cloze`);
        const target = ed.built.fieldsBox.querySelectorAll('.ed-input')[index];
        if (target) caretAfter(target, `{{c${n}::${sel}`);
      });
      return;
    }
  }
  scheduleSave();
}

/// Focus an editor and put the caret just after some text in it.
function caretAfter(el, text) {
  el.focus();
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const at = node.textContent.lastIndexOf(text);
    if (at >= 0) {
      const r = document.createRange();
      r.setStart(node, at + text.length);
      r.collapse(true);
      const s = window.getSelection();
      s.removeAllRanges();
      s.addRange(r);
      return;
    }
  }
}

function focusFirstEmpty() {
  const inputs = [...(ed.built?.fieldsBox.querySelectorAll('.ed-input') || [])];
  (inputs.find((el) => !el.textContent.trim()) || inputs[0])?.focus();
}

/// Keys on the Add screen; returns true when handled.
function editorKey(e) {
  const ctrl = e.ctrlKey || e.metaKey;
  const key = e.key;
  if (ctrl && key === 'Enter') { e.preventDefault(); addNote(); return true; }
  if (ctrl && (key === 'j' || key === 'J')) {
    e.preventDefault();
    if (!ed.panelOpen) togglePanel();
    else ed.built?.panel.querySelector('textarea')?.focus();
    return true;
  }
  if (ctrl && e.shiftKey && (key === 'C' || key === 'c')) { e.preventDefault(); insertCloze(e.altKey); return true; }
  if (ctrl && (key === 'p' || key === 'P')) { e.preventDefault(); ed.back = !ed.back; edUpdatePreview(); return true; }
  const inPanel = e.target?.closest && e.target.closest('.ed-panel');
  if (inPanel) {
    if (key === 'Escape') {
      if (state.pair?.busy) call('pair_cancel');
      else focusFirstEmpty();
      return true;
    }
    return false;
  }
  const focused = ed.focused;
  if (key === 'Tab' && !e.shiftKey && focused && suggestionFor(focused)) {
    e.preventDefault(); resolveField(focused, true); return true;
  }
  if (key === 'Escape') {
    if (focused && suggestionFor(focused)) resolveField(focused, false);
    else if (ed.view?.suggestions.length) resolveAll(false);
    else { if (ed.saveTimer) saveNow(); go('decks'); }
    return true;
  }
  return false;
}
