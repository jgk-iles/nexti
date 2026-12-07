// API tokens for scripts and remote agents (nexti-server).
import type { FormEvent } from 'react';
import { createToken, revokeToken } from '../actions/app';
import { useStore } from '../store';

export function Tokens() {
  const tokens = useStore((s) => s.tokens);
  const secret = useStore((s) => s.newSecret);
  const submit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget;
    const scopes = [...f.querySelectorAll<HTMLInputElement>('input[name=scope]:checked')].map((i) => i.value);
    createToken({
      name: (f.elements.namedItem('name') as HTMLInputElement).value,
      scopes,
      decks: (f.elements.namedItem('decks') as HTMLInputElement).value,
      auto: (f.elements.namedItem('auto') as HTMLInputElement).checked,
    }).then((ok) => { if (ok) f.reset(); });
  };
  const check = (v: string, on: boolean) => (
    <label key={v}><input type="checkbox" name="scope" value={v} defaultChecked={on} />{v}</label>
  );
  return <>
    <div className="toolbar"><div className="title">API tokens</div></div>
    <div className="tokens">
      <div className="muted">Tokens let scripts and remote agents use the Nexti API (nexti-server). Their changes arrive as proposals unless you let them apply without review.</div>
      <form className="token-form" onSubmit={submit}>
        <label>Name<input type="text" name="name" placeholder="e.g. My script" /></label>
        <label>Limit to decks (optional, comma-separated)<input type="text" name="decks" placeholder="All decks" /></label>
        <div className="checks">{check('read', true)}{check('add', false)}{check('edit', false)}{check('review', false)}</div>
        <div className="checks"><label><input type="checkbox" name="auto" />Apply its changes without review</label></div>
        <div className="actions"><button className="btn primary" type="submit">Create token</button></div>
      </form>
      {secret
        ? <div>
          <div className="muted">Copy this token now. It is not shown again.</div>
          <div className="secret">{secret}</div>
        </div>
        : <div />}
      {tokens.length
        ? tokens.map((t) => (
          <div key={t.id} className="trow">
            <div className="muted">{t.id}</div>
            <div>{t.name}</div>
            <div className="muted">{`${t.scopes.join(', ')} · ${t.decks.length ? t.decks.join(', ') : 'all decks'}${t.auto ? ' · no review' : ''}`}</div>
            <button className="btn" onClick={() => revokeToken(t.id)}>Revoke</button>
          </div>
        ))
        : <div className="muted">No tokens yet.</div>}
    </div>
  </>;
}
