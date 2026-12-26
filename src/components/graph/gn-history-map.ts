import { LitElement, css, html, nothing, type PropertyValues } from 'lit';
import { customElement, property, query, state } from 'lit/decorators.js';
import { localized, msg } from '@lit/localize';
import { getAppLocale } from '../../i18n/index.ts';
import { getThemeFromCSS } from '../../graph/canvas-renderer.ts';
import type { HistoryIndex } from '../../graph/history-index.ts';
import type { LayoutNode } from '../../graph/lane-assignment.ts';
import {
  initialMap,
  type HistoryNavigation,
  type MapMode,
  type RiverScale,
} from '../../graph/history-navigation.ts';
import {
  buildScene,
  noisyPath,
  pathRegions,
  type HistoryScene,
  type SceneInput,
  type Station,
} from '../../graph/history-scene.ts';
import { colorNumber, paintScene, type Hit } from '../../graph/history-paint.ts';
import { traceToTarget, type Route } from '../../graph/history-trace.ts';
import { getHistoryInsights } from '../../services/git/history-insights.ts';

export interface HistoryPick {
  oid: string;
  event: MouseEvent | KeyboardEvent;
}

interface SceneCache {
  nodes: LayoutNode[];
  ids: string[];
  scenes: Map<MapMode, { key: string; scene: HistoryScene }>;
  inspected: Set<string>;
  regions: Map<string, string>;
}

// Retain only the active layout for very large histories.
const cache = new WeakMap<HistoryIndex, SceneCache>();

@customElement('gn-history-map')
@localized()
export class GnHistoryMap extends LitElement {
  static styles = css`
    :host {
      display: flex;
      flex-direction: column;
      height: 100%;
      min-width: 0;
      color: var(--color-text-primary);
      background: var(--color-bg-primary);
      font-size: var(--font-size-sm, 12.5px);
    }
    * {
      box-sizing: border-box;
    }
    .bar,
    .info,
    .row {
      display: flex;
      gap: 5px;
      align-items: center;
      padding: 5px 8px;
    }
    .bar {
      flex-wrap: wrap;
      background: var(--color-bg-secondary);
      border-bottom: 1px solid var(--color-border);
      max-height: 30%;
      overflow: auto;
    }
    .info {
      flex-wrap: wrap;
      border-top: 1px solid var(--color-border);
      overflow: auto;
      max-height: 36%;
    }
    .row {
      padding: 0;
      flex-wrap: wrap;
      width: 100%;
    }
    .stage {
      position: relative;
      flex: 1;
      min-height: 0;
      overflow: hidden;
    }
    .map-body {
      display: flex;
      flex: 1;
      min-height: 0;
    }
    .members {
      display: flex;
      flex-direction: column;
      width: min(38%, 330px);
      background: var(--color-bg-secondary);
      border-left: 1px solid var(--color-border);
    }
    .members header,
    .members footer {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 6px;
      padding: 8px;
    }
    .members strong {
      overflow-wrap: anywhere;
    }
    .members main {
      flex: 1;
      overflow: auto;
    }
    .members main button {
      display: grid;
      width: 100%;
      border: 0;
      border-top: 1px solid var(--color-border);
      border-radius: 0;
      padding: 9px 12px;
      gap: 4px;
      text-align: left;
      white-space: normal;
      overflow-wrap: anywhere;
    }
    .members main button:hover {
      background: var(--color-bg-hover);
    }
    .members small {
      color: var(--color-text-secondary);
      font-size: var(--font-size-xs);
    }
    .members .ref {
      font-weight: 600;
      color: var(--color-primary);
    }
    .hint {
      position: absolute;
      pointer-events: none;
      padding: 9px 12px;
      border: 1px solid var(--color-border-strong);
      border-radius: var(--radius-md, 6px);
      max-width: min(360px, 90%);
      max-height: 80%;
      overflow: hidden;
      white-space: pre-line;
      overflow-wrap: anywhere;
      background: var(--color-bg-secondary);
      box-shadow: var(--shadow-lg);
      line-height: 1.5;
      z-index: 1;
    }
    canvas {
      position: absolute;
      inset: 0;
      width: 100%;
      height: 100%;
      touch-action: none;
      cursor: grab;
    }
    canvas:active {
      cursor: grabbing;
    }
    button,
    select {
      font: inherit;
      color: inherit;
      background: var(--color-bg-primary);
      border-radius: var(--radius-sm, 4px);
      border: 1px solid var(--color-border);
      padding: 3px 6px;
      cursor: pointer;
      max-width: 100%;
      text-overflow: ellipsis;
      overflow: hidden;
      white-space: nowrap;
    }
    button:hover,
    button[aria-pressed='true'] {
      color: var(--color-primary);
      border-color: currentColor;
    }
    button[aria-pressed='true'] {
      font-weight: bold;
      background: var(--color-primary-bg);
    }
    button:disabled {
      cursor: default;
      opacity: 0.6;
    }
    select {
      max-width: min(100%, 12em);
    }
    .bar label {
      flex: 1 1 125px;
    }
    .bar select {
      flex: 1;
      min-width: 0;
      max-width: 18em;
      height: 26px;
    }
    label {
      display: flex;
      align-items: center;
      gap: 4px;
      min-width: 0;
      max-width: 100%;
    }
    :focus-visible {
      outline: 2px solid var(--color-primary);
      outline-offset: -2px;
    }
    .muted {
      color: var(--color-text-secondary);
    }
    .summary {
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
      flex: 1;
      min-width: 8em;
    }
    .swatch {
      width: 1.8em;
      border-top: 4px solid;
    }
    .alert {
      margin: auto;
      padding: 1em;
    }
    .route {
      display: flex;
      gap: 4px;
      overflow: auto;
      width: 100%;
      align-items: center;
    }
    .route button {
      flex: none;
    }
    details {
      width: 100%;
      overflow-wrap: anywhere;
    }
    summary {
      cursor: pointer;
    }
    @media (forced-colors: active) {
      button[aria-pressed='true'] {
        border: 2px solid Highlight;
      }
    }
  `;

