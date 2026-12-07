// Agents: add agents to pair with, from the ACP Registry or a command line.
// The work is in Rust (src/agents.rs, nexti-acp's registry module).
// Shares app.js's globals (state, h, call, notify, go).
'use strict';

state.agentsScreen = { registry: null, added: [], saved: [], permissions: [], loading: false, error: null, filter: '' };

async function loadAgents() {
  const a = state.agentsScreen;
  a.saved = await invoke('agents_saved').catch(() => []);
  a.permissions = await invoke('agent_permissions').catch(() => []);
  if (state.screen === 'agents') renderAgents();
  if (a.registry || a.loading) return;
  a.loading = true;
  try {
    const r = await invoke('agents_registry');
    a.registry = r.agents;
    a.added = r.added;
    a.error = null;
  } catch (e) {
    a.error = String(e);
  } finally {
    a.loading = false;
    if (state.screen === 'agents') renderAgents();
  }
}

async function afterAgentChange(message) {
  notify(message);
  const a = state.agentsScreen;
  a.saved = await invoke('agents_saved').catch(() => []);
  a.added = [...new Set([...a.saved.map((s) => s.name), ...a.added.filter((n) => !a.registry?.some((r) => r.name === n))])];
  state.agents = await call('pair_agents');
  renderAgents();
}

async function addAgent(spec) {
  try { await call('agent_add', { spec }); } catch (_) { return; }
  await afterAgentChange(`${spec.name} added: pick it on Pair with agent`);
}

async function removeAgent(name) {
  try { await call('agent_remove', { name }); } catch (_) { return; }
  await afterAgentChange(`${name} removed`);
}

async function forgetPermissions(agent) {
  await invoke('agent_forget_permissions', { name: agent });
  state.agentsScreen.permissions = await invoke('agent_permissions').catch(() => []);
  notify(`${agent} will ask again before acting`);
  renderAgents();
}

function renderAgents() {
  const root = document.getElementById('screen-agents');
  const a = state.agentsScreen;
  const perms = a.permissions.filter((p) => p.answers.length).map((p) => h('div', { class: 'trow agent-row' },
    h('div', {}, h('b', {}, p.agent)),
    h('div', { class: 'muted' }, p.answers.map(([k, v]) => `${v === 'allow' ? 'Always allow' : 'Always refuse'}: ${k}`).join(' · ')),
    h('button', { class: 'btn', onclick: () => forgetPermissions(p.agent) }, 'Ask again')));
  const yours = a.saved.map((s) => h('div', { class: 'trow agent-row' },
    h('div', {}, h('b', {}, s.name)),
    h('div', { class: 'muted mono' }, [s.command, ...s.args].join(' ')),
    h('button', { class: 'btn', onclick: () => removeAgent(s.name) }, 'Remove')));
  const custom = h('form', { class: 'token-form', onsubmit: async (e) => {
    e.preventDefault();
    const f = e.target;
    const name = f.querySelector('[name=name]').value;
    try { await call('agent_add_custom', { name, command: f.querySelector('[name=command]').value }); } catch (_) { return; }
    f.reset();
    await afterAgentChange(`${name} added`);
  } },
    h('label', {}, 'Name', h('input', { type: 'text', name: 'name', placeholder: 'e.g. My agent' })),
    h('label', {}, 'Command that starts it in ACP mode', h('input', { type: 'text', name: 'command', placeholder: 'e.g. my-agent --acp' })),
    h('div', { class: 'actions' }, h('button', { class: 'btn', type: 'submit' }, 'Add custom agent')));
  const filter = a.filter.toLowerCase();
  const listed = (a.registry || []).filter((r) => !filter || `${r.name} ${r.description}`.toLowerCase().includes(filter));
  const reg = a.loading
    ? [h('div', { class: 'muted' }, 'Loading the ACP Registry…')]
    : a.error
      ? [h('div', { class: 'muted' }, `Couldn't load the ACP Registry: ${a.error}`)]
      : listed.map((r) => {
        const added = a.added.includes(r.name);
        const how = { npx: 'needs Node.js (npx)', uvx: 'needs uv (uvx)', binary: 'download not supported yet' }[r.runs_with];
        return h('div', { class: 'trow agent-row' },
          h('div', {}, h('b', {}, r.name), h('div', { class: 'muted' }, `v${r.version} · ${how}`)),
          h('div', { class: 'muted' }, r.description),
          added
            ? h('span', { class: 'muted' }, 'Added')
            : h('button', { class: 'btn', disabled: !r.spec, onclick: () => addAgent(r.spec) }, 'Add'));
      });
  const search = h('input', { class: 'bsearch', type: 'search', placeholder: 'Filter agents', value: a.filter });
  search.addEventListener('input', () => {
    a.filter = search.value;
    renderAgents();
    const el = document.querySelector('#screen-agents .bsearch');
    el.focus();
    el.setSelectionRange(el.value.length, el.value.length);
  });
  root.replaceChildren(
    h('div', { class: 'toolbar' }, h('div', { class: 'title' }, 'Agents'), h('div', { class: 'grow' }),
      h('button', { class: 'btn', onclick: () => go('pair') }, 'Back to pairing')),
    h('div', { class: 'tokens' },
      h('div', { class: 'muted' }, 'Agents run on this computer and pair with Nexti over ACP. Whatever they change arrives as a proposal for you to accept.'),
      h('h3', {}, 'Added on this computer'),
      ...(yours.length ? yours : [h('div', { class: 'muted' }, 'None yet. Claude and Gemini are always offered.')]),
      custom,
      ...(perms.length ? [h('h3', {}, 'Remembered answers'), ...perms] : []),
      h('h3', {}, 'From the ACP Registry'),
      search,
      ...reg),
  );
}
