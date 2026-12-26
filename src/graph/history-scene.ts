import { assignLanes, type GraphCommit } from './lane-assignment.ts';
import type { MapMode, RiverScale } from './history-navigation.ts';

export interface SceneInput {
  mode: MapMode;
  commits: GraphCommit[];
  target?: string;
  anchors: Set<string>;
  lineAnchors?: Set<string>;
  scale: RiverScale;
  expanded: string[];
  regions: Map<string, string>;
  regionOrder: string[];
}

export interface Station {
  x: number;
  y: number;
  oid: string;
  line: string;
  interchange: boolean;
  members?: string[];
  boundaries?: string[];
}

export interface Connection {
  parent: string;
  child: string;
  number: number;
}

export interface District {
  name: string;
  x: number;
  y: number;
  members: string[];
  detailZoom: number;
}

export interface HistoryScene {
  points: Station[];
  edges: Connection[];
  tracks: Map<Connection, number>;
  byOid: Map<string, Station>;
  groups: Map<string, string[]>;
  districts: District[];
  bins: Map<string, number[]>;
  longEdges: number[];
  left: number;
  right: number;
  top: number;
  bottom: number;
}

export function pathRegions(paths: string[]): string[] {
  const votes = new Map<string, number>();
  for (const path of new Set(paths)) {
    const [root, ...rest] = path.split('/');
    const region = rest.length ? `${root}/` : './';
    const noisy =
      /(?:^|\/)(?:dist|build|target|vendor|generated|node_modules|[^/]*\.lock|[^/]*-lock\.json|[^/]*\.min\.[^/]+)(?:\/|$)/i.test(
        path,
      );
    votes.set(region, Math.min(8, (votes.get(region) ?? 0) + (noisy ? 0.01 : 1)));
  }
  return [...votes.keys()].sort((a, b) => votes.get(b)! - votes.get(a)! || (a < b ? -1 : 1));
}

function atlas(scene: HistoryScene, input: SceneInput): void {
  for (const commit of input.commits) {
    const region = input.regions.get(commit.oid) ?? '';
    const members = scene.groups.get(region);
    if (members) members.push(commit.oid);
    else scene.groups.set(region, [commit.oid]);
  }
  const order = new Set([...input.regionOrder, ...[...scene.groups.keys()].sort()]);
  for (const name of order) {
    const members = scene.groups.get(name);
    if (!members) continue;
    const i = scene.districts.length;
    const x = (i % 4) * 370;
    const y = Math.floor(i / 4) * 286;
    const columns = Math.ceil(Math.sqrt(members.length * 1.5));
    const rows = Math.ceil(members.length / columns);
    // A district remains a single target until its stations can be picked separately.
    const detailZoom = Math.max(0.78, (26 * columns) / 308, (26 * rows) / 180);
    scene.districts.push({ name, x, y, members, detailZoom });
    for (const [index, oid] of members.entries()) {
      scene.points.push({
        oid,
        line: name,
        interchange: false,
        x: x + (((index % columns) + 0.5) / columns - 0.5) * 308,
        y: y + ((Math.floor(index / columns) + 0.5) / rows - 0.5) * 180 + 16,
      });
    }
  }
}

function paths(scene: HistoryScene, input: SceneInput): void {
  const { nodes } = assignLanes(input.commits, { headOid: input.target });
  const lines = new Map<number, string>();
  for (const id of input.lineAnchors ?? []) {
    const node = nodes.get(id);
    if (node) lines.set(node.colorIndex, id);
  }
  const expanded = new Set(input.expanded);
  const folded = new Set<string>();
  const limit =
    input.mode !== 'river' || input.scale === 'commits' ? 1 : input.scale === 'work' ? 6 : 100;
  for (const node of nodes.values()) {
    const line = lines.get(node.colorIndex) ?? node.oid;
    lines.set(node.colorIndex, line);
    const stops = scene.groups.get(line);
    if (stops) stops.push(node.oid);
    else scene.groups.set(line, [node.oid]);
    if (folded.has(node.oid)) continue;
    const point: Station = {
      oid: node.oid,
      line,
      x: -node.row * 112,
      y: node.lane * 100,
      interchange: node.childLanes.length > 1 || node.commit.parentIds.length > 1,
    };
    scene.points.push(point);
    if (limit === 1) continue;
    const members: string[] = [];
    let cursor = nodes.get(node.oid);
    while (
      cursor &&
      cursor.colorIndex === node.colorIndex &&
      cursor.lane === node.lane &&
      cursor.childLanes.length === 1 &&
      cursor.commit.parentIds.length === 1 &&
      nodes.has(cursor.commit.parentIds[0]) &&
      !input.anchors.has(cursor.oid) &&
      !expanded.has(cursor.oid) &&
      members.length < limit
    ) {
      members.push(cursor.oid);
      cursor = nodes.get(cursor.commit.parentIds[0]);
    }
    if (members.length > 1) {
      point.members = members;
      point.x = (point.x - nodes.get(members[members.length - 1])!.row * 112) / 2;
      for (const oid of members) folded.add(oid);
    }
  }
}

const binSize = 512;

