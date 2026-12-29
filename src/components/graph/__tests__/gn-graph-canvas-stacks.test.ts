/**
 * Declared stacks in the history host: the stack bar, its link to the
 * selection and the branch list, and what happens without usable metadata.
 */

type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;
let cbId = 0;
let mockInvoke: MockInvoke = () => Promise.resolve(null);
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: unknown) => mockInvoke(command, args),
  transformCallback: () => cbId++,
};

import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import type { Commit, RefsByCommit, Stack } from '../../../types/git.types.ts';
import { commitsStore } from '../../../stores/commits.store.ts';
import '../gn-graph-canvas.ts';
import type { GnGraphCanvas } from '../gn-graph-canvas.ts';
import { clearGraphCacheForTests } from '../gn-graph-canvas.ts';

const commit = (oid: string, parentIds: string[], timestamp: number): Commit => {
  const who = { name: 'A', email: 'a@example.com', timestamp };
  return { oid, shortId: oid, message: oid, summary: oid, body: '', author: who, committer: who, parentIds, timestamp };
};
const branchRef = (name: string, isHead = false) =>
  ({ name: `refs/heads/${name}`, shorthand: name, refType: 'localBranch' as const, isHead });

const COMMITS = [commit('b1', ['a1'], 5), commit('m2', ['m1'], 4), commit('a1', ['m1'], 3), commit('m1', [], 1)];
const REFS: RefsByCommit = { m2: [branchRef('main', true)], a1: [branchRef('a')], b1: [branchRef('b')] };
const STACKS: Stack[] = [{
  base: 'main',
  branches: [
    { name: 'a', parent: 'main', depth: 1, ahead: 1, behind: 1, isHead: false, parentMissing: false },
    { name: 'b', parent: 'a', depth: 2, ahead: 1, behind: 0, isHead: false, parentMissing: false },
  ],
}];

let commits = COMMITS;
let refs = REFS;
let stacks: Stack[] | Error = STACKS;

async function render(path = '/test/stacks'): Promise<GnGraphCanvas> {
  const el = await fixture<GnGraphCanvas>(html`<gn-graph-canvas .repositoryPath=${path}></gn-graph-canvas>`);
  await waitUntil(() => el.getLoadedCommits().length === commits.length, 'commits load');
  await el.updateComplete;
  await el.updateComplete;
  return el;
}
const bar = (el: GnGraphCanvas) => el.shadowRoot!.querySelector<HTMLElement>('.stack-bar');
const step = (el: GnGraphCanvas, name: string) =>
  bar(el)!.querySelector<HTMLButtonElement>(`.stack-step[data-branch="${name}"]`)!;
const selectedStep = (el: GnGraphCanvas) =>
  bar(el)!.querySelector<HTMLElement>('.stack-step[aria-current="true"]')?.dataset.branch ?? null;
const selectedOid = () => commitsStore.getState().selection.selectedOid;
const listed = () => commitsStore.getState().selectedStackBranch;

