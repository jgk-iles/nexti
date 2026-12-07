// Small helpers shared by the screens.
import type { Counts } from './types';

export const total = (c: Counts): number => c.new + c.learning + c.review;
export const shortName = (name: string): string => name.split('::').pop() ?? name;
export const plural = (n: number, word: string): string => `${n} ${word}${n === 1 ? '' : 's'}`;

/** Plain text of a field's HTML, for lists (never inserted as HTML). */
export function plainText(html: string): string {
  const doc = new DOMParser().parseFromString(`<body>${html}`, 'text/html');
  for (const br of doc.querySelectorAll('br,div,p,li')) br.append(' ');
  return (doc.body.textContent ?? '').replace(/\s+/g, ' ').trim();
}

/** Plain text, trimmed but not collapsed (the Add screen's diffs). */
export function edPlainText(html: string): string {
  return (new DOMParser().parseFromString(`<body>${html}</body>`, 'text/html').body.textContent ?? '').trim();
}

export function isDark(): boolean {
  const forced = document.documentElement.dataset.theme;
  if (forced) return forced === 'dark';
  return !window.matchMedia('(prefers-color-scheme: light)').matches;
}

/** CSS variables handed to the card iframe, so default card styling matches. */
export function cardVars(): string {
  const cs = getComputedStyle(document.documentElement);
  const v = (n: string) => cs.getPropertyValue('--' + n).trim();
  return `:root{--nx-base:${v('base')};--nx-surface:${v('surface')};--nx-raised:${v('raised')};` +
    `--nx-line:${v('line')};--nx-text:${v('text')};--nx-muted:${v('muted')};` +
    `--nx-accent:${v('accent')};--nx-accent-soft:${v('accent-soft')};` +
    `--nx-good:${v('good')};--nx-hard:${v('hard')};--nx-again:${v('again')}}`;
}

export function loadFonts(base: string): void {
  const faces: [string, number, string][] = [
    ['Inter', 400, 'Inter-Regular.ttf'],
    ['Inter', 500, 'Inter-Medium.ttf'],
    ['Inter', 600, 'Inter-SemiBold.ttf'],
    ['Inter', 700, 'Inter-Bold.ttf'],
    ['JetBrains Mono', 500, 'JetBrainsMono-Medium.ttf'],
  ];
  for (const [family, weight, file] of faces) {
    const face = new FontFace(family, `url(${base}/fonts/${file})`, { weight: String(weight) });
    face.load().then((f) => document.fonts.add(f)).catch(() => {});
  }
}

export function when(iso: string): string {
  const d = new Date(iso);
  const today = new Date();
  const time = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  return d.toDateString() === today.toDateString()
    ? time
    : `${d.toLocaleDateString([], { month: 'short', day: 'numeric' })} ${time}`;
}

export function ago(ms: number | null): string {
  if (!ms) return 'never';
  const s = Math.round((Date.now() - ms) / 1000);
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return new Date(ms).toLocaleString();
}
