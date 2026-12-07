// Image occlusion mask editor: draw rectangles, ellipses and polygons over an
// image; each mask (or group of masks) becomes one card. The Add screen
// mounts it for image occlusion note types.
//
// onImage(name) fires after the user picks, pastes or drops an image: it is
// already in the collection's media, so the Image field becomes
// `<img src="name">`. onChange(text) receives the new Occlusion field text,
// built by the core (occlusion_field) so it matches what Anki writes. A new
// `occlusionText` prop (from outside: added, cleared, accepted suggestion)
// replaces the masks. Positions are fractions of the image size, so the SVG
// uses a 0..1 viewBox stretched over the image.
//
// Masks are edited in place many times a second while dragging, so they
// live in a ref and the component is redrawn by hand (draw()).
import { useEffect, useReducer, useRef, type KeyboardEvent as RKeyboardEvent, type PointerEvent as RPointerEvent } from 'react';
import { invoke } from '../tauri';
import type { Mask, Shape } from '../types';

const TOOLS = [
  { id: 'select', label: 'Select', key: 'v' },
  { id: 'rect', label: 'Rectangle', key: 'r' },
  { id: 'ellipse', label: 'Ellipse', key: 'e' },
  { id: 'polygon', label: 'Polygon', key: 'p' },
] as const;
type Tool = (typeof TOOLS)[number]['id'];
const MIN = 0.005; // smallest mask, as a fraction of the image
type Pt = [number, number];

const clamp = (v: number) => Math.min(1, Math.max(0, v));

type Drag =
  | { kind: 'draw'; start: Pt; end: Pt }
  | { kind: 'move'; last: Pt; moved: boolean }
  | { kind: 'resize'; mask: Mask; origin: { x: number; y: number } };

/** Bounding box of a mask, as fractions. */
export function bounds(m: { left?: number; top?: number; shape: Shape }) {
  const s = m.shape as { kind: string; width?: number; height?: number; rx?: number; ry?: number; points?: Pt[] };
  const left = m.left ?? 0;
  const top = m.top ?? 0;
  if (s.kind === 'rect') return { x: left, y: top, w: s.width!, h: s.height! };
  if (s.kind === 'ellipse') return { x: left, y: top, w: s.rx! * 2, h: s.ry! * 2 };
  if (s.kind === 'polygon' && s.points!.length) {
    const xs = s.points!.map((p) => p[0]);
    const ys = s.points!.map((p) => p[1]);
    const x = Math.min(...xs);
    const y = Math.min(...ys);
    return { x, y, w: Math.max(...xs) - x, h: Math.max(...ys) - y };
  }
  return { x: left, y: top, w: 0, h: 0 };
}

function moveBy(m: Mask, dx: number, dy: number) {
  m.left += dx;
  m.top += dy;
  if (m.shape.kind === 'polygon') {
    const s = m.shape as { points: Pt[] };
    s.points = s.points.map(([x, y]) => [x + dx, y + dy]);
  }
}

/** Resize to a new bounding box (bottom-right handle). */
function resizeTo(m: Mask, w: number, h: number) {
  const s = m.shape as { kind: string; width: number; height: number; rx: number; ry: number; points: Pt[] };
  w = Math.max(MIN, w);
  h = Math.max(MIN, h);
  if (s.kind === 'rect') { s.width = w; s.height = h; } else if (s.kind === 'ellipse') { s.rx = w / 2; s.ry = h / 2; } else if (s.kind === 'polygon') {
    const b = bounds(m);
    const sx = b.w ? w / b.w : 1;
    const sy = b.h ? h / b.h : 1;
    s.points = s.points.map(([x, y]) => [b.x + (x - b.x) * sx, b.y + (y - b.y) * sy]);
  }
}

interface Props {
  imageSrc: string;
  occlusionText: string;
  onChange: (text: string) => void;
  onImage: (name: string) => void;
}

