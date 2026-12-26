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
}

export function colorNumber(line: string): number {
  let color = 0;
  for (let i = 0; i < line.length; i++) color = (color * 31 + line.charCodeAt(i)) >>> 0;
  return color;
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
  ctx.font = `500 ${font}px system-ui`;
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
    const overview = zoom < area.detailZoom;
    if (!overview) details.add(area.name);
    const active = selectedRegions.has(area.name);
    const match = matchingRegions.has(area.name);
    ctx.beginPath();
    ctx.roundRect(cx - w / 2, cy - h / 2, w, h, Math.min(18, w / 4));
    ctx.fillStyle = color(area.name);
    ctx.globalAlpha = group === area.name || match ? 0.23 : 0.09;
    ctx.fill();
    ctx.globalAlpha = 1;
    ctx.lineWidth = group === area.name || active ? 3 : 1;
    ctx.strokeStyle = color(area.name);
    ctx.stroke();
    ctx.fillStyle = theme.textColor;
    const label = `${active ? '◆ ' : ''}${match ? '★ ' : ''}${area.name || drawing.unclassified} · ${area.members.length}`;
    ctx.fillText(label, cx, overview ? cy : cy - h / 2 + 16, w * 0.95);
    hits.push({ x: cx, y: cy, w: w / 2, h: h / 2, district: area.name });
  }
  if (mode === 'atlas' && !details.size && !drawing.overlay) return hits;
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
      const pad = mode === 'atlas' ? 32 : 0;
      if (
        Math.max(ax, bx) < -pad ||
        Math.min(ax, bx) > width + pad ||
        Math.max(ay, by, ty) < -pad ||
        Math.min(ay, by, ty) > height + pad
      )
        continue;
      const line = edge.number === 1 ? b.line : a.line;
      const traced = route.get(edge.parent) === edge.child;
      const size = mode === 'river' ? 9 : 3;
      const middle = (ax + bx) / 2;
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      if (mode === 'river') {
        ctx.bezierCurveTo(middle, ay, middle, by, bx, by);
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
      ctx.lineWidth = size + 4;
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
  function station(p: Station, active: boolean): void {
    const px = x + p.x * zoom;
    const py = y + p.y * zoom;
    const commit = history.byOid.get(p.oid)!;
    const refs = history.refsByCommit[p.oid]?.map((r) => r.shorthand).join(', ');
    const hit = highlights.has(p.oid) || p.members?.some((oid) => highlights.has(oid));
    const merge = commit.parentIds.length > 1;
    const onRoute = route.has(p.oid);
    const radius = active ? 9 : merge || p.interchange ? 7 : 5;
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
      ctx.fillText('…', px - 20, py);
    }
    ctx.globalAlpha =
      active || onRoute || hit || group === undefined || group === p.line ? 1 : 0.32;
    ctx.beginPath();
    if (p.members) ctx.roundRect(px - 19, py - 11, 38, 22, 9);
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
    if (p.interchange || hit || active || drawing.target === p.oid) {
      ctx.beginPath();
      ctx.strokeStyle = theme.textColor;
      ctx.lineWidth = 1.5;
      ctx.arc(px, py, p.members ? 23 : radius + 5, 0, Math.PI * 2);
      ctx.stroke();
    }
    const detailed = mode === 'atlas' ? zoom > 2.8 : zoom >= 0.8;
    if (p.members) {
      ctx.fillStyle = active ? theme.background : theme.textColor;
      ctx.fillText(label, px, py);
    }
    ctx.fillStyle = theme.textColor;
    if (active || detailed || refs || hit) {
      const max = Math.max(70, Math.min(170, 104 * zoom));
      const title = `${hit ? '★ ' : ''}${refs || (p.members ? '' : label)}`;
      ctx.fillText(title, px, py - font - 11, max);
      if (!p.members && (active || detailed)) {
        const chars = Math.max(10, Math.floor(max / (font * 0.56)));
        const text =
          commit.summary.length > chars ? `${commit.summary.slice(0, chars)}…` : commit.summary;
        ctx.fillText(text, px, py + font + 10, max);
      }
    }
    ctx.globalAlpha = 1;
    hits.push({ x: px, y: py, w: p.members ? 22 : 12, h: 13, station: p });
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
  return hits;
}
