// Sync: connect this collection to a Nexti server, sync now, see when it
// last synced. The work happens in Rust (src/sync.rs, nexti-sync).
import { getState, update } from '../store';
import { call, invoke, notify } from '../tauri';
import type { SyncReport, SyncStatus } from '../types';
import { go, refresh } from './app';

export const AUTO_SYNC_MS = 5 * 60 * 1000;

export async function loadSync(): Promise<void> {
  let status: SyncStatus | null = null;
  try { status = await invoke<SyncStatus | null>('sync_status'); } catch { status = null; }
  update('sync', { status });
}

export function syncSummary(r: SyncReport): string {
  const parts: string[] = [];
  if (r.pushed) parts.push(`${r.pushed} sent`);
  if (r.pulled) parts.push(`${r.pulled} received`);
  if (r.media_up + r.media_down) parts.push(`${r.media_up + r.media_down} files`);
  return parts.length ? `Synced: ${parts.join(', ')}` : 'Synced: already up to date';
}

export async function runSync(command: string, args: Record<string, unknown> = {}, { quiet = false } = {}): Promise<void> {
  if (getState().sync.busy) return;
  update('sync', { busy: true, error: null });
  try {
    const r = await invoke<SyncReport>(command, args);
    if (!quiet || r.pulled) notify(syncSummary(r));
    if (r.pulled) await refresh();
  } catch (e) {
    update('sync', { error: String(e) });
    if (!quiet || getState().screen === 'sync') notify(`Sync failed: ${e}`);
  } finally {
    update('sync', { busy: false });
    await loadSync();
  }
}

export function syncNow(opts?: { quiet?: boolean }): void {
  if (!getState().sync.status) { go('sync'); return; }
  runSync('sync_now', {}, opts);
}

export async function disconnectSync(): Promise<void> {
  try { await call('sync_disconnect'); } catch { return; }
  notify('Disconnected. Your collection stays on this computer.');
  await loadSync();
}

/** Sync when the app opens and every few minutes, quietly. */
export async function startAutoSync(): Promise<void> {
  await loadSync();
  if (getState().sync.status) syncNow({ quiet: true });
  setInterval(() => { if (getState().sync.status) syncNow({ quiet: true }); }, AUTO_SYNC_MS);
}
