/**
 * Declared stacks in the graph layout: which commits each stack claims, that
 * a stack holds exactly one lane, and that drawing it never changes ancestry
 * or the layout of anything outside it.
 */
import { expect } from '@open-wc/testing';
import {
  appendLanes,
  assignLanes,
  validateLayout,
  type GraphCommit,
  type GraphLayout,
} from '../lane-assignment.ts';
import { resolveStackLanes, stackBranchOf, type StackLanes } from '../stack-lanes.ts';
import type { RefsByCommit, Stack, StackBranch } from '../../types/git.types.ts';

/** `['b1', 'a1']` lines, newest first; later parents are merges. */
function history(...rows: Array<[string, ...string[]]>): GraphCommit[] {
  return rows.map(([oid, ...parentIds], i) => ({
    oid,
    parentIds,
    timestamp: 10_000 - i,
    message: oid,
    author: 'Test',
  }));
}

function refs(tips: Record<string, string>, head?: string): RefsByCommit {
  const result: RefsByCommit = {};
  for (const [name, oid] of Object.entries(tips)) {
    (result[oid] ??= []).push({
      name: `refs/heads/${name}`,
      shorthand: name,
      refType: 'localBranch',
      isHead: name === head,
    });
  }
  return result;
}

const entry = (name: string, parent: string, extra: Partial<StackBranch> = {}): StackBranch => ({
  name,
  parent,
  depth: 1,
  ahead: 1,
  behind: 0,
  isHead: false,
  parentMissing: false,
  ...extra,
});

const byOid = (commits: GraphCommit[]) => new Map(commits.map((c) => [c.oid, c]));

function layOut(
  commits: GraphCommit[],
  tips: Record<string, string>,
  stacks: Stack[],
  head = 'main',
): { layout: GraphLayout; stacks: StackLanes } {
  const resolved = resolveStackLanes(stacks, refs(tips, head), byOid(commits), tips[head]);
  const layout = assignLanes(commits, { headOid: tips[head], stacks: resolved });
  expect(validateLayout(layout, commits)).to.deep.equal([]);
  // One edge per parent link, exactly as in the commits
  const drawn = layout.edges.map((e) => `${e.toOid}>${e.fromOid}`).sort();
  const actual = commits
    .flatMap((c) => c.parentIds.filter((p) => layout.nodes.has(p)).map((p) => `${c.oid}>${p}`))
    .sort();
  expect(drawn).to.deep.equal(actual);
  return { layout, stacks: resolved };
}

const lanesOf = (layout: GraphLayout, ...oids: string[]) =>
  oids.map((oid) => layout.nodes.get(oid)!.lane);

const linear: Stack = { base: 'main', branches: [entry('a', 'main'), entry('b', 'a', { depth: 2 })] };

