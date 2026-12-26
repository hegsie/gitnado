import { expect } from '@open-wc/testing';
import { HistoryIndex } from '../history-index.ts';
import { getThemeFromCSS } from '../canvas-renderer.ts';
import { paintScene } from '../history-paint.ts';
import { inferFeatures } from '../history-features.ts';
import {
  buildScene,
  metroTrack,
  pathRegions,
  sceneWindow,
  type SceneInput,
} from '../history-scene.ts';
import { traceToTarget } from '../history-trace.ts';
import { closeHistory, openHistory, HistoryNavigation } from '../history-navigation.ts';
import { commit, nestedHistory, oid } from './history-fixture.ts';

function input(): SceneInput {
  return {
    mode: 'river',
    commits: nestedHistory().map((c) => ({ ...c, author: c.author.name })),
    target: oid(22),
    anchors: new Set(),
    scale: 'overview',
    expanded: [],
    regions: new Map(),
    regionOrder: [],
  };
}

describe('History geometry', () => {
  it('distinguishes shallow and missing parents from roots even at compressed stop spacing', () => {
    const commits = [commit(3, 99), { ...commit(2), shallowParentIds: [oid(98)] }, commit(1)];
    const history = new HistoryIndex();
    history.replace(commits, {});
    const ctx = document.createElement('canvas').getContext('2d')!;
    const markers: number[] = [];
    ctx.fillText = (text, x) => {
      if (text === '…') markers.push(x);
    };
    for (const mode of ['river', 'metro'] as const) {
      const scene = buildScene({
        ...input(),
        mode,
        commits: commits.map((c) => ({ ...c, author: 'A' })),
      });
      markers.length = 0;
      paintScene(ctx, 300, 300, {
        mode,
        history,
        scene,
        camera: { x: 200, y: 80, zoom: 0.3 },
        theme: getThemeFromCSS(),
        selected: new Set(),
        highlights: new Set(),
        route: new Map(),
        overlay: false,
        unclassified: '',
        font: 12,
      });
      expect(markers).to.have.members([3, 2].map((i) => 200 + scene.byOid.get(oid(i))!.x * 0.3));
    }
  });

  it('finds work across folders without treating a shared project root as a feature', () => {
    const rows = [
      ['feat(request-grid): filter records', 'src/Example/RequestGrid.ts', 'src/actions.ts'],
      ['fix: request grid pagination', 'docs/RequestGrid.md', 'src/actions.ts'],
      ['fix pagination', 'src/actions.ts'],
      ['feat: add SSO support', 'src/Example/SSO.ts'],
      ['Merge pull request #32 from owner/feature/SSO', 'src/Example/SSO.ts'],
      ['SSO for request grid', 'src/Example/SSO.ts'],
      ['refactor', 'src/Example/SSO.ts', 'src/RequestGrid.ts'],
      ['Example', 'src/Example/Index.ts'],
      ['Example', 'src/Example/Routes.ts'],
      ['fix Azure DevOps', 'src/Example/Build.ts'],
      ['Azure DevOps', 'docs/setup.md'],
      ['cleanup', 'src/Example/SSO.ts'],
    ].map(([subject, ...paths], i) => ({ oid: oid(i), subject, paths }));
    const matches = inferFeatures(rows);
    expect(matches.get(oid(0))?.name).to.equal('Request Grid');
    expect(matches.get(oid(1))?.name).to.equal('Request Grid');
    expect(matches.get(oid(2))).to.include({
      name: 'Request Grid',
      evidence: 'src/actions.ts',
      direct: false,
    });
    expect(matches.get(oid(4))?.name).to.equal('SSO');
    expect(matches.get(oid(5))?.related).to.deep.equal(['SSO']);
    expect(matches.has(oid(6))).to.equal(false);
    expect(matches.has(oid(7))).to.equal(false);
    expect(matches.get(oid(9))?.name).to.equal('Azure DevOps');
    expect(matches.get(oid(11))).to.include({ name: 'SSO', direct: false });
    expect(inferFeatures([...rows].reverse())).to.deep.equal(matches);
  });

  it('keeps separate features with the same noun even when their changes share files', () => {
    const matches = inferFeatures(
      ['Database access', 'Database tags', 'Database access', 'Database tags'].map((topic, i) => ({
        oid: oid(i),
        subject: `feat: ${topic}`,
        paths: ['src/Database.ts'],
      })),
    );
    expect(matches.get(oid(0))!.name).to.equal('Database Access');
    expect(matches.get(oid(1))!.name).to.equal('Database Tags');
  });

  it('keeps the strongest distinct topics and never propagates across broad or conflicting edits', () => {
    const names = [
      'account',
      'editor',
      'reports',
      'exports',
      'history',
      'search',
      'alerts',
      'calendar',
      'bookings',
      'imports',
      'billing',
      'catalog',
      'printing',
    ];
    const rows = names.flatMap((name, i) =>
      [0, 1].map((n) => ({
        oid: oid(2 * i + n),
        subject: `feat(${name}): ${name} picker${name}`,
        paths: [`src/${name}.ts`, 'src/navigation.ts', n ? 'src/single.ts' : 'src/more.ts'],
      })),
    );
    rows.push(
      { oid: 'shared', subject: 'cleanup', paths: ['src/navigation.ts'] },
      { oid: 'bulk', subject: 'format', paths: names.map((n) => `src/${n}.ts`) },
    );
    const matches = inferFeatures(rows);
    expect(new Set([...matches.values()].map((m) => m.name))).to.have.length(11);
    expect(matches.has('shared')).to.be.false;
    expect(matches.has('bulk')).to.be.false;
  });

  it('keeps reused River lanes separate and culls inside a dense Atlas region', () => {
    const data = input();
    data.target = oid(6);
    data.commits = [
      commit(6, 3),
      commit(5, 4, 2),
      commit(4, 3),
      commit(3, 1),
      commit(2, 1),
      commit(1),
    ].map((c, i) => ({ ...c, author: 'A', timestamp: 6 - i }));
    const scene = buildScene(data);
    const edge = scene.edges.find((e) => e.child === oid(5) && e.parent === oid(2))!;
    expect(Math.abs(scene.tracks.get(edge)! - scene.byOid.get(oid(4))!.y)).to.be.at.least(50);
    const atlas = buildScene({
      ...data,
      mode: 'atlas',
      commits: Array.from({ length: 10000 }, (_, i) => ({ ...commit(i), author: 'A' })),
    });
    const center = sceneWindow(atlas, -12, -12, 24, 24);
    expect(center.size).to.be.within(1, 800);
    for (const [i, point] of atlas.points.entries()) {
      if (Math.abs(point.x) <= 12 && Math.abs(point.y) <= 12) expect(center.has(i)).to.be.true;
    }
  });

  it('keeps tiny cards, mixed Atlas detail levels and distant folded ranges selectable', () => {
    const commits = Array.from({ length: 501 }, (_, i) => commit(501 - i, 500 - i));
    commits[0].summary = '';
    commits[1].parentIds.push(oid(1));
    commits[3].message = commits[2].message;
    const history = new HistoryIndex();
    history.replace(commits, {
      [commits[0].oid]: [
        {
          name: 'refs/heads/main',
          shorthand: 'feature/very-long-branch-with-distinctive-suffix',
          refType: 'localBranch',
          isHead: true,
        },
      ],
    });
    const data = {
      ...input(),
      commits: commits.map((c) => ({ ...c, author: 'A' })),
      regions: new Map([
        [commits[0].oid, 'a/'],
        [commits[1].oid, 'b/'],
      ]),
    };
    const ctx = document.createElement('canvas').getContext('2d')!;
    const drawing = {
      history,
      theme: getThemeFromCSS(),
      selected: new Set<string>(),
      highlights: new Set<string>(),
      route: new Map<string, string>(),
      unclassified: 'Unclassified',
      font: 12,
    };
    const atlas = buildScene({ ...data, mode: 'atlas' });
    const cards = (zoom: number, overlay = false) =>
      paintScene(ctx, 1300, 400, {
        ...drawing,
        overlay,
        mode: 'atlas',
        scene: atlas,
        camera: { x: 200, y: 200, zoom },
      });
    expect(cards(0.01).filter((h) => h.district !== undefined)).to.have.length(3);
    expect(cards(1).some((h) => h.station?.oid === commits[1].oid)).to.be.true;
    expect(cards(1, true).filter((h) => h.district !== undefined)).to.have.length(1);
    const river = buildScene({ ...data, scale: 'work', target: commits[0].oid });
    const ranges = (zoom: number, y: number, width: number) =>
      paintScene(ctx, width, 100, {
        ...drawing,
        overlay: false,
        mode: 'river',
        scene: river,
        camera: { x: width / 2, y, zoom },
        target: commits[0].oid,
      });
    expect(ranges(0.03, -200, 200)).to.be.empty;
    expect(ranges(0.03, 50, 200)[0].cluster).to.exist;
    expect(ranges(1, 50, 62).some((h) => h.station && h.y < 50)).to.be.true;
    expect(ranges(1, 50, 28).filter((h) => h.station && h.x === 14)).to.have.length(1);
  });

  it('separates interleaved Atlas edges without connecting the middle two stations', () => {
    const commits = [
      commit(7, 5),
      commit(6, 4),
      commit(5),
      commit(4),
      commit(3),
      commit(2),
      commit(1),
    ];
    const history = new HistoryIndex();
    history.replace(commits, {});
    const scene = buildScene({
      ...input(),
      mode: 'atlas',
      commits: commits.map((c) => ({ ...c, author: 'A' })),
    });
    const canvas = document.createElement('canvas');
    canvas.width = 400;
    canvas.height = 300;
    const ctx = canvas.getContext('2d')!;
    paintScene(ctx, 400, 300, {
      mode: 'atlas',
      scene,
      camera: { x: 200, y: 179, zoom: 1 },
      history,
      theme: { ...getThemeFromCSS(), background: '#ffffff', laneColors: ['#000000'] },
      selected: new Set(),
      highlights: new Set(),
      route: new Map(),
      overlay: true,
      unclassified: '',
      font: 12,
    });
    const red = (x: number, y: number) => ctx.getImageData(x, y, 1, 1).data[0];
    expect(red(93, 144)).to.equal(0);
    expect(red(200, 150)).to.be.greaterThan(200);
    expect(red(161, 123)).to.be.lessThan(100);
    expect(red(238, 123)).to.be.lessThan(100);
    expect(red(307, 144)).to.equal(0);
  });

  it('detours around a reused lane between non-adjacent Metro stops', () => {
    const commits = [
      commit(8, 3, 4),
      commit(7, 6, 5),
      commit(6, 2),
      commit(5, 3),
      commit(4, 3),
      commit(3, 1),
      commit(2, 1),
      commit(1),
    ];
    const scene = buildScene({
      ...input(),
      mode: 'metro',
      target: oid(8),
      commits: commits.map((c, i) => ({ ...c, author: 'A', timestamp: 8 - i })),
    });
    const track = (id: number) => scene.tracks.get(scene.edges.find((e) => e.parent === oid(id))!)!;
    expect(Math.abs(track(2) - track(4))).to.be.at.least(12);
  });

  it('keeps Metro tracks away from unrelated stations at forks and multi-lane crossings', () => {
    for (const commits of [
      [commit(4, 3, 2), commit(3, 1), commit(2, 1), commit(1)],
      nestedHistory(),
      [commit(6, 5, 4, 3), commit(5, 2), commit(4, 2), commit(3, 1), commit(2, 1), commit(1)],
    ]) {
      const scene = buildScene({
        ...input(),
        mode: 'metro',
        target: commits[0].oid,
        commits: commits.map((c) => ({ ...c, author: 'A', timestamp: 0 })),
      });
      for (const edge of scene.edges) {
        const { parent, child } = edge;
        const start = scene.byOid.get(parent)!;
        const end = scene.byOid.get(child)!;
        let { x, y } = start;
        for (const [tx, ty] of metroTrack(start, end, scene.tracks.get(edge))) {
          const dx = tx - x,
            dy = ty - y;
          expect(!dx || !dy || Math.abs(dx) === Math.abs(dy)).to.be.true;
          for (const p of scene.points) {
            if (p === start || p === end) continue;
            const t = Math.max(
              0,
              Math.min(1, ((p.x - x) * dx + (p.y - y) * dy) / (dx * dx + dy * dy)),
            );
            expect(Math.hypot(x + t * dx - p.x, y + t * dy - p.y)).to.be.greaterThan(25);
          }
          x = tx;
          y = ty;
        }
        expect([x, y]).to.deep.equal([end.x, end.y]);
      }
    }
  });

  it('collapses only straight runs and restores every ordered edge and stable junction', () => {
    const data = input();
    const overview = buildScene(data);
    expect(overview.points.length).to.be.lessThan(22);
    expect(overview.byOid.size).to.equal(22);
    const expanded = overview.points.flatMap((p) => p.members ?? []);
    expect(new Set(expanded).size).to.equal(expanded.length);
    for (const id of [1, 17, 21, 22]) expect(overview.byOid.get(oid(id))!.members).to.be.undefined;
    const full = buildScene({ ...data, expanded });
    const expected = data.commits.flatMap((c) =>
      c.parentIds.map((parent, i) => ({ parent, child: c.oid, number: i + 1 })),
    );
    expect(full.edges).to.deep.equal(expected);
    expect(full.points.length).to.equal(22);
    for (const { parent, child } of full.edges)
      expect(full.byOid.get(parent)!.x).to.be.lessThan(full.byOid.get(child)!.x);
    const junction = overview.byOid.get(oid(21))!;
    expect(full.byOid.get(oid(21))).to.include({
      line: junction.line,
      y: junction.y,
      interchange: true,
    });
    expect(overview.right - overview.left).to.be.lessThan(full.right - full.left);
    expect(buildScene({ ...data, scale: 'commits' }).edges).to.deep.equal(expected);
    expect(buildScene({ ...data, mode: 'metro' }).edges).to.deep.equal(expected);
    data.anchors.add(oid(9));
    expect(buildScene(data).byOid.get(oid(9))!.members).to.be.undefined;
  });

  it('pins the selected target chain and never turns a missing parent into a station', () => {
    const data = input();
    const scene = buildScene({
      ...data,
      mode: 'metro',
      target: oid(20),
      commits: data.commits.slice(0, 7),
    });
    for (const id of [20, 17, 16]) expect(scene.byOid.get(oid(id))!.y).to.equal(0);
    expect(scene.byOid.has(oid(1))).to.equal(false);
    expect(scene.edges.some((e) => e.parent === oid(1))).to.equal(false);
    expect(scene.byOid.get(oid(16))!.boundaries).to.deep.equal([oid(1)]);
    expect(buildScene({ ...data, commits: [] }).points).to.be.empty;
  });

  it('indexes visible geometry including long edges crossing the viewport', () => {
    const data = input();
    data.mode = 'metro';
    data.commits = Array.from({ length: 220 }, (_, i) => ({
      ...commit(i + 1, i + 2),
      author: 'Test',
      parentIds: i === 0 ? [oid(2), oid(220)] : [oid(i + 2)],
    }));
    const scene = buildScene(data);
    const visible = sceneWindow(scene, -11000, 0, 450, 300);
    expect(visible.size).to.be.lessThan(scene.points.length);
    expect(visible.has(-2)).to.equal(true);
    for (const [index, p] of scene.points.entries()) {
      if (p.x >= -11000 && p.x <= -10550) expect(visible.has(index)).to.equal(true);
    }
    expect(sceneWindow(scene, -50000, -50000, 100000, 100000).size).to.equal(
      scene.points.length + scene.edges.length,
    );
    expect(sceneWindow(scene, 99999, 99999, 20, 20).size).to.equal(scene.longEdges.length);
  });

  it('assigns one primary region per OID, downweights churn, caps votes and keeps secondary links', () => {
    const paths = [
      'src/汉字.ts',
      'src/汉字.ts',
      'src/b.ts',
      'doc/b.ts',
      'Cargo.lock',
      'dist/generated.js',
      'package-lock.json',
    ];
    expect(pathRegions(paths)).to.deep.equal(['src/', 'doc/', './', 'dist/']);
    expect(pathRegions([...paths].reverse())).to.deep.equal(pathRegions(paths));
    const broad = Array.from({ length: 120 }, (_, i) => `vendor/${i}.ts`);
    expect(pathRegions([...broad, 'lib/a', 'lib/b'])[0]).to.equal('lib/');
    expect(pathRegions(['b/x', 'a/x'])).to.deep.equal(['a/', 'b/']);
    const scene = buildScene({
      ...input(),
      mode: 'atlas',
      regionOrder: ['gone/', 'doc/'],
      regions: new Map([
        [oid(20), 'src/'],
        [oid(21), 'doc/'],
        [oid(22), 'src/'],
      ]),
    });
    expect(scene.districts.map((d) => d.name)).to.deep.equal(['doc/', '', 'src/']);
    expect(scene.groups.get('src/')).to.deep.equal([oid(22), oid(20)]);
    expect(new Set(scene.districts.flatMap((d) => d.members)).size).to.equal(22);
    expect(scene.byOid.size).to.equal(22);
  });
});