export function OcclusionEditor({ imageSrc, occlusionText, onChange, onImage }: Props) {
  const [, draw] = useReducer((n: number) => n + 1, 0);
  const st = useRef({
    masks: [] as Mask[],
    selected: new Set<Mask>(),
    tool: 'rect' as Tool,
    hideAll: true,
    drag: null as Drag | null,
    poly: null as Pt[] | null, // polygon being drawn
    cursor: null as Pt | null,
  }).current;
  const root = useRef<HTMLDivElement>(null);
  const layer = useRef<SVGSVGElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const handlers = useRef({ onChange, onImage });
  handlers.current = { onChange, onImage };

  // ---------- model ----------
  function renumber() {
    // Keep card numbers 1..n in order of first appearance.
    const map = new Map<number, number>();
    for (const m of st.masks) if (!map.has(m.ordinal)) map.set(m.ordinal, map.size + 1);
    for (const m of st.masks) m.ordinal = map.get(m.ordinal)!;
  }
  const nextOrdinal = () => st.masks.reduce((n, m) => Math.max(n, m.ordinal), 0) + 1;

  async function emit() {
    renumber();
    for (const m of st.masks) m.occlude_inactive = st.hideAll;
    draw();
    const text = st.masks.length ? await invoke<string>('occlusion_field', { masks: st.masks }) : '';
    handlers.current.onChange(text);
  }

  function add(shape: Shape, left: number, top: number) {
    const m: Mask = { ordinal: nextOrdinal(), left, top, angle: 0, shape, occlude_inactive: st.hideAll, fill: null };
    st.masks.push(m);
    st.selected = new Set([m]);
    return m;
  }

  function removeSelected() {
    if (!st.selected.size) return;
    st.masks = st.masks.filter((m) => !st.selected.has(m));
    st.selected.clear();
    emit();
  }

  function group() {
    if (st.selected.size < 2) return;
    const ord = Math.min(...[...st.selected].map((m) => m.ordinal));
    for (const m of st.selected) m.ordinal = ord;
    emit();
  }

  function ungroup() {
    let n = nextOrdinal();
    const seen = new Set<number>();
    for (const m of st.masks) {
      if (!st.selected.has(m)) continue;
      if (seen.has(m.ordinal)) m.ordinal = n++;
      else seen.add(m.ordinal);
    }
    emit();
  }

  function setTool(t: Tool) {
    st.tool = t;
    st.poly = null;
    if (t !== 'select') st.selected.clear();
    draw();
  }

  function finishPolygon() {
    const pts = st.poly;
    st.poly = null;
    st.cursor = null;
    if (pts && pts.length >= 3) {
      const b = bounds({ shape: { kind: 'polygon', points: pts } });
      add({ kind: 'polygon', points: pts }, b.x, b.y);
      emit();
    }
    draw();
  }

  // ---------- outside changes ----------
  useEffect(() => {
    let stale = false;
    (async () => {
      const parsed = occlusionText ? await invoke<Mask[]>('occlusion_parse', { text: occlusionText }) : [];
      if (stale) return;
      st.masks = parsed.map((m) => ({
        ...m,
        shape: m.shape.kind === 'polygon'
          ? { ...m.shape, points: (m.shape as { points: Pt[] }).points.map((p) => [p[0], p[1]] as Pt) }
          : m.shape,
      }));
      if (st.masks.length) st.hideAll = st.masks.some((m) => m.occlude_inactive);
      st.selected.clear();
      draw();
    })();
    return () => { stale = true; };
  }, [occlusionText, st]);

  // ---------- pointer ----------
  function point(e: { clientX: number; clientY: number }): Pt {
    const r = layer.current!.getBoundingClientRect();
    return [clamp((e.clientX - r.left) / r.width), clamp((e.clientY - r.top) / r.height)];
  }

  function startDrag(e: RPointerEvent, d: Drag) {
    st.drag = d;
    root.current?.setPointerCapture?.(e.pointerId);
  }

  function onStageDown(e: RPointerEvent) {
    if (e.button !== 0) return;
    root.current?.focus();
    const p = point(e);
    if (st.tool === 'select') {
      st.selected.clear();
      draw();
      return;
    }
    if (st.tool === 'polygon') {
      if (!st.poly) st.poly = [p];
      else {
        const [fx, fy] = st.poly[0];
        const r = layer.current!.getBoundingClientRect();
        const near = Math.hypot((p[0] - fx) * r.width, (p[1] - fy) * r.height) < 10;
        if (near && st.poly.length >= 3) finishPolygon();
        else st.poly.push(p);
      }
      draw();
      return;
    }
    startDrag(e, { kind: 'draw', start: p, end: p });
    draw();
  }

  function onMaskDown(e: RPointerEvent, m: Mask) {
    if (st.tool !== 'select' || st.poly) return;
    e.stopPropagation();
    if (e.shiftKey) {
      if (st.selected.has(m)) st.selected.delete(m); else st.selected.add(m);
    } else if (!st.selected.has(m)) {
      st.selected = new Set([m]);
    }
    startDrag(e, { kind: 'move', last: point(e), moved: false });
    draw();
  }

  function onMove(e: RPointerEvent) {
    const p = point(e);
    if (st.poly) { st.cursor = p; draw(); return; }
    const d = st.drag;
    if (!d) return;
    if (d.kind === 'draw') {
      d.end = p;
    } else if (d.kind === 'move') {
      const dx = p[0] - d.last[0];
      const dy = p[1] - d.last[1];
      d.last = p;
      if (dx || dy) d.moved = true;
      for (const m of st.selected) moveBy(m, dx, dy);
    } else if (d.kind === 'resize') {
      resizeTo(d.mask, p[0] - d.origin.x, p[1] - d.origin.y);
    }
    draw();
  }

  function onUp() {
    const d = st.drag;
    st.drag = null;
    if (!d) return;
    if (d.kind === 'draw') {
      const x = Math.min(d.start[0], d.end[0]);
      const y = Math.min(d.start[1], d.end[1]);
      const w = Math.abs(d.end[0] - d.start[0]);
      const h = Math.abs(d.end[1] - d.start[1]);
      if (w > MIN && h > MIN) {
        add(st.tool === 'rect' ? { kind: 'rect', width: w, height: h } : { kind: 'ellipse', rx: w / 2, ry: h / 2 }, x, y);
        emit();
      }
      draw();
    } else if ((d.kind === 'move' && d.moved) || d.kind === 'resize') {
      emit();
    }
  }

  // ---------- keys ----------
  function onKeyDown(e: RKeyboardEvent) {
    if (e.target !== root.current) return;
    const k = e.key;
    let handled = true;
    if (k === 'Escape' && st.poly) { st.poly = null; draw(); } else if (k === 'Enter' && st.poly) finishPolygon();
    else if (k === 'Delete' || k === 'Backspace') removeSelected();
    else if (k === 'g' || k === 'G') group();
    else if ((e.ctrlKey || e.metaKey) && k === 'a') { st.tool = 'select'; st.selected = new Set(st.masks); draw(); } else {
      const t = TOOLS.find((x) => x.key === k.toLowerCase());
      if (t && !e.ctrlKey && !e.metaKey) setTool(t.id); else handled = false;
    }
    if (handled) { e.preventDefault(); e.stopPropagation(); e.nativeEvent.stopImmediatePropagation(); }
  }

  // ---------- images ----------
  async function addImageFile(file: File | null | undefined) {
    if (!file || !file.type.startsWith('image/')) return;
    const bytes = new Uint8Array(await file.arrayBuffer());
    const name = await invoke<string>('media_add', bytes, { headers: { 'x-name': encodeURIComponent(file.name || 'image.png') } });
    handlers.current.onImage(name);
  }

  // ---------- view ----------
  const maskNode = (m: Mask, i: number) => {
    const s = m.shape as { kind: string; width: number; height: number; rx: number; ry: number; points: Pt[] };
    const common = {
      className: 'io-mask' + (st.selected.has(m) ? ' sel' : ''),
      vectorEffect: 'non-scaling-stroke',
      transform: m.angle ? `rotate(${m.angle} ${m.left} ${m.top})` : undefined,
      onPointerDown: (e: RPointerEvent) => onMaskDown(e, m),
    };
    if (s.kind === 'rect') return <rect key={i} x={m.left} y={m.top} width={s.width} height={s.height} {...common} />;
    if (s.kind === 'ellipse') return <ellipse key={i} cx={m.left + s.rx} cy={m.top + s.ry} rx={s.rx} ry={s.ry} {...common} />;
    if (s.kind === 'polygon') return <polygon key={i} points={s.points.map((p) => p.join(',')).join(' ')} {...common} />;
    return null;
  };

  // Card number badges, drawn in HTML so text isn't stretched.
  const badges: { key: string; x: number; y: number; ordinal: number }[] = [];
  const done = new Set<string>();
  for (const m of st.masks) {
    const b = bounds(m);
    const key = m.ordinal + ':' + b.x.toFixed(3) + b.y.toFixed(3);
    if (done.has(key)) continue;
    done.add(key);
    badges.push({ key, x: b.x + b.w / 2, y: b.y + b.h / 2, ordinal: m.ordinal });
  }
  const handleMask = st.selected.size === 1 && st.tool === 'select' ? [...st.selected][0] : null;
  const hb = handleMask ? bounds(handleMask) : null;
  const d = st.drag;
  let preview = null;
  if (d?.kind === 'draw') {
    const x = Math.min(d.start[0], d.end[0]);
    const y = Math.min(d.start[1], d.end[1]);
    const w = Math.abs(d.end[0] - d.start[0]);
    const h = Math.abs(d.end[1] - d.start[1]);
    preview = st.tool === 'rect'
      ? <rect className="io-mask sel" vectorEffect="non-scaling-stroke" x={x} y={y} width={w} height={h} />
      : <ellipse className="io-mask sel" vectorEffect="non-scaling-stroke" cx={x + w / 2} cy={y + h / 2} rx={w / 2} ry={h / 2} />;
  }
  const cards = new Set(st.masks.map((m) => m.ordinal)).size;
  const status = st.poly
    ? 'Click to add corners. Click the first corner, or press Enter, to finish. Esc cancels.'
    : `${st.masks.length} mask${st.masks.length === 1 ? '' : 's'}, ${cards} card${cards === 1 ? '' : 's'}.`
      + (st.selected.size > 1 ? ' G groups the selection into one card.' : '');

  return (
    <div className="io-editor" tabIndex={0} ref={root}
      onKeyDown={onKeyDown} onPointerMove={onMove} onPointerUp={onUp}
      onPaste={(e) => {
        const item = [...(e.clipboardData?.items || [])].find((i) => i.type.startsWith('image/'));
        if (item) { e.preventDefault(); addImageFile(item.getAsFile()); }
      }}
      onDragOver={(e) => e.preventDefault()}
      onDrop={(e) => { e.preventDefault(); addImageFile(e.dataTransfer?.files?.[0]); }}>
      <div className="io-toolbar">
        {TOOLS.map((t) => (
          <button key={t.id} className={'io-tool' + (st.tool === t.id ? ' on' : '')} title={`${t.label} (${t.key.toUpperCase()})`}
            onClick={() => setTool(t.id)}>{t.label}</button>
        ))}
        <span className="io-sep" />
        <button className="io-tool" disabled={st.selected.size < 2} onClick={group} title="Ask the selected masks together (G)">Group</button>
        <button className="io-tool" disabled={!st.selected.size} onClick={ungroup} title="One card per mask">Ungroup</button>
        <button className="io-tool" disabled={!st.selected.size} onClick={removeSelected} title="Delete (Del)">Delete</button>
        <span className="io-grow" />
        <label className="io-mode" title="Hide all, guess one: other masks stay covered. Hide one, guess one: only the asked mask is covered.">
          <select value={st.hideAll ? 'all' : 'one'} onChange={(e) => { st.hideAll = e.target.value === 'all'; emit(); }}>
            <option value="all">Hide all, guess one</option>
            <option value="one">Hide one, guess one</option>
          </select>
        </label>
        <button className="io-tool" onClick={() => fileInput.current?.click()}>{imageSrc ? 'Change image' : 'Choose image'}</button>
      </div>
      <div className="io-empty" style={{ display: imageSrc ? 'none' : '' }} onClick={() => fileInput.current?.click()}>
        Choose or paste an image to start.
      </div>
      <div className="io-stage" style={{ display: imageSrc ? '' : 'none' }} onPointerDown={onStageDown}>
        <img className="io-img" alt="" draggable={false} src={imageSrc || undefined} />
        <svg className="io-layer" viewBox="0 0 1 1" preserveAspectRatio="none" ref={layer}>
          {st.masks.map(maskNode)}
          {st.poly
            ? <polyline className="io-draft" vectorEffect="non-scaling-stroke"
              points={[...st.poly, ...(st.cursor ? [st.cursor] : [])].map((p) => p.join(',')).join(' ')} />
            : null}
          {preview}
        </svg>
        {badges.map((b) => (
          <div key={b.key} className="io-badge" style={{ left: `${b.x * 100}%`, top: `${b.y * 100}%` }}>{String(b.ordinal)}</div>
        ))}
        {handleMask && hb
          ? <div className="io-handle" title="Drag to resize" style={{ left: `${(hb.x + hb.w) * 100}%`, top: `${(hb.y + hb.h) * 100}%` }}
            onPointerDown={(e) => { e.stopPropagation(); startDrag(e, { kind: 'resize', mask: handleMask, origin: { x: hb.x, y: hb.y } }); }} />
          : null}
      </div>
      <div className="io-status">{status}</div>
      <input ref={fileInput} type="file" accept="image/*" hidden onChange={(e) => addImageFile(e.target.files?.[0])} />
    </div>
  );
}
