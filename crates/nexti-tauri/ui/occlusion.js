// Image occlusion mask editor: draw rectangles, ellipses and polygons over an
// image; each mask (or group of masks) becomes one card. Self-contained so the
// Add screen can mount it for image occlusion note types:
//
//   const ed = openOcclusionEditor(container, { imageSrc, occlusionText, onChange, onImage });
//   ed.setImage(src); ed.destroy();
//
// onImage(name) fires after the user picks, pastes or drops an image: it is
// already in the collection's media, so set the Image field to
// `<img src="name">` and call setImage(`${base}/media/${name}`).
// onChange(text) receives the new Occlusion field text, built by the core
// (occlusion_field) so it matches what Anki writes. Positions are fractions
// of the image size, so the SVG uses a 0..1 viewBox stretched over the image.
(() => {
  const { invoke } = window.__TAURI__.core;
  const NS = 'http://www.w3.org/2000/svg';
  const TOOLS = [
    { id: 'select', label: 'Select', key: 'v' },
    { id: 'rect', label: 'Rectangle', key: 'r' },
    { id: 'ellipse', label: 'Ellipse', key: 'e' },
    { id: 'polygon', label: 'Polygon', key: 'p' },
  ];
  const MIN = 0.005; // smallest mask, as a fraction of the image

  function el(tag, attrs = {}, ...kids) {
    const n = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (k.startsWith('on')) n.addEventListener(k.slice(2), v);
      else if (v !== false && v != null) n.setAttribute(k, v === true ? '' : v);
    }
    n.append(...kids.filter((k) => k != null));
    return n;
  }
  function svg(tag, attrs = {}) {
    const n = document.createElementNS(NS, tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
    return n;
  }
  const clamp = (v) => Math.min(1, Math.max(0, v));

  /// Bounding box of a mask, as fractions.
  function bounds(m) {
    const s = m.shape;
    if (s.kind === 'rect') return { x: m.left, y: m.top, w: s.width, h: s.height };
    if (s.kind === 'ellipse') return { x: m.left, y: m.top, w: s.rx * 2, h: s.ry * 2 };
    if (s.kind === 'polygon' && s.points.length) {
      const xs = s.points.map((p) => p[0]);
      const ys = s.points.map((p) => p[1]);
      const x = Math.min(...xs);
      const y = Math.min(...ys);
      return { x, y, w: Math.max(...xs) - x, h: Math.max(...ys) - y };
    }
    return { x: m.left, y: m.top, w: 0, h: 0 };
  }

  function moveBy(m, dx, dy) {
    m.left += dx;
    m.top += dy;
    if (m.shape.kind === 'polygon') m.shape.points = m.shape.points.map(([x, y]) => [x + dx, y + dy]);
  }

  /// Resize to a new bounding box (bottom-right handle).
  function resizeTo(m, w, h) {
    const s = m.shape;
    w = Math.max(MIN, w);
    h = Math.max(MIN, h);
    if (s.kind === 'rect') { s.width = w; s.height = h; } else if (s.kind === 'ellipse') { s.rx = w / 2; s.ry = h / 2; } else if (s.kind === 'polygon') {
      const b = bounds(m);
      const sx = b.w ? w / b.w : 1;
      const sy = b.h ? h / b.h : 1;
      s.points = s.points.map(([x, y]) => [b.x + (x - b.x) * sx, b.y + (y - b.y) * sy]);
    }
  }

  window.openOcclusionEditor = function openOcclusionEditor(container, opts) {
    const st = {
      masks: [],
      selected: new Set(),
      tool: 'rect',
      hideAll: true,
      drag: null, // { kind: 'draw'|'move'|'resize', ... }
      poly: null, // polygon being drawn: [[x, y], ...]
      cursor: null,
    };

    const img = el('img', { class: 'io-img', alt: '', draggable: 'false' });
    const layer = svg('svg', { class: 'io-layer', viewBox: '0 0 1 1', preserveAspectRatio: 'none' });
    const empty = el('div', { class: 'io-empty' }, 'Choose or paste an image to start.');
    const stage = el('div', { class: 'io-stage' }, img, layer);
    const toolbar = el('div', { class: 'io-toolbar' });
    const status = el('div', { class: 'io-status' });
    const fileInput = el('input', { type: 'file', accept: 'image/*', hidden: true });
    const root = el('div', { class: 'io-editor', tabindex: '0' }, toolbar, empty, stage, status, fileInput);
    container.replaceChildren(root);

    // ---------- model ----------
    function renumber() {
      // Keep card numbers 1..n in order of first appearance.
      const map = new Map();
      for (const m of st.masks) if (!map.has(m.ordinal)) map.set(m.ordinal, map.size + 1);
      for (const m of st.masks) m.ordinal = map.get(m.ordinal);
    }
    const nextOrdinal = () => st.masks.reduce((n, m) => Math.max(n, m.ordinal), 0) + 1;

    async function emit() {
      renumber();
      for (const m of st.masks) m.occlude_inactive = st.hideAll;
      draw();
      const text = st.masks.length ? await invoke('occlusion_field', { masks: st.masks }) : '';
      opts.onChange?.(text);
    }

    function add(shape, left, top) {
      const m = { ordinal: nextOrdinal(), left, top, angle: 0, shape, occlude_inactive: st.hideAll, fill: null };
      st.masks.push(m);
      st.selected = new Set([m]);
      return m;
    }

    function removeSelected() {
      if (!st.selected.size) return;
      st.masks = st.masks.filter((m) => !st.selected.has(m));
      st.selected.clear();
      draw();
      emit();
    }

    function group() {
      if (st.selected.size < 2) return;
      const ord = Math.min(...[...st.selected].map((m) => m.ordinal));
      for (const m of st.selected) m.ordinal = ord;
      draw();
      emit();
    }

    function ungroup() {
      let n = nextOrdinal();
      const seen = new Set();
      for (const m of st.masks) {
        if (!st.selected.has(m)) continue;
        if (seen.has(m.ordinal)) m.ordinal = n++;
        else seen.add(m.ordinal);
      }
      draw();
      emit();
    }

    // ---------- view ----------
    function maskNode(m) {
      const s = m.shape;
      const cls = 'io-mask' + (st.selected.has(m) ? ' sel' : '');
      let node;
      if (s.kind === 'rect') node = svg('rect', { x: m.left, y: m.top, width: s.width, height: s.height });
      else if (s.kind === 'ellipse') node = svg('ellipse', { cx: m.left + s.rx, cy: m.top + s.ry, rx: s.rx, ry: s.ry });
      else if (s.kind === 'polygon') node = svg('polygon', { points: s.points.map((p) => p.join(',')).join(' ') });
      else return null;
      node.setAttribute('class', cls);
      node.setAttribute('vector-effect', 'non-scaling-stroke');
      if (m.angle) node.setAttribute('transform', `rotate(${m.angle} ${m.left} ${m.top})`);
      node.addEventListener('pointerdown', (e) => {
        if (st.tool !== 'select' || st.poly) return;
        e.stopPropagation();
        if (e.shiftKey) {
          if (st.selected.has(m)) st.selected.delete(m); else st.selected.add(m);
        } else if (!st.selected.has(m)) {
          st.selected = new Set([m]);
        }
        startDrag(e, { kind: 'move', last: point(e), moved: false });
        draw();
      });
      return node;
    }

    function draw() {
      layer.replaceChildren();
      for (const m of st.masks) {
        const n = maskNode(m);
        if (n) layer.append(n);
      }
      // Card number badges, drawn in HTML so text isn't stretched.
      for (const b of stage.querySelectorAll('.io-badge,.io-handle')) b.remove();
      const done = new Set();
      for (const m of st.masks) {
        const b = bounds(m);
        const key = m.ordinal + ':' + b.x.toFixed(3) + b.y.toFixed(3);
        if (done.has(key)) continue;
        done.add(key);
        stage.append(el('div', {
          class: 'io-badge',
          style: `left:${(b.x + b.w / 2) * 100}%;top:${(b.y + b.h / 2) * 100}%`,
        }, String(m.ordinal)));
      }
      // Resize handle for a single selection.
      if (st.selected.size === 1 && st.tool === 'select') {
        const m = [...st.selected][0];
        const b = bounds(m);
        const h = el('div', {
          class: 'io-handle',
          style: `left:${(b.x + b.w) * 100}%;top:${(b.y + b.h) * 100}%`,
          title: 'Drag to resize',
        });
        h.addEventListener('pointerdown', (e) => {
          e.stopPropagation();
          startDrag(e, { kind: 'resize', mask: m, origin: { x: b.x, y: b.y } });
        });
        stage.append(h);
      }
      if (st.poly) {
        const pts = [...st.poly, ...(st.cursor ? [st.cursor] : [])];
        layer.append(svg('polyline', {
          class: 'io-draft', points: pts.map((p) => p.join(',')).join(' '), 'vector-effect': 'non-scaling-stroke',
        }));
      }
      if (st.drag?.kind === 'draw' && st.drag.preview) layer.append(st.drag.preview);
      renderToolbar();
      const cards = new Set(st.masks.map((m) => m.ordinal)).size;
      status.textContent = st.poly
        ? 'Click to add corners. Click the first corner, or press Enter, to finish. Esc cancels.'
        : `${st.masks.length} mask${st.masks.length === 1 ? '' : 's'}, ${cards} card${cards === 1 ? '' : 's'}.`
          + (st.selected.size > 1 ? ' G groups the selection into one card.' : '');
      empty.style.display = img.getAttribute('src') ? 'none' : '';
      stage.style.display = img.getAttribute('src') ? '' : 'none';
    }

    function renderToolbar() {
      const tb = TOOLS.map((t) => el('button', {
        class: 'io-tool' + (st.tool === t.id ? ' on' : ''), title: `${t.label} (${t.key.toUpperCase()})`,
        onclick: () => setTool(t.id),
      }, t.label));
      toolbar.replaceChildren(
        ...tb,
        el('span', { class: 'io-sep' }),
        el('button', { class: 'io-tool', disabled: st.selected.size < 2, onclick: group, title: 'Ask the selected masks together (G)' }, 'Group'),
        el('button', { class: 'io-tool', disabled: !st.selected.size, onclick: ungroup, title: 'One card per mask' }, 'Ungroup'),
        el('button', { class: 'io-tool', disabled: !st.selected.size, onclick: removeSelected, title: 'Delete (Del)' }, 'Delete'),
        el('span', { class: 'io-grow' }),
        el('label', { class: 'io-mode', title: 'Hide all, guess one: other masks stay covered. Hide one, guess one: only the asked mask is covered.' },
          el('select', {
            onchange: (e) => { st.hideAll = e.target.value === 'all'; emit(); },
          },
          el('option', { value: 'all', selected: st.hideAll }, 'Hide all, guess one'),
          el('option', { value: 'one', selected: !st.hideAll }, 'Hide one, guess one'))),
        el('button', { class: 'io-tool', onclick: () => fileInput.click() }, img.getAttribute('src') ? 'Change image' : 'Choose image'),
      );
    }

    function setTool(t) {
      st.tool = t;
      st.poly = null;
      if (t !== 'select') st.selected.clear();
      draw();
    }

    // ---------- pointer ----------
    function point(e) {
      const r = layer.getBoundingClientRect();
      return [clamp((e.clientX - r.left) / r.width), clamp((e.clientY - r.top) / r.height)];
    }

    function startDrag(e, d) {
      st.drag = d;
      root.setPointerCapture?.(e.pointerId);
    }

    stage.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      root.focus();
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
          const r = layer.getBoundingClientRect();
          const near = Math.hypot((p[0] - fx) * r.width, (p[1] - fy) * r.height) < 10;
          if (near && st.poly.length >= 3) finishPolygon();
          else st.poly.push(p);
        }
        draw();
        return;
      }
      const preview = svg(st.tool === 'rect' ? 'rect' : 'ellipse', { class: 'io-mask sel', 'vector-effect': 'non-scaling-stroke' });
      startDrag(e, { kind: 'draw', start: p, end: p, preview });
      draw();
    });

    root.addEventListener('pointermove', (e) => {
      const p = point(e);
      if (st.poly) { st.cursor = p; draw(); return; }
      const d = st.drag;
      if (!d) return;
      if (d.kind === 'draw') {
        d.end = p;
        const x = Math.min(d.start[0], p[0]);
        const y = Math.min(d.start[1], p[1]);
        const w = Math.abs(p[0] - d.start[0]);
        const h = Math.abs(p[1] - d.start[1]);
        if (st.tool === 'rect') Object.entries({ x, y, width: w, height: h }).forEach(([k, v]) => d.preview.setAttribute(k, v));
        else Object.entries({ cx: x + w / 2, cy: y + h / 2, rx: w / 2, ry: h / 2 }).forEach(([k, v]) => d.preview.setAttribute(k, v));
      } else if (d.kind === 'move') {
        const dx = p[0] - d.last[0];
        const dy = p[1] - d.last[1];
        d.last = p;
        if (dx || dy) d.moved = true;
        for (const m of st.selected) moveBy(m, dx, dy);
        draw();
      } else if (d.kind === 'resize') {
        resizeTo(d.mask, p[0] - d.origin.x, p[1] - d.origin.y);
        draw();
      }
    });

    root.addEventListener('pointerup', () => {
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
    });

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

    // ---------- keys ----------
    root.addEventListener('keydown', (e) => {
      if (e.target !== root) return;
      const k = e.key;
      let handled = true;
      if (k === 'Escape' && st.poly) { st.poly = null; draw(); } else if (k === 'Enter' && st.poly) finishPolygon();
      else if (k === 'Delete' || k === 'Backspace') removeSelected();
      else if (k === 'g' || k === 'G') group();
      else if ((e.ctrlKey || e.metaKey) && k === 'a') { st.tool = 'select'; st.selected = new Set(st.masks); draw(); } else {
        const t = TOOLS.find((x) => x.key === k.toLowerCase());
        if (t && !e.ctrlKey && !e.metaKey) setTool(t.id); else handled = false;
      }
      if (handled) { e.preventDefault(); e.stopPropagation(); }
    });

    // ---------- images ----------
    async function addImageFile(file) {
      if (!file || !file.type.startsWith('image/')) return;
      const bytes = new Uint8Array(await file.arrayBuffer());
      const name = await invoke('media_add', bytes, { headers: { 'x-name': encodeURIComponent(file.name || 'image.png') } });
      opts.onImage?.(name);
    }
    fileInput.addEventListener('change', () => addImageFile(fileInput.files[0]));
    root.addEventListener('paste', (e) => {
      const item = [...(e.clipboardData?.items || [])].find((i) => i.type.startsWith('image/'));
      if (item) { e.preventDefault(); addImageFile(item.getAsFile()); }
    });
    root.addEventListener('dragover', (e) => e.preventDefault());
    root.addEventListener('drop', (e) => {
      e.preventDefault();
      addImageFile(e.dataTransfer?.files?.[0]);
    });
    empty.addEventListener('click', () => fileInput.click());

    function setImage(src) {
      if (src) img.setAttribute('src', src); else img.removeAttribute('src');
      draw();
    }

    async function setOcclusionText(text) {
      st.masks = text ? (await invoke('occlusion_parse', { text })).map((m) => ({
        ...m,
        shape: m.shape.kind === 'polygon' ? { ...m.shape, points: m.shape.points.map((p) => [p[0], p[1]]) } : m.shape,
      })) : [];
      if (st.masks.length) st.hideAll = st.masks.some((m) => m.occlude_inactive);
      st.selected.clear();
      draw();
    }

    setImage(opts.imageSrc || '');
    setOcclusionText(opts.occlusionText || '');
    return {
      setImage,
      setOcclusionText,
      focus: () => root.focus(),
      destroy: () => container.replaceChildren(),
    };
  };
})();