/** Pack overlapping spans into separate tracks in each inter-lane gap. */
function routeMetro(scene: HistoryScene): void {
  const gaps = new Map<number, number[]>();
  for (const edge of scene.edges) {
    const a = scene.byOid.get(edge.parent)!;
    const b = scene.byOid.get(edge.child)!;
    if (a.y === b.y && b.x - a.x <= 112) continue;
    const gap = a.y + (b.y > a.y ? 50 : -50);
    const ends = gaps.get(gap) ?? [];
    const free = ends.findIndex((end) => end >= b.x);
    const slot = free < 0 ? ends.length : free;
    ends[slot] = a.x;
    gaps.set(gap, ends);
    scene.tracks.set(edge, slot);
  }
  const offsets = new Map<number, number>();
  let extra = 0;
  for (let lane = 0; lane <= scene.bottom; lane += 100) {
    offsets.set(lane, extra);
    extra += Math.max(0, (gaps.get(lane + 50)?.length ?? 0) - 1) * 12;
  }
  for (const [edge, slot] of scene.tracks) {
    const a = scene.byOid.get(edge.parent)!;
    const b = scene.byOid.get(edge.child)!;
    const gap = a.y + (b.y > a.y ? 50 : -50);
    const track = gap < 0 ? gap - slot * 12 : gap + offsets.get(gap - 50)! + slot * 12;
    scene.tracks.set(edge, track);
    scene.top = Math.min(scene.top, track);
  }
  for (const point of scene.points) point.y += offsets.get(point.y)!;
}

export function metroTrack(a: Station, b: Station, track?: number): [number, number][] {
  if (track === undefined) return [[b.x, b.y]];
  const direction = Math.sign(track - a.y);
  const approach = Math.sign(b.y - track);
  return [
    [a.x + 36, a.y + direction * 36],
    [a.x + 36, track],
    [b.x - 48, track],
    [b.x - 36, track + approach * 12],
    [b.x - 36, b.y - approach * 20],
    [b.x - 16, b.y],
    [b.x, b.y],
  ];
}

function insert(scene: HistoryScene, x: number, y: number, value: number): void {
  const key = `${x}:${y}`;
  const entries = scene.bins.get(key);
  if (entries) entries.push(value);
  else scene.bins.set(key, [value]);
}

/** Positive entries index stations, negative entries encode edges as -(index + 1). */
export function buildScene(input: SceneInput): HistoryScene {
  const scene: HistoryScene = {
    points: [],
    edges: [],
    tracks: new Map(),
    byOid: new Map(),
    groups: new Map(),
    districts: [],
    left: 0,
    right: 0,
    top: 0,
    bottom: 0,
    bins: new Map(),
    longEdges: [],
  };
  if (input.mode === 'atlas') atlas(scene, input);
  else paths(scene, input);
  for (const p of scene.points) {
    for (const oid of p.members ?? [p.oid]) scene.byOid.set(oid, p);
    scene.bottom = Math.max(scene.bottom, p.y);
  }
  for (const commit of input.commits) {
    const to = scene.byOid.get(commit.oid)!;
    if (commit.shallowParentIds?.length) to.boundaries = commit.shallowParentIds;
    for (const [index, parent] of commit.parentIds.entries()) {
      const from = scene.byOid.get(parent);
      if (!from) {
        (to.boundaries ??= []).push(parent);
        continue;
      }
      if (from === to) continue;
      scene.edges.push({ parent, child: commit.oid, number: index + 1 });
    }
  }
  if (input.mode === 'metro') routeMetro(scene);
  for (const [i, p] of scene.points.entries()) {
    scene.left = Math.min(scene.left, p.x);
    scene.right = Math.max(scene.right, p.x);
    scene.bottom = Math.max(scene.bottom, p.y);
    insert(scene, Math.floor(p.x / binSize), Math.floor(p.y / binSize), i);
  }
  for (const [i, edge] of scene.edges.entries()) {
    const from = scene.byOid.get(edge.parent)!;
    const to = scene.byOid.get(edge.child)!;
    const track = scene.tracks.get(edge) ?? from.y;
    const code = -i - 1;
    const x1 = Math.floor(Math.min(from.x, to.x) / binSize);
    const x2 = Math.floor(Math.max(from.x, to.x) / binSize);
    const y1 = Math.floor(Math.min(from.y, to.y, track) / binSize);
    const y2 = Math.floor(Math.max(from.y, to.y, track) / binSize);
    if ((x2 - x1 + 1) * (y2 - y1 + 1) > 32) scene.longEdges.push(code);
    else
      for (let x = x1; x <= x2; x++) {
        for (let y = y1; y <= y2; y++) insert(scene, x, y, code);
      }
  }
  return scene;
}

export function sceneWindow(
  scene: HistoryScene,
  x: number,
  y: number,
  w: number,
  h: number,
): Set<number> {
  const entries = new Set(scene.longEdges);
  const left = Math.floor(x / binSize);
  const right = Math.floor((x + w) / binSize);
  const top = Math.floor(y / binSize);
  const bottom = Math.floor((y + h) / binSize);
  if ((right - left + 1) * (bottom - top + 1) > scene.bins.size) {
    for (const [key, bin] of scene.bins) {
      const [col, row] = key.split(':').map(Number);
      if (col >= left && col <= right && row >= top && row <= bottom) {
        for (const entry of bin) entries.add(entry);
      }
    }
  } else {
    for (let col = left; col <= right; col++) {
      for (let row = top; row <= bottom; row++) {
        for (const entry of scene.bins.get(`${col}:${row}`) ?? []) entries.add(entry);
      }
    }
  }
  return entries;
}
