// The window's size class, kept in the store so screens and actions can
// ask whether there is room for side panels. CSS uses the same breakpoints
// (styles/responsive.css); keep them in step.
import { getState, setState, type Layout } from '../store';

export const COMPACT_MAX = 639;
export const MEDIUM_MAX = 1023;
/** The Add screen's agent panel sits beside the form from this width. */
export const DOCK_MIN = 1200;

export function layoutFor(width: number): Layout {
  if (width <= COMPACT_MAX) return 'compact';
  if (width <= MEDIUM_MAX) return 'medium';
  return 'expanded';
}

/** Follow the window's width; call once at start. */
export function startLayout(): void {
  const apply = () => {
    const w = window.innerWidth;
    const layout = layoutFor(w);
    const dock = w >= DOCK_MIN;
    const s = getState();
    if (s.layout === layout && s.dock === dock) return;
    const patch: Partial<ReturnType<typeof getState>> = { layout, dock };
    // Leaving the narrow layouts: details sit beside their lists again.
    if (layout === 'expanded') patch.detail = false;
    if (layout !== 'compact') patch.moreOpen = false;
    // An agent panel that would now cover the form starts closed.
    if (s.dock && !dock) patch.editor = { ...s.editor, panelOpen: false };
    if (!s.dock && dock) patch.editor = { ...s.editor, panelOpen: localStorage.getItem('nexti.addPanel') !== 'closed' };
    setState(patch);
  };
  apply();
  window.addEventListener('resize', apply);
}

/** The sidebar actually shown: the person's choice, else full when wide. */
export function sidebarMode(layout: Layout, pref: 'full' | 'rail' | null): 'full' | 'rail' | 'none' {
  if (layout === 'compact') return 'none';
  return pref ?? (layout === 'expanded' ? 'full' : 'rail');
}

export function toggleSidebar(): void {
  const s = getState();
  const now = sidebarMode(s.layout, s.sidebarPref);
  if (now === 'none') return;
  const next = now === 'full' ? 'rail' : 'full';
  localStorage.setItem('nexti.sidebar', next);
  setState({ sidebarPref: next });
}

export function showDetail(on: boolean): void {
  if (getState().layout !== 'expanded' || !on) setState({ detail: on });
}

export function setMore(open: boolean): void { setState({ moreOpen: open }); }
