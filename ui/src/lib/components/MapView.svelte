<script lang="ts">
  import { onMount } from 'svelte';
  import { app } from '../app.svelte.ts';
  import { Camera, clamp, easeOut, lerpView, type View } from '../map/camera.ts';
  import { overlaps, placeLabels, MIN_FILE_LABEL_W, MIN_LABEL_H, PLATE_PAD_X, type LabelCandidate, type PlacedLabel } from '../map/labels.ts';
  import { pick } from '../map/pick.ts';
  import { changedIn } from '../map/mapped.ts';
  import { css, readPalette, type Palette } from '../map/palette.ts';
  import { Renderer } from '../map/renderer.ts';
  import { buildScene } from '../map/scene.ts';
  import { isContainer, type MapNode, type Overlap, type Session } from '../types.ts';
  import { describe, facts } from '../format.ts';
  import { accessibleName, markerClass, markerHost } from '../agents.ts';
  import { chipWords, heatWords, LEVEL, overlapRegions, overlapSentence, tone, worstFirst } from '../observe.ts';

  /** Containers this big on screen get their children loaded. */
  const OPEN_PX = 64;
  const FLY_MS = 240;
  /** Breathing room around the whole workspace, as a share of the view. */
  const FIT_MARGIN = 0.006;

  let host: HTMLDivElement;
  let glCanvas: HTMLCanvasElement;
  let labelCanvas: HTMLCanvasElement;

  const cam = new Camera();
  let renderer: Renderer | null = null;
  let failure = $state<string | null>(null);
  let palette: Palette | null = null;
  let framed = false;
  let origin: [number, number] = [0, 0];
  let scene: Float32Array | undefined;
  let sceneDirty = true;
  let frame = 0;
  let fly: { from: View; to: View; start: number } | null = null;
  let openTimer: ReturnType<typeof setTimeout> | null = null;
  const measured = new Map<string, number>();

  let pointer = $state<{ x: number; y: number } | null>(null);
  let card = $state<MapNode | null>(null);
  let cardTimer: ReturnType<typeof setTimeout> | null = null;
  let drag: { x: number; y: number; view: View; moved: boolean } | null = null;
  let dragging = $state(false);

  interface Marker {
    id: string;
    x: number;
    y: number;
    label: string;
    cls: string;
    mono: string;
    /** The session it stands for; the "+n" chip has none. */
    session: string | null;
    glide: boolean;
  }
  /** Agents on the map, placed each frame from the camera. */
  let markers = $state<Marker[]>([]);
  let markerKey = '';
  /**
   * Which region each session's marker last sat on, the file it worked on
   * then, and when it last moved to another file (zooming changes the
   * region but isn't a move, so it doesn't glide).
   */
  const hosts = new Map<string, { host: string; file: string; at: number }>();
  /** Overlaps on the map: a word beside the region's name, since a ring's
   * colour alone says nothing to many people. */
  interface Chip {
    id: string;
    x: number;
    y: number;
    text: string;
    label: string;
    tone: 'warn' | 'crit';
    overlap: string;
  }
  let chips = $state<Chip[]>([]);
  let chipKey = '';
  /** The label plates drawn last, so a chip can sit beside one. */
  let plates = new Map<string, PlacedLabel>();
  /** Dot, gaps and padding of a badge, besides its text. */
  const CHIP_EXTRA = 30;
  const CHIP_H = 22;
  const MARKER = 28;
  const MARKER_GAP = 4;
  const MARKER_PAD = 6;
  const GLIDE_MS = 200;

  const reducedMotion = () => matchMedia('(prefers-reduced-motion: reduce)').matches;

  function request(): void {
    if (!frame) frame = requestAnimationFrame(render);
  }

  function setView(v: View): void {
    cam.set(v);
    request();
    scheduleOpen();
  }

  function render(now: number): void {
    frame = 0;
    if (fly) {
      const t = Math.min(1, (now - fly.start) / FLY_MS);
      cam.set(lerpView(fly.from, fly.to, easeOut(t), cam.width, cam.height));
      if (t < 1) request();
      else {
        fly = null;
        scheduleOpen();
      }
    }
    if (!renderer || !palette) return;
    const graph = app.graph;
    const root = graph.get(graph.root);
    if (root && !framed && cam.width > 1 && cam.height > 1) frameRoot(root);
    // Keep instances near the camera so float32 stays precise at deep zoom.
    const cx = cam.x + cam.width / 2 / cam.scale;
    const cy = cam.y + cam.height / 2 / cam.scale;
    if (Math.hypot(cx - origin[0], cy - origin[1]) * cam.scale > 1e5) {
      origin = [cx, cy];
      sceneDirty = true;
    }
    if (sceneDirty) {
      const built = buildScene(
        {
          graph,
          palette,
          lens: app.lens,
          selected: app.selected,
          hovered: app.hovered,
          origin,
          mapped: app.shownChange,
          heat: app.heat,
          now: app.heatNow,
          overlaps: overlapRegions(graph, app.overlaps),
        },
        scene,
      );
      scene = built.data;
      renderer.upload(built.data, built.count);
      sceneDirty = false;
    }
    const dpr = devicePixelRatio || 1;
    renderer.draw([cam.x - origin[0], cam.y - origin[1]], cam.scale, cam.width, cam.height, dpr, palette);
    drawLabels(dpr);
    placeMarkers();
    placeChips();
  }

  /** The smallest region with room for a chip beside its name, for every
   * overlap that calls for attention. `name` is how wide a region's name
   * is, or null when it isn't showing. */
  function chipHosts(name: (id: string) => number | null): Map<string, Overlap[]> {
    const at = new Map<string, Overlap[]>();
    for (const o of app.loudOverlaps) {
      const text = LEVEL[o.level];
      const seen = new Set<string>();
      for (const f of o.files) {
        if (!tone(f.level)) continue;
        const host = f.target.findLast((id) => {
          const n = app.graph.get(id);
          const w = n ? name(id) : null;
          return !!n && w !== null && w + chipWidth(text) + MARKER + 5 * MARKER_PAD <= n.rect[2] * cam.scale;
        });
        if (!host || seen.has(host)) continue;
        seen.add(host);
        const list = at.get(host);
        if (list) list.push(o);
        else at.set(host, [o]);
      }
    }
    return at;
  }

  function placeChips(): void {
    const out: Chip[] = [];
    for (const [host, list] of chipHosts((id) => plates.get(id)?.w ?? null)) {
      const plate = plates.get(host);
      const worst = [...list].sort(worstFirst)[0];
      if (!plate || !worst) continue;
      const x = plate.x + plate.w + MARKER_PAD;
      const y = plate.y + plate.h / 2 - CHIP_H / 2;
      // Inside the map, like the markers: focusing one never scrolls it.
      if (x < 0 || y < 0 || x + chipWidth(chipWords(list)) > cam.width || y + CHIP_H > cam.height) continue;
      out.push({
        id: host,
        x,
        y,
        text: chipWords(list),
        label: list.map((o) => overlapSentence(o, app.sessions)).join('. '),
        tone: tone(worst.level) ?? 'warn',
        overlap: worst.id,
      });
    }
    const key = out.map((c) => `${c.id}:${Math.round(c.x)}:${Math.round(c.y)}:${c.label}`).join('|');
    if (key !== chipKey) {
      chipKey = key;
      chips = out;
    }
  }

  function chipWidth(text: string): number {
    const key = `r${text}`;
    let w = measured.get(key);
    if (w === undefined) {
      const ctx = labelCanvas.getContext('2d');
      if (!ctx) return 0;
      ctx.font = fonts().repo;
      w = ctx.measureText(text).width;
      measured.set(key, w);
    }
    return w + CHIP_EXTRA;
  }

  /** Puts each live session's marker on its region's top-right corner, or
   * just under a name that's in the way. */
  function placeMarkers(): void {
    const graph = app.graph;
    const live = app.sessions.filter((s) => s.state !== 'ended' && s.target.length > 0);
    const side = (id: string) => {
      const n = graph.get(id);
      return n ? Math.min(n.rect[2], n.rect[3]) * cam.scale : 0;
    };
    const now = performance.now();
    const clash = new Set(
      app.loudOverlaps.filter((o) => o.level === 'conflict').flatMap((o) => [...o.a.sessions, ...o.b.sessions]),
    );
    const groups = new Map<string, Session[]>();
    for (const s of live) {
      const host = markerHost(graph, s, side);
      if (!host) continue;
      const file = s.target[s.target.length - 1] ?? '';
      const prev = hosts.get(s.id);
      if (!prev) hosts.set(s.id, { host, file, at: -Infinity });
      else if (prev.host !== host) hosts.set(s.id, { host, file, at: prev.file !== file ? now : prev.at });
      const g = groups.get(host);
      if (g) g.push(s);
      else groups.set(host, [s]);
    }
    for (const id of [...hosts.keys()]) if (!live.some((s) => s.id === id)) hosts.delete(id);

    const out: Marker[] = [];
    let gliding = false;
    for (const [host, list] of groups) {
      const n = graph.get(host);
      if (!n) continue;
      const [sx, sy] = cam.toScreen(n.rect[0], n.rect[1]);
      const sw = n.rect[2] * cam.scale;
      const sh = n.rect[3] * cam.scale;
      if (sx > cam.width || sy > cam.height || sx + sw < 0 || sy + sh < 0) continue;
      // Corner of the part in view, so a marker stays on screen like a label.
      const right = Math.min(sx + sw, cam.width) - MARKER_PAD;
      let top = Math.max(sy, 0) + MARKER_PAD;
      const across = Math.min(list.length, 3) * (MARKER + MARKER_GAP) - MARKER_GAP;
      const under = Math.min(sy + sh, cam.height) - MARKER;
      for (const p of plates.values()) {
        if (overlaps(p, { x: right - across, y: top, w: across, h: MARKER }) && p.y + p.h + MARKER_GAP <= under) {
          top = p.y + p.h + MARKER_GAP;
        }
      }
      // A marker must fit inside the map: one that sticks out past an edge
      // is invisible when focused, and focusing it would scroll the map.
      const fits = (x: number) => x >= 0 && top + MARKER <= cam.height;
      list.sort((a, b) => Number(b.inbox) - Number(a.inbox) || a.started - b.started);
      const shown = list.length > 3 ? list.slice(0, 2) : list;
      shown.forEach((s, i) => {
        const x = right - MARKER - i * (MARKER + MARKER_GAP);
        if (!fits(x)) return;
        const glide = now - (hosts.get(s.id)?.at ?? -Infinity) < GLIDE_MS + 20;
        gliding ||= glide;
        out.push({
          id: s.id,
          x,
          y: top,
          label: accessibleName(s, clash.has(s.id)),
          cls: markerClass(s, clash.has(s.id)),
          mono: s.monogram,
          session: s.id,
          glide,
        });
      });
      const rest = list.slice(shown.length);
      const x = right - MARKER - 2 * (MARKER + MARKER_GAP);
      if (rest.length && fits(x)) {
        // Agents waiting on you keep their warning inside the chip.
        const waiting = rest.filter((s) => s.inbox).length;
        out.push({
          id: `more:${host}`,
          x,
          y: top,
          label: waiting
            ? `${rest.length} more agents here, ${waiting} ${waiting === 1 ? 'needs' : 'need'} you`
            : `${rest.length} more agents here`,
          cls: waiting ? 'bd-agent bd-agent--waiting' : 'bd-agent bd-agent--done',
          mono: `+${rest.length}`,
          session: null,
          glide: false,
        });
      }
    }
    const key = out.map((m) => `${m.id}:${Math.round(m.x)}:${Math.round(m.y)}:${m.cls}:${m.label}:${m.glide}`).join('|');
    if (key !== markerKey) {
      markerKey = key;
      markers = out;
    }
    if (gliding) setTimeout(request, GLIDE_MS + 40);
  }

  function pickMarker(m: Marker): void {
    // The session as it is now, not as it was when the marker was drawn.
    const s = m.session ? app.sessions.find((x) => x.id === m.session) : undefined;
    if (s?.inbox) {
      app.showSession(s);
      app.openAgents('inbox');
    } else if (s) {
      app.openSession(s.id);
    } else {
      app.openAgents(m.cls.includes('waiting') ? 'inbox' : 'fleet');
    }
  }

  function frameRoot(root: MapNode): void {
    const fit = cam.framing(root.rect, FIT_MARGIN);
    cam.minScale = fit.scale * 0.6;
    cam.maxScale = fit.scale * 20000;
    cam.set(fit);
    framed = true;
    scheduleOpen();
  }

  function fonts(): { plate: string; repo: string } {
    const s = getComputedStyle(document.documentElement);
    const v = (n: string) => s.getPropertyValue(`--${n}`).trim();
    return {
      plate: `${v('map-label-weight')} ${v('map-label-size')} ${v('font-sans')}`,
      repo: `${v('title-weight')} ${v('label-size')} ${v('font-display')}`,
    };
  }

  function drawLabels(dpr: number): void {
    const ctx = labelCanvas.getContext('2d');
    if (!ctx || !palette) return;
    const w = Math.round(cam.width * dpr);
    const h = Math.round(cam.height * dpr);
    if (labelCanvas.width !== w || labelCanvas.height !== h) {
      labelCanvas.width = w;
      labelCanvas.height = h;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, cam.width, cam.height);
    const graph = app.graph;
    const hidden = graph.groupHidden();
    const f = fonts();
    const measure = (text: string, repo: boolean) => {
      const key = `${repo ? 'r' : 'p'}${text}`;
      let m = measured.get(key);
      if (m === undefined) {
        ctx.font = repo ? f.repo : f.plate;
        m = ctx.measureText(text).width;
        measured.set(key, m);
      }
      return m;
    };
    const fit = (text: string, repo: boolean, max: number) => {
      let lo = 0;
      let hi = text.length;
      while (lo < hi) {
        const mid = Math.ceil((lo + hi) / 2);
        if (measure(`${text.slice(0, mid)}…`, repo) <= max) lo = mid;
        else hi = mid - 1;
      }
      return lo >= 2 ? `${text.slice(0, lo)}…` : '';
    };

    const named = (id: string): number | null => {
      const n = graph.get(id);
      if (!n || n.kind === 'workspace' || (n.kind === 'group' && hidden)) return null;
      return measure(n.name, n.kind === 'repo' || n.kind === 'group') + 2 * PLATE_PAD_X;
    };
    const chipped = chipHosts(named);
    const candidates: LabelCandidate[] = [];
    for (const n of graph.nodes.values()) {
      if (n.kind === 'workspace' || (n.kind === 'group' && hidden)) continue;
      let [sx, sy] = cam.toScreen(n.rect[0], n.rect[1]);
      let sw = n.rect[2] * cam.scale;
      let sh = n.rect[3] * cam.scale;
      if (sx > cam.width || sy > cam.height || sx + sw < 0 || sy + sh < 0) continue;
      const file = n.kind === 'file';
      if (sw < (file ? MIN_FILE_LABEL_W : 40) || sh < MIN_LABEL_H) continue;
      if (!file) {
        // Containers keep their name in view while you're inside them.
        const nx = clamp(sx, 0, sx + sw - 40);
        const ny = clamp(sy, 0, sy + sh - MIN_LABEL_H);
        sw -= nx - sx;
        sh -= ny - sy;
        sx = nx;
        sy = ny;
      }
      const repo = n.kind === 'repo' || n.kind === 'group';
      const chip = chipped.get(n.id);
      candidates.push({
        id: n.id,
        text: n.name,
        x: sx,
        y: sy,
        w: sw,
        h: sh,
        repo,
        beside: chip ? MARKER_PAD + chipWidth(chipWords(chip)) : 0,
        priority:
          (repo ? 1e15 : 0) + Math.log2(1 + changedIn(n, app.shownChange).lines) * 1e9 + (file ? 0 : 1e8) + Math.min(sw * sh, 1e7),
      });
    }
    const labels = placeLabels(candidates, measure, fit);
    plates = new Map(labels.map((l) => [l.id, l]));
    for (const l of labels) {
      ctx.fillStyle = css(palette.raised);
      ctx.beginPath();
      ctx.roundRect(l.x, l.y, l.w, l.h, 4);
      ctx.fill();
      if (l.id === app.selected) {
        ctx.strokeStyle = css(palette.accent);
        ctx.lineWidth = 1;
        ctx.stroke();
      }
      ctx.fillStyle = css(palette.ink);
      ctx.font = l.repo ? f.repo : f.plate;
      ctx.textBaseline = 'middle';
      ctx.fillText(l.text, l.x + PLATE_PAD_X, l.y + l.h / 2 + 0.5);
    }
  }

  /** Loads children of containers that are big enough to show them. */
  function scheduleOpen(): void {
    if (openTimer) clearTimeout(openTimer);
    openTimer = setTimeout(openVisible, 90);
  }

  function openVisible(): void {
    const graph = app.graph;
    const [vx, vy, vw, vh] = cam.visible();
    const want: [string, number][] = [];
    for (const n of graph.nodes.values()) {
      if (!isContainer(n.kind) || n.kids === 0 || graph.opened.has(n.id)) continue;
      const [x, y, w, h] = n.rect;
      if (x > vx + vw || y > vy + vh || x + w < vx || y + h < vy) continue;
      const side = Math.min(w, h) * cam.scale;
      if (side >= OPEN_PX || n.kind === 'group' || n.kind === 'workspace') want.push([n.id, w * h]);
    }
    if (!want.length) return;
    want.sort((a, b) => b[1] - a[1]);
    app.openContainers(want.slice(0, 300).map((w) => w[0]));
  }

  /** How much of the map's left side the agents panel hides, when enough
   * is left beside it to show anything. */
  const covered = (): number => (app.agents && app.covered < cam.width * 0.6 ? app.covered : 0);

  function flyTo(id: string): void {
    const n = app.graph.get(id);
    if (!n) return;
    const target = cam.framing(n.rect, n.kind === 'file' ? 0.3 : 0.06, covered());
    if (reducedMotion()) {
      setView(target);
      return;
    }
    fly = { from: { x: cam.x, y: cam.y, scale: cam.scale }, to: target, start: performance.now() };
    request();
  }

  function reveal(id: string): void {
    const n = app.graph.get(id);
    if (!n) return;
    const [x, y] = cam.toScreen(n.rect[0], n.rect[1]);
    const w = n.rect[2] * cam.scale;
    const h = n.rect[3] * cam.scale;
    const inView = x >= covered() && y >= 0 && x + w <= cam.width && y + h <= cam.height;
    if (!inView || Math.min(w, h) < 8) flyTo(id);
    else request();
  }

  function zoom(factor: number, sx = cam.width / 2, sy = cam.height / 2): void {
    fly = null;
    setView(cam.zoomAround(sx, sy, factor));
  }

  function fit(): void {
    const root = app.graph.get(app.graph.root);
    if (!root) return;
    const target = cam.framing(root.rect, FIT_MARGIN, covered());
    if (reducedMotion()) setView(target);
    else {
      fly = { from: { x: cam.x, y: cam.y, scale: cam.scale }, to: target, start: performance.now() };
      request();
    }
  }

  function local(e: { clientX: number; clientY: number }): [number, number] {
    const r = host.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }

  function nodeAt(sx: number, sy: number): MapNode | null {
    const [wx, wy] = cam.toWorld(sx, sy);
    return pick(app.graph, wx, wy, cam.scale);
  }

  function onPointerDown(e: PointerEvent): void {
    if (e.button !== 0) return;
    host.setPointerCapture(e.pointerId);
    const [x, y] = local(e);
    drag = { x, y, view: { x: cam.x, y: cam.y, scale: cam.scale }, moved: false };
  }

  function onPointerMove(e: PointerEvent): void {
    const [x, y] = local(e);
    if (drag) {
      const dx = x - drag.x;
      const dy = y - drag.y;
      if (!drag.moved && Math.hypot(dx, dy) > 3) {
        drag.moved = true;
        dragging = true;
        fly = null;
        hover(null);
      }
      if (drag.moved) {
        setView({ scale: drag.view.scale, x: drag.view.x - dx / drag.view.scale, y: drag.view.y - dy / drag.view.scale });
      }
      return;
    }
    pointer = { x, y };
    hover(nodeAt(x, y));
  }

  function onPointerUp(e: PointerEvent): void {
    if (!drag) return;
    const wasClick = !drag.moved;
    drag = null;
    dragging = false;
    host.releasePointerCapture(e.pointerId);
    if (wasClick) {
      const [x, y] = local(e);
      const n = nodeAt(x, y);
      app.select(n?.id ?? null);
      host.focus({ preventScroll: true });
    }
  }

  function onDoubleClick(e: MouseEvent): void {
    const [x, y] = local(e);
    const n = nodeAt(x, y);
    if (n) {
      app.select(n.id);
      flyTo(n.id);
    }
  }

  function onWheel(e: WheelEvent): void {
    e.preventDefault();
    const [x, y] = local(e);
    const mouseWheel = e.deltaMode !== 0 || (e.deltaX === 0 && Number.isInteger(e.deltaY) && Math.abs(e.deltaY) >= 40);
    if (e.ctrlKey || mouseWheel) {
      const k = e.ctrlKey ? 0.012 : 0.0025;
      const unit = e.deltaMode === 1 ? 16 : 1;
      zoom(Math.exp(-e.deltaY * unit * k), x, y);
    } else {
      fly = null;
      setView({ scale: cam.scale, x: cam.x + e.deltaX / cam.scale, y: cam.y + e.deltaY / cam.scale });
    }
  }

  function hover(n: MapNode | null): void {
    const id = n?.id ?? null;
    if (app.hovered !== id) app.hovered = id;
    if (cardTimer) clearTimeout(cardTimer);
    card = null;
    if (n) cardTimer = setTimeout(() => (card = app.graph.get(id) ?? null), 140);
  }

  function onLeave(): void {
    pointer = null;
    hover(null);
  }

  onMount(() => {
    try {
      renderer = new Renderer(glCanvas);
    } catch (e) {
      failure = e instanceof Error ? e.message : String(e);
      return;
    }
    palette = readPalette();
    const resize = new ResizeObserver(() => {
      const r = host.getBoundingClientRect();
      const before = { w: cam.width, h: cam.height };
      cam.width = Math.max(1, r.width);
      cam.height = Math.max(1, r.height);
      // Keep the centre where it was.
      cam.x -= (cam.width - before.w) / 2 / cam.scale;
      cam.y -= (cam.height - before.h) / 2 / cam.scale;
      request();
      scheduleOpen();
    });
    resize.observe(host);
    host.addEventListener('wheel', onWheel, { passive: false });
    const scheme = matchMedia('(prefers-color-scheme: dark)');
    const repaint = () =>
      requestAnimationFrame(() => {
        palette = readPalette();
        sceneDirty = true;
        request();
      });
    scheme.addEventListener('change', repaint);
    document.fonts?.ready.then(() => {
      measured.clear();
      request();
    });
    app.controls = { flyTo, reveal, fit, zoom: (f) => zoom(f) };
    return () => {
      resize.disconnect();
      host.removeEventListener('wheel', onWheel);
      scheme.removeEventListener('change', repaint);
      if (frame) cancelAnimationFrame(frame);
      app.controls = null;
    };
  });

  // Sessions moved or changed state: place their markers again.
  $effect(() => {
    void app.sessions;
    request();
  });

  // Two of them began to clash, or stopped: rings and chips.
  $effect(() => {
    void app.overlaps;
    sceneDirty = true;
    request();
  });

  // An agent wrote, or a colour is due to fade. Only one lens shows it.
  $effect(() => {
    void app.heatRev;
    if (app.lens !== 'agents') return;
    sceneDirty = true;
    request();
  });

  // Data, selection, hover or lens changed: rebuild instances.
  $effect(() => {
    void app.rev;
    void app.selected;
    void app.hovered;
    void app.lens;
    void app.mapped;
    sceneDirty = true;
    request();
    scheduleOpen();
  });

  // A new workspace: frame it again.
  $effect(() => {
    void app.ws;
    framed = false;
    measured.clear();
  });

  // Theme changed: reread the palette once the attribute has applied.
  $effect(() => {
    void app.theme;
    requestAnimationFrame(() => {
      palette = readPalette();
      sceneDirty = true;
      request();
    });
  });

  const selectedNode = $derived.by(() => {
    void app.rev;
    return app.graph.get(app.selected) ?? null;
  });
  /** Under the Agents lens, what its colour says, in words. */
  const heatOf = (id: string): string | null => {
    void app.heatRev;
    return app.lens === 'agents' ? heatWords(app.heat.get(id), app.heatNow) : null;
  };
  const announcement = $derived(
    selectedNode ? [describe(app.graph, selectedNode, app.shownChange), heatOf(selectedNode.id)].filter(Boolean).join(' · ') : '',
  );
  const label = $derived(
    `Map of ${app.workspace?.name ?? 'the workspace'}. Arrow keys move between regions, Enter zooms in, Escape goes up a level.`,
  );