describe('gn-graph-canvas stacks', () => {
  beforeEach(() => {
    clearGraphCacheForTests();
    localStorage.clear();
    commitsStore.getState().reset();
    commits = COMMITS;
    refs = REFS;
    stacks = STACKS;
    mockInvoke = async (command) => {
      switch (command) {
        case 'get_commit_history': return commits;
        case 'get_commit_total': return commits.length;
        case 'get_refs_by_commit': return refs;
        case 'get_stacks':
          if (stacks instanceof Error) throw stacks;
          return stacks;
        default: return null;
      }
    };
  });

  it('lists the stack bottom to top with its restack status', async () => {
    const el = await render();
    expect(bar(el)!.getAttribute('aria-label')).to.equal('Stack on main');
    const steps = [...bar(el)!.querySelectorAll<HTMLElement>('.stack-step')];
    expect(steps.map((s) => s.dataset.branch)).to.deep.equal(['a', 'b']);
    expect(step(el, 'a').textContent).to.contain('needs restack');
    expect(step(el, 'b').textContent).to.not.contain('needs restack');
  });

  it('selects a branch tip and tells the branch list, in every history view', async () => {
    const el = await render();
    for (const mode of ['classic', 'river', 'atlas', 'metro']) {
      el.historyCommand(mode);
      await el.updateComplete;
      step(el, 'a').click();
      await el.updateComplete;
      expect([selectedOid(), selectedStep(el), listed()], mode).to.deep.equal(['a1', 'a', 'a']);
      step(el, 'b').click();
      await el.updateComplete;
      expect([selectedOid(), selectedStep(el), listed()], mode).to.deep.equal(['b1', 'b', 'b']);
    }
  });

  it('follows a commit selected elsewhere, and clears outside the stack', async () => {
    const el = await render();
    el.selectCommit('a1');
    await el.updateComplete;
    expect([selectedStep(el), listed()]).to.deep.equal(['a', 'a']);
    el.selectCommit('m1');
    await el.updateComplete;
    expect([selectedStep(el), listed()]).to.deep.equal([null, null]);
  });

  it('tells apart branches that share a tip', async () => {
    refs = { m2: [branchRef('main', true)], b1: [branchRef('b'), branchRef('c')], a1: [branchRef('a')] };
    stacks = [{ base: 'main', branches: [...STACKS[0].branches, { ...STACKS[0].branches[1], name: 'c', parent: 'b', ahead: 0 }] }];
    const el = await render();
    step(el, 'c').click();
    await el.updateComplete;
    expect([selectedOid(), selectedStep(el), listed()]).to.deep.equal(['b1', 'c', 'c']);
  });

  it('moves the selection to the new tip once a restack has been loaded', async () => {
    const el = await render();
    expect(el.revealStackBranch('a')).to.equal(true);
    expect(selectedOid()).to.equal('a1');

    commits = [commit('b1x', ['a1x'], 7), commit('a1x', ['m2'], 6), commit('m2', ['m1'], 4), commit('m1', [], 1)];
    refs = { m2: [branchRef('main')], a1x: [branchRef('a', true)], b1x: [branchRef('b')] };
    el.refresh();
    await waitUntil(() => selectedOid() === 'a1x', 'the new tip is selected');
    await el.updateComplete;
    expect([selectedStep(el), listed()]).to.deep.equal(['a', 'a']);
  });

  it('does not take the selection back from the user after a reload', async () => {
    const el = await render();
    el.revealStackBranch('a');
    el.selectCommit('m1');
    commits = [commit('m3', ['m2'], 8), ...COMMITS];
    refs = { ...REFS, m2: [], m3: [branchRef('main', true)] };
    el.refresh();
    await waitUntil(() => el.getLoadedCommits().length === 5, 'reload');
    await el.updateComplete;
    expect(selectedOid()).to.equal('m1');
  });

  it('asks the host to move up and down, only on the stack that is checked out', async () => {
    const el = await render();
    const moves: string[] = [];
    el.addEventListener('stack-navigate', (e) => moves.push((e as CustomEvent<{ direction: string }>).detail.direction));
    bar(el)!.querySelector<HTMLButtonElement>('.stack-up')!.click();
    bar(el)!.querySelector<HTMLButtonElement>('.stack-down')!.click();
    expect(moves).to.deep.equal(['up', 'down']);

    refs = { ...REFS, m2: [branchRef('main')], m1: [branchRef('other', true)] };
    el.refresh();
    await waitUntil(() => bar(el)!.querySelector<HTMLButtonElement>('.stack-up')!.disabled, 'disabled off the stack');
  });

  it('offers every stack when there are several', async () => {
    refs = { ...REFS, m1: [branchRef('old')] };
    stacks = [STACKS[0], {
      base: 'gone',
      branches: [{ name: 'old', parent: 'gone', depth: 1, ahead: 0, behind: 0, isHead: false, parentMissing: true }],
    }];
    const el = await render();
    const select = bar(el)!.querySelector('select')!;
    expect([...select.options].map((o) => o.textContent!.trim())).to.deep.equal(['Stack on main', 'Stack on gone']);
    select.selectedIndex = 1;
    select.dispatchEvent(new Event('change'));
    await el.updateComplete;
    expect(selectedOid()).to.equal('m1');
    expect(step(el, 'old').textContent).to.contain('parent missing');
  });

  it('says so when a branch tip is not loaded', async () => {
    refs = { m2: [branchRef('main', true)], a1: [branchRef('a')] };
    const el = await render();
    let notice = '';
    el.addEventListener('graph-notice', (e) => { notice = (e as CustomEvent<{ message: string }>).detail.message; });
    step(el, 'b').click();
    expect(notice).to.equal('The tip of b is not loaded in the graph yet');
  });

  it('draws the plain graph when stacks cannot be read or there are none', async () => {
    for (const [i, value] of [new Error('config locked'), []].entries()) {
      stacks = value as Stack[] | Error;
      const el = await render(`/test/no-stacks-${i}`);
      expect(bar(el)).to.equal(null);
      expect(el.selectCommit('b1')).to.equal(true);
      expect(listed()).to.equal(null);
    }
  });

  it('hasStackBranch + revealStackBranch disambiguate stacked branches sharing a tip commit', async () => {
    refs = {
      m2: [branchRef('main', true)],
      a1: [branchRef('a'), branchRef('b')],
    };
    const el = await render('/test/shared-tip');
    expect(el.hasStackBranch('a')).to.equal(true);
    expect(el.hasStackBranch('b')).to.equal(true);
    expect(el.hasStackBranch('main')).to.equal(false);

    expect(el.revealStackBranch('b')).to.equal(true);
    await el.updateComplete;
    expect([selectedStep(el), listed()]).to.deep.equal(['b', 'b']);

    expect(el.revealStackBranch('a')).to.equal(true);
    await el.updateComplete;
    expect([selectedStep(el), listed()]).to.deep.equal(['a', 'a']);

    // Direct selectCommit by OID clears pickedStackBranch
    el.selectCommit('m2');
    await el.updateComplete;
    expect(listed()).to.equal(null);
  });
});
