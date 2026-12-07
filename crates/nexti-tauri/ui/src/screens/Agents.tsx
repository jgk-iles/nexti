// Agents: add agents to pair with, from the ACP Registry or a command line.
import type { FormEvent } from 'react';
import { go } from '../actions/app';
import { addAgent, addCustomAgent, forgetPermissions, removeAgent } from '../actions/agents';
import { update, useStore } from '../store';

const HOW: Record<string, string> = { npx: 'needs Node.js (npx)', uvx: 'needs uv (uvx)', binary: 'download not supported yet' };

export function Agents() {
  const a = useStore((s) => s.agentsScreen);
  const addCustom = async (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget;
    const v = (n: string) => (f.elements.namedItem(n) as HTMLInputElement).value;
    if (await addCustomAgent(v('name'), v('command'))) f.reset();
  };
  const perms = a.permissions.filter((p) => p.answers.length);
  const filter = a.filter.toLowerCase();
  const listed = (a.registry || []).filter((r) => !filter || `${r.name} ${r.description}`.toLowerCase().includes(filter));
  return <>
    <div className="toolbar">
      <div className="title">Agents</div><div className="grow" />
      <button className="btn" onClick={() => go('pair')}>Back to pairing</button>
    </div>
    <div className="tokens">
      <div className="muted">Agents run on this computer and pair with Nexti over ACP. Whatever they change arrives as a proposal for you to accept.</div>
      <h3>Added on this computer</h3>
      {a.saved.length
        ? a.saved.map((s) => (
          <div key={s.name} className="trow agent-row">
            <div><b>{s.name}</b></div>
            <div className="muted mono">{[s.command, ...s.args].join(' ')}</div>
            <button className="btn" onClick={() => removeAgent(s.name)}>Remove</button>
          </div>
        ))
        : <div className="muted">None yet. Claude and Gemini are always offered.</div>}
      <form className="token-form" onSubmit={addCustom}>
        <label>Name<input type="text" name="name" placeholder="e.g. My agent" /></label>
        <label>Command that starts it in ACP mode<input type="text" name="command" placeholder="e.g. my-agent --acp" /></label>
        <div className="actions"><button className="btn" type="submit">Add custom agent</button></div>
      </form>
      {perms.length ? <>
        <h3>Remembered answers</h3>
        {perms.map((p) => (
          <div key={p.agent} className="trow agent-row">
            <div><b>{p.agent}</b></div>
            <div className="muted">{p.answers.map(([k, v]) => `${v === 'allow' ? 'Always allow' : 'Always refuse'}: ${k}`).join(' · ')}</div>
            <button className="btn" onClick={() => forgetPermissions(p.agent)}>Ask again</button>
          </div>
        ))}
      </> : null}
      <h3>From the ACP Registry</h3>
      <input className="bsearch" type="search" placeholder="Filter agents" value={a.filter}
        onChange={(e) => update('agentsScreen', { filter: e.target.value })} />
      {a.loading
        ? <div className="muted">Loading the ACP Registry…</div>
        : a.error
          ? <div className="muted">{`Couldn't load the ACP Registry: ${a.error}`}</div>
          : listed.map((r) => (
            <div key={r.name} className="trow agent-row">
              <div><b>{r.name}</b><div className="muted">{`v${r.version} · ${HOW[r.runs_with]}`}</div></div>
              <div className="muted">{r.description}</div>
              {a.added.includes(r.name)
                ? <span className="muted">Added</span>
                : <button className="btn" disabled={!r.spec} onClick={() => r.spec && addAgent(r.spec)}>Add</button>}
            </div>
          ))}
    </div>
  </>;
}
