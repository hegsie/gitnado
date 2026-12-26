import { expect, fixture, html, nextFrame, oneEvent, waitUntil } from '@open-wc/testing';
import { commit, nestedHistory, oid } from '../../../graph/__tests__/history-fixture.ts';
import type { Commit } from '../../../types/git.types.ts';
import type { HistoryScene } from '../../../graph/history-scene.ts';
import type { Hit } from '../../../graph/history-paint.ts';
import type { HistoryNavigation } from '../../../graph/history-navigation.ts';
import { settingsStore } from '../../../stores/settings.store.ts';
import {
  clearGraphCacheForTests,
  evictGraphCache,
  type GnGraphCanvas,
} from '../gn-graph-canvas.ts';
import type { GnHistoryMap } from '../gn-history-map.ts';

const path = '/test/views';
const other = '/test/worktree';
const calls: string[] = [];
const branch = {
  name: 'refs/heads/trunk',
  shorthand: 'trunk',
  refType: 'localBranch',
  isHead: true,
};
const remote = {
  name: 'refs/remotes/up/topic',
  shorthand: 'up/topic',
  refType: 'remoteBranch',
  isHead: false,
};
let commits: Commit[];
let pageSize: number;
let cb = 0;
let insights: (ids: string[], patch: boolean) => Promise<unknown>;
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  transformCallback: () => cb++,
  invoke: async (
    command: string,
    args: { commitOids: string[]; patchIds: boolean; skip?: number },
  ) => {
    calls.push(command);
    switch (command) {
      case 'get_commit_history':
        return args.skip ? commits.slice(args.skip) : commits.slice(0, pageSize);
      case 'get_commit_total':
        return commits.length;
      case 'get_refs_by_commit':
        return { [oid(22)]: [branch], [oid(20)]: [remote] };
      case 'search_commits':
        return [commits[2]];
      case 'get_history_insights':
        return insights(args.commitOids, args.patchIds);
      default:
        return [];
    }
  },
};
interface Internals {
  scrollState: { getScroll(): { scrollTop: number }; setScroll(y: number, x: number): void };
  ROW_HEIGHT: number;
  navigation: HistoryNavigation;
  selectedNodes: Set<string>;
  selectedNode: { oid: string } | null;
  lastClickedNode: { oid: string } | null;
}
function state(el: GnGraphCanvas) {
  return el as unknown as Internals;
}
function map(el: GnGraphCanvas) {
  return el.shadowRoot!.querySelector('gn-history-map') as GnHistoryMap;
}
function scene(el: GnGraphCanvas) {
  return (map(el) as unknown as { scene: HistoryScene }).scene;
}
function canvas(el: GnGraphCanvas) {
  return map(el).shadowRoot!.querySelector('canvas')!;
}
function hits(el: GnGraphCanvas) {
  return (map(el) as unknown as { hits: Hit[] }).hits;
}
function pointAt(el: GnGraphCanvas, hit: Hit, type = 'click') {
  const rect = canvas(el).getBoundingClientRect();
  canvas(el).dispatchEvent(
    new PointerEvent(type, { clientX: rect.left + hit.x, clientY: rect.top + hit.y }),
  );
}
function button(el: GnGraphCanvas, text: string) {
  const found = [...map(el).shadowRoot!.querySelectorAll('button')].find(
    (b) => b.getAttribute('aria-label') === text || b.textContent!.trim().startsWith(text),
  );
  expect(found, text).not.to.be.undefined;
  return found!;
}
async function command(el: GnGraphCanvas, mode: string) {
  el.historyCommand(mode);
  await el.updateComplete;
  await map(el)?.updateComplete;
  await nextFrame();
}
async function graph() {
  const el = await fixture<GnGraphCanvas>(
    html`<gn-graph-canvas
      style="width:960px;height:640px"
      .repositoryPath=${path}
      .commitCount=${pageSize}
    ></gn-graph-canvas>`,
  );
  await waitUntil(() => el.getLoadedCommits().length === Math.min(pageSize, commits.length));
  await el.updateComplete;
  return el;
}
function pick(el: GnGraphCanvas, id: number, init: MouseEventInit = {}, type = 'click') {
  const point = scene(el).byOid.get(oid(id))!;
  const camera = map(el).visit.maps[map(el).mode].camera!;
  const rect = canvas(el).getBoundingClientRect();
  canvas(el).dispatchEvent(
    new MouseEvent(type, {
      ...init,
      bubbles: true,
      cancelable: true,
      clientX: rect.left + camera.x + point.x * camera.zoom,
      clientY: rect.top + camera.y + point.y * camera.zoom,
    }),
  );
}