</script>

<!-- The map is one keyboard-driven widget: arrows, Enter and Escape move through it. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div
  class="map"
  class:dragging
  bind:this={host}
  role="application"
  aria-roledescription="map"
  aria-label={label}
  tabindex="0"
  onpointerdown={onPointerDown}
  onpointermove={onPointerMove}
  onpointerup={onPointerUp}
  onpointercancel={onPointerUp}
  onpointerleave={onLeave}
  ondblclick={onDoubleClick}
>
  <canvas bind:this={glCanvas} aria-hidden="true"></canvas>
  <canvas bind:this={labelCanvas} class="labels" aria-hidden="true"></canvas>

  {#if failure}
    <p class="failure">{failure}</p>
  {/if}

  {#if card && pointer && !dragging}
    <div
      class="hovercard"
      style:left="{Math.min(pointer.x + 14, cam.width - 280)}px"
      style:top="{Math.min(pointer.y + 16, cam.height - 84)}px"
    >
      <strong>{card.name}</strong>
      <span class="path">{app.graph.displayPath(card.id)}</span>
      {#if heatOf(card.id)}<span>{heatOf(card.id)}</span>{/if}
      <span class="facts">{facts(card, app.shownChange)}</span>
    </div>
  {/if}

  <div class="markers" role="group" aria-label="Agents on the map">
    {#each markers as m (m.id)}
      <button
        class="{m.cls} marker"
        class:glide={m.glide}
        style:transform="translate({m.x}px, {m.y}px)"
        aria-label={m.label}
        title={m.label}
        onpointerdown={(e) => e.stopPropagation()}
        ondblclick={(e) => e.stopPropagation()}
        onclick={() => pickMarker(m)}>{m.mono}</button
      >
    {/each}
  </div>

  {#if chips.length}
    <div class="markers" role="group" aria-label="Overlaps on the map">
      {#each chips as c (c.id)}
        <button
          class="bd-badge bd-badge--{c.tone} marker chip"
          style:transform="translate({c.x}px, {c.y}px)"
          aria-label={c.label}
          title={c.label}
          onpointerdown={(e) => e.stopPropagation()}
          ondblclick={(e) => e.stopPropagation()}
          onclick={() => app.openOverlap(c.overlap)}>{c.text}</button
        >
      {/each}
    </div>
  {/if}

  <div class="sr-only" aria-live="polite">{announcement}</div>
</div>

<style>
  .map {
    position: absolute;
    inset: 0;
    /* clip, not hidden: nothing (focus included) may scroll the map. */
    overflow: clip;
    background: var(--surface);
    cursor: default;
    touch-action: none;
    outline: none;
  }
  .map:focus-visible {
    box-shadow: inset 0 0 0 var(--stroke-strong) var(--accent);
  }
  .map.dragging {
    cursor: grabbing;
  }
  canvas {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    display: block;
  }
  .labels {
    pointer-events: none;
  }
  .hovercard {
    position: absolute;
    z-index: 2;
    max-width: 280px;
    display: grid;
    gap: 2px;
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-md);
    background: var(--surface-raised);
    box-shadow: var(--shadow-pop);
    font: var(--body-sm);
    color: var(--ink);
    pointer-events: none;
  }
  .hovercard strong {
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .path {
    font: var(--code-sm);
    color: var(--ink-muted);
    overflow-wrap: anywhere;
  }
  .facts {
    color: var(--ink-muted);
    font-variant-numeric: tabular-nums;
  }
  .markers {
    position: absolute;
    inset: 0;
    pointer-events: none;
    z-index: 1;
  }
  .marker {
    position: absolute;
    left: 0;
    top: 0;
    padding: 0;
    border: 0;
    pointer-events: auto;
    cursor: pointer;
  }
  .chip {
    height: 22px;
    padding: 0 var(--space-2);
    border: 1px solid;
    white-space: nowrap;
  }
  .marker.glide {
    transition: transform 200ms cubic-bezier(0.2, 0.8, 0.2, 1);
  }
  .marker:focus-visible {
    outline: var(--stroke-strong) solid var(--accent);
    outline-offset: 2px;
  }
  .failure {
    position: absolute;
    inset: 0;
    margin: auto;
    height: fit-content;
    max-width: 40ch;
    text-align: center;
    font: var(--body);
    color: var(--ink);
  }
</style>
