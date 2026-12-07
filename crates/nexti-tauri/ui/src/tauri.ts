// Calls into Rust. Errors show in the hints bar and are rethrown, like the
// old app's call().
import { invoke } from '@tauri-apps/api/core';
import { setState } from './store';

export { invoke };
export { listen } from '@tauri-apps/api/event';

export function notify(text: string | null): void {
  setState({ notice: text });
}

export async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (e) {
    notify(String(e));
    throw e;
  }
}