describe('stack lanes', () => {
  it('draws a stack in one lane and marks where each branch ends', () => {
    const commits = history(['b2', 'b1'], ['m2', 'm1'], ['b1', 'a1'], ['a1', 'm1'], ['m1']);
    const { layout } = layOut(commits, { main: 'm2', a: 'a1', b: 'b2' }, [linear]);

    expect(new Set(lanesOf(layout, 'b2', 'b1', 'a1')).size).to.equal(1);
    expect(lanesOf(layout, 'm2', 'm1')).to.deep.equal([0, 0]);
    const [stack] = layout.stacks!;
    expect(stack.base).to.equal('main');
    expect(stack.segments.map((s) => [s.branch, s.tipOid, s.rows])).to.deep.equal([
      ['a', 'a1', [layout.nodes.get('a1')!.row]],
      ['b', 'b2', [layout.nodes.get('b2')!.row, layout.nodes.get('b1')!.row]],
    ]);
    expect(layout.edges.some((e) => e.bypass)).to.equal(false);
  });

  it('keeps two intertwined stacks and a loose branch in separate lanes', () => {
    const commits = history(
      ['y1', 'x1'],
      ['b1', 'a1'],
      ['l2', 'l1'],
      ['x1', 'd1'],
      ['a1', 'm1'],
      ['l1', 'm1'],
      ['d1', 'm1'],
      ['m1'],
    );
    const other: Stack = { base: 'dev', branches: [entry('x', 'dev'), entry('y', 'x')] };
    const { layout } = layOut(
      commits,
      { main: 'm1', dev: 'd1', a: 'a1', b: 'b1', x: 'x1', y: 'y1', loose: 'l2' },
      [linear, other],
    );
    const [first] = new Set(lanesOf(layout, 'a1', 'b1'));
    const [second] = new Set(lanesOf(layout, 'x1', 'y1'));
    const [loose] = new Set(lanesOf(layout, 'l1', 'l2'));
    expect(new Set([0, first, second, loose]).size).to.equal(4);
    // The base branch is not part of the stack, even though it continues it
    expect(layout.nodes.get('d1')!.colorIndex).to.not.equal(layout.nodes.get('x1')!.colorIndex);
  });

  it('follows first parents through merges and leaves the merged side alone', () => {
    // a merges main back in, b merges a topic branch
    const commits = history(
      ['b2', 'b1', 't1'],
      ['t1', 'b1'],
      ['b1', 'a2'],
      ['a2', 'a1', 'm2'],
      ['m2', 'm1'],
      ['a1', 'm1'],
      ['m1'],
    );
    const { layout, stacks } = layOut(commits, { main: 'm2', a: 'a2', b: 'b2' }, [linear]);
    expect(new Set(lanesOf(layout, 'b2', 'b1', 'a2', 'a1')).size).to.equal(1);
    expect(stacks.claims.has('t1')).to.equal(false);
    expect(stacks.claims.has('m2')).to.equal(false);
    expect(layout.nodes.get('t1')!.lane).to.not.equal(layout.nodes.get('b1')!.lane);
    expect(layout.nodes.get('m2')!.lane).to.equal(0);
  });

  it('draws siblings in the same lane, with lines going around commits they do not descend from', () => {
    const forked: Stack = { base: 'main', branches: [entry('a', 'main'), entry('b', 'a'), entry('c', 'a')] };
    const commits = history(['c1', 'a1'], ['b1', 'a1'], ['a1', 'm1'], ['m1']);
    const { layout } = layOut(commits, { main: 'm1', a: 'a1', b: 'b1', c: 'c1' }, [forked]);
    expect(new Set(lanesOf(layout, 'a1', 'b1', 'c1')).size).to.equal(1);
    const bypass = layout.edges.filter((e) => e.bypass).map((e) => e.toOid);
    expect(bypass).to.deep.equal(['c1']);
  });

  it('keeps an amended parent and its stale child in one lane and reports the restack', () => {
    // a1 was amended to a1x; b still sits on the old a1
    const commits = history(['a1x', 'm1'], ['b1', 'a1'], ['a1', 'm1'], ['m1']);
    const moved: Stack = { base: 'main', branches: [entry('a', 'main'), entry('b', 'a', { behind: 1, ahead: 2 })] };
    const { layout } = layOut(commits, { main: 'm1', a: 'a1x', b: 'b1' }, [moved]);
    expect(new Set(lanesOf(layout, 'a1x', 'b1', 'a1')).size).to.equal(1);
    expect(layout.stacks![0].segments.map((s) => s.status)).to.deep.equal(['current', 'needs-restack']);
  });

  it('gives the stack the same lane whichever of its branches is checked out', () => {
    const commits = history(['b1', 'a1'], ['m2', 'm1'], ['a1', 'm1'], ['m1']);
    const tips = { main: 'm2', a: 'a1', b: 'b1' };
    const seen = ['main', 'a', 'b'].map((head) => {
      const { layout } = layOut(commits, tips, [linear], head);
      return [...layout.nodes.values()].map((n) => [n.oid, n.row, n.lane, n.colorIndex]);
    });
    expect(seen[1]).to.deep.equal(seen[0]);
    expect(seen[2]).to.deep.equal(seen[0]);
  });

  it('does not change a layout when nothing is stacked', () => {
    const commits = history(['x2', 'x1'], ['m2', 'm1', 'x1'], ['x1', 'm1'], ['m1']);
    const plain = assignLanes(commits, { headOid: 'm2' });
    const { layout } = layOut(commits, { main: 'm2', x: 'x2' }, []);
    expect([...layout.nodes.values()]).to.deep.equal([...plain.nodes.values()]);
    expect(layout.edges).to.deep.equal(plain.edges);
    expect(layout.stacks).to.deep.equal([]);
  });

  it('claims nothing for a branch that adds nothing or was merged, but still marks it', () => {
    const commits = history(['m2', 'm1', 'a1'], ['a1', 'm1'], ['m1']);
    const { layout, stacks } = layOut(commits, { main: 'm2', a: 'a1', b: 'a1' }, [linear]);
    expect(stacks.claims.size).to.equal(0);
    expect(layout.stacks![0].segments.map((s) => [s.branch, s.rows])).to.deep.equal([['a', []], ['b', []]]);
  });

  it('falls back to a marker when the parent is gone, and still lanes what sits on top', () => {
    const orphan: Stack = {
      base: 'gone',
      branches: [entry('a', 'gone', { parentMissing: true, ahead: 0 }), entry('b', 'a')],
    };
    const commits = history(['b1', 'a1'], ['a1', 'm1'], ['m1']);
    const { layout, stacks } = layOut(commits, { main: 'm1', a: 'a1', b: 'b1' }, [orphan], 'b');
    expect([...stacks.claims.keys()]).to.deep.equal(['b1']);
    expect(layout.stacks![0].segments.map((s) => s.status)).to.deep.equal(['parent-missing', 'current']);
    // The mainline is the history the stack grew from
    expect(lanesOf(layout, 'a1', 'm1')).to.deep.equal([0, 0]);
  });

  it('uses the commit count as the limit when the parent tip is not loaded', () => {
    const commits = history(['b1', 'o2'], ['o2', 'o1'], ['o1']);
    const { stacks } = layOut(commits, { b: 'b1', loose: 'o1' }, [
      { base: 'main', branches: [entry('b', 'main')] },
    ], 'loose');
    expect([...stacks.claims.keys()]).to.deep.equal(['b1']);
  });

  it('ignores branches whose tip is not loaded and stacks with no loaded branch', () => {
    const commits = history(['m1']);
    const { layout } = layOut(commits, { main: 'm1' }, [linear]);
    expect(layout.stacks).to.deep.equal([]);
  });

  it('continues the same lane when an older page is appended', () => {
    const page1 = history(['b1', 'a2'], ['m2', 'm1'], ['a2', 'a1']);
    const page2 = history(['z1', 'm1'], ['a1', 'm1'], ['m1']);
    page2.forEach((c) => { c.timestamp -= 5000; });
    const all = refs({ main: 'm2', a: 'a2', b: 'b1', loose: 'z1' }, 'main');
    const first = resolveStackLanes([linear], all, byOid(page1), 'm2');
    expect(first.lanes[0].open).to.equal(true);
    const layout = assignLanes(page1, { headOid: 'm2', stacks: first });
    const before = lanesOf(layout, 'b1', 'a2');

    const commits = [...page1, ...page2];
    appendLanes(layout, page2, resolveStackLanes([linear], all, byOid(commits), 'm2'));
    expect(validateLayout(layout, commits)).to.deep.equal([]);
    expect(lanesOf(layout, 'b1', 'a2', 'a1')).to.deep.equal([...before, before[0]]);
    expect(layout.nodes.get('z1')!.lane).to.not.equal(before[0]);
    expect(layout.stacks![0].segments[0].rows).to.have.length(2);
  });

  it('frees the lane for others once the stack ends', () => {
    const commits = history(['a1', 'm2'], ['m2', 'm1'], ['l1', 'm1'], ['m1']);
    const { layout } = layOut(commits, { main: 'm2', a: 'a1', loose: 'l1' }, [linear]);
    expect(layout.nodes.get('l1')!.lane).to.equal(layout.nodes.get('a1')!.lane);
  });

  it('keeps a later sibling in the stack lane even when an earlier sibling merged it', () => {
    const siblings: Stack = {
      base: 'main',
      branches: [entry('a', 'main'), entry('b', 'main')],
    };
    const commits = history(['a2', 'a1', 'b1'], ['a1', 'm1'], ['b1', 'm1'], ['m1']);
    const { layout, stacks } = layOut(commits, { main: 'm1', a: 'a2', b: 'b1' }, [siblings]);
    expect(stacks.lanes[0].segments.map((s) => [s.branch, s.oids])).to.deep.equal([
      ['a', ['a2', 'a1']],
      ['b', ['b1']],
    ]);
    expect(new Set(lanesOf(layout, 'a2', 'a1', 'b1')).size).to.equal(1);
    expect(validateLayout(layout, commits)).to.deep.equal([]);
  });

  it('never claims base commits when a child is rebased onto a newer base or merged parent', () => {
    // Scenario 1: b (declared parent a) rebased directly onto newer main m2 while a stays on m1
    const commits1 = history(['b1', 'm2'], ['m2', 'm1'], ['a1', 'm1'], ['m1']);
    const r1 = layOut(commits1, { main: 'm2', a: 'a1', b: 'b1' }, [linear], 'main');
    expect(r1.stacks.lanes[0].segments.map((s) => [s.branch, s.oids])).to.deep.equal([
      ['a', ['a1']],
      ['b', ['b1']],
    ]);
    expect(r1.stacks.claims.has('m2')).to.equal(false);
    expect(r1.stacks.mainlineOid).to.equal('m2');

    // Scenario 2: a merged into main via merge commit mm, and b rebased onto mm
    const commits2 = history(['b1', 'mm'], ['mm', 'm1', 'a1'], ['a1', 'm1'], ['m1']);
    const r2 = layOut(commits2, { main: 'mm', a: 'a1', b: 'b1' }, [linear], 'main');
    expect(r2.stacks.lanes[0].segments.map((s) => [s.branch, s.oids])).to.deep.equal([
      ['a', []],
      ['b', ['b1']],
    ]);
    expect(r2.stacks.claims.has('mm')).to.equal(false);
    expect(r2.stacks.mainlineOid).to.equal('mm');
  });

  it('handles deep linear stacks in linear time without quadratic ancestry rescanning', () => {
    const depth = 1000;
    const specs: Array<[string, ...string[]]> = [];
    const branchTips: Record<string, string> = { main: 'm0' };
    const entries: Stack['branches'] = [];
    for (let i = depth; i >= 1; i--) {
      specs.push([`c${i}`, i === 1 ? 'm0' : `c${i - 1}`]);
    }
    specs.push(['m0']);
    for (let i = 1; i <= depth; i++) {
      const name = `b${i}`;
      branchTips[name] = `c${i}`;
      entries.push(entry(name, i === 1 ? 'main' : `b${i - 1}`));
    }
    const commits = history(...specs);
    const { stacks } = layOut(commits, branchTips, [{ base: 'main', branches: entries }], 'main');
    expect(stacks.lanes[0].segments).to.have.lengthOf(depth);
    expect(stacks.lanes[0].segments[0].oids).to.deep.equal(['c1']);
    expect(stacks.lanes[0].segments[depth - 1].oids).to.deep.equal([`c${depth}`]);
    expect(stacks.claims.has('m0')).to.equal(false);
  });

  it('handles wide sibling fans with children over deep shared history without quadratic blowup', () => {
    const sharedDepth = 5000;
    const siblingCount = 200;
    const specs: Array<[string, ...string[]]> = [];
    const branchTips: Record<string, string> = { main: 'm0' };
    const entries: Stack['branches'] = [];
    for (let i = 1; i <= siblingCount; i++) {
      specs.push([`child_${i}`, `sib_${i}`]);
      specs.push([`sib_${i}`, `s${sharedDepth}`]);
      branchTips[`sib_${i}`] = `sib_${i}`;
      branchTips[`child_${i}`] = `child_${i}`;
      entries.push(entry(`sib_${i}`, 'main'));
      entries.push(entry(`child_${i}`, `sib_${i}`));
    }
    for (let i = sharedDepth; i >= 1; i--) {
      specs.push([`s${i}`, i === 1 ? 'm0' : `s${i - 1}`]);
    }
    specs.push(['m0']);
    const commits = history(...specs);
    const start = performance.now();
    const result = resolveStackLanes(
      [{ base: 'main', branches: entries }],
      refs(branchTips, 'main'),
      byOid(commits),
      'm0',
    );
    const elapsedMs = performance.now() - start;
    expect(elapsedMs).to.be.lessThan(500);
    expect(result.lanes[0].segments).to.have.lengthOf(siblingCount * 2);
    expect(result.lanes[0].segments[0].oids).to.have.lengthOf(sharedDepth + 1);
    expect(result.lanes[0].segments[1].oids).to.deep.equal(['child_1']);
    expect(result.lanes[0].segments[2].oids).to.deep.equal(['sib_2']);
    expect(result.lanes[0].segments[3].oids).to.deep.equal(['child_2']);
    expect(result.claims.has('m0')).to.equal(false);
  });

  it('keeps a continuing stack on one lane when an unrelated boundary commit shared its lane on the first page', () => {
    const commits = history(
      ['loose', 'x'],
      ['b', 'a'],
      ['main', 'root'],
      ['a', 'root'],
      ['x', 'root'],
      ['root'],
    );
    const allRefs = refs({ main: 'main', a: 'a', b: 'b', loose: 'loose' }, 'main');
    const page1 = commits.slice(0, 3);
    const page2 = commits.slice(3);
    const layout = assignLanes(page1, {
      headOid: 'main',
      stacks: resolveStackLanes([linear], allRefs, byOid(page1), 'main'),
    });
    appendLanes(
      layout,
      page2,
      resolveStackLanes([linear], allRefs, byOid(commits), 'main'),
    );
    expect(validateLayout(layout, commits)).to.deep.equal([]);
    expect(layout.nodes.get('a')!.lane).to.equal(layout.nodes.get('b')!.lane);
  });

  it('handles staggered sibling fan-ins over deep shared history in O(N log K) time and memory', () => {
    const count = 2000;
    const specs: Array<[string, ...string[]]> = [];
    const branchTips: Record<string, string> = { main: 'm0' };
    const entries: Stack['branches'] = [];
    for (let i = 1; i <= count; i++) {
      specs.push([`child_${i}`, `sib_${i}`]);
      specs.push([`sib_${i}`, `s${i}`]);
      branchTips[`sib_${i}`] = `sib_${i}`;
      branchTips[`child_${i}`] = `child_${i}`;
      entries.push(entry(`sib_${i}`, 'main'));
      entries.push(entry(`child_${i}`, `sib_${i}`));
    }
    for (let i = count; i >= 1; i--) {
      specs.push([`s${i}`, i === 1 ? 'm0' : `s${i - 1}`]);
    }
    specs.push(['m0']);
    const commits = history(...specs);
    const start = performance.now();
    const result = resolveStackLanes(
      [{ base: 'main', branches: entries }],
      refs(branchTips, 'main'),
      byOid(commits),
      'm0',
    );
    const elapsedMs = performance.now() - start;
    expect(elapsedMs).to.be.lessThan(500);
    expect(result.lanes[0].segments).to.have.lengthOf(count * 2);
    expect(result.lanes[0].segments[0].oids).to.deep.equal(['sib_1', 's1']);
    expect(result.lanes[0].segments[1].oids).to.deep.equal(['child_1']);
    expect(result.lanes[0].segments[count * 2 - 2].oids).to.deep.equal([`sib_${count}`, `s${count}`]);
    expect(result.lanes[0].segments[count * 2 - 1].oids).to.deep.equal([`child_${count}`]);
    expect(result.claims.has('m0')).to.equal(false);
  });

  it('does not route an unrelated boundary continuation straight through intervening stack commits', () => {
    const commits = history(
      ['loose', 'up'],
      ['b', 'a'],
      ['main', 'root'],
      ['a', 'root'],
      ['root'],
      ['up'],
    );
    const allRefs = refs({ main: 'main', a: 'a', b: 'b', loose: 'loose' }, 'main');
    const page1 = commits.slice(0, 3);
    const page2 = commits.slice(3);
    const layout = assignLanes(page1, {
      headOid: 'main',
      stacks: resolveStackLanes([linear], allRefs, byOid(page1), 'main'),
    });
    appendLanes(
      layout,
      page2,
      resolveStackLanes([linear], allRefs, byOid(commits), 'main'),
    );
    expect(validateLayout(layout, commits)).to.deep.equal([]);
    expect(layout.nodes.get('a')!.lane).to.equal(layout.nodes.get('b')!.lane);
    // `loose` (row 0) and `up` (row 5) must not share lane 1 across `b` and `a`.
    expect(layout.nodes.get('up')!.lane).to.not.equal(layout.nodes.get('loose')!.lane);
  });

  it('does not let a finished stack steal a lane from a continuing stack on an appended page', () => {
    const stackA: Stack = { base: 'baseA', branches: [entry('a1', 'baseA')] };
    const stackB: Stack = { base: 'main', branches: [entry('b1', 'main'), entry('b2', 'main')] };
    const commits = history(
      ['a1', 'baseA'],
      ['b1', 'main'],
      ['main', 'root'],
      ['b2', 'root'],
      ['root'],
      ['baseA'],
    );
    const allRefs = refs({ baseA: 'baseA', a1: 'a1', main: 'main', b1: 'b1', b2: 'b2' }, 'main');
    const page1 = commits.slice(0, 3);
    const page2 = commits.slice(3);
    const layout = assignLanes(page1, {
      headOid: 'main',
      stacks: resolveStackLanes([stackA, stackB], allRefs, byOid(page1), 'main'),
    });
    appendLanes(
      layout,
      page2,
      resolveStackLanes([stackA, stackB], allRefs, byOid(commits), 'main'),
    );
    expect(validateLayout(layout, commits)).to.deep.equal([]);
    expect(layout.nodes.get('b2')!.lane).to.equal(layout.nodes.get('b1')!.lane);
  });

  it('handles reconverging diamond chains without quadratic treap rescanning', () => {
    const diamonds = 1500;
    const specs: Array<[string, ...string[]]> = [];
    const branchTips: Record<string, string> = { main: 'm0' };
    const entries: Stack['branches'] = [];
    // Each diamond i has left/right arms adding sibling branches that reconverge at d_i
    for (let i = diamonds; i >= 1; i--) {
      const prev = i === 1 ? 'm0' : `d_${i - 1}`;
      specs.push([`lchild_${i}`, `lsib_${i}`]);
      specs.push([`rchild_${i}`, `rsib_${i}`]);
      specs.push([`lsib_${i}`, `l_${i}`]);
      specs.push([`rsib_${i}`, `r_${i}`]);
      specs.push([`d_${i}`, `l_${i}`, `r_${i}`]);
      specs.push([`l_${i}`, prev]);
      specs.push([`r_${i}`, prev]);
      branchTips[`lsib_${i}`] = `lsib_${i}`;
      branchTips[`lchild_${i}`] = `lchild_${i}`;
      branchTips[`rsib_${i}`] = `rsib_${i}`;
      branchTips[`rchild_${i}`] = `rchild_${i}`;
      entries.push(entry(`lsib_${i}`, 'main'));
      entries.push(entry(`lchild_${i}`, `lsib_${i}`));
      entries.push(entry(`rsib_${i}`, 'main'));
      entries.push(entry(`rchild_${i}`, `rsib_${i}`));
    }
    specs.push(['m0']);
    const commits = history(...specs);
    const start = performance.now();
    const result = resolveStackLanes(
      [{ base: 'main', branches: entries }],
      refs(branchTips, 'main'),
      byOid(commits),
      'm0',
    );
    const elapsedMs = performance.now() - start;
    expect(elapsedMs).to.be.lessThan(500);
    expect(result.lanes[0].segments).to.have.lengthOf(diamonds * 4);
    expect(result.claims.has('m0')).to.equal(false);
  });

  it('does not route a vertical edge through intervening commits on stack-slot allocation or multi-child inheritance', () => {
    // Case 1: stack commit arrives on page 2 with a child in lane 1 above an intervening commit
    const stackOnly: Stack = { base: 'main', branches: [entry('a', 'main')] };
    const c1 = history(['loose', 'a'], ['other', 'main'], ['main', 'root'], ['a', 'root'], ['root']);
    const refMap1 = refs({ main: 'main', a: 'a' }, 'main');
    const stacks1 = resolveStackLanes([stackOnly], refMap1, byOid(c1), 'main');
    const layout1 = assignLanes(c1.slice(0, 3), { headOid: 'main', stacks: stacks1 });
    appendLanes(layout1, c1.slice(3), stacks1);
    const loose1 = layout1.nodes.get('loose')!;
    const other1 = layout1.nodes.get('other')!;
    const a1 = layout1.nodes.get('a')!;
    const edge1 = layout1.edges.find((e) => e.fromOid === 'a' && e.toOid === 'loose')!;
    if (a1.lane === loose1.lane && other1.lane === loose1.lane) {
      expect(edge1.bypass).to.equal(true);
    } else {
      expect(a1.lane).to.not.equal(loose1.lane);
    }

    // Case 2: multi-child inheritance where another child sits higher in the same lane
    const c2 = history(['mergeChild', 'q', 'p'], ['lowerChild', 'p'], ['p', 'root'], ['q', 'root'], ['root']);
    const layout2 = assignLanes(c2.slice(0, 2), { headOid: 'root' });
    appendLanes(layout2, c2.slice(2));
    const mergeChild = layout2.nodes.get('mergeChild')!;
    const lowerChild = layout2.nodes.get('lowerChild')!;
    const pNode = layout2.nodes.get('p')!;
    const pToMerge = layout2.edges.find((e) => e.fromOid === 'p' && e.toOid === 'mergeChild')!;
    if (pNode.lane === mergeChild.lane && lowerChild.lane === mergeChild.lane) {
      expect(pToMerge.bypass).to.equal(true);
    } else {
      expect(pNode.lane).to.not.equal(mergeChild.lane);
    }
  });

  it('finds the stack branch of a commit, or of a tip that adds nothing', () => {
    const commits = history(['b1', 'a1'], ['a1', 'm1'], ['m1']);
    const { stacks } = layOut(commits, { main: 'm1', a: 'a1', b: 'b1' }, [linear]);
    expect(stackBranchOf(stacks.lanes, 'a1')?.segment.branch).to.equal('a');
    expect(stackBranchOf(stacks.lanes, 'm1')).to.equal(undefined);
    expect(stackBranchOf(stacks.lanes, undefined)).to.equal(undefined);
  });

  it('resolves many stacks sharing a deep base history without re-scanning base ancestry per stack', () => {
    const baseDepth = 10000;
    const stackCount = 80;
    const specs: Array<[string, ...string[]]> = [];
    const branchTips: Record<string, string> = { main: `m${baseDepth}` };
    const stacks: Stack[] = [];
    for (let s = 0; s < stackCount; s++) {
      specs.push([`s${s}_b`, `s${s}_a`]);
      specs.push([`s${s}_a`, `m${baseDepth - s}`]);
      branchTips[`s${s}_a`] = `s${s}_a`;
      branchTips[`s${s}_b`] = `s${s}_b`;
      stacks.push({
        base: 'main',
        branches: [entry(`s${s}_a`, 'main'), entry(`s${s}_b`, `s${s}_a`)],
      });
    }
    for (let i = baseDepth; i >= 1; i--) {
      specs.push([`m${i}`, i === 1 ? 'm0' : `m${i - 1}`]);
    }
    specs.push(['m0']);
    const commits = history(...specs);
    const start = performance.now();
    const result = resolveStackLanes(stacks, refs(branchTips, 'main'), byOid(commits), `m${baseDepth}`);
    const elapsedMs = performance.now() - start;
    expect(elapsedMs).to.be.lessThan(500);
    expect(result.lanes).to.have.lengthOf(stackCount);
    expect(result.lanes[0].segments.map((s) => s.oids)).to.deep.equal([['s0_a'], ['s0_b']]);
    expect(result.claims.has(`m${baseDepth}`)).to.equal(false);
  });

  it('does not re-walk shared second-parent merge ancestry for leaf stack branches', () => {
    const sideDepth = 10000;
    const stackCount = 50;
    const specs: Array<[string, ...string[]]> = [];
    const branchTips: Record<string, string> = { main: 'm0' };
    const stacks: Stack[] = [];
    for (let s = 0; s < stackCount; s++) {
      specs.push([`leaf_${s}`, 'm0', `side_${sideDepth}`]);
      branchTips[`leaf_${s}`] = `leaf_${s}`;
      stacks.push({ base: 'main', branches: [entry(`leaf_${s}`, 'main')] });
    }
    for (let i = sideDepth; i >= 1; i--) {
      specs.push([`side_${i}`, i === 1 ? 'side_0' : `side_${i - 1}`]);
    }
    specs.push(['side_0']);
    specs.push(['m0']);
    const commits = history(...specs);
    const start = performance.now();
    const result = resolveStackLanes(stacks, refs(branchTips, 'main'), byOid(commits), 'm0');
    const elapsedMs = performance.now() - start;
    expect(elapsedMs).to.be.lessThan(300);
    expect(result.lanes).to.have.lengthOf(stackCount);
    expect(result.lanes[0].segments[0].oids).to.deep.equal(['leaf_0']);
    expect(result.claims.has(`side_${sideDepth}`)).to.equal(false);
  });
});
