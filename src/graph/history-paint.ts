import type { RenderTheme } from './canvas-renderer.ts';
import type { HistoryIndex } from './history-index.ts';
import type { Camera, MapMode } from './history-navigation.ts';
import { metroTrack, sceneWindow, type HistoryScene, type Station } from './history-scene.ts';

export interface Hit {
  x: number;
  y: number;
  w: number;
  h: number;
  station?: Station;
  district?: string;
  path?: string;
  cluster?: Station;
}

interface Drawing {
  mode: MapMode;
  scene: HistoryScene;
  camera: Camera;
  history: HistoryIndex;
  theme: RenderTheme;
  selected: Set<string>;
  highlights: Set<string>;
  route: Map<string, string>;
  target?: string;
  group?: string;
  overlay: boolean;
  unclassified: string;
  font: number;
  paths?: [string, number][];
  pathLabel?: string;
}

export function colorNumber(line: string): number {
  let color = 0;
  for (let i = 0; i < line.length; i++) color = (color * 31 + line.charCodeAt(i)) >>> 0;
  return color;
}

/** Canvas fillText's maxWidth squeezes glyphs in WebKit. Keep the font intact instead. */
function fitText(
  ctx: CanvasRenderingContext2D,
  text: string,
  width: number,
  keepEnd = false,
): string {
  if (ctx.measureText(text).width <= width) return text;
  if (width < ctx.measureText('…').width) return '';
  const letters = Array.from(text);
  const shorten = (length: number) => {
    const suffix = keepEnd ? Math.ceil(length * 0.65) : 0;
    return (
      letters.slice(0, length - suffix).join('') +
      '…' +
      letters.slice(letters.length - suffix).join('')
    );
  };
  let lo = 0;
  let hi = letters.length;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (ctx.measureText(shorten(mid)).width <= width) lo = mid;
    else hi = mid;
  }
  return shorten(lo);
}