describe('Metro route truth', () => {
  const history = new HistoryIndex();
  beforeEach(() => history.replace(nestedHistory(), {}));
  const trace = (id: number, tip: number, via?: string) =>
    traceToTarget(history, new Set(history.byOid.keys()), oid(id), oid(tip), via);

  it('distinguishes all three equivalent patches and the nested integration', () => {
    expect(trace(20, 15).status).to.equal('no-path');
    history.append([commit(1, 99)]);
    expect(trace(20, 22)).to.deep.equal({
      status: 'integrated',
      stops: [20, 21, 22].map(oid),
      parentNumbers: [2, 2],
      integration: oid(22),
      alternatives: [oid(21)],
    });
    expect(trace(14, 22).integration).to.equal(oid(15));
    expect(trace(9, 22).integration).to.equal(oid(12));
    expect(trace(3, 22).status).to.equal('on-target');
    expect(trace(22, 22).stops).to.deep.equal([oid(22)]);
    expect(trace(20, 15).status).to.equal('incomplete');
    expect(trace(20, 23).status).to.equal('incomplete');
    expect(trace(23, 22).status).to.equal('incomplete');
  });

  it('prefers first-parent ancestry, offers real alternatives and ignores dead ends', () => {
    history.replace(
      [
        commit(7, 6, 5, 4),
        commit(6, 2),
        commit(5, 2),
        commit(4, 1),
        commit(3, 2),
        commit(2, 1),
        commit(1),
      ],
      {},
    );
    expect(trace(2, 7).stops).to.deep.equal([2, 6, 7].map(oid));
    expect(trace(2, 7).alternatives).to.have.members([oid(5), oid(6)]);
    expect(trace(2, 7, oid(5)).stops).to.deep.equal([2, 5, 7].map(oid));
    expect(trace(2, 7, oid(3)).stops).to.deep.equal([2, 6, 7].map(oid));
    expect(traceToTarget(history, new Set([oid(7), oid(2)]), oid(2), oid(7)).status).to.equal(
      'excluded',
    );
    expect(traceToTarget(history, new Set(), oid(2), oid(7)).status).to.equal('excluded');
    history.replace([commit(2), commit(7, 6)], {});
    expect(trace(2, 7).status).to.equal('incomplete');
  });

  it('reports the earliest integration even when displaying a later route', () => {
    history.replace(
      [commit(7, 6, 5), commit(6, 1, 4), commit(5, 2), commit(4, 2), commit(2, 1), commit(1)],
      {},
    );
    expect(trace(2, 7).integration).to.equal(oid(6));
    const alternate = trace(2, 7, oid(5));
    expect(alternate.stops).to.deep.equal([2, 5, 7].map(oid));
    expect(alternate.integration).to.equal(oid(6));
  });

  it('keeps a proven route without asserting first integration across an earlier gap', () => {
    const boundary = { ...commit(3), shallowParentIds: [oid(2)] };
    history.replace([commit(5, 3, 4), commit(4, 2), boundary, commit(2)], {});
    expect(trace(2, 5).status).to.equal('incomplete');
    expect(trace(2, 5).integration).to.be.undefined;
    expect(trace(2, 5).stops).to.deep.equal([2, 4, 5].map(oid));
    expect(trace(3, 5).status).to.equal('on-target');
    expect(trace(2, 3).status).to.equal('incomplete');
    history.append([commit(3, 2)]);
    expect(trace(2, 5).status).to.equal('on-target');
    history.replace([commit(5, 3, 4), commit(4, 2), commit(3), commit(2, 1)], {});
    expect(trace(2, 5).integration).to.equal(oid(5));
  });
});

