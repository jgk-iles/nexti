// Safe HTML for the Add screen's field editors. Field HTML can come from
// imported decks or an agent. The app window has IPC, so only plain
// formatting goes into it (the CSP also blocks inline scripts); cards
// themselves render in the sandboxed preview frame.

const ALLOWED = new Set(['B', 'I', 'U', 'EM', 'STRONG', 'BR', 'DIV', 'P', 'SPAN', 'SUB', 'SUP', 'UL', 'OL',
  'LI', 'CODE', 'PRE', 'RUBY', 'RT', 'RP', 'HR', 'IMG', 'FONT', 'S', 'STRIKE', 'BLOCKQUOTE', 'TABLE', 'TBODY',
  'THEAD', 'TR', 'TD', 'TH', 'H1', 'H2', 'H3', 'A', 'MARK', 'SMALL']);

/** Replace `target`'s content with the allowed parts of `html`. Media
 *  (bare file names) load from `${base}/media/`. */
export function cleanInto(target: HTMLElement, html: string, base: string): void {
  const doc = new DOMParser().parseFromString(`<body>${html}</body>`, 'text/html');
  const walk = (from: Node, to: Node) => {
    for (const n of from.childNodes) {
      if (n.nodeType === Node.TEXT_NODE) { to.appendChild(document.createTextNode(n.textContent ?? '')); continue; }
      if (n.nodeType !== Node.ELEMENT_NODE) continue;
      const e = n as Element;
      if (!ALLOWED.has(e.tagName)) { walk(e, to); continue; }
      const el = document.createElement(e.tagName);
      for (const a of e.attributes) {
        const name = a.name.toLowerCase();
        if (name === 'class' || name === 'color') el.setAttribute(name, a.value);
        else if (name === 'style' && !/url\s*\(/i.test(a.value)) el.setAttribute('style', a.value);
        else if (name === 'src' && e.tagName === 'IMG' && /^[^:/\\]+$/.test(a.value)) {
          el.setAttribute('src', `${base}/media/${encodeURIComponent(a.value)}`);
          el.dataset.name = a.value;
        }
      }
      walk(e, el);
      to.appendChild(el);
    }
  };
  target.replaceChildren();
  walk(doc.body, target);
}

/** Field HTML from an editor element (media back to bare file names). */
export function fieldHtml(el: HTMLElement): string {
  const copy = el.cloneNode(true) as HTMLElement;
  for (const img of copy.querySelectorAll<HTMLImageElement>('img[data-name]')) {
    img.setAttribute('src', img.dataset.name!);
    img.removeAttribute('data-name');
  }
  let html = copy.innerHTML;
  if (html === '<br>') html = '';
  return html;
}

/** `html` as the editor would store it, plus the first image's address. */
export function cleaned(html: string, base: string): { html: string; imageSrc: string } {
  const div = document.createElement('div');
  cleanInto(div, html, base);
  return { html: fieldHtml(div), imageSrc: div.querySelector('img')?.getAttribute('src') || '' };
}
