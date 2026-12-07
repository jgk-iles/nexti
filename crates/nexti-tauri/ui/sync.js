// Sync screen: connect this collection to a Nexti server, sync now, see
// when it last synced. The work happens in Rust (src/sync.rs, nexti-sync).
// Shares app.js's globals (state, h, call, notify, refresh, render).
'use strict';

const AUTO_SYNC_MS = 5 * 60 * 1000;
state.sync = { status: null, busy: false, error: null };

async function loadSync() {
  try { state.sync.status = await invoke('sync_status'); } catch (_) { state.sync.status = null; }
  if (state.screen === 'sync') renderSync();
}

function syncSummary(r) {
  const parts = [];
  if (r.pushed) parts.push(`${r.pushed} sent`);
  if (r.pulled) parts.push(`${r.pulled} received`);
  if (r.media_up + r.media_down) parts.push(`${r.media_up + r.media_down} files`);
  return parts.length ? `Synced: ${parts.join(', ')}` : 'Synced: already up to date';
}

async function runSync(command, args = {}, { quiet = false } = {}) {
  if (state.sync.busy) return;
  state.sync.busy = true;
  state.sync.error = null;
  if (state.screen === 'sync') renderSync();
  try {
    const r = await invoke(command, args);
    if (!quiet || r.pulled) notify(syncSummary(r));
    if (r.pulled) await refresh();
  } catch (e) {
    state.sync.error = String(e);
    if (!quiet || state.screen === 'sync') notify(`Sync failed: ${e}`);
  } finally {
    state.sync.busy = false;
    await loadSync();
  }
}

function syncNow(opts) {
  if (!state.sync.status) { go('sync'); return; }
  runSync('sync_now', {}, opts);
}

async function disconnectSync() {
  try { await call('sync_disconnect'); } catch (_) { return; }
  notify('Disconnected. Your collection stays on this computer.');
  await loadSync();
}

function ago(ms) {
  if (!ms) return 'never';
  const s = Math.round((Date.now() - ms) / 1000);
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return new Date(ms).toLocaleString();
}

function renderSync() {
  const root = document.getElementById('screen-sync');
  const st = state.sync.status;
  const busy = state.sync.busy;
  const error = state.sync.error && h('div', { class: 'sync-error' }, state.sync.error);
  let body;
  if (!st) {
    const form = h('form', { class: 'token-form sync-form', onsubmit: (e) => {
      e.preventDefault();
      const f = e.target;
      runSync('sync_connect', {
        server: f.querySelector('[name=server]').value,
        username: f.querySelector('[name=username]').value,
        password: f.querySelector('[name=password]').value,
      });
    } },
      h('label', { class: 'wide' }, 'Server address', h('input', { type: 'text', name: 'server', placeholder: 'https://nexti.example.com', required: true })),
      h('label', {}, 'User name (leave empty on a single-user server)', h('input', { type: 'text', name: 'username', autocomplete: 'username' })),
      h('label', {}, 'Password', h('input', { type: 'password', name: 'password', autocomplete: 'current-password', required: true })),
      h('div', { class: 'actions' },
        h('button', { class: 'btn primary', type: 'submit', disabled: busy }, busy ? 'Connecting and uploading…' : 'Connect'),
        h('span', { class: 'muted' }, 'The first sync uploads this collection, or merges it with what the server already has.')),
    );
    body = [
      h('div', { class: 'muted' }, 'This collection is on this computer only. Connect it to a Nexti server to use it on your other devices and with remote agents.'),
      form,
    ];
  } else {
    body = [
      h('div', { class: 'sync-card' },
        h('div', { class: 'sync-line' }, h('span', { class: 'muted' }, 'Server'), h('span', {}, st.server)),
        h('div', { class: 'sync-line' }, h('span', { class: 'muted' }, 'Last sync'), h('span', {}, busy ? 'Syncing…' : ago(st.last_sync_ms))),
        h('div', { class: 'sync-line' }, h('span', { class: 'muted' }, 'Waiting to send'), h('span', {}, st.pending ? `${st.pending} changes` : 'nothing')),
        h('div', { class: 'actions' },
          h('button', { class: 'btn primary', disabled: busy, onclick: () => syncNow() }, busy ? 'Syncing…' : 'Sync now'),
          h('button', { class: 'btn', disabled: busy, onclick: disconnectSync }, 'Disconnect'))),
      h('div', { class: 'muted' }, 'Nexti syncs when it starts and every few minutes. If two devices change the same thing, the later change wins; the other stays in History.'),
    ];
  }
  root.replaceChildren(
    h('div', { class: 'toolbar' }, h('div', { class: 'title' }, 'Sync')),
    h('div', { class: 'tokens' }, ...body, error || h('div')),
  );
}

// Sync when the app opens and every few minutes, quietly.
(async () => {
  await loadSync();
  if (state.sync.status) syncNow({ quiet: true });
  setInterval(() => { if (state.sync.status) syncNow({ quiet: true }); }, AUTO_SYNC_MS);
})();
