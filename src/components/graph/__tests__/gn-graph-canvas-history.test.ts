import { expect, fixture, html, oneEvent, waitUntil } from '@open-wc/testing';
import { commit, nestedHistory, oid } from '../../../graph/__tests__/history-fixture.ts';
import type { Commit } from '../../../types/git.types.ts';
import { clearGraphCacheForTests, type GnGraphCanvas } from '../gn-graph-canvas.ts';

let invoke: (command: string) => Promise<unknown>;
let callbackId = 0;
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string) => invoke(command),
  transformCallback: () => callbackId++,
};

const branch = {
  name: 'refs/heads/trunk',
  shorthand: 'trunk',
  refType: 'localBranch',
  isHead: true,
};
const repo = '/test/history-revisions';

describe('Classic history revisions', () => {
  beforeEach(() => {
    clearGraphCacheForTests();
  });

  it('does not publish intermediate commits or refs from a superseded path search', async () => {
    let page = nestedHistory();
    let finishSearch: ((results: Commit[]) => void) | undefined;
    invoke = async (command) => {
      switch (command) {
        case 'get_commit_history':
          return page;
        case 'get_refs_by_commit':
          return { [page[0].oid]: [branch] };
        case 'get_commit_total':
          return page.length;
        case 'search_commits':
          return new Promise<Commit[]>((resolve) => {
            finishSearch = resolve;
          });
        default:
          return null;
      }
    };
    const el = await fixture<GnGraphCanvas>(
      html`<gn-graph-canvas .repositoryPath=${repo}></gn-graph-canvas>`,
    );
    await waitUntil(() => el.hasLoadedCommit(oid(22)));
    expect(el.selectCommit(oid(20))).to.equal(true);
    const changes: Array<string | undefined> = [];
    el.addEventListener('graph-commits-changed', () => changes.push(el.getHeadOid()));
    const selections: unknown[] = [];
    el.addEventListener('commit-selected', (event) =>
      selections.push((event as CustomEvent).detail),
    );

    page = [commit(23)];
    el.searchFilter = {
      filePath: 'a.txt',
      query: '',
      author: '',
      branch: '',
      dateFrom: '',
      dateTo: '',
    };
    await waitUntil(() => !!finishSearch);
    expect(el.getHeadOid()).to.equal(oid(22));
    expect(el.hasLoadedCommit(oid(20))).to.equal(true);
    expect(changes).to.be.empty;

    page = [commit(24, 22), ...nestedHistory()];
    const changed = oneEvent(el, 'graph-commits-changed');
    el.searchFilter = null;
    await changed;
    finishSearch!([commit(23)]);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(changes).to.deep.equal([oid(24)]);
    expect(selections).to.be.empty;
    expect(el.hasLoadedCommit(oid(23))).to.equal(false);
    expect(el.selectCommit(oid(20).slice(0, 7))).to.equal(false);
    expect(el.jumpToHead()).to.equal(true);
    expect(selections).to.deep.equal([{ commit: page[0], commits: [page[0]], refs: [branch] }]);
  });

  it('publishes semantic hits without retaining refs from an earlier page when ref loading fails', async () => {
    let failRefs = false;
    invoke = async (command) => {
      switch (command) {
        case 'get_commit_history':
          return nestedHistory();
        case 'get_refs_by_commit':
          if (failRefs) throw new Error('Refs unavailable');
          return { [oid(22)]: [branch] };
        case 'semantic_search':
          return [{ oid: oid(20), distance: 0.1, summary: 'Same change' }];
        default:
          return null;
      }
    };
    const el = await fixture<GnGraphCanvas>(
      html`<gn-graph-canvas .repositoryPath=${repo}></gn-graph-canvas>`,
    );
    await waitUntil(() => el.getHeadOid() === oid(22));
    failRefs = true;
    const changed = oneEvent(el, 'graph-commits-changed');
    el.searchFilter = {
      query: 'change',
      searchMode: 'semantic',
      filePath: '',
      author: '',
      branch: '',
      dateFrom: '',
      dateTo: '',
    };
    await changed;
    expect(el.getHeadOid()).to.be.undefined;
    const graph = el as unknown as { matchedCommitOids: Set<string> };
    expect([...graph.matchedCommitOids]).to.deep.equal([oid(20)]);
    expect(el.selectCommit(oid(20))).to.equal(true);
  });

  it('matches badges by full OID first and falls back to a ref on the same page', async () => {
    invoke = async (command) => {
      switch (command) {
        case 'get_commit_history':
          return nestedHistory();
        case 'get_refs_by_commit':
          return { [oid(22)]: [branch] };
        case 'detect_github_repo':
          return { owner: 'example', repo: 'history' };
        case 'check_github_connection':
          return { connected: true };
        case 'list_pull_requests':
          return [
            { number: 1, headSha: oid(20), headRef: 'trunk', state: 'open' },
            { number: 2, headSha: oid(23), headRef: 'trunk', state: 'open' },
          ];
        default:
          return null;
      }
    };
    const el = await fixture<GnGraphCanvas>(
      html`<gn-graph-canvas .repositoryPath=${repo}></gn-graph-canvas>`,
    );
    const graph = el as unknown as { pullRequestsByCommit: Record<string, { number: number }[]> };
    await waitUntil(() => !!graph.pullRequestsByCommit[oid(22)]);
    expect(graph.pullRequestsByCommit[oid(20)].map((pr) => pr.number)).to.deep.equal([1]);
    expect(graph.pullRequestsByCommit[oid(22)].map((pr) => pr.number)).to.deep.equal([2]);
  });
});
