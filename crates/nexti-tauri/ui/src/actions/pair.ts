// Pairing with an agent over ACP: the Rust side runs the session and emits
// `pair` events with the whole chat; this only sends what you type.
import { getState } from '../store';
import { call } from '../tauri';

export const startPair = (index: number) => call('pair_start', { index });
export const stopPair = () => call('pair_stop');
export const cancelPair = () => call('pair_cancel');
export const answerPermission = (option: string | null) => call('pair_answer', { option });

/** Send a message; false when the agent can't take one now. */
export function sendToAgent(text: string, context?: string): boolean {
  const p = getState().pair;
  const t = text.trim();
  if (!t || !p?.ready || p.busy) return false;
  call('pair_send', context ? { text: t, context } : { text: t });
  return true;
}
