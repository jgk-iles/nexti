import { beforeEach, describe, expect, it } from 'vitest';
import { layoutFor, setMore, showDetail, sidebarMode, toggleSidebar } from '../actions/layout';
import { handleKey, frameKey } from '../actions/keys';
import { getState, resetState, setState } from '../store';

describe('layout', () => {
  beforeEach(() => { localStorage.clear(); resetState(); });

  it('sorts widths into size classes', () => {
    expect(layoutFor(390)).toBe('compact');
    expect(layoutFor(639)).toBe('compact');
    expect(layoutFor(640)).toBe('medium');
    expect(layoutFor(1023)).toBe('medium');
    expect(layoutFor(1024)).toBe('expanded');
  });

  it('shows the full sidebar when wide, a rail when medium, none on phones', () => {
    expect(sidebarMode('expanded', null)).toBe('full');
    expect(sidebarMode('medium', null)).toBe('rail');
    expect(sidebarMode('compact', 'full')).toBe('none');
    expect(sidebarMode('medium', 'full')).toBe('full');
  });

  it('collapses and expands the sidebar, and remembers it', () => {
    setState({ layout: 'expanded' });
    toggleSidebar();
    expect(getState().sidebarPref).toBe('rail');
    expect(localStorage.getItem('nexti.sidebar')).toBe('rail');
    handleKey({ ...frameKey('\\', true) });
    expect(getState().sidebarPref).toBe('full');
  });

  it('opens details over the list only when narrow', () => {
    setState({ layout: 'expanded' });
    showDetail(true);
    expect(getState().detail).toBe(false);
    setState({ layout: 'compact' });
    showDetail(true);
    expect(getState().detail).toBe(true);
    setMore(true);
    expect(getState().moreOpen).toBe(true);
  });
});
