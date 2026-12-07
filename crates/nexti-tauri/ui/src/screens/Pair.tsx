// Pair with an agent: pick one, then chat. Agent replies are rendered from
// markdown in Rust.
import { go } from '../actions/app';
import { sendToAgent, startPair, stopPair } from '../actions/pair';
import { ChatLog, Composer } from '../components/Chat';
import { useStore } from '../store';

export function Pair() {
  const p = useStore((s) => s.pair) || { active: false, ready: false, busy: false, agent: '', entries: [], permission: null };
  const agents = useStore((s) => s.agents);
  const toolbar = (
    <div className="toolbar">
      <div className="title">{p.active ? `Pairing with ${p.agent}` : 'Pair with an agent'}</div>
      <div className="grow" />
      {p.active ? <button className="btn" onClick={() => stopPair()}>Stop agent</button> : null}
    </div>
  );
  if (!p.active && !p.entries.length) {
    return <>
      {toolbar}
      <div className="agents">
        <p className="intro">Your own agent runs on this computer and talks to Nexti over ACP. It can read your decks and propose cards; nothing changes until you accept.</p>
        {agents.map((a, i) => (
          <div key={a.name} className="choice">
            <button className={i === 0 ? 'btn primary' : 'btn'} onClick={() => startPair(i)}>{`Pair with ${a.name}`}</button>
            <span className="detail">{a.detail}</span>
          </div>
        ))}
        <div className="choice"><button className="btn" onClick={() => go('agents')}>Find more agents…</button></div>
      </div>
    </>;
  }
  return <>
    {toolbar}
    <ChatLog pair={p} />
    <Composer placeholder="Ask for cards on any topic…" autoFocus
      disabled={!p.active || !p.ready} sendDisabled={!p.active || !p.ready || p.busy}
      onSend={(text) => sendToAgent(text)} />
  </>;
}