describe('History navigation', () => {
  const path = '/navigation/one';
  const key = `gitnado-history-view:${path}`;
  afterEach(() => {
    closeHistory(path);
    localStorage.removeItem(key);
  });
  it('bounds visits and restores viewport, selection and anchor without persisting them', () => {
    const tab = openHistory(path);
    expect(openHistory(path)).to.equal(tab);
    expect(tab.command('back')).to.be.false;
    expect(tab.command('previous')).to.be.true;
    expect(tab.current.mode).to.equal('metro');
    tab.current.selection = { primary: oid(1), oids: [oid(2), oid(1)], anchor: oid(2) };
    tab.current.maps.metro.camera = { x: 7, y: 4, zoom: 3 };
    tab.command('next');
    tab.current.maps.metro.camera!.x = 3;
    tab.current.selection.oids.reverse();
    tab.command('back');
    expect(tab.current.maps.metro.camera!.x).to.equal(7);
    expect(tab.current.selection.oids).to.deep.equal([oid(2), oid(1)]);
    tab.command('forward');
    expect(tab.current.mode).to.equal('classic');
    for (let i = 0; i < 60; i++) tab.command('next');
    expect(tab.past.length).to.equal(50);
    tab.command('atlas');
    closeHistory(path);
    expect(openHistory(path).current.mode).to.equal('atlas');
    expect(openHistory(path).current.selection.oids).to.be.empty;
    expect(openHistory(path).command('reset')).to.be.true;
    expect(localStorage.getItem(key)).to.be.null;
  });
  it('reads legacy preferences and falls back for invalid or unavailable preferences', () => {
    for (const value of [
      'broken',
      'null',
      '{"version":1,"mode":"retired"}',
      '{"version":2,"mode":"atlas"}',
    ]) {
      localStorage.setItem(key, value);
      expect(new HistoryNavigation(path).current.mode).to.equal('classic');
    }
    localStorage.setItem(key, 'river');
    const tab = openHistory(path);
    expect(tab.current.mode).to.equal('river');
    expect(tab.command('invalid')).to.be.false;
    const write = Storage.prototype.setItem;
    try {
      Storage.prototype.setItem = () => {
        throw new Error('quota');
      };
      expect(tab.command('river')).to.be.true;
      expect(tab.command('next')).to.be.true;
      expect(tab.current.mode).to.equal('atlas');
    } finally {
      Storage.prototype.setItem = write;
    }
  });
});
