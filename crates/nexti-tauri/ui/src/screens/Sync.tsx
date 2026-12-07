// Sync with a Nexti server.
import type { FormEvent } from 'react';
import { disconnectSync, runSync, syncNow } from '../actions/sync';
import { useStore } from '../store';
import { ago } from '../util';

export function Sync() {
  const { status: st, busy, error } = useStore((s) => s.sync);
  const connect = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = e.currentTarget.elements;
    const v = (n: string) => (f.namedItem(n) as HTMLInputElement).value;
    runSync('sync_connect', { server: v('server'), username: v('username'), password: v('password') });
  };
  return <>
    <div className="toolbar"><div className="title">Sync</div></div>
    <div className="tokens">
      {!st ? <>
        <div className="muted">This collection is on this computer only. Connect it to a Nexti server to use it on your other devices and with remote agents.</div>
        <form className="token-form sync-form" onSubmit={connect}>
          <label className="wide">Server address<input type="text" name="server" placeholder="https://nexti.example.com" required /></label>
          <label>User name (leave empty on a single-user server)<input type="text" name="username" autoComplete="username" /></label>
          <label>Password<input type="password" name="password" autoComplete="current-password" required /></label>
          <div className="actions">
            <button className="btn primary" type="submit" disabled={busy}>{busy ? 'Connecting and uploading…' : 'Connect'}</button>
            <span className="muted">The first sync uploads this collection, or merges it with what the server already has.</span>
          </div>
        </form>
      </> : <>
        <div className="sync-card">
          <div className="sync-line"><span className="muted">Server</span><span>{st.server}</span></div>
          <div className="sync-line"><span className="muted">Last sync</span><span>{busy ? 'Syncing…' : ago(st.last_sync_ms)}</span></div>
          <div className="sync-line"><span className="muted">Waiting to send</span><span>{st.pending ? `${st.pending} changes` : 'nothing'}</span></div>
          <div className="actions">
            <button className="btn primary" disabled={busy} onClick={() => syncNow()}>{busy ? 'Syncing…' : 'Sync now'}</button>
            <button className="btn" disabled={busy} onClick={disconnectSync}>Disconnect</button>
          </div>
        </div>
        <div className="muted">Nexti syncs when it starts and every few minutes. If two devices change the same thing, the later change wins; the other stays in History.</div>
      </>}
      {error ? <div className="sync-error">{error}</div> : <div />}
    </div>
  </>;
}