  @property() mode!: MapMode;
  @property() path!: string;
  @property({ attribute: false }) history!: HistoryIndex;
  @property({ attribute: false }) revision = 0;
  @property({ attribute: false }) nodes: LayoutNode[] = [];
  @property({ attribute: false }) visit!: HistoryNavigation['current'];
  @property({ attribute: false }) navigation!: HistoryNavigation;
  @property({ attribute: false }) primary?: string;
  @property({ attribute: false }) selected: string[] = [];
  @property({ attribute: false }) searchHits = new Set<string>();
  @property({ type: Boolean }) hasMore = false;
  @property({ type: Boolean }) loading = false;
  @property({ type: Boolean }) shallow = false;
  @query('canvas') private canvas!: HTMLCanvasElement;
  @query('.hint') private hint!: HTMLElement;
  @state() private scene?: HistoryScene;
  @state() private busy = false;
  @state() private failed = false;
  @state() private indexing = false;
  @state() private indexError = false;
  @state() private comparing = false;
  @state() private copies?: string[];
  @state() private unavailablePatch = false;
  private data!: SceneCache;
  private frame = 0;
  private worker?: Worker;
  private batch = 0;
  private resize = new ResizeObserver(() => {
    if (this.view.camera?.autoFit && this.scene) this.fit(true);
    else this.draw();
  });
  private colors = new MutationObserver(() => this.draw());
  private hits: Hit[] = [];
  private refs = new Map<string, string>();
  private route?: Route;
  @state() private routePage = 0;
  @state() private memberPage = 0;
  @state() private linePage = 0;
  private lineIds: string[] = [];
  private rankedPaths?: { members: string[]; paths: [string, number][] };
  private isPatchRequest = false;
  private highlights = new Set<string>();
  private routeEdges = new Map<string, string>();
  private drag?: { x: number; y: number; moved: boolean };
  private zoomOid?: string;
  private get view() {
    return this.visit.maps[this.mode];
  }
  private get target() {
    return this.visit.target ? this.refs.get(this.visit.target) : this.history.headOid;
  }
  private get camera() {
    return this.view.camera!;
  }
  private get features() {
    return this.mode === 'atlas' && !this.view.folders;
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.batch++;
    this.worker?.terminate();
    this.worker = undefined;
    this.resize.disconnect();
    this.colors.disconnect();
    cancelAnimationFrame(this.frame);
  }