const transitions = [
  'river',
  'classic',
  'atlas',
  'classic',
  'metro',
  'river',
  'atlas',
  'river',
  'metro',
  'atlas',
  'metro',
  'classic',
];
describe('Shared history host', () => {
  beforeEach(() => {
    clearGraphCacheForTests();
    for (const p of [path, other]) {
      localStorage.removeItem(`gitnado-history-view:${p}`);
      localStorage.removeItem(`gitnado-hidden-branches-${p}`);
    }
    calls.length = 0;
    pageSize = 5000;
    commits = nestedHistory();
    insights = async (ids, patch) =>
      ids.map((id, i) => ({
        oid: id,
        paths: [id === oid(20) ? 'src/a.txt' : `tests/${i}.ts`],
        truncated: false,
        patchId: patch && [9, 14, 20].map(oid).includes(id) ? 'identical' : null,
      }));
  });

  it('keeps no selection and single selection distinct across all twelve transitions', async () => {
    const el = await graph();
    for (const selection of [undefined, oid(14)]) {
      if (selection) el.selectCommit(selection);
      for (const mode of transitions) {
        await command(el, mode);
        expect(state(el).selectedNode?.oid).to.equal(selection);
        expect(state(el).navigation.current.selection.oids).to.deep.equal(
          selection ? [selection] : [],
        );
      }
    }
    expect(calls.filter((c) => c === 'get_commit_history')).to.have.length(1);
  });

  it('records one Classic visit per selection and ignores layout-driven scrolling', async () => {
    commits = Array.from({ length: 150 }, (_, i) => commit(150 - i, 149 - i));
    const el = await graph();
    el.selectCommit(oid(1));
    expect(state(el).navigation.past).to.have.length(1);
    expect(state(el).scrollState.getScroll().scrollTop).to.be.greaterThan(0);
    await command(el, 'back');
    expect(state(el).scrollState.getScroll().scrollTop).to.equal(0);
    el.shadowRoot!.querySelector('canvas')!.dispatchEvent(new WheelEvent('wheel', { deltaY: -60 }));
    state(el).scrollState.setScroll(1, 0);
    expect(state(el).navigation.future).to.have.length(1);
    await command(el, 'forward');
    expect(state(el).selectedNode?.oid).to.equal(oid(1));
  });

  it('catches up to a deep Classic viewport after refresh and density changes in River', async () => {
    pageSize = 100;
    commits = Array.from({ length: 400 }, (_, i) => commit(400 - i, 399 - i));
    const el = await graph();
    const initialHeight = state(el).ROW_HEIGHT;
    state(el).scrollState.setScroll(8000, 0);
    await waitUntil(() => el.hasLoadedCommit(oid(1)));
    await command(el, 'river');
    const density = settingsStore.getState().density;
    try {
      settingsStore.getState().setDensity('compact');
      const changed = oneEvent(el, 'graph-commits-changed');
      el.refresh();
      await changed;
      expect(el.getLoadedCommits().length).to.equal(100);
      await command(el, 'classic');
      await waitUntil(() => el.hasLoadedCommit(oid(1)));
      expect(state(el).ROW_HEIGHT).to.equal(Math.round(28 * el.getZoom()));
      expect(state(el).scrollState.getScroll().scrollTop / state(el).ROW_HEIGHT).to.be.closeTo(
        8000 / initialHeight,
        0.01,
      );
    } finally {
      settingsStore.getState().setDensity(density);
    }
  });

  it('forgets an unavailable selection after going back to an empty visit', async () => {
    const el = await graph();
    el.selectCommit(oid(20));
    for (const page of [[commit(22)], nestedHistory()]) {
      commits = page;
      const changed = oneEvent(el, 'graph-commits-changed');
      el.refresh();
      await changed;
      if (page.length === 1) await command(el, 'back');
      expect(state(el).selectedNode).to.be.null;
      expect(state(el).navigation.current.selection.oids).to.be.empty;
    }
  });

  it('keeps the selected line and station anchored when new commits extend a tip', async () => {
    commits = [commit(22, 21), commit(21)];
    const el = await graph();
    el.selectCommit(oid(21));
    await command(el, 'metro');
    const view = map(el).visit.maps.metro;
    view.group = scene(el).byOid.get(oid(21))!.line;
    const x = () => view.camera!.x + scene(el).byOid.get(oid(21))!.x * view.camera!.zoom;
    const before = x();
    commits.unshift(...Array.from({ length: 20 }, (_, i) => commit(42 - i, 41 - i)));
    const changed = oneEvent(el, 'graph-commits-changed');
    el.refresh();
    await changed;
    await nextFrame();
    expect(scene(el).groups.get(view.group!)).to.include(oid(21));
    expect(x()).to.be.closeTo(before, 0.01);
  });

  it('anchors an unselected map through a refresh while Classic is open', async () => {
    commits = Array.from({ length: 22 }, (_, i) => commit(22 - i, 21 - i));
    const el = await graph();
    await command(el, 'metro');
    await nextFrame();
    const view = map(el).visit.maps.metro;
    const anchor = view.anchor!.oid;
    const x = () => view.camera!.x + scene(el).byOid.get(anchor)!.x * view.camera!.zoom;
    const before = x();
    await command(el, 'classic');
    commits.unshift(...Array.from({ length: 60 }, (_, i) => commit(82 - i, 81 - i)));
    const changed = oneEvent(el, 'graph-commits-changed');
    el.refresh();
    await changed;
    await command(el, 'metro');
    expect(x()).to.be.closeTo(before, 0.01);
  });

  it('reconciles saved line IDs on both rebuilt and cached scenes', async () => {
    commits = [commit(22, 20), commit(20, 1), commit(1)];
    const el = await graph();
    await command(el, 'metro');
    const navigation = state(el).navigation;
    const view = () => navigation.current.maps.metro;
    view().group = oid(22);
    const target = map(el).shadowRoot!.querySelector('select')!;
    target.value = remote.name;
    target.dispatchEvent(new Event('change'));
    await nextFrame();
    await command(el, 'back');
    expect(scene(el).groups.get(view().group!)).to.include(oid(22));
    view().group = oid(99);
    navigation.remember();
    view().group = undefined;
    await command(el, 'back');
    expect(view().group).to.be.undefined;
  });

  it('reuses path evidence when paging, shares highlights with Classic and explains off-page selections', async () => {
    pageSize = 8;
    localStorage.setItem(`gitnado-history-view:${path}`, 'atlas');
    const requests: string[][] = [];
    const load = insights;
    insights = async (ids, patch) => {
      requests.push(ids);
      return load(ids, patch);
    };
    const el = await graph();
    el.selectCommit(oid(20));
    await nextFrame();
    button(el, 'Highlight path').click();
    button(el, 'Load more').click();
    await waitUntil(() => el.getLoadedCommits().length === 22);
    await nextFrame();
    expect(requests.map((r) => r.length)).to.deep.equal([8, 14]);
    button(el, 'Folders').click();
    await nextFrame();
    expect(scene(el).groups.get('src/')).to.deep.equal([oid(20)]);
    await command(el, 'classic');
    const classic = el as unknown as { renderer: { highlightedOids: Set<string> } };
    expect([...classic.renderer.highlightedOids]).to.deep.equal([oid(20)]);
    const clear = [...el.shadowRoot!.querySelectorAll('button')].find((b) =>
      b.textContent!.includes('Clear highlight'),
    )!;
    clear.click();
    expect(classic.renderer.highlightedOids.size).to.equal(0);
    await command(el, 'metro');
    el.selectCommit(oid(3));
    const changed = oneEvent(el, 'graph-commits-changed');
    el.refresh();
    await changed;
    await nextFrame();
    const notice = el.shadowRoot!.querySelector('.history-notice')!;
    expect(notice.textContent).to.contain('Outside loaded history');
    notice.querySelector('button')!.click();
    await waitUntil(() => el.hasLoadedCommit(oid(3)));
    await nextFrame();
    expect(state(el).selectedNode!.oid).to.equal(oid(3));
    expect(el.shadowRoot!.querySelector('.history-notice')).to.be.null;
  });

  it('preserves hidden selections in order while switching tabs and clearing a branch filter', async () => {
    commits = [commit(22, 1), commit(20, 1), commit(1)];
    const el = await graph();
    el.selectCommit(oid(22));
    await command(el, 'metro');
    pick(el, 20, { ctrlKey: true });
    el.toggleBranch(remote.shorthand);
    await nextFrame();
    expect(state(el).selectedNode).to.be.null;
    expect(state(el).navigation.current.selection.primary).to.equal(oid(20));
    el.repositoryPath = other;
    await el.updateComplete;
    await nextFrame();
    el.repositoryPath = path;
    await el.updateComplete;
    await nextFrame();
    expect(el.shadowRoot!.querySelector('.history-notice')!.textContent).to.include(
      'Excluded by filter',
    );
    el.shadowRoot!.querySelector<HTMLButtonElement>('.history-notice button')!.click();
    await nextFrame();
    expect([...state(el).selectedNodes]).to.deep.equal([oid(22), oid(20)]);
    expect(state(el).lastClickedNode!.oid).to.equal(oid(20));
  });

  it('cancels an export when its renderer is replaced during the data fill', async () => {
    const el = await graph();
    let resolve!: () => void;
    const host = el as unknown as { queueDataFetch: () => Promise<void>; isLoadingStats: boolean };
    host.queueDataFetch = () =>
      new Promise<void>((r) => {
        resolve = r;
      });
    const result = el.exportAsImage();
    await command(el, 'river');
    resolve();
    await result;
    expect(host.isLoadingStats).to.be.false;
  });

  it('preserves the exact selection, anchor, search hits and refs across all twelve transitions', async () => {
    const el = await graph();
    const updated = oneEvent(el, 'graph-commits-changed');
    el.searchFilter = {
      query: '',
      author: '',
      dateFrom: '',
      dateTo: '',
      filePath: 'src/a.txt',
      branch: '',
    };
    await updated;
    await command(el, 'metro');
    el.selectCommit(oid(20));
    await nextFrame();
    pick(el, 21, { metaKey: true });
    await el.updateComplete;
    await command(el, 'classic');
    expect([...state(el).selectedNodes]).to.deep.equal([oid(20), oid(21)]);
    const events: Event[] = [];
    for (const type of ['commit-selected', 'graph-commits-changed'])
      el.addEventListener(type, (e) => events.push(e));
    calls.length = 0;
    for (const mode of transitions) {
      await command(el, mode);
      expect(el.historyMode).to.equal(mode);
      expect(el.getHeadOid()).to.equal(oid(22));
      expect(el.searchFilter.filePath).to.equal('src/a.txt');
      expect(state(el).selectedNode!.oid).to.equal(oid(21));
      expect([...state(el).selectedNodes]).to.deep.equal([oid(20), oid(21)]);
      expect(state(el).lastClickedNode!.oid).to.equal(oid(21));
      expect(!!el.shadowRoot!.querySelector('canvas[role=img]')).to.equal(mode === 'classic');
      if (mode !== 'classic') {
        expect([...map(el).searchHits]).to.deep.equal([oid(20)]);
        expect(scene(el).byOid.has(oid(21))).to.be.true;
        expect(el.shadowRoot!.querySelector('[title="Export graph"]')).to.be.null;
        el.exportAsSvg();
        await el.exportAsImage();
      }
    }
    expect(events).to.be.empty;
    expect(calls.filter((c) => /history|checkout|fetch|stage|reset/.test(c))).to.deep.equal([
      'get_history_insights',
    ]);
  });

  it('routes toolbar, compact and arrow-key switches and restores independent worktree positions', async () => {
    const el = await graph();
    const picker = el.shadowRoot!.querySelector('[role=radiogroup]')!;
    picker.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight' }));
    await el.updateComplete;
    await nextFrame();
    expect(el.historyMode).to.equal('river');
    picker.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    expect(map(el).shadowRoot!.activeElement).to.equal(canvas(el));
    el.selectCommit(oid(20));
    await nextFrame();
    canvas(el).dispatchEvent(new WheelEvent('wheel', { deltaX: 15, deltaY: 7 }));
    const saved = { ...map(el).visit.maps.river.camera };
    const compact = el.shadowRoot!.querySelector('select.view-compact') as HTMLSelectElement;
    compact.value = 'metro';
    compact.dispatchEvent(new Event('change'));
    await el.updateComplete;
    button(el, 'Zoom in').click();
    await command(el, 'river');
    expect(map(el).visit.maps.river.camera).to.deep.equal(saved);
    el.repositoryPath = other;
    await el.updateComplete;
    await waitUntil(() => el.hasLoadedCommit(oid(20)));
    expect(el.historyMode).to.equal('classic');
    expect(state(el).selectedNode).to.be.null;
    el.selectCommit(oid(14));
    await command(el, 'atlas');
    el.repositoryPath = path;
    await el.updateComplete;
    await nextFrame();
    expect(state(el).selectedNode!.oid).to.equal(oid(20));
    expect(el.historyMode).to.equal('river');
    expect(map(el).visit.maps.river.camera).to.deep.equal(saved);
    evictGraphCache(other);
    await command(el, 'reset');
    expect(el.historyMode).to.equal('classic');
  });

  it('expands ribbons without selecting their members and restores the camera with Back', async () => {
    const el = await graph();
    el.selectCommit(oid(9));
    await command(el, 'river');
    button(el, 'Overview').click();
    await nextFrame();
    expect(scene(el).byOid.get(oid(9))!.members).to.include(oid(9));
    button(el, 'Reveal commit').click();
    await nextFrame();
    expect(scene(el).byOid.get(oid(9))!.members).to.be.undefined;
    expect([...state(el).selectedNodes]).to.deep.equal([oid(9)]);
    button(el, 'Fit').click();
    const fit = { ...map(el).visit.maps.river.camera };
    await command(el, 'back');
    await command(el, 'forward');
    expect(map(el).visit.maps.river.camera).to.deep.equal(fit);
    button(el, 'Reset').click();
    await nextFrame();
    button(el, 'Commits').click();
    await nextFrame();
    expect(scene(el).points).to.have.length(22);
    button(el, 'Work').click();
    await nextFrame();
    const event = new KeyboardEvent('keydown', { key: 'Enter' });
    canvas(el).dispatchEvent(event);
    await nextFrame();
    expect(scene(el).byOid.get(oid(9))!.members).to.be.undefined;
  });

  it('offers ordered parent navigation, a real trace and patch matches without reselecting a copy', async () => {
    const el = await graph();
    el.selectCommit(oid(20));
    await command(el, 'metro');
    button(el, 'Trace to target').click();
    await nextFrame();
    const root = map(el).shadowRoot!;
    expect(root.querySelectorAll('.route button')).to.have.length(3);
    expect(root.querySelector('.route')!.textContent).to.contain('P2');
    button(el, 'All stops').click();
    button(el, 'Same patch').click();
    await nextFrame();
    expect(root.querySelector('[title^="' + oid(14) + '"]')).not.to.be.null;
    expect(state(el).selectedNode!.oid).to.equal(oid(20));
    const target = root.querySelector('select')!;
    target.value = remote.name;
    target.dispatchEvent(new Event('change'));
    await nextFrame();
    expect(root.textContent).to.contain('Already on target');
    expect(el.getHeadOid()).to.equal(oid(22));
    const context = oneEvent(el, 'commit-context-menu');
    canvas(el).dispatchEvent(new KeyboardEvent('keydown', { key: 'ContextMenu' }));
    expect((await context).detail.commit.oid).to.equal(oid(20));
    const ref = oneEvent(el, 'ref-context-menu');
    button(el, remote.shorthand).dispatchEvent(new MouseEvent('contextmenu'));
    expect((await ref).detail.fullName).to.equal(remote.name);
    const activated = oneEvent(el, 'ref-context-menu');
    button(el, remote.shorthand).click();
    expect((await activated).detail.fullName).to.equal(remote.name);
    const line = root.querySelectorAll('select')[1];
    line.selectedIndex = 1;
    line.dispatchEvent(new Event('change'));
    await nextFrame();
    expect(map(el).visit.maps.metro.group).not.to.be.undefined;
    const members = root.querySelectorAll('select')[2];
    members.selectedIndex = 1;
    members.dispatchEvent(new Event('change'));
    await nextFrame();
    expect(state(el).selectedNode!.oid).to.equal(members.options[1].value);
  });

  it('distinguishes highlighting a path from filtering, with retry and stale response rejection', async () => {
    const el = await graph();
    el.selectCommit(oid(20));
    const good = insights;
    insights = async () => {
      throw new Error('Unavailable');
    };
    await command(el, 'atlas');
    expect(map(el).shadowRoot!.textContent).to.include('Path data unavailable');
    insights = good;
    button(el, 'Retry').click();
    await nextFrame();
    const root = map(el).shadowRoot!;
    button(el, 'Highlight path').click();
    await nextFrame();
    expect(el.searchFilter).to.be.null;
    expect(map(el).visit.highlight).to.equal('src/a.txt');
    button(el, 'Folders').click();
    await nextFrame();
    const region = root.querySelectorAll('select')[1];
    region.value = ':src/';
    region.dispatchEvent(new Event('change'));
    await nextFrame();
    expect(map(el).visit.maps.atlas.group).to.equal('src/');
    expect(state(el).selectedNode!.oid).to.equal(oid(20));
    button(el, 'Ancestry').click();
    button(el, 'Clear highlight').click();
    await nextFrame();
    expect(map(el).visit.highlight).to.equal('');
    let settle!: (value: unknown) => void;
    insights = () =>
      new Promise((resolve) => {
        settle = resolve;
      });
    button(el, 'Same patch').click();
    await nextFrame();
    button(el, 'Cancel').click();
    button(el, 'Trace to target').click();
    await nextFrame();
    settle([]);
    await nextFrame();
    expect(el.historyMode).to.equal('metro');
    expect(map(el).shadowRoot!.textContent).to.include('First integration');
    expect(map(el).shadowRoot!.textContent).not.to.include('Patch unavailable');
  });

  it('opens inferred features across folders, pages their commits and highlights the evidence', async () => {
    commits = Array.from({ length: 80 }, (_, i) => ({
      ...commit(80 - i),
      summary:
        i < 60
          ? `feat: request grid pagination and selection for compact windows ${i}`
          : `fix: billing export ${i}`,
    }));
    insights = async (ids) =>
      ids.map((id, i) => ({
        oid: id,
        paths: [
          i >= 60 ? 'src/BillingExport.ts' : i % 2 ? 'src/RequestGrid.ts' : 'docs/RequestGrid.md',
        ],
      }));
    const el = await graph();
    await command(el, 'atlas');
    await nextFrame();
    const root = map(el).shadowRoot!;
    const view = map(el).visit.maps.atlas;
    button(el, 'Features').click();
    expect(scene(el).groups.get('Request Grid')).to.have.length(60);
    expect(scene(el).groups.get('Billing Export')).to.have.length(20);
    const sample = hits(el).find((h) => h.station?.line === 'Request Grid')!;
    pointAt(el, sample, 'pointermove');
    const hint = root.querySelector<HTMLElement>('.hint')!;
    expect(hint.textContent).to.include('compact windows');
    expect(hint.getBoundingClientRect().right).to.be.at.most(
      canvas(el).getBoundingClientRect().right,
    );
    canvas(el).dispatchEvent(new PointerEvent('pointerleave'));
    expect(hint.hidden).to.be.true;
    pointAt(el, sample);
    await nextFrame();
    expect(state(el).selectedNode!.oid).to.equal(sample.station!.oid);
    expect(root.querySelector('details')!.textContent).to.include('Request Grid');
    const card = hits(el).find((h) => h.district === 'Request Grid')!;
    pointAt(el, { ...card, y: card.y - card.h + 15 });
    await nextFrame();
    await nextFrame();
    expect(view.group).to.equal('Request Grid');
    const list = () => root.querySelectorAll<HTMLButtonElement>('.members main button');
    expect(list()).to.have.length(50);
    const path = hits(el).find((h) => h.path)!;
    pointAt(el, path, 'pointermove');
    expect(hint.textContent).to.equal(path.path);
    pointAt(el, path);
    await nextFrame();
    expect(map(el).visit.highlight).to.equal(path.path);
    root.querySelector<HTMLButtonElement>('.members footer button:last-child')!.click();
    await nextFrame();
    expect(list()).to.have.length(10);
    const member = list()[0];
    const id = member.title;
    member.click();
    await nextFrame();
    expect(state(el).selectedNode!.oid).to.equal(id);
    root.querySelector<HTMLButtonElement>('.members footer button')!.click();
    await nextFrame();
    root.querySelector<HTMLButtonElement>('.members header button')!.click();
    await nextFrame();
    const zoom = view.camera!.zoom;
    expect(hits(el).some((h) => h.station?.oid === id)).to.be.true;
    canvas(el).click();
    expect(view.camera!.zoom).to.equal(zoom);
    button(el, 'All').focus();
    button(el, 'All').click();
    await nextFrame();
    expect(root.querySelector('.members')).to.be.null;
    expect(root.activeElement).to.equal(canvas(el));
    const select = root.querySelectorAll('select')[1];
    select.value = ':Billing Export';
    select.dispatchEvent(new Event('change'));
    await nextFrame();
    root.querySelector<HTMLButtonElement>('.members header button')!.click();
    await nextFrame();
    expect(hits(el).some((h) => h.station?.line === 'Billing Export')).to.be.true;
    button(el, 'Folders').click();
    await nextFrame();
    expect(scene(el).groups.get('docs/')).to.have.length(30);
    await command(el, 'back');
    expect(scene(el).groups.get('Request Grid')).to.have.length(60);
  });

  it('pages a large line legend without dropping an isolated line or its member controls', async () => {
    commits = Array.from({ length: 225 }, (_, i) => commit(225 - i));
    const el = await graph();
    await command(el, 'river');
    const root = map(el).shadowRoot!;
    const legend = root.querySelectorAll('select')[1];
    expect(legend.options.length).to.equal(101);
    legend.selectedIndex = 1;
    const line = legend.value;
    legend.dispatchEvent(new Event('change'));
    await nextFrame();
    root.querySelectorAll<HTMLButtonElement>('.bar [aria-label=Forward]')[1].click();
    await nextFrame();
    expect(legend.options.length).to.equal(102);
    expect(legend.value).to.equal(line);
    root.querySelectorAll<HTMLButtonElement>('.bar [aria-label=Back]')[1].click();
    await nextFrame();
    expect(legend.value).to.equal(line);
    button(el, 'All').click();
    await nextFrame();
    expect(root.querySelector('.members')).to.be.null;
  });

  it('ignores obsolete region choices and focuses the first member with no selection', async () => {
    const el = await graph();
    await command(el, 'atlas');
    button(el, 'Folders').click();
    await nextFrame();
    const root = map(el).shadowRoot!;
    const legend = root.querySelectorAll('select')[1];
    for (const value of [':src/', ':tests/']) {
      legend.value = value;
      legend.dispatchEvent(new Event('change'));
    }
    await nextFrame();
    const view = map(el).visit.maps.atlas;
    expect(view.group).to.equal('tests/');
    root.querySelector<HTMLButtonElement>('.members header button')!.click();
    await nextFrame();
    const first = scene(el).groups.get('tests/')![0];
    const hit = hits(el).find((h) => h.station?.oid === first)!;
    expect(hit.x).to.be.closeTo(canvas(el).clientWidth / 2, 1);
    expect(state(el).selectedNode).to.be.null;
    view.group = 'removed/';
    map(el).requestUpdate();
    await nextFrame();
    expect(root.querySelector('.members')).to.be.null;
  });

  it('retains only one large map layout while switching views', async () => {
    commits = Array.from({ length: 10001 }, (_, i) => commit(i + 1, i + 2));
    pageSize = commits.length;
    const el = await graph();
    for (const mode of ['metro', 'river']) {
      await command(el, mode);
      await waitUntil(() => scene(el)?.byOid.size === commits.length, 'large worker layout', {
        timeout: 5000,
      });
      const { data } = map(el) as unknown as { data: { scenes: Map<string, unknown> } };
      expect([...data.scenes.keys()]).to.deep.equal([mode]);
    }
  });

  it('shows full refs and folded counts with a tooltip inside the lower canvas edge', async () => {
    const el = await graph();
    await command(el, 'river');
    const surface = canvas(el);
    const tip = hits(el).find((h) => h.station?.oid === oid(22))!;
    surface.dispatchEvent(new WheelEvent('wheel', { deltaY: tip.y - surface.clientHeight + 16 }));
    await nextFrame();
    const hint = map(el).shadowRoot!.querySelector<HTMLElement>('.hint')!;
    pointAt(
      el,
      hits(el).find((h) => h.station?.oid === oid(22))!,
      'pointermove',
    );
    expect(hint.textContent).to.include('trunk');
    expect(hint.getBoundingClientRect().bottom).to.be.at.most(
      surface.getBoundingClientRect().bottom,
    );
    button(el, 'Fit').click();
    await nextFrame();
    pointAt(
      el,
      hits(el).find((h) => h.station?.members)!,
      'pointermove',
    );
    expect(hint.textContent).to.include('Commits');
  });

  it('preserves an off-centre pointer across folding even when the selection is off screen', async () => {
    commits = Array.from({ length: 400 }, (_, i) => commit(400 - i, 399 - i));
    const el = await graph();
    el.selectCommit(oid(399));
    await command(el, 'river');
    const view = map(el).visit.maps.river;
    const surface = canvas(el);
    const point = scene(el).byOid.get(oid(270))!;
    const x = () => view.camera!.x + view.camera!.zoom * scene(el).byOid.get(point.oid)!.x;
    surface.dispatchEvent(new WheelEvent('wheel', { deltaX: x() - 230 }));
    await nextFrame();
    for (const deltaY of [120, -120]) {
      surface.dispatchEvent(
        new WheelEvent('wheel', {
          ctrlKey: true,
          deltaY,
          clientX: surface.getBoundingClientRect().left + 230,
        }),
      );
      await nextFrame();
      expect(x()).to.be.closeTo(230, 1);
    }
    expect(view.scale).to.equal('work');
    expect(state(el).selectedNode!.oid).to.equal(oid(399));
  });

  it('keeps fitted ranges bounded and zooms to the clicked range, not a neighbouring station', async () => {
    commits = Array.from({ length: 700 }, (_, i) => commit(i + 1, i + 2));
    const el = await graph();
    await command(el, 'metro');
    button(el, 'Fit').click();
    await nextFrame();
    expect(hits(el).length).to.be.within(2, 16);
    const range = hits(el).find((h) => h.cluster)!;
    pointAt(el, range, 'pointermove');
    expect(map(el).shadowRoot!.querySelector('.hint')!.textContent).to.equal('Zoom in');
    pointAt(el, range);
    await nextFrame();
    expect(hits(el).some((h) => h.station === range.cluster)).to.be.true;
    const c = map(el).visit.maps.metro.camera!;
    c.zoom = 0.08;
    c.x = 850;
    canvas(el).dispatchEvent(new WheelEvent('wheel', { deltaY: 1 }));
    await nextFrame();
    pick(el, 1);
    await nextFrame();
    expect(state(el).selectedNode!.oid).to.equal(oid(1));
  });

  it('does not write old worker positions into restored visits', async () => {
    commits = [...nestedHistory(), ...Array.from({ length: 1000 }, (_, i) => commit(100 + i))];
    const el = await graph();
    el.selectCommit(oid(20));
    await command(el, 'metro');
    const ready = () =>
      waitUntil(() => !!scene(el) && !map(el).shadowRoot!.querySelector('[role=status]'));
    await ready();
    const camera = () => ({ ...map(el).visit.maps.metro.camera });
    const before = camera();
    const target = map(el).shadowRoot!.querySelector('select')!;
    target.value = remote.name;
    target.dispatchEvent(new Event('change'));
    await nextFrame();
    await ready();
    for (let i = 0; i < 2; i++) {
      await command(el, 'back');
      await ready();
      expect(camera()).to.deep.equal(before);
      await command(el, 'forward');
      await ready();
    }
  });

  it('handles large pages in a worker and discards obsolete layouts', async () => {
    commits = Array.from({ length: 1100 }, (_, i) => commit(i + 1, i + 2));
    const el = await graph();
    await command(el, 'river');
    await command(el, 'metro');
    await waitUntil(() => scene(el)?.byOid.size === 1100, 'layout worker to finish', {
      timeout: 5000,
    });
    expect(scene(el).points.length).to.equal(1100);
    await command(el, 'river');
    await waitUntil(() => scene(el)?.byOid.size === 1100, 'river worker to finish', {
      timeout: 5000,
    });
    expect(scene(el).points.length).to.be.lessThan(1100);
    const ribbon = scene(el).points.find((p) => p.members)!;
    const member = ribbon.members!.at(-1)!;
    el.selectCommit(member);
    await nextFrame();
    button(el, 'Reveal commit').click();
    await waitUntil(() => !scene(el).byOid.get(member)?.members);
    const camera = map(el).visit.maps.river.camera!;
    expect(camera.x + scene(el).byOid.get(member)!.x * camera.zoom).to.be.within(
      0,
      canvas(el).clientWidth,
    );
    await command(el, 'classic');
  });

  it('recovers from failed, cancelled and obsolete worker requests without losing the selection', async () => {
    commits = Array.from({ length: 1000 }, (_, i) => commit(i + 1, i + 2));
    const el = await graph();
    el.selectCommit(oid(22));
    const WorkerClass = window.Worker;
    const pending: Worker[] = [];
    const stopped = new Set<Worker>();
    try {
      window.Worker = class {
        constructor() {
          pending.push(this as unknown as Worker);
        }
        postMessage() {}
        terminate() {
          stopped.add(this as unknown as Worker);
        }
      } as unknown as typeof Worker;
      await command(el, 'river');
      const surface = canvas(el);
      surface.dispatchEvent(new WheelEvent('wheel', { deltaY: 4 }));
      surface.dispatchEvent(new WheelEvent('wheel', { ctrlKey: true, deltaY: 4 }));
      surface.click();
      button(el, 'Overview').click();
      pending[0].onerror!(new ErrorEvent('error'));
      pending[0].onmessage!(new MessageEvent('message'));
      expect(scene(el)).to.be.undefined;
      pending[1].onerror!(new ErrorEvent('error'));
      await nextFrame();
      expect(map(el).shadowRoot!.textContent).to.contain('Layout failed');
      button(el, 'Retry').click();
      await nextFrame();
      button(el, 'Cancel').click();
      await nextFrame();
      await command(el, 'metro');
      const layout = pending.at(-1)!;
      expect(stopped.has(layout)).to.be.false;
      await command(el, 'river');
      expect(stopped.has(layout)).to.be.true;
      pending.at(-1)!.onerror!(new ErrorEvent('error'));
      await nextFrame();
      window.Worker = class {
        constructor() {
          throw new Error('unavailable');
        }
      } as unknown as typeof Worker;
      button(el, 'Retry').click();
      await nextFrame();
      button(el, 'Return to Classic').click();
      await nextFrame();
      expect(el.historyMode).to.equal('classic');
      expect(state(el).selectedNode!.oid).to.equal(oid(22));
    } finally {
      window.Worker = WorkerClass;
    }
  });

  it('supports keyboard, pointer, context, contrast and semantic zoom independently of selection', async () => {
    const el = await graph();
    await command(el, 'river');
    const surface = canvas(el);
    const key = async (key: string, init: KeyboardEventInit = {}) => {
      surface.dispatchEvent(new KeyboardEvent('keydown', { key, ...init }));
      await nextFrame();
    };
    const camera = map(el).visit.maps.river.camera!;
    const x = camera.x,
      y = camera.y;
    await key('ArrowLeft', { altKey: true });
    await key('ArrowDown', { altKey: true });
    expect(camera.x).to.equal(x + 80);
    expect(camera.y).to.equal(y - 80);
    await key('-');
    await key('+');
    await key('Enter');
    expect(state(el).selectedNode!.oid).to.equal(oid(22));
    await key('ArrowRight');
    await key('ArrowLeft');
    expect(state(el).selectedNode!.oid).to.equal(oid(15));
    await key('ArrowUp');
    await key('ArrowDown');
    const copy = oneEvent(el, 'copy-sha');
    const write = navigator.clipboard.writeText;
    let copied = '';
    try {
      navigator.clipboard.writeText = async (text) => {
        copied = text;
      };
      await key('c', { ctrlKey: true });
      expect(copied).to.equal(state(el).selectedNode!.oid);
      expect((await copy).detail.sha).to.equal(copied.slice(0, 7));
    } finally {
      navigator.clipboard.writeText = write;
    }
    await key('c');
    await key('x');
    for (let i = 0; i < 8; i++) await key('=');
    expect(map(el).visit.maps.river.scale).to.equal('commits');
    for (let i = 0; i < 10; i++) await key('-');
    expect(map(el).visit.maps.river.scale).to.equal('overview');
    surface.dispatchEvent(new WheelEvent('wheel', { metaKey: true, deltaY: -150 }));
    const old = window.matchMedia;
    try {
      window.matchMedia = (query) => (query.includes('forced-colors') ? old('all') : old(query));
      surface.setPointerCapture = () => {};
      surface.hasPointerCapture = () => true;
      surface.dispatchEvent(new PointerEvent('pointermove'));
      surface.dispatchEvent(new PointerEvent('pointerdown', { clientX: 1 }));
      for (const clientX of [2, 20, 22])
        surface.dispatchEvent(new PointerEvent('pointermove', { clientX }));
      await nextFrame();
      const before = state(el).selectedNode;
      surface.click();
      expect(state(el).selectedNode).to.equal(before);
      surface.dispatchEvent(new PointerEvent('pointerdown'));
      button(el, 'Fit').click();
      await nextFrame();
      const menu = oneEvent(el, 'commit-context-menu');
      pick(el, 22, {}, 'contextmenu');
      expect((await menu).detail.commit.oid).to.equal(oid(22));
      await key('Escape');
    } finally {
      window.matchMedia = old;
    }
  });

  it('explains missing parents and follows alternatives without revising first integration', async () => {
    commits = [
      commit(22, 6, 5),
      commit(6, 1, 4),
      commit(5, 2),
      commit(4, 2),
      commit(2, 1),
      commit(1, 99),
    ];
    const el = await graph();
    el.selectCommit(oid(2));
    await command(el, 'metro');
    button(el, 'Trace to target').click();
    await nextFrame();
    const root = map(el).shadowRoot!;
    const via = root.querySelector<HTMLSelectElement>('.info select')!;
    via.value = oid(5);
    via.dispatchEvent(new Event('change'));
    await nextFrame();
    expect(root.querySelector<HTMLButtonElement>('[role=status] button')!.title).to.contain(oid(6));
    await command(el, 'back');
    expect(root.querySelector<HTMLSelectElement>('.info select')!.value).to.equal(oid(4));
    await command(el, 'forward');
    expect(root.querySelector<HTMLSelectElement>('.info select')!.value).to.equal(oid(5));
    button(el, 'All stops').click();
    await nextFrame();
    expect(root.querySelectorAll('.route button')).to.have.length(3);
    el.selectCommit(oid(1));
    await nextFrame();
    expect(root.querySelector<HTMLButtonElement>(`[title^="${oid(99)}"]`)!.disabled).to.be.true;
    el.shallow = true;
    await nextFrame();
    expect(root.textContent).to.include('History incomplete');
  });

  it('marks shallow stops without connecting through a hidden parent', async () => {
    commits = [{ ...commit(22), shallowParentIds: [oid(1)] }, commit(1)];
    const el = await graph();
    el.selectCommit(oid(22));
    for (const mode of ['metro', 'river']) {
      await command(el, mode);
      expect(scene(el).edges).to.be.empty;
      expect(scene(el).byOid.get(oid(22))!.boundaries).to.deep.equal([oid(1)]);
      expect(map(el).shadowRoot!.textContent).to.include('Shallow history');
    }
  });

  it('allows direct ribbon expansion and reports missing target refs without guessing a branch', async () => {
    const el = await graph();
    await command(el, 'river');
    const ribbon = scene(el).points.find((p) => p.members)!;
    pick(el, Number.parseInt(ribbon.oid, 16));
    await nextFrame();
    expect(scene(el).byOid.get(ribbon.oid)!.members).to.be.undefined;
    expect(state(el).selectedNode).to.be.null;
    map(el).reveal(oid(999));
    map(el).visit.target = 'refs/heads/deleted';
    await command(el, 'metro');
    canvas(el).dispatchEvent(new KeyboardEvent('keydown', { key: 'ContextMenu' }));
    el.selectCommit(oid(22));
    await nextFrame();
    button(el, 'Trace to target').click();
    await nextFrame();
    expect(map(el).shadowRoot!.textContent).to.include('History incomplete');
    expect(map(el).shadowRoot!.textContent).to.include('Incoming');
    button(el, 'Trace to target').click();
    await nextFrame();
    const target = map(el).shadowRoot!.querySelector('select')!;
    expect(target.value).to.equal('refs/heads/deleted');
    expect(target.selectedOptions[0].disabled).to.be.true;
    expect(map(el).shadowRoot!.querySelector('.route')).to.be.null;
  });

  it('bounds long route lists without losing the target or the Git parent numbers', async () => {
    commits = Array.from({ length: 205 }, (_, i) =>
      i % 2 ? commit(22 + i, 23 + i, 1000 + i) : commit(22 + i, 23 + i),
    );
    const el = await graph();
    el.selectCommit(oid(226));
    await command(el, 'metro');
    const root = map(el).shadowRoot!;
    button(el, 'Trace to target').click();
    await nextFrame();
    expect(root.querySelectorAll('select[aria-label="Merge hops"] option')).to.have.length(2);
    button(el, 'All stops').click();
    await nextFrame();
    expect(root.querySelectorAll('.route button')).to.have.length(100);
    const pages = root.querySelector<HTMLSelectElement>('.info select')!;
    pages.selectedIndex = 2;
    pages.dispatchEvent(new Event('change'));
    await nextFrame();
    const lastPage = root.querySelectorAll<HTMLButtonElement>('.route button');
    expect(lastPage).to.have.length(5);
    expect(lastPage[4].title).to.contain(oid(22));
    expect(lastPage[4].textContent).to.include('P1');
  });

  it('classifies partial and missing evidence, fits districts and drops comparisons on selection change', async () => {
    const el = await graph();
    let finish!: (data: unknown) => void;
    insights = () =>
      new Promise((r) => {
        finish = r;
      });
    el.selectCommit(oid(20));
    await command(el, 'atlas');
    button(el, 'Cancel').click();
    await nextFrame();
    finish([]);
    insights = async () => [
      { oid: oid(20), paths: ['lib/漢字.txt'], truncated: true },
      { oid: oid(21), paths: [], truncated: false },
    ];
    button(el, 'Resume').click();
    await nextFrame();
    expect(map(el).shadowRoot!.textContent).to.include('Partial path list');
    button(el, 'Folders').click();
    await nextFrame();
    const surface = canvas(el);
    const camera = map(el).visit.maps.atlas.camera!;
    const rect = surface.getBoundingClientRect();
    const area = scene(el).districts.find((d) => d.name === 'lib/')!;
    surface.dispatchEvent(
      new MouseEvent('click', {
        clientX: rect.left + camera.x + (area.x + 140) * camera.zoom,
        clientY: rect.top + camera.y + area.y * camera.zoom,
      }),
    );
    expect(map(el).visit.maps.atlas.group).to.equal('lib/');
    button(el, 'Zoom out').click();
    button(el, 'Zoom out').click();
    button(el, 'Fit').click();
    for (let i = 0; i < 4; i++) button(el, 'Zoom out').click();
    await nextFrame();
    button(el, 'Ancestry').click();
    await nextFrame();
    insights = () =>
      new Promise((r) => {
        finish = r;
      });
    button(el, 'Same patch').click();
    el.selectCommit(oid(14));
    await nextFrame();
    finish([]);
    await nextFrame();
    expect(map(el).shadowRoot!.textContent).not.to.include('Patch unavailable');
    insights = async () => [];
    button(el, 'Same patch').click();
    await nextFrame();
    expect(map(el).shadowRoot!.textContent).to.include('Patch unavailable');
  });

  it('shows a usable partial Atlas, culls offscreen regions and flags shallow merge counts', async () => {
    commits = [
      commit(22, 21, 20),
      commit(21),
      commit(20),
      ...Array.from({ length: 120 }, (_, i) => commit(i + 100)),
    ];
    const el = await graph();
    el.shallow = true;
    el.selectCommit(oid(22));
    const load = insights;
    let resume!: () => void;
    insights = async (ids, patch) => {
      if (ids.length < 100)
        await new Promise<void>((resolve) => {
          resume = resolve;
        });
      return load(ids, patch);
    };
    await command(el, 'atlas');
    button(el, 'Folders').click();
    await nextFrame();
    expect(scene(el).groups.get('')).to.have.length(23);
    expect(map(el).shadowRoot!.textContent).to.include('History incomplete');
    resume();
    await waitUntil(() => !scene(el).groups.has(''));
    canvas(el).dispatchEvent(new WheelEvent('wheel', { deltaX: 3000 }));
    await nextFrame();
    expect((map(el) as unknown as { hits: unknown[] }).hits).to.be.empty;
    button(el, 'Fit').click();
    await nextFrame();
    expect((map(el) as unknown as { hits: unknown[] }).hits.length).to.be.greaterThan(0);
  });
});
