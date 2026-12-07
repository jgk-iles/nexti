// Agents: add agents to pair with, from the ACP Registry or a command line.
// The work is in Rust (src/agents.rs, nexti-acp's registry module).
import { getState, setState, update } from '../store';
import { call, invoke, notify } from '../tauri';
import type { AgentChoice, AgentSpec, RegistryView, RememberedView } from '../types';

export async function loadAgents(): Promise<void> {
  const saved = await invoke<AgentSpec[]>('agents_saved').catch(() => []);
  const permissions = await invoke<RememberedView[]>('agent_permissions').catch(() => []);
  update('agentsScreen', { saved, permissions });
  const a = getState().agentsScreen;
  if (a.registry || a.loading) return;
  update('agentsScreen', { loading: true });
  try {
    const r = await invoke<RegistryView>('agents_registry');
    update('agentsScreen', { registry: r.agents, added: r.added, error: null });
  } catch (e) {
    update('agentsScreen', { error: String(e) });
  } finally {
    update('agentsScreen', { loading: false });
  }
}

async function afterAgentChange(message: string): Promise<void> {
  notify(message);
  const saved = await invoke<AgentSpec[]>('agents_saved').catch(() => []);
  const a = getState().agentsScreen;
  const added = [...new Set([...saved.map((s) => s.name), ...a.added.filter((n) => !a.registry?.some((r) => r.name === n))])];
  update('agentsScreen', { saved, added });
  setState({ agents: await call<AgentChoice[]>('pair_agents') });
}

export async function addAgent(spec: AgentSpec): Promise<void> {
  try { await call('agent_add', { spec }); } catch { return; }
  await afterAgentChange(`${spec.name} added: pick it on Pair with agent`);
}

export async function addCustomAgent(name: string, command: string): Promise<boolean> {
  try { await call('agent_add_custom', { name, command }); } catch { return false; }
  await afterAgentChange(`${name} added`);
  return true;
}

export async function removeAgent(name: string): Promise<void> {
  try { await call('agent_remove', { name }); } catch { return; }
  await afterAgentChange(`${name} removed`);
}

export async function forgetPermissions(agent: string): Promise<void> {
  await invoke('agent_forget_permissions', { name: agent });
  update('agentsScreen', { permissions: await invoke<RememberedView[]>('agent_permissions').catch(() => []) });
  notify(`${agent} will ask again before acting`);
}