export function paintScene(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  drawing: Drawing,
): Hit[] {
  const { mode, scene, camera, theme, history, selected, highlights, route, group, font } = drawing;
  const { x, y, zoom } = camera;
  const hits: Hit[] = [];
  const color = (id: string) => theme.laneColors[colorNumber(id) % theme.laneColors.length];
  ctx.fillStyle = theme.background;
  ctx.fillRect(0, 0, width, height);
  ctx.font = `500 ${Math.max(12, font)}px system-ui`;
  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  const details = new Set<string>();
  const selectedRegions = new Set(Array.from(selected, (id) => scene.byOid.get(id)?.line));
  const matchingRegions = new Set(Array.from(highlights, (id) => scene.byOid.get(id)?.line));
  for (const area of scene.districts) {
    const cx = x + area.x * zoom;
    const cy = y + area.y * zoom;
    const w = 340 * zoom;
    const h = 250 * zoom;
    if (cx + w < 0 || cy + h < 0 || cx - w > width || cy - h > height) continue;
    const paths = group === area.name ? drawing.paths : undefined;
    const overview =
      zoom < area.detailZoom || (!drawing.overlay && zoom < (paths?.length ? 2.6 : 1.55));
    if (!overview) details.add(area.name);
    const active = selectedRegions.has(area.name);
    const match = matchingRegions.has(area.name);
    ctx.beginPath();
    ctx.roundRect(cx - w / 2, cy - h / 2, w, h, Math.min(10, w / 4));
    ctx.fillStyle = color(area.name);
    ctx.globalAlpha = group === area.name || match ? 0.16 : 0.055;
    ctx.fill();
    ctx.globalAlpha = 1;
    ctx.lineWidth = group === area.name || active ? 2 : 1;
    ctx.strokeStyle = color(area.name);
    ctx.globalAlpha = group === area.name || active || match ? 1 : 0.46;
    ctx.stroke();
    ctx.globalAlpha = 1;
    if (overview) hits.push({ x: cx, y: cy, w: w / 2, h: h / 2, district: area.name });
    ctx.fillStyle = theme.textColor;
    const name = `${active ? '◆ ' : ''}${match ? '★ ' : ''}${area.name || drawing.unclassified}`;
    const count = area.members.length;
    if (!overview || w < 125) {
      ctx.fillText(
        fitText(ctx, `${name} · ${count}`, w * 0.95),
        cx,
        overview ? cy : cy - h / 2 + 16,
      );
      continue;
    }
    const left = cx - w / 2 + 13;
    const right = cx + w / 2 - 13;
    const top = cy - h / 2;
    ctx.save();
    ctx.textAlign = 'left';
    ctx.font = `600 ${Math.max(13, font)}px system-ui`;
    ctx.fillText(
      fitText(ctx, name, right - left - ctx.measureText(String(count)).width - 10),
      left,
      top + 20,
    );
    ctx.textAlign = 'right';
    ctx.fillStyle = color(area.name);
    ctx.fillText(String(count), right, top + 20);
    ctx.globalAlpha = 0.18;
    ctx.fillRect(left, top + 36, right - left, 3);
    ctx.globalAlpha = 1;
    ctx.fillRect(left, top + 36, ((right - left) * count) / scene.byOid.size, 3);
    ctx.textAlign = 'left';
    ctx.font = `400 ${Math.max(12, font)}px system-ui`;
    if (paths?.length && h > 120) {
      ctx.fillStyle = theme.textColor;
      ctx.fillText(fitText(ctx, drawing.pathLabel!, right - left), left, top + 60);
      for (const [i, [path, total]] of paths.slice(0, Math.floor((h - 75) / 28)).entries()) {
        const row = top + 88 + i * 28;
        ctx.fillStyle = color(area.name);
        ctx.globalAlpha = 0.18;
        ctx.fillRect(left, row - 11, ((right - left) * total) / count, 22);
        ctx.globalAlpha = 1;
        ctx.fillStyle = theme.textColor;
        ctx.textAlign = 'left';
        ctx.fillText(fitText(ctx, path, right - left - 60, true), left + 5, row);
        ctx.textAlign = 'right';
        ctx.fillText(String(total), right, row);
        hits.push({ x: cx, y: row, w: w / 2 - 13, h: 12, path });
      }
      ctx.restore();
      continue;
    }
    const rows = Math.min(area.examples.length, Math.floor((h - 55) / 25));
    for (let i = 0; i < rows; i++) {
      const oid = area.examples[i];
      const commit = history.byOid.get(oid)!;
      const row = top + 60 + i * 25;
      ctx.fillStyle = color(area.name);
      ctx.fillText(commit.parentIds.length > 1 ? '◆' : '●', left, row);
      ctx.fillStyle = theme.textColor;
      const summary = commit.summary.replace(/^\w+(\([^)]+\))?!?:\s+/, '');
      ctx.fillText(fitText(ctx, summary || commit.shortId, right - left - 18), left + 18, row);
      hits.push({ x: cx, y: row, w: w / 2 - 13, h: 11, station: scene.byOid.get(oid) });
    }
    ctx.restore();
  }
  if (mode === 'atlas' && !details.size) return hits;
  // Below four pixels per stop, show zoomable ranges instead of overlapping
  // hit targets. River and Metro stations are in strictly decreasing x order.
  if (mode !== 'atlas' && zoom * 112 < 4) {
    const step = zoom * 112;
    const stride = Math.ceil(70 / step);
    const first = Math.max(0, Math.floor((x - width) / (step * stride)) * stride);
    const marked = new Set<number>();
    const mark = (id: string) => {
      const p = scene.byOid.get(id);
      if (p) marked.add(Math.floor(-p.x / (112 * stride)));
    };
    selected.forEach(mark);
    highlights.forEach(mark);
    if (drawing.target) mark(drawing.target);
    for (let i = first; i < scene.points.length && x - i * step >= 0; i += stride) {
      const end = Math.min(i + stride, scene.points.length);
      const point = scene.points[Math.floor((i + end) / 2)];
      const cx = x + point.x * zoom;
      const cy = y + point.y * zoom;
      const w = Math.max(12, ((end - i) * step) / 2 - 2);
      if (cy < -14 || cy > height + 14) continue;
      ctx.fillStyle = color(point.line);
      ctx.globalAlpha = 0.23;
      ctx.fillRect(cx - w, cy - 14, w * 2, 28);
      ctx.globalAlpha = 1;
      ctx.fillStyle = theme.textColor;
      const count =
        scene.points[end - 1].offset! -
        scene.points[i].offset! +
        (scene.points[end - 1].members?.length ?? 1);
      ctx.fillText(`${marked.has(i / stride) ? '★ ' : ''}${count}`, cx, cy);
      hits.push({ x: cx, y: cy, w, h: 14, cluster: point });
    }
    return hits;
  }
  const window = sceneWindow(
    scene,
    (-x - 90) / zoom,
    (-y - 60) / zoom,
    (width + 180) / zoom,
    (height + 120) / zoom,
  );
  ctx.lineJoin = 'round';
  ctx.lineCap = 'round';
  const endpoints = new Map<Station, [number, number][]>();
  function endpoint(point: Station, dx: number, dy: number): void {
    const length = Math.hypot(dx, dy);
    const stubs = endpoints.get(point) ?? [];
    stubs.push([(dx * 13) / length, (dy * 13) / length]);
    endpoints.set(point, stubs);
  }
  if (mode !== 'atlas' || drawing.overlay) {
    for (const code of window) {
      if (code >= 0) continue;
      const edge = scene.edges[-code - 1];
      const a = scene.byOid.get(edge.parent)!;
      const b = scene.byOid.get(edge.child)!;
      if (mode === 'atlas' && (!details.has(a.line) || !details.has(b.line))) continue;
      const ax = x + a.x * zoom;
      const ay = y + a.y * zoom;
      const bx = x + b.x * zoom;
      const by = y + b.y * zoom;
      const track = scene.tracks.get(edge);
      const ty = track === undefined ? ay : y + track * zoom;
      const pad = mode === 'atlas' ? 32 : 12;
      if (
        Math.max(ax, bx) < -pad ||
        Math.min(ax, bx) > width + pad ||
        Math.max(ay, by, ty) < -pad ||
        Math.min(ay, by, ty) > height + pad
      )
        continue;
      const line = edge.number === 1 ? b.line : a.line;
      const traced = route.get(edge.parent) === edge.child;
      const size = mode === 'river' ? Math.max(1.5, Math.min(5, 7 * zoom)) : 3;
      const middle = (ax + bx) / 2;
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      if (mode === 'river') {
        if (track === undefined) ctx.bezierCurveTo(middle, ay, middle, by, bx, by);
        else {
          const bend = 40 * zoom;
          ctx.bezierCurveTo(ax + bend, ay, ax + bend, ty, ax + 2 * bend, ty);
          ctx.lineTo(bx - 2 * bend, ty);
          ctx.bezierCurveTo(bx - bend, ty, bx - bend, by, bx, by);
        }
      } else if (mode === 'metro') {
        for (const [tx, ty] of metroTrack(a, b, track)) ctx.lineTo(x + tx * zoom, y + ty * zoom);
      } else {
        // Two interleaved collinear edges must not paint a shared segment.
        const bend = Math.min(0.35, 64 / Math.hypot(bx - ax, by - ay));
        const cx = middle - (by - ay) * bend;
        const cy = (ay + by) / 2 + (bx - ax) * bend;
        ctx.quadraticCurveTo(cx, cy, bx, by);
        endpoint(a, cx - ax, cy - ay);
        endpoint(b, cx - bx, cy - by);
      }
      ctx.strokeStyle = theme.background;
      ctx.lineWidth = size + (mode === 'river' ? 2 : 4);
      ctx.stroke();
      ctx.globalAlpha = traced
        ? 1
        : route.size || (group !== undefined && group !== line)
          ? 0.22
          : 0.8;
      ctx.strokeStyle = traced ? theme.textColor : color(line);
      ctx.lineWidth = size + (traced ? 2 : 0);
      if (edge.number > 1) ctx.setLineDash([8, 5]);
      ctx.stroke();
      ctx.setLineDash([]);
      if (mode === 'metro' && zoom > 0.38) {
        const arrow = bx - 10 * zoom;
        ctx.beginPath();
        ctx.moveTo(arrow - 5, by - 4);
        ctx.lineTo(arrow, by);
        ctx.lineTo(arrow - 5, by + 4);
        ctx.stroke();
      }
      ctx.globalAlpha = 1;
    }
  }
  const priority: Station[] = [];
  const captions: { point: Station; text: string; rank: number; below: boolean }[] = [];
  const compressed = mode !== 'atlas' && zoom < 0.36;
  function station(p: Station, active: boolean): void {
    const px = x + p.x * zoom;
    const py = y + p.y * zoom;
    const commit = history.byOid.get(p.oid)!;
    const refs = history.refsByCommit[p.oid]?.map((r) => r.shorthand).join(', ');
    const hit = highlights.has(p.oid) || p.members?.some((oid) => highlights.has(oid));
    const merge = commit.parentIds.length > 1;
    const onRoute = route.has(p.oid);
    const radius = active ? 8 : compressed ? 3 : merge || p.interchange ? 6 : 4;
    const label = p.members ? `${p.members.length}` : commit.shortId;
    if (mode === 'atlas' && drawing.overlay) {
      // Break crossing lines at every station, then reconnect only real endpoints.
      ctx.beginPath();
      ctx.arc(px, py, 13, 0, Math.PI * 2);
      ctx.fillStyle = theme.background;
      ctx.fill();
      ctx.beginPath();
      for (const [dx, dy] of endpoints.get(p) ?? []) {
        ctx.moveTo(px, py);
        ctx.lineTo(px + dx, py + dy);
      }
      ctx.lineWidth = 3;
      ctx.strokeStyle = color(p.line);
      ctx.stroke();
    }
    if (p.boundaries) {
      ctx.fillStyle = theme.textColor;
      ctx.fillText('…', compressed ? px : px - 20, compressed ? py - 14 : py);
    }
    ctx.globalAlpha =
      active || onRoute || hit || group === undefined || group === p.line ? 1 : 0.32;
    ctx.beginPath();
    const badge = p.members && !compressed;
    if (badge) ctx.roundRect(px - 17, py - 10, 34, 20, 7);
    else if (merge) {
      ctx.moveTo(px, py - radius - 2);
      ctx.lineTo(px + radius + 2, py);
      ctx.lineTo(px, py + radius + 2);
      ctx.lineTo(px - radius - 2, py);
      ctx.closePath();
    } else ctx.arc(px, py, radius, 0, Math.PI * 2);
    ctx.fillStyle = active ? theme.textColor : theme.background;
    ctx.fill();
    ctx.lineWidth = active || hit || onRoute ? 4 : 2;
    ctx.strokeStyle = color(p.line);
    ctx.stroke();
    const target = drawing.target === p.oid;
    if (hit || active || target) {
      ctx.beginPath();
      ctx.strokeStyle = theme.textColor;
      ctx.lineWidth = 1.5;
      ctx.arc(px, py, badge ? 21 : radius + 5, 0, Math.PI * 2);
      ctx.stroke();
    }
    const detailed = mode === 'atlas' ? zoom > 2.8 : zoom >= 0.6;
    if (badge) {
      ctx.fillStyle = active ? theme.background : theme.textColor;
      ctx.fillText(label, px, py);
    }
    if (
      active ||
      target ||
      hit ||
      ((group === undefined || group === p.line) && (refs || detailed))
    ) {
      const title = refs || (badge ? '' : label);
      if (title)
        captions.push({
          point: p,
          text: `${hit ? '★ ' : ''}${title}`,
          rank: active ? 0 : target ? 1 : hit ? 2 : refs ? 3 : 5,
          below: false,
        });
      if (!p.members && (active || detailed)) {
        const text = commit.summary.replace(/^Merge pull request (#\d+) from [^/]+\//i, '$1 · ');
        captions.push({ point: p, text, rank: active ? 2 : 4, below: true });
      }
    }
    ctx.globalAlpha = 1;
    hits.push({ x: px, y: py, w: badge ? 19 : 12, h: 13, station: p });
  }
  for (const code of window) {
    if (code < 0) continue;
    const p = scene.points[code];
    const px = x + p.x * zoom;
    const py = y + p.y * zoom;
    if (px < -90 || px > width + 90 || py < -60 || py > height + 60) continue;
    if (mode === 'atlas' && !details.has(p.line)) continue;
    if (selected.has(p.oid) || p.members?.some((oid) => selected.has(oid))) priority.push(p);
    else station(p, false);
  }
  for (const p of priority) station(p, true);
  // Place labels in screen space, reserving stations first and skipping crowded captions.
  const occupied = hits.filter((h) => h.station);
  const halfHeight = Math.ceil(Math.max(12, font) / 2) + 4;
  const limit = Math.max(1, Math.floor((width * height) / 4200));
  let placed = 0;
  for (const { point, text, rank, below } of captions.sort((a, b) => a.rank - b.rank)) {
    if (placed >= limit) break;
    const px = x + point.x * zoom;
    const py = y + point.y * zoom;
    if (px < 0 || py < 0 || px > width || py > height) continue;
    const title = fitText(ctx, text, Math.min(width - 26, rank <= 3 ? 208 : 140), !below);
    if (!title) continue;
    const w = Math.ceil(ctx.measureText(title).width / 2) + 7;
    const cx = Math.max(w + 4, Math.min(width - w - 4, px));
    for (const side of below ? [1] : [-1, 1]) {
      const cy = py + side * (halfHeight + 17);
      if (cy < halfHeight + 3 || cy > height - halfHeight - 3) continue;
      if (
        occupied.some(
          (h) => Math.abs(h.x - cx) < h.w + w + 3 && Math.abs(h.y - cy) < h.h + halfHeight + 2,
        )
      )
        continue;
      ctx.beginPath();
      ctx.roundRect(cx - w, cy - halfHeight, w * 2, halfHeight * 2, 5);
      ctx.fillStyle = theme.background;
      ctx.fill();
      if (rank <= 3) {
        ctx.strokeStyle = color(point.line);
        ctx.lineWidth = 1;
        ctx.stroke();
      }
      ctx.fillStyle = theme.textColor;
      ctx.fillText(title, cx, cy);
      const box = { x: cx, y: cy, w, h: halfHeight, station: point };
      occupied.push(box);
      hits.push(box);
      placed++;
      break;
    }
  }
  return hits;
}
