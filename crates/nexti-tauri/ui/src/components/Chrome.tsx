// Title bar and window buttons where the page draws them (GNOME, Windows,
// and the inline traffic-light space on macOS). Left buttons sit in the
// sidebar's header bar, or in the content's while studying (the sidebar is
// hidden then); right buttons always in the content's.
import { windowAction } from '../actions/chrome';
import { sidebarMode } from '../actions/layout';
import { useStore } from '../store';

// Icons drawn like each desktop's own: libadwaita's symbolic icons on
// GNOME, Segoe Fluent's thin chrome glyphs on Windows.
const ICONS: Record<string, Record<string, string>> = {
  gnome: {
    close: '<path d="M5 5l6 6M11 5l-6 6"/>',
    maximize: '<rect x="4.5" y="4.5" width="7" height="7" rx="1"/>',
    restore: '<rect x="4.5" y="4.5" width="7" height="7" rx="1"/>',
    minimize: '<path d="M5 11h6"/>',
  },
  windows: {
    close: '<path d="M3 3l10 10M13 3L3 13"/>',
    maximize: '<rect x="3.5" y="3.5" width="9" height="9" rx="1.5"/>',
    restore: '<rect x="3.5" y="5.5" width="7" height="7" rx="1.2"/><path d="M5.5 5.5V4.8c0-.7.6-1.3 1.3-1.3h4.4c.7 0 1.3.6 1.3 1.3v4.4c0 .7-.6 1.3-1.3 1.3h-.7"/>',
    minimize: '<path d="M3 8h10"/>',
  },
};
const LABELS: Record<string, string> = { close: 'Close', maximize: 'Maximize', minimize: 'Minimize' };

function WindowButton({ kind }: { kind: string }) {
  const style = useStore((s) => s.chrome?.style ?? 'gnome');
  const maximized = useStore((s) => s.maximized);
  const icons = ICONS[style] || ICONS.gnome;
  const icon = kind === 'maximize' && maximized ? icons.restore : icons[kind];
  return (
    <button
      className={'wb wb-' + kind}
      aria-label={LABELS[kind]}
      tabIndex={-1}
      onClick={(e) => { e.stopPropagation(); windowAction(kind); }}
      // Don't let a press on a button start a window drag.
      onMouseDown={(e) => e.stopPropagation()}
    >
      <svg viewBox="0 0 16 16" aria-hidden="true" dangerouslySetInnerHTML={{ __html: icon }} />
    </button>
  );
}

/** One slot of window buttons: the sidebar's, or the title bar's left or right. */
export function WindowButtons({ slot, className }: { slot: 'side' | 'left' | 'right'; className: string }) {
  const chrome = useStore((s) => s.chrome);
  // Without a full sidebar (studying, the icon rail, or a phone-sized
  // window) the left buttons move to the content's title bar.
  const studying = useStore((s) => s.screen === 'study' || sidebarMode(s.layout, s.sidebarPref) !== 'full');
  let kinds: string[] = [];
  if (chrome?.title_bar) {
    if (slot === 'right') kinds = chrome.buttons_right;
    else if ((slot === 'left') === studying) kinds = chrome.buttons_left;
  }
  return <span className={className}>{kinds.map((k) => <WindowButton key={k} kind={k} />)}</span>;
}

export function Titlebar() {
  return (
    <header id="titlebar" data-tauri-drag-region>
      <WindowButtons slot="left" className="wbs left" />
      <span className="grow" data-tauri-drag-region />
      <WindowButtons slot="right" className="wbs right" />
    </header>
  );
}
