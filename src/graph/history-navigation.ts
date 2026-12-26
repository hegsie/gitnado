import type { HistoryInsight } from '../services/git/history-insights.ts';

export const historyModes = ['classic', 'river', 'atlas', 'metro'] as const;
export type HistoryMode = (typeof historyModes)[number];
export type MapMode = Exclude<HistoryMode, 'classic'>;
export type RiverScale = 'overview' | 'work' | 'commits';

export interface Camera {
  x: number;
  y: number;
  zoom: number;
  focus?: string;
  autoFit?: boolean;
}

export interface MapState {
  camera?: Camera;
  anchor?: { oid: string; x: number; y: number };
  scale: RiverScale;
  expanded: string[];
  group?: string;
  folders?: boolean;
  overlay: boolean;
  trace: boolean;
  allStops: boolean;
  via?: { source: string; child: string; target: string };
}

export interface Selection {
  primary?: string;
  oids: string[];
  anchor?: string;
}

interface Visit {
  mode: HistoryMode;
  selection: Selection;
  classic?: Camera & { rowHeight: number };
  maps: Record<MapMode, MapState>;
  target: string;
  highlight: string;
}

export function initialMap(): MapState {
  return { scale: 'work', expanded: [], overlay: false, trace: false, allStops: false };
}

function preferenceKey(path: string): string {
  return `gitnado-history-view:${path}`;
}

export function isHistoryMode(value: unknown): value is HistoryMode {
  return historyModes.some((mode) => mode === value);
}

function preferredMode(path: string): HistoryMode {
  try {
    const saved = localStorage.getItem(preferenceKey(path));
    if (!saved) return 'classic';
    if (isHistoryMode(saved)) return saved;
    const pref = JSON.parse(saved);
    if (pref?.version === 1 && isHistoryMode(pref.mode)) return pref.mode;
  } catch {
    // A corrupt or unavailable preference must not prevent opening history.
  }
  return 'classic';
}

/** Per-open-worktree navigation. Only explicit mode preferences survive tab closure. */
export class HistoryNavigation {
  // Immutable Git evidence is scoped to this open worktree, never cloned
  // into visits or persisted with the mode preference.
  readonly evidence = new Map<string, HistoryInsight>();
  readonly regionOrder: string[] = [];
  readonly featureOrder: string[] = [];
  readonly lineAnchors = new Set<string>();
  readonly past: Visit[] = [];
  readonly future: Visit[] = [];
  current: Visit;

  constructor(private readonly path: string) {
    this.current = {
      mode: preferredMode(path),
      selection: { oids: [] },
      maps: { river: initialMap(), atlas: initialMap(), metro: initialMap() },
      target: '',
      highlight: '',
    };
  }

  remember(): void {
    this.past.push(structuredClone(this.current));
    if (this.past.length > 50) this.past.shift();
    this.future.length = 0;
  }

  highlights(search: Set<string>): Set<string> {
    const path = this.current.highlight;
    if (!path) return search;
    const result = new Set(search);
    for (const [oid, row] of this.evidence) {
      if (row.paths.includes(path)) result.add(oid);
    }
    return result;
  }

  command(command: string): boolean {
    if (command === 'back' || command === 'forward') {
      const [from, to] = command === 'back' ? [this.past, this.future] : [this.future, this.past];
      const visit = from.pop();
      if (!visit) return false;
      to.push(this.current);
      this.current = visit;
      return true;
    }
    const index = historyModes.indexOf(this.current.mode);
    const mode =
      command === 'reset'
        ? 'classic'
        : command === 'next'
          ? historyModes[(index + 1) % historyModes.length]
          : command === 'previous'
            ? historyModes[(index + historyModes.length - 1) % historyModes.length]
            : command;
    if (!isHistoryMode(mode)) return false;
    if (mode !== this.current.mode) this.remember();
    this.current.mode = mode;
    try {
      const key = preferenceKey(this.path);
      if (command === 'reset') localStorage.removeItem(key);
      else localStorage.setItem(key, JSON.stringify({ version: 1, mode }));
    } catch {
      // Navigation is still usable without durable storage.
    }
    return true;
  }
}

const tabs = new Map<string, HistoryNavigation>();

export function openHistory(path: string): HistoryNavigation {
  let tab = tabs.get(path);
  if (!tab) {
    tab = new HistoryNavigation(path);
    tabs.set(path, tab);
  }
  return tab;
}

export function closeHistory(path: string): void {
  tabs.delete(path);
}

export function clearHistoryTabs(): void {
  tabs.clear();
}