  protected firstUpdated(): void {
    this.resize.observe(this.canvas);
    this.colors.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme', 'data-graph-scheme', 'style'],
    });
  }

  protected willUpdate(changed: PropertyValues<this>): void {
    if (changed.has('nodes') || changed.has('revision') || changed.has('visit')) {
      this.zoomOid = undefined;
      const prior = cache.get(this.history);
      if (prior?.nodes === this.nodes) this.data = prior;
      else {
        this.scene = undefined;
        this.hits = [];
        cancelAnimationFrame(this.frame);
        this.frame = 0;
        this.canvas?.getContext('2d')?.clearRect(0, 0, this.canvas.width, this.canvas.height);
        this.data = {
          nodes: this.nodes,
          ids: this.nodes.map((n) => n.oid),
          scenes: new Map(),
          inspected: new Set(),
          regions: new Map(),
        };
        for (const { oid } of this.nodes) {
          const row = this.navigation.evidence.get(oid);
          if (!row) continue;
          this.data.inspected.add(oid);
          const region = pathRegions(row.paths)[0];
          if (region) this.data.regions.set(oid, region);
        }
        cache.set(this.history, this.data);
      }
      this.batch++;
      this.indexing = this.comparing = this.indexError = false;
      this.refs = new Map();
      for (const [oid, refs] of Object.entries(this.history.refsByCommit)) {
        for (const ref of refs) {
          if (ref.refType === 'localBranch' || ref.refType === 'remoteBranch')
            this.refs.set(ref.name, oid);
        }
      }
      this.layout();
      this.memberPage = 0;
      if (this.mode === 'atlas' && this.data.inspected.size < this.nodes.length)
        void this.readEvidence(false);
    }
    if (changed.has('primary') || changed.has('nodes') || changed.has('visit')) {
      if (this.comparing) {
        this.batch++;
        this.comparing = false;
      }
      this.copies = undefined;
      this.unavailablePatch = false;
      this.updateTrace();
    }
  }

  protected updated(changed: PropertyValues<this>): void {
    if (
      !this.busy &&
      this.scene &&
      (changed.has('primary') || changed.has('visit') || !this.view.camera)
    )
      this.position();
    this.draw();
  }

  public focusMap(): void {
    this.canvas?.focus({ preventScroll: true });
  }

  private signal(name: string, detail?: unknown): void {
    this.dispatchEvent(new CustomEvent(`history-${name}`, { detail }));
  }

  private adoptScene(scene: HistoryScene): void {
    this.scene = scene;
    this.lineIds = [...scene.groups.keys()];
    const { group, anchor, camera } = this.view;
    if (group !== undefined && !scene.groups.has(group)) {
      this.view.group = scene.byOid.get(group)?.line;
    }
    this.linePage = Math.max(0, Math.floor(this.lineIds.indexOf(this.view.group ?? '') / 100));
    this.memberPage = 0;
    if (camera && anchor) {
      const point = scene.byOid.get(anchor.oid);
      if (point) {
        camera.x += (anchor.x - point.x) * camera.zoom;
        camera.y += (anchor.y - point.y) * camera.zoom;
        anchor.x = point.x;
        anchor.y = point.y;
      }
    }
  }

  private layout(reveal?: string, pointer?: Station): void {
    this.worker?.terminate();
    this.worker = undefined;
    this.failed = this.busy = false;
    const key = JSON.stringify([
      this.target,
      this.view.scale,
      this.view.expanded,
      this.features,
      this.mode === 'atlas' && this.data.inspected.size,
    ]);
    const saved = this.data.scenes.get(this.mode);
    this.refreshHighlights();
    if (saved?.key === key) {
      this.adoptScene(saved.scene);
      this.requestUpdate();
      return;
    }
    const anchors = new Set([...Object.keys(this.history.refsByCommit), ...this.searchHits]);
    if (this.target) anchors.add(this.target);
    const regionOrder = this.features ? this.navigation.featureOrder : this.navigation.regionOrder;
    const input: SceneInput = {
      mode: this.mode,
      commits: this.nodes.map(({ commit }) => ({
        oid: commit.oid,
        parentIds: commit.parentIds,
        shallowParentIds: commit.shallowParentIds,
        timestamp: commit.timestamp,
        message: this.mode === 'atlas' ? this.history.byOid.get(commit.oid)!.summary : '',
        author: '',
      })),
      lanes:
        this.mode !== 'atlas' && this.target === this.history.headOid
          ? this.nodes.map(({ lane, colorIndex, childLanes }) => ({ lane, colorIndex, childLanes }))
          : undefined,
      target: this.target,
      anchors,
      lineAnchors: this.navigation.lineAnchors,
      scale: this.view.scale,
      expanded: this.view.expanded,
      regions: this.view.folders ? this.data.regions : new Map(),
      regionOrder,
      features: this.features
        ? this.data.ids.map((oid) => ({
            oid,
            subject: [
              this.history.byOid.get(oid)!.summary,
              ...(this.history.refsByCommit[oid] ?? []).map((r) => r.shorthand),
            ].join(' · '),
            paths: (this.navigation.evidence.get(oid)?.paths ?? [])
              .filter((path) => !noisyPath(path))
              .slice(0, 12),
          }))
        : undefined,
    };
    const ready = (scene: HistoryScene) => {
      if (pointer) this.view.anchor = { oid: pointer.oid, x: pointer.x, y: pointer.y };
      this.adoptScene(scene);
      if (this.nodes.length > 10000) this.data.scenes.clear();
      this.data.scenes.set(this.mode, { key, scene });
      if (this.mode === 'atlas') {
        regionOrder.length = 0;
        for (const { name } of scene.districts) if (name) regionOrder.push(name);
      } else {
        this.navigation.lineAnchors.clear();
        for (const id of scene.groups.keys()) this.navigation.lineAnchors.add(id);
      }
      this.busy = false;
      if (this.canvas) {
        this.position();
        if (reveal) this.reveal(reveal);
      }
    };
    try {
      if (input.commits.length < 1000) ready(buildScene(input));
      else {
        this.busy = true;
        const worker = new Worker(
          new URL('../../graph/history-layout.worker.ts', import.meta.url),
          { type: 'module' },
        );
        this.worker = worker;
        worker.onmessage = ({ data }: MessageEvent<HistoryScene>) => {
          if (this.worker !== worker) return;
          worker.terminate();
          this.worker = undefined;
          ready(data);
        };
        worker.onerror = () => {
          if (this.worker === worker) this.failLayout();
        };
        worker.postMessage(input);
      }
    } catch {
      this.failLayout();
    }
  }

  private failLayout(): void {
    this.worker?.terminate();
    this.worker = undefined;
    this.busy = false;
    this.failed = true;
  }

  private async readEvidence(patch: boolean): Promise<void> {
    const token = ++this.batch;
    this.isPatchRequest = patch;
    const source = this.primary;
    this.indexError = this.unavailablePatch = false;
    this.comparing = patch;
    this.indexing = !patch;
    const ids = this.nodes
      .map((n) => n.oid)
      .filter((oid) =>
        patch ? this.history.byOid.get(oid)!.parentIds.length === 1 : !this.data.inspected.has(oid),
      );
    const patches = new Map<string, string>();
    for (let start = 0; start < ids.length; start += 100) {
      const batch = ids.slice(start, start + 100);
      const result = await getHistoryInsights(this.path, batch, patch);
      if (token !== this.batch) return;
      if (!result.success || !result.data) {
        this.indexError = true;
        break;
      }
      for (const row of result.data) {
        if (patch) {
          if (row.patchId) patches.set(row.oid, row.patchId);
        } else {
          this.navigation.evidence.set(row.oid, row);
          const region = pathRegions(row.paths)[0];
          if (region) this.data.regions.set(row.oid, region);
        }
      }
      if (!patch) {
        for (const id of batch) this.data.inspected.add(id);
        const done = start + batch.length;
        if (!this.busy && done < ids.length && Number.isInteger(Math.log10(done))) this.layout();
        this.requestUpdate();
      }
    }
    if (patch && source && source === this.primary && !this.indexError) {
      const expected = patches.get(source);
      this.unavailablePatch = !expected;
      this.copies = [...patches]
        .filter(([id, key]) => id !== source && key === expected)
        .map(([id]) => id);
    }
    this.indexing = this.comparing = false;
    if (!patch) this.layout();
  }

  private refreshHighlights(): void {
    this.highlights = this.navigation.highlights(this.searchHits);
  }

  private updateTrace(): void {
    this.routePage = 0;
    const via = this.view.via;
    this.route =
      this.view.trace && this.primary
        ? traceToTarget(
            this.history,
            new Set(this.nodes.map((n) => n.oid)),
            this.primary,
            this.target ?? '',
            via && via.source === this.primary && via.target === this.visit.target
              ? via.child
              : undefined,
          )
        : undefined;
    this.routeEdges.clear();
    const stops = this.route?.stops ?? [];
    for (let i = 0; i < stops.length; i++) this.routeEdges.set(stops[i], stops[i + 1] ?? '');
    this.requestUpdate();
  }

  private position(): void {
    const focus = this.primary || this.history.headOid;
    if (!this.view.camera || this.camera.autoFit) this.fit(true);
    if (focus && this.camera.focus !== focus && (this.primary || !this.view.anchor))
      this.reveal(focus);
    this.camera.focus = focus;
    const point = this.scene!.byOid.get(this.primary ?? '');
    if (point) this.view.anchor = { oid: this.primary!, x: point.x, y: point.y };
  }

  private fit(initial = false): void {
    this.zoomOid = undefined;
    const scene = this.scene!;
    const width = this.canvas.clientWidth;
    const height = this.canvas.clientHeight;
    const atlas = this.mode === 'atlas';
    const regions = scene.districts;
    const left = atlas ? -170 : scene.left;
    const right = atlas ? Math.max(0, Math.min(3, regions.length - 1)) * 370 + 170 : scene.right;
    const top = atlas ? -125 : scene.top;
    const bottom = atlas ? (regions.at(-1)?.y ?? 0) + 125 : scene.bottom;
    const pad = atlas ? 24 : 124;
    const zoom = Math.max(
      initial ? (atlas ? 0.48 : 0.6) : 0.000001,
      Math.min(1.35, width / (right - left + pad), height / (bottom - top + pad)),
    );
    this.view.camera = {
      x: (width - zoom * (left + right)) / 2,
      y: (height - zoom * (top + bottom)) / 2,
      zoom,
      focus: initial ? undefined : this.primary || this.history.headOid,
      autoFit: initial && this.mode === 'atlas',
    };
    this.draw();
  }

  public reveal(oid: string): void {
    const point = this.scene?.byOid.get(oid);
    if (!point || !this.view.camera) return;
    const camera = this.camera;
    const w = this.canvas.clientWidth;
    const h = this.canvas.clientHeight;
    const x = point.x * camera.zoom + camera.x;
    const y = point.y * camera.zoom + camera.y;
    camera.x += Math.max(Math.min(w / 2, 65), Math.min(w - 65, x)) - x;
    camera.y += Math.max(Math.min(h / 2, 50), Math.min(h - 50, y)) - y;
    camera.focus = oid;
    this.draw();
  }

  private zoom(factor: number, x?: number, y?: number): void {
    if (!this.view.camera) return;
    this.signal('gesture');
    const camera = this.camera;
    camera.autoFit = false;
    const point = this.scene?.byOid.get(this.primary ?? '');
    const px = x ?? (point ? camera.x + point.x * camera.zoom : this.canvas.clientWidth / 2);
    const py = y ?? (point ? camera.y + point.y * camera.zoom : this.canvas.clientHeight / 2);
    const zoom = Math.min(128, Math.max(0.000001, camera.zoom * factor));
    camera.x = px + ((camera.x - px) * zoom) / camera.zoom;
    camera.y = py + ((camera.y - py) * zoom) / camera.zoom;
    camera.zoom = zoom;
    if (this.mode === 'river') {
      const old = this.view.scale;
      const level =
        zoom > 1.4
          ? 'commits'
          : zoom < 0.54
            ? 'overview'
            : zoom > 0.54 && zoom < 1.24
              ? 'work'
              : old;
      if (level !== old) {
        const index = Math.round((camera.x - px) / (112 * zoom));
        const anchor =
          this.scene?.points[Math.max(0, Math.min(index, this.scene.points.length - 1))];
        if (anchor && x !== undefined) {
          // The same fold may cover many work-scale groups. Preserve the original
          // member on the return trip, not just the folded station's first OID.
          if (!this.zoomOid || this.scene!.byOid.get(this.zoomOid) !== anchor)
            this.zoomOid = anchor.oid;
          this.scale(level, { ...anchor, oid: this.zoomOid });
        } else this.scale(level);
      }
    }
    this.draw();
  }

  private scale(level: RiverScale, pointer?: Station): void {
    this.view.scale = level;
    this.layout(undefined, pointer);
    this.requestUpdate();
  }

  private pan(dx: number, dy: number): void {
    if (!this.view.camera) return;
    this.zoomOid = undefined;
    this.signal('gesture');
    this.camera.autoFit = false;
    this.camera.x += dx;
    this.camera.y += dy;
    this.draw();
  }

  private draw(): void {
    if (this.frame || !this.scene || !this.view.camera) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.hint.hidden = true;
      const canvas = this.canvas;
      const width = canvas.clientWidth;
      const height = canvas.clientHeight;
      const ratio = window.devicePixelRatio;
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
      const ctx = canvas.getContext('2d')!;
      ctx.scale(ratio, ratio);
      const theme = getThemeFromCSS();
      if (matchMedia('(forced-colors: active)').matches) {
        theme.background = 'Canvas';
        theme.textColor = 'CanvasText';
        theme.laneColors = ['LinkText', 'CanvasText'];
      }
      this.hits = paintScene(ctx, width, height, {
        mode: this.mode,
        scene: this.scene!,
        camera: this.camera,
        theme,
        history: this.history,
        selected: new Set(this.selected),
        highlights: this.highlights,
        route: this.routeEdges,
        group: this.view.group,
        target: this.target,
        overlay: this.view.overlay,
        unclassified: msg('Unclassified'),
        paths: this.regionPaths(),
        pathLabel: msg('Highlight path'),
        font: parseFloat(getComputedStyle(this).fontSize),
      });
      if (!this.primary && !this.busy) {
        let distance = Infinity;
        for (const hit of this.hits) {
          if (!hit.station) continue;
          const next = Math.hypot(hit.x - width / 2, hit.y - height / 2);
          if (next < distance) {
            const { oid, x, y } = hit.station;
            this.view.anchor = { oid, x, y };
            distance = next;
          }
        }
      }
    });
  }

  private regionPaths(): [string, number][] | undefined {
    if (this.mode !== 'atlas' || this.view.group === undefined) return;
    const members = this.scene!.groups.get(this.view.group);
    if (!members) return;
    if (this.rankedPaths?.members !== members) {
      const counts = new Map<string, number>();
      for (const id of members) {
        for (const path of new Set(this.navigation.evidence.get(id)?.paths)) {
          counts.set(path, (counts.get(path) ?? 0) + 1);
        }
      }
      this.rankedPaths = {
        members,
        paths: [...counts].sort((a, b) => b[1] - a[1]).slice(0, 50),
      };
    }
    return this.rankedPaths.paths;
  }

  private highlightPath(path: string): void {
    this.signal('step');
    this.visit.highlight = path;
    this.refreshHighlights();
    this.requestUpdate();
  }

  private pick(oid: string, event: MouseEvent | KeyboardEvent): void {
    this.signal('pick', { oid, event });
  }

  private expand(point: Station): void {
    this.signal('step');
    this.view.expanded = [...new Set([...this.view.expanded, ...point.members!])];
    this.layout(point.members!.find((id) => this.selected.includes(id)) ?? point.oid);
  }

  private chooseGroup(id: string | undefined): void {
    this.signal('step');
    this.view.group = id;
    this.memberPage = 0;
    const area = this.scene!.districts.find((r) => r.name === id);
    if (area) {
      this.requestUpdate();
      void this.updateComplete.then(() => {
        if (!this.isConnected || this.view.group !== id) return;
        const width = this.canvas.clientWidth;
        const height = this.canvas.clientHeight;
        const zoom = Math.max(0.5, Math.min(width / 360, height / 270));
        this.view.camera = {
          x: width / 2 - area.x * zoom,
          y: height / 2 - area.y * zoom,
          zoom,
          focus: this.primary,
        };
        this.draw();
      });
    } else if (id) this.reveal(id);
    else if (this.mode === 'atlas') this.fit(true);
    this.requestUpdate();
  }

  private hitAt(event: MouseEvent): Hit | undefined {
    let closest: Hit | undefined;
    let distance = Infinity;
    for (let i = this.hits.length - 1; i >= 0; i--) {
      const h = this.hits[i];
      const dx = event.offsetX - h.x;
      const dy = event.offsetY - h.y;
      if (Math.abs(dx) > h.w || Math.abs(dy) > h.h) continue;
      if (h.district !== undefined) return closest ?? h;
      if (dx * dx + dy * dy < distance) {
        closest = h;
        distance = dx * dx + dy * dy;
      }
    }
    return closest;
  }

  private inspect(event: PointerEvent): void {
    const hit = this.hitAt(event);
    const point = hit?.station;
    const commit = point && this.history.byOid.get(point.oid);
    this.canvas.style.cursor = hit ? 'pointer' : 'grab';
    this.hint.hidden = !commit && !hit?.path && !hit?.cluster;
    if (hit?.path || hit?.cluster) {
      this.hint.textContent = hit.path ?? msg('Zoom in');
      this.placeHint(event);
    }
    if (!commit) return;
    const refs = this.history.refsByCommit[commit.oid]?.map((r) => r.shorthand).join(', ');
    this.hint.textContent = [
      refs,
      point?.members && `${msg('Commits')} · ${point.members.length}`,
      commit.summary,
      `${commit.shortId} · ${commit.author.name}`,
    ]
      .filter(Boolean)
      .join('\n');
    this.placeHint(event);
  }

  private placeHint(event: PointerEvent): void {
    this.hint.style.left = `${Math.max(0, Math.min(event.offsetX + 14, this.canvas.clientWidth - this.hint.offsetWidth - 8))}px`;
    this.hint.style.top = `${Math.max(0, event.offsetY + this.hint.offsetHeight + 20 < this.canvas.clientHeight ? event.offsetY + 14 : event.offsetY - this.hint.offsetHeight - 14)}px`;
  }

  private activate(event: MouseEvent): void {
    if (event.type === 'contextmenu') event.preventDefault();
    if (this.drag?.moved || (this.busy && this.mode !== 'atlas')) return;
    const hit = this.hitAt(event);
    if (hit?.cluster) this.zoom(0.6 / this.camera.zoom, hit.x, hit.y);
    else if (hit?.path) this.highlightPath(hit.path);
    else if (hit?.station?.members) this.expand(hit.station);
    else if (hit?.station) this.pick(hit.station.oid, event);
    else if (hit?.district !== undefined) this.chooseGroup(hit.district);
  }

  private key(event: KeyboardEvent): void {
    const source = this.primary || this.target;
    const point = this.scene?.byOid.get(source ?? '');
    const step = event.key === 'ArrowLeft' || event.key === 'ArrowUp' ? -1 : 1;
    if (event.key.startsWith('Arrow')) {
      const horizontal = event.key === 'ArrowLeft' || event.key === 'ArrowRight';
      if (event.altKey) this.pan(horizontal ? -step * 80 : 0, horizontal ? 0 : -step * 80);
      else if (horizontal && point && this.mode !== 'atlas') {
        const stops = this.scene!.groups.get(point.line)!;
        const index = stops.indexOf(source!);
        const next = stops[index - step];
        if (next) this.pick(next, event);
      } else {
        const index = this.nodes.findIndex((n) => n.oid === source);
        const next = this.nodes[Math.max(0, index + step)];
        if (next) this.pick(next.oid, event);
      }
    } else if (event.key === '+' || event.key === '=') this.zoom(1.25);
    else if (event.key === '-') this.zoom(0.8);
    else if (event.key === 'Escape') this.signal('command', 'back');
    else if (event.key === 'c' && (event.metaKey || event.ctrlKey)) this.signal('copy', event);
    else if (event.key === 'Enter' || event.key === ' ') {
      if (point?.members) this.expand(point);
      else if (point) this.pick(point.oid, event);
    } else if (event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
      if (source) {
        const rect = this.canvas.getBoundingClientRect();
        this.pick(
          source,
          new MouseEvent('contextmenu', { clientX: rect.left + 40, clientY: rect.top + 40 }),
        );
      }
    } else return;
    event.preventDefault();
    event.stopPropagation();
  }

  private commitButton(id: string, prefix = '') {
    const commit = this.history.byOid.get(id);
    const visible = this.scene?.byOid.has(id);
    const title = `${id} ${commit?.summary ?? msg('History incomplete')}`;
    return html`<button
      title=${title}
      aria-label=${prefix + title}
      ?disabled=${!visible}
      @click=${(e: MouseEvent) => this.pick(id, e)}
    >
      ${prefix}${id.slice(0, 7)}
      ${visible ? '' : commit ? msg('Excluded by filter') : msg('History incomplete')}
    </button>`;
  }

  private renderTrace() {
    if (!this.route) return nothing;
    const { status, stops, integration, parentNumbers, alternatives } = this.route;
    const indices = [];
    for (let i = 0; i < stops.length; i++) {
      if (
        this.view.allStops ||
        i === 0 ||
        i === stops.length - 1 ||
        this.history.byOid.get(stops[i])!.parentIds.length > 1
      )
        indices.push(i);
    }
    const pageSize = 100;
    const text = {
      'on-target': msg('Already on target'),
      integrated: msg('First integration'),
      'no-path': this.shallow ? msg('Shallow history') : msg('No ancestry path'),
      incomplete: msg('History incomplete'),
      excluded: msg('Excluded by filter'),
    };
    return html`<div class="row" role="status">
        ${text[status]} ${integration ? this.commitButton(integration) : ''}
        ${
          stops.length
            ? html`<button
                @click=${() => {
                  this.routePage = 0;
                  this.view.allStops = !this.view.allStops;
                  this.requestUpdate();
                }}
              >
                ${this.view.allStops ? msg('Merge hops') : msg('All stops')} · ${stops.length}
              </button>`
            : ''
        }
        ${
          alternatives.length > 1
            ? html`<label
                >${msg('Via')}<select
                  @change=${(e: Event) => {
                    this.signal('step');
                    this.view.via = {
                      source: this.primary!,
                      target: this.visit.target,
                      child: (e.target as HTMLSelectElement).value,
                    };
                    this.updateTrace();
                  }}
                >
                  ${alternatives.map((id) => html`<option .selected=${stops[1] === id} value=${id}>${id.slice(0, 12)}</option>`)}
                </select></label
              >`
            : ''
        }
        ${
          indices.length > pageSize
            ? html` <select
                aria-label=${this.view.allStops ? msg('All stops') : msg('Merge hops')}
                @change=${(event: Event) => {
                  this.routePage = (event.target as HTMLSelectElement).selectedIndex;
                }}
              >
                ${Array.from(
                  { length: Math.ceil(indices.length / pageSize) },
                  (_, i) =>
                    html`<option .selected=${this.routePage === i}>
                      ${i * pageSize + 1}–${Math.min((i + 1) * pageSize, indices.length)} /
                      ${indices.length}
                    </option>`,
                )}
              </select>`
            : nothing
        }
        <span class="muted"
          >${msg('Target first-parent history first, then Git parent order.')}</span
        >
      </div>
      <div class="route">
        ${indices
          .slice(this.routePage * pageSize, (this.routePage + 1) * pageSize)
          .map((i) => this.commitButton(stops[i], i ? `P${parentNumbers[i - 1]} · ` : ''))}
      </div>`;
  }

  private renderAtlas() {
    const evidence = this.navigation.evidence.get(this.primary ?? '');
    const feature = this.scene?.features?.get(this.primary ?? '');
    return html` <button
        aria-pressed=${this.view.overlay}
        @click=${() => {
          this.view.overlay = !this.view.overlay;
          this.requestUpdate();
        }}
      >
        ${msg('Ancestry')}
      </button>
      ${this.indexing ? html`<span role="status">${msg('Indexing paths')} ${this.data.inspected.size}/${this.nodes.length}</span>` : ''}
      ${
        !this.indexing && this.data.inspected.size < this.nodes.length
          ? html`<button @click=${() => this.readEvidence(false)}>${msg('Resume')}</button>`
          : ''
      }
      ${
        this.primary
          ? html`<details>
              <summary>
                ${msg('Why here?')}
                ${this.scene?.byOid.get(this.primary)?.line || msg('Unclassified')}
              </summary>
              ${
                this.features
                  ? html`
                      ${msg('Inferred from recurring subjects, branch names and files changed together. Paths compare against parent one, without following renames.')}
                      ${
                        feature
                          ? html`<div>${feature.evidence}</div>
                              ${feature.related.filter((name) => this.scene!.groups.has(name)).map((name) => html`<button @click=${() => this.chooseGroup(name)}>${name}</button>`)} `
                          : nothing
                      }
                    `
                  : msg(
                      'Top directory by changed paths against parent one. Lockfiles and generated paths have less weight. Rename following is off.',
                    )
              }
              ${
                evidence
                  ? html`${pathRegions(evidence.paths).join(' · ')}
                      ${evidence.truncated ? msg('Partial path list') : ''}
                      <div class="row">
                        ${evidence.paths.map(
                          (path) =>
                            html`<button
                              title=${path}
                              aria-pressed=${path === this.visit.highlight}
                              @click=${() => this.highlightPath(path)}
                            >
                              ${msg('Highlight path')}: ${path}
                            </button>`,
                        )}
                      </div>`
                  : msg('Path data unavailable')
              }
            </details>`
          : ''
      }`;
  }

  private renderSelection() {
    const commit = this.history.byOid.get(this.primary ?? '');
    if (!commit) return nothing;
    const point = this.scene?.byOid.get(commit.oid);
    const refs = this.history.refsByCommit[commit.oid] ?? [];
    const merge = commit.parentIds.length > 1 ? this.history.mergeAncestry(commit.oid) : null;
    const children = this.history.childrenOf(commit.oid);
    return html` <div class="row">
        <strong>${commit.shortId}</strong>
        <span class="summary" title=${commit.summary}>${commit.summary}</span>
        ${point?.members ? html`<button @click=${() => this.expand(point)}>${msg('Reveal commit')} · ${point.members.length}</button>` : ''}
        <button
          aria-pressed=${this.view.trace}
          @click=${() => {
            if (this.mode === 'atlas') {
              this.signal('command', 'metro');
              this.visit.maps.metro.trace = true;
            } else {
              this.signal('step');
              this.view.trace = !this.view.trace;
              this.updateTrace();
            }
          }}
        >
          ${msg('Trace to target')}
        </button>
        ${
          commit.parentIds.length === 1
            ? html`<button
                ?disabled=${this.indexing || this.comparing}
                @click=${() => this.readEvidence(true)}
              >
                ${msg('Same patch')}
              </button>`
            : ''
        }
      </div>
      ${
        merge
          ? html`<div class="row">
              ${msg('Incoming')} ${merge.incoming.size} · ${msg('Shared')} ${merge.shared.size}
              ${merge.missing.size || this.shallow ? msg('History incomplete') : ''}
              <span class="muted">${msg('See the selected parent comparison in Details')}</span>
            </div>`
          : ''
      }
      ${this.renderTrace()}
      ${
        this.copies
          ? html`<div role="status">
              ${this.unavailablePatch ? msg('Patch unavailable') : msg('Same patch')}
              ${this.copies.length} ${this.copies.map((id) => this.commitButton(id))}
            </div>`
          : ''
      }
      <details>
        <summary>
          ${msg('Commit and links')} · ${commit.author.name} ·
          ${new Date(commit.timestamp * 1000).toLocaleString(getAppLocale())}
        </summary>
        ${commit.oid} · ${commit.summary}
        <div class="row">
          ${msg('Parents')} ${commit.parentIds.map((id, i) => this.commitButton(id, `P${i + 1} `))}
          ${commit.shallowParentIds?.map(
            (id, i) =>
              html`<span title=${id}
                >P${i + 1} ${id.slice(0, 7)} · ${msg('Shallow history')}</span
              >`,
          )}
          ${msg('Children')} ${children.map((id) => this.commitButton(id))}
        </div>
        <div class="row">
          ${refs.map(
            (ref) =>
              html`<button
                title=${ref.name}
                ?disabled=${ref.refType === 'detachedHead'}
                aria-haspopup="menu"
                @click=${(e: MouseEvent) => {
                  const button = e.currentTarget as HTMLButtonElement;
                  const rect = button.getBoundingClientRect();
                  button.dispatchEvent(
                    new MouseEvent('contextmenu', { clientX: rect.left, clientY: rect.bottom }),
                  );
                }}
                @contextmenu=${(e: MouseEvent) => {
                  e.preventDefault();
                  if (ref.refType !== 'detachedHead')
                    this.dispatchEvent(
                      new CustomEvent('ref-context-menu', {
                        bubbles: true,
                        composed: true,
                        detail: {
                          refName: ref.shorthand,
                          fullName: ref.name,
                          refType: ref.refType,
                          isHead: ref.isHead,
                          position: { x: e.clientX, y: e.clientY },
                        },
                      }),
                    );
                }}
              >
                ${ref.shorthand}
              </button>`,
          )}
          ${(['classic', 'river', 'atlas', 'metro'] as const)
            .filter((m) => m !== this.mode)
            .map(
              (m) =>
                html`<button @click=${() => this.signal('command', m)}>
                  ${msg('Show in')} ${m[0].toUpperCase() + m.slice(1)}
                </button>`,
            )}
        </div>
      </details>`;
  }

  private renderMembers() {
    const group = this.view.group;
    if (group === undefined) return nothing;
    const members = this.scene?.groups.get(group);
    if (!members) return nothing;
    const district = this.scene!.districts.find((area) => area.name === group);
    const start = this.memberPage * 50;
    const end = Math.min(start + 50, members.length);
    const page = (delta: number) => {
      this.memberPage += delta;
      this.shadowRoot!.querySelector('.members main')!.scrollTop = 0;
    };
    return html`<aside class="members" aria-label=${msg('Commits')}>
      <header>
        <strong>${this.groupName(group)} · ${members.length}</strong>
        ${
          district
            ? html`<button
                aria-label=${msg('Zoom in')}
                @click=${() => {
                  const focus = this.scene!.byOid.get(
                    members.includes(this.primary ?? '') ? this.primary! : members[0],
                  )!;
                  const zoom = Math.max(district.detailZoom, 3);
                  this.signal('step');
                  this.view.camera = {
                    zoom,
                    x: this.canvas.clientWidth / 2 - focus.x * zoom,
                    y: this.canvas.clientHeight / 2 - focus.y * zoom,
                    focus: this.primary,
                  };
                  this.draw();
                }}
              >
                ＋
              </button>`
            : nothing
        }
        <button
          @click=${() => {
            this.chooseGroup(undefined);
            this.focusMap();
          }}
        >
          ${msg('All')}
        </button>
      </header>
      <main>
        ${members.slice(start, end).map((id) => {
          const commit = this.history.byOid.get(id)!;
          const refs = this.history.refsByCommit[id];
          return html`<button
            title=${id}
            aria-pressed=${this.selected.includes(id)}
            @click=${(e: MouseEvent) => this.pick(id, e)}
          >
            ${refs?.length ? html`<span class="ref">${refs.map((r) => r.shorthand).join(', ')}</span>` : nothing}
            <span
              >${this.highlights.has(id) ? '★ ' : ''}${commit.parentIds.length > 1 ? '◆ ' : ''}${commit.summary}</span
            >
            <small>${commit.shortId} · ${commit.author.name}</small>
          </button>`;
        })}
      </main>
      ${
        members.length > 50
          ? html`<footer>
              <button aria-label=${msg('Back')} ?disabled=${!start} @click=${() => page(-1)}>
                ←
              </button>
              ${start + 1}–${end} / ${members.length}
              <button
                aria-label=${msg('Forward')}
                ?disabled=${end === members.length}
                @click=${() => page(1)}
              >
                →
              </button>
            </footer>`
          : nothing
      }
    </aside>`;
  }

  private groupName(id: string) {
    if (this.mode === 'atlas') return id || msg('Unclassified');
    const tip = this.scene!.groups.get(id)![0];
    return this.history.refsByCommit[tip]?.[0]?.shorthand || `${msg('Path')} ${id.slice(0, 7)}`;
  }

  private renderLegend() {
    if (!this.scene) return nothing;
    const group = this.view.group;
    const stops = group === undefined ? undefined : this.scene.groups.get(group);
    const atlas = this.mode === 'atlas';
    const members = stops ?? this.data.ids;
    const lines = this.lineIds.slice(this.linePage * 100, this.linePage * 100 + 100);
    if (stops && !lines.includes(group!)) lines.unshift(group!);
    const selected = members.indexOf(this.primary ?? '');
    const start = Math.max(0, selected - 40);
    return html`<label
        >${atlas ? msg('Region') : msg('Line')}
        ${group !== undefined ? html`<span class="swatch" style="border-color:var(--color-branch-${(colorNumber(group) % 16) + 1})"></span>` : ''}
        <select
          @change=${(e: Event) => this.chooseGroup((e.target as HTMLSelectElement).value.slice(1) || ((e.target as HTMLSelectElement).value ? '' : undefined))}
        >
          <option value="" .selected=${group === undefined}>
            ${msg('All')} · ${this.nodes.length}
          </option>
          ${lines.map(
            (id) =>
              html`<option value=${':' + id} .selected=${group === id}>
                ${this.groupName(id)} · ${this.scene!.groups.get(id)!.length}
              </option>`,
          )}
        </select>
      </label>
      ${
        this.lineIds.length > 100
          ? html`
              <button
                aria-label=${msg('Back')}
                ?disabled=${!this.linePage}
                @click=${() => this.linePage--}
              >
                ‹
              </button>
              ${this.linePage + 1}/${Math.ceil(this.lineIds.length / 100)}
              <button
                aria-label=${msg('Forward')}
                ?disabled=${(this.linePage + 1) * 100 >= this.lineIds.length}
                @click=${() => this.linePage++}
              >
                ›
              </button>
            `
          : nothing
      }
      <label
        >${msg('Commits')}
        <select
          @change=${(e: Event) => this.pick((e.target as HTMLSelectElement).value, new MouseEvent('click'))}
        >
          <option disabled .selected=${selected < 0}>${msg('Select a commit')}</option>
          ${members
            .slice(start, start + 100)
            .map(
              (id) =>
                html`<option value=${id} .selected=${this.primary === id}>
                  ${this.highlights.has(id) ? '★' : ''}${id.slice(0, 10)}
                  ${this.history.byOid.get(id)!.summary}
                </option>`,
            )}
        </select>
      </label>`;
  }

  render() {
    return html`<div class="bar">
        <button aria-label=${msg('Back')} @click=${() => this.signal('command', 'back')}>←</button>
        <button aria-label=${msg('Forward')} @click=${() => this.signal('command', 'forward')}>
          →
        </button>
        <button aria-label=${msg('Zoom out')} @click=${() => this.zoom(0.8)}>−</button>
        <button aria-label=${msg('Zoom in')} @click=${() => this.zoom(1.25)}>+</button>
        <button
          ?disabled=${!this.scene}
          @click=${() => {
            this.signal('step');
            this.fit();
          }}
        >
          ${msg('Fit')}
        </button>
        <button
          @click=${() => {
            this.signal('step');
            this.visit.maps[this.mode] = initialMap();
            this.updateTrace();
            this.layout();
          }}
        >
          ${msg('Reset')}
        </button>
        ${
          this.mode === 'atlas'
            ? [false, true].map(
                (folders) => html`
                  <button
                    aria-pressed=${folders === !this.features}
                    @click=${() => {
                      if (folders === !this.features) return;
                      this.signal('step');
                      this.visit.maps.atlas = { ...initialMap(), folders };
                      this.layout();
                      this.requestUpdate();
                    }}
                  >
                    ${folders ? msg('Folders') : msg('Features')}
                  </button>
                `,
              )
            : nothing
        }
        ${
          this.mode === 'river'
            ? (['overview', 'work', 'commits'] as const).map(
                (level) =>
                  html` <button
                    aria-pressed=${level === this.view.scale}
                    @click=${() => {
                      this.signal('step');
                      this.scale(level);
                    }}
                  >
                    ${{ overview: msg('Overview'), work: msg('Work'), commits: msg('Commits') }[level]}
                  </button>`,
              )
            : ''
        }
        <label
          >${msg('Target')}
          <select
            @change=${(e: Event) => {
              this.signal('step');
              this.visit.target = (e.target as HTMLSelectElement).value;
              this.view.via = undefined;
              this.layout();
              this.updateTrace();
            }}
          >
            <option value="" .selected=${!this.visit.target}>HEAD</option>
            ${
              this.visit.target && !this.refs.has(this.visit.target)
                ? html`<option value=${this.visit.target} disabled selected>
                    ${this.visit.target} · ${msg('History incomplete')}
                  </option>`
                : nothing
            }
            ${[...this.refs.keys()].map((name) => html`<option value=${name} .selected=${this.visit.target === name}>${name.replace(/^refs\/(heads|remotes)\//, '')}</option>`)}
          </select>
        </label>
        ${this.renderLegend()}
      </div>
      <div class="map-body">
        <div class="stage">
          <canvas
            tabindex="0"
            role="img"
            aria-label=${`${this.mode}: ${msg('Arrow keys navigate commits. Alt plus arrows pans. Plus and minus zoom.')}`}
            @keydown=${this.key}
            @click=${this.activate}
            @contextmenu=${this.activate}
            @wheel=${(e: WheelEvent) => {
              e.preventDefault();
              if (e.metaKey || e.ctrlKey)
                this.zoom(
                  Math.exp(-Math.max(-200, Math.min(200, e.deltaY)) * 0.004),
                  e.offsetX,
                  e.offsetY,
                );
              else this.pan(-e.deltaX, -e.deltaY);
            }}
            @pointerdown=${(e: PointerEvent) => {
              this.hint.hidden = true;
              this.drag = { x: e.clientX, y: e.clientY, moved: false };
              this.canvas.setPointerCapture(e.pointerId);
            }}
            @pointerleave=${() => {
              this.hint.hidden = true;
            }}
            @pointermove=${(e: PointerEvent) => {
              if (!this.drag || !this.canvas.hasPointerCapture(e.pointerId)) return this.inspect(e);
              const dx = e.clientX - this.drag.x;
              const dy = e.clientY - this.drag.y;
              if (this.drag.moved || Math.hypot(dx, dy) > 3) {
                this.drag = { x: e.clientX, y: e.clientY, moved: true };
                this.pan(dx, dy);
              }
            }}
          ></canvas>
          <div class="hint" hidden></div>
        </div>
        ${this.renderMembers()}
      </div>
      <div class="info">
        ${
          this.failed
            ? html`<div class="alert" role="alert">
                ${msg('Layout failed')}
                <button @click=${() => this.layout()}>${msg('Retry')}</button>
                <button @click=${() => this.signal('command', 'classic')}>
                  ${msg('Return to Classic')}
                </button>
              </div>`
            : ''
        }
        ${
          this.busy || this.indexing || this.comparing
            ? html`<span role="status">${msg('Working…')}</span>
                <button
                  @click=${() => {
                    if (this.busy && !this.indexing) this.failLayout();
                    this.batch++;
                    this.comparing = this.indexing = false;
                  }}
                >
                  ${msg('Cancel')}
                </button>`
            : ''
        }
        ${
          this.indexError
            ? html`<span role="alert">${msg('Path data unavailable')}</span>
                <button @click=${() => this.readEvidence(this.isPatchRequest)}>
                  ${msg('Retry')}
                </button>`
            : ''
        }
        <span class="muted"
          >${this.features ? msg('Inferred features, not ancestry') : this.mode === 'atlas' ? msg('Related paths, not ancestry') : msg('Older → newer · topological order')}
          · ${msg('◆ merge')} ${this.mode === 'atlas' ? '' : msg('· dashed: incoming parent')}</span
        >
        ${this.hasMore ? html`<button ?disabled=${this.loading} @click=${() => this.signal('more')}>${msg('Load more')}</button>` : ''}
        ${this.mode === 'atlas' ? this.renderAtlas() : ''}
        ${
          this.visit.highlight
            ? html`<button
                @click=${() => {
                  this.signal('step');
                  this.visit.highlight = '';
                  this.refreshHighlights();
                  this.requestUpdate();
                }}
              >
                ${msg('Clear highlight')} · ${this.visit.highlight}
              </button>`
            : ''
        }
        ${this.renderSelection()}
      </div>`;
  }
}
