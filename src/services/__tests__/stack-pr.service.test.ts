// ── Tauri mock (must be set before any imports) ────────────────────────────
type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;
let cbId = 0;
let mockInvoke: MockInvoke = () => Promise.resolve(null);
const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: unknown) => {
    calls.push({ command, args: (args ?? {}) as Record<string, unknown> });
    return mockInvoke(command, args);
  },
  transformCallback: () => cbId++,
};

import { expect } from '@open-wc/testing';
import type { Branch, Stack } from '../../types/git.types.ts';
import type { PullRequestProviderTarget } from '../pull-request.service.ts';
import { bottomRequests, planStackPullRequests, summarizeStackSync, syncStackPullRequests, withoutCreating } from '../stack-pr.service.ts';
import { withoutMergedBranches } from '../../utils/stack-navigation.ts';
import { STACK_SECTION_START } from '../../utils/stack-pr-table.ts';

const GITHUB: PullRequestProviderTarget = {
  provider: 'github', providerName: 'GitHub', itemNoun: 'pull request', itemNounPlural: 'pull requests',
  itemNounTitle: 'Pull Requests', repoLabel: 'octo/gitnado',
  github: { owner: 'octo', repo: 'gitnado' } as PullRequestProviderTarget['github'],
};
const GITLAB: PullRequestProviderTarget = {
  provider: 'gitlab', providerName: 'GitLab', itemNoun: 'merge request', itemNounPlural: 'merge requests',
  itemNounTitle: 'Merge Requests', repoLabel: 'octo/gitnado',
  gitlab: { instanceUrl: 'https://gitlab.com', projectPath: 'octo/gitnado' } as PullRequestProviderTarget['gitlab'],
};
const BITBUCKET: PullRequestProviderTarget = {
  provider: 'bitbucket', providerName: 'Bitbucket', itemNoun: 'pull request', itemNounPlural: 'pull requests',
  itemNounTitle: 'Pull Requests', repoLabel: 'ws/gitnado',
  bitbucket: { workspace: 'ws', repoSlug: 'gitnado' } as PullRequestProviderTarget['bitbucket'],
};
const ADO: PullRequestProviderTarget = {
  provider: 'azure-devops', providerName: 'Azure DevOps', itemNoun: 'pull request', itemNounPlural: 'pull requests',
  itemNounTitle: 'Pull Requests', repoLabel: 'org/proj/repo',
  ado: { organization: 'org', project: 'proj', repository: 'repo' } as PullRequestProviderTarget['ado'],
};

const entry = (name: string, parent: string, depth: number, parentMissing = false) => ({
  name, parent, depth, ahead: 1, behind: 0, isHead: false, parentMissing,
});
// main <- feat-a <- feat-b <- feat-c
const STACK: Stack = {
  base: 'main',
  branches: [entry('feat-a', 'main', 1), entry('feat-b', 'feat-a', 2), entry('feat-c', 'feat-b', 3)],
};
const branch = (name: string, upstream: string | null = `origin/${name}`) =>
  ({ name, shorthand: name, isHead: false, isRemote: false, upstream, targetOid: `${name}-oid` }) as unknown as Branch;
const BRANCHES = new Map([branch('feat-a'), branch('feat-b'), branch('feat-c')].map((b) => [b.name, b]));

const ghPr = (number: number, head: string, base: string) => ({
  number, title: `PR ${number}`, state: 'open', user: { login: 'me' }, createdAt: '', updatedAt: '',
  headRef: head, baseRef: base, draft: false, mergeable: null, htmlUrl: `https://gh/pr/${number}`,
});

describe('stack pull requests', () => {
  beforeEach(() => { calls.length = 0; });

  it('skips ambiguous heads and branches tracking a different remote', async () => {
    mockInvoke = async (command) => command === 'list_pull_requests'
      ? [ghPr(11, 'feat-a', 'main'), ghPr(12, 'feat-a', 'release')]
      : null;
    const target = { ...GITHUB, github: { ...GITHUB.github!, remoteName: 'origin' } };
    const plan = await planStackPullRequests(STACK, BRANCHES, target, 'tok');
    expect(plan.data![0].reason).to.include('multiple open');
    expect(bottomRequests(STACK, plan.data!)).to.be.empty;
    const branches = new Map(BRANCHES);
    branches.set('feat-a', branch('feat-a', 'fork/feat-a'));
    const other = await planStackPullRequests(STACK, branches, target, 'tok');
    expect(other.data![0].reason).to.include('does not track origin/feat-a');
    expect(bottomRequests(STACK, other.data!)).to.be.empty;
  });

  it('plans create / retarget / refresh per level and skips unpushed branches and what sits on them', async () => {
    mockInvoke = async (command) => command === 'list_pull_requests'
      ? [ghPr(11, 'feat-a', 'main'), ghPr(12, 'feat-b', 'main')]
      : null;
    const branches = new Map(BRANCHES);
    const plan = await planStackPullRequests(STACK, branches, GITHUB, 'tok');
    expect(plan.data!.map((s) => [s.branch, s.action])).to.deep.equal([
      ['feat-a', 'refresh'], ['feat-b', 'retarget'], ['feat-c', 'create'],
    ]);

    branches.set('feat-b', branch('feat-b', null));
    const skipped = await planStackPullRequests(STACK, branches, GITHUB, 'tok');
    expect(skipped.data!.map((s) => [s.branch, s.action, s.reason])).to.deep.equal([
      ['feat-a', 'refresh', undefined],
      ['feat-b', 'skip', 'it has not been pushed yet'],
      ['feat-c', 'skip', 'feat-b below it has no pull request'],
    ]);
  });

  it('skips a branch whose parent is gone and reports a listing failure', async () => {
    mockInvoke = async () => [];
    const orphan: Stack = { base: 'gone', branches: [entry('feat-a', 'gone', 1, true)] };
    const plan = await planStackPullRequests(orphan, BRANCHES, GITHUB, 'tok');
    expect(plan.data![0]).to.include({ action: 'skip', reason: 'its parent gone no longer exists' });

    mockInvoke = async () => { throw 'rate limited'; };
    const failed = await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok');
    expect(failed.success).to.be.false;
  });

  it('creates missing PRs bottom-up, retargets, and writes the full stack table into every PR', async () => {
    let next = 13;
    const bodies = new Map<number, string>([[11, 'Intro from the author'], [12, '']]);
    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      switch (command) {
        case 'list_pull_requests': return [ghPr(11, 'feat-a', 'main'), ghPr(12, 'feat-b', 'main')];
        case 'get_commit': return { summary: `tip of ${args.oid}` };
        case 'create_pull_request': { const n = next++; bodies.set(n, args.input.body); return ghPr(n, args.input.head, args.input.base); }
        case 'get_pull_request': return { body: bodies.get(args.number) ?? null };
        case 'update_pull_request': bodies.set(args.number, args.input.body); return null;
        default: return null;
      }
    };
    const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
    const outcomes = await syncStackPullRequests('/repo', STACK, BRANCHES, plan, GITHUB, 'tok');

    expect(outcomes.map((o) => [o.branch, o.action, o.ok, o.number])).to.deep.equal([
      ['feat-a', 'refresh', true, 11], ['feat-b', 'retarget', true, 12], ['feat-c', 'create', true, 13],
    ]);
    const create = calls.find((c) => c.command === 'create_pull_request')!;
    expect(create.args.input).to.deep.include({ head: 'feat-c', base: 'feat-b', title: 'tip of feat-c-oid' });

    const updates = calls.filter((c) => c.command === 'update_pull_request');
    expect(updates.map((u) => [u.args.number, (u.args.input as { base?: string }).base])).to.deep.equal([
      [11, undefined], [12, 'feat-a'], [13, undefined],
    ]);
    // Every PR links all three, marks itself, and keeps the author's text.
    for (const [n, self] of [[11, 'feat-a'], [12, 'feat-b'], [13, 'feat-c']] as const) {
      const body = bodies.get(n)!;
      expect(body).to.contain(STACK_SECTION_START);
      expect(body).to.contain('[#11](https://gh/pr/11) `feat-a`');
      expect(body).to.contain('[#13](https://gh/pr/13) `feat-c`');
      expect(body).to.contain(`\`${self}\` ← this one`);
    }
    expect(bodies.get(11)!.startsWith('Intro from the author\n\n')).to.be.true;
    expect(bodies.get(11)!.split(STACK_SECTION_START)).to.have.length(2);
  });

  it('reports per-branch failures without stopping the rest', async () => {
    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      switch (command) {
        case 'list_pull_requests': return [ghPr(11, 'feat-a', 'main')];
        case 'create_pull_request':
          if (args.input.head === 'feat-b') throw 'head branch not found';
          return ghPr(20, args.input.head, args.input.base);
        case 'get_pull_request': return { body: '' };
        default: return null;
      }
    };
    const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
    const outcomes = await syncStackPullRequests('/repo', STACK, BRANCHES, plan, GITHUB, 'tok');
    expect(outcomes.map((o) => [o.branch, o.ok])).to.deep.equal([['feat-a', true], ['feat-b', false], ['feat-c', true]]);
    expect(outcomes[1].error).to.contain('head branch not found');
    const summary = summarizeStackSync(outcomes, 'pull request');
    expect(summary.ok).to.be.false;
    expect(summary.message).to.contain('created 1 pull request');
    expect(summary.message).to.contain('failed: feat-b: head branch not found');
  });

  it('uses GitLab field names and the ! reference prefix', async () => {
    const mr = (iid: number, sourceBranch: string, targetBranch: string) => ({
      iid, title: `MR ${iid}`, sourceBranch, targetBranch, draft: false, webUrl: `https://gl/mr/${iid}`, author: { name: 'me' }, mergeStatus: 'can_be_merged',
    });
    const stack: Stack = { base: 'main', branches: [entry('feat-a', 'main', 1), entry('feat-b', 'feat-a', 2)] };
    let desc = '';
    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      switch (command) {
        case 'list_gitlab_merge_requests': return [mr(4, 'feat-a', 'main'), mr(5, 'feat-b', 'main')];
        case 'get_gitlab_merge_request': return { description: null };
        case 'update_gitlab_merge_request': if (args.iid === 5) desc = args.input.description; return null;
        default: return null;
      }
    };
    const plan = (await planStackPullRequests(stack, BRANCHES, GITLAB, 'tok')).data!;
    await syncStackPullRequests('/repo', stack, BRANCHES, plan, GITLAB, 'tok');
    const retarget = calls.find((c) => c.command === 'update_gitlab_merge_request' && c.args.iid === 5)!;
    expect(retarget.args.input).to.deep.include({ targetBranch: 'feat-a' });
    expect(desc).to.contain('[!4](https://gl/mr/4) `feat-a`');
  });

  it('does not drop a child merged into justMerged after justMerged landed, or when justMerged has no provider timestamp', async () => {
    const closed = (
      number: number,
      headRef: string,
      baseRef: string,
      headSha: string,
      mergedAt: string | null,
    ) => ({ ...ghPr(number, headRef, baseRef), state: 'closed', headSha, mergedAt });

    // Case 1: provider has feat-a merged at 10:00 and feat-b merged into feat-a at 11:00.
    // Even with justMerged='feat-a' (retry at 12:00), feat-b must NOT be collapsed.
    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      if (command !== 'list_pull_requests') return null;
      if (args.state === 'open') return [ghPr(3, 'feat-c', 'feat-b')];
      return [
        closed(1, 'feat-a', 'main', 'feat-a-oid', '2026-01-01T10:00:00Z'),
        closed(2, 'feat-b', 'feat-a', 'feat-b-oid', '2026-01-01T11:00:00Z'),
      ];
    };
    const planWithTs = (
      await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok', 'feat-a')
    ).data!;
    expect(planWithTs.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
      ['feat-a', 'skip', 'main'],
      ['feat-b', 'create', 'main'],
      ['feat-c', 'refresh', 'feat-b'],
    ]);

    // Case 2: provider listing has not caught up yet (feat-a missing from closed list).
    // Fail closed instead of synthesizing Date.now().
    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      if (command !== 'list_pull_requests') return null;
      if (args.state === 'open') return [ghPr(3, 'feat-c', 'feat-b')];
      return [closed(2, 'feat-b', 'feat-a', 'feat-b-oid', '2026-01-01T09:00:00Z')];
    };
    const planWithoutTs = (
      await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok', 'feat-a')
    ).data!;
    expect(planWithoutTs.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
      ['feat-a', 'skip', 'main'],
      ['feat-b', 'create', 'main'],
      ['feat-c', 'refresh', 'feat-b'],
    ]);
  });

  it('fails closed for a child merged into an intermediate branch even when merged earlier than its parent', async () => {
    const stack4: Stack = {
      base: 'main',
      branches: [
        entry('feat-a', 'main', 1),
        entry('feat-b', 'feat-a', 2),
        entry('feat-c', 'feat-b', 3),
        entry('feat-d', 'feat-c', 4),
      ],
    };
    const branches4 = new Map<string, Branch>([
      ...BRANCHES,
      ['feat-d', branch('feat-d')],
    ]);
    const closed = (
      number: number,
      headRef: string,
      baseRef: string,
      headSha: string,
      mergedAt: string,
    ) => ({ ...ghPr(number, headRef, baseRef), state: 'closed', headSha, mergedAt });

    // Even if feat-c merged into feat-b before feat-b landed on main, provider
    // listings cannot prove feat-b wasn't force-pushed before landing, so feat-c
    // stays in the plan targeting main while direct merges (feat-a, feat-b) collapse.
    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      if (command !== 'list_pull_requests') return null;
      if (args.state === 'open') return [ghPr(4, 'feat-d', 'feat-c')];
      return [
        closed(1, 'feat-a', 'main', 'feat-a-oid', '2026-01-01T09:00:00Z'),
        closed(2, 'feat-b', 'main', 'feat-b-oid', '2026-01-01T10:00:00Z'),
        closed(3, 'feat-c', 'feat-b', 'feat-c-oid', '2026-01-01T09:30:00Z'),
      ];
    };
    const plan = (
      await planStackPullRequests(stack4, branches4, GITHUB, 'tok', 'feat-b')
    ).data!;
    expect(plan.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
      ['feat-a', 'skip', 'main'],
      ['feat-b', 'skip', 'feat-a'],
      ['feat-c', 'create', 'main'],
      ['feat-d', 'refresh', 'feat-c'],
    ]);
  });

  it('fails closed on same-second merge timestamps so work merged into a stale parent is never dropped', async () => {
    const stack3: Stack = {
      base: 'main',
      branches: [
        entry('feat-a', 'main', 1),
        entry('feat-b', 'feat-a', 2),
        entry('feat-c', 'feat-b', 3),
      ],
    };
    const sameSecond = '2026-01-01T10:00:00Z';
    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      if (command !== 'list_pull_requests') return null;
      if (args.state === 'open') return [ghPr(3, 'feat-c', 'feat-b')];
      return [
        { ...ghPr(1, 'feat-a', 'main'), state: 'closed', headSha: 'feat-a-oid', mergedAt: sameSecond },
        { ...ghPr(2, 'feat-b', 'feat-a'), state: 'closed', headSha: 'feat-b-oid', mergedAt: sameSecond },
      ];
    };
    const plan = (await planStackPullRequests(stack3, BRANCHES, GITHUB, 'tok')).data!;
    expect(plan.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
      ['feat-a', 'skip', 'main'],
      ['feat-b', 'create', 'main'],
      ['feat-c', 'refresh', 'feat-b'],
    ]);
  });

  it('summarises a clean sync', () => {
    const s = summarizeStackSync([
      { branch: 'a', action: 'create', ok: true },
      { branch: 'b', action: 'retarget', ok: true },
      { branch: 'c', action: 'refresh', ok: true },
      { branch: 'd', action: 'skip', ok: true, error: 'it has not been pushed yet' },
    ], 'merge request');
    expect(s).to.deep.equal({
      ok: true,
      message: 'Stack merge requests: created 1 merge request, retargeted 1 merge request, updated 1 merge request, skipped d (it has not been pushed yet)',
    });
  });

  it('paginates through multiple pages of open pull requests when planning a stack', async () => {
    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      if (command === 'list_pull_requests') {
        if (args.page === 1) {
          return Array.from({ length: 100 }, (_, idx) => ghPr(100 + idx, `other-${idx}`, 'main'));
        }
        if (args.page === 2) {
          return [ghPr(250, 'feat-a', 'main')];
        }
        return [];
      }
      return null;
    };

    const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
    expect(plan[0].existing?.number).to.equal(250);
    expect(plan[0].action).to.equal('refresh');
    expect(calls.filter((c) => c.command === 'list_pull_requests' && c.args.state === 'open').length).to.equal(2);
  });

  it('paginates through multiple pages of open pull requests on GitLab, Bitbucket, and Azure DevOps', async () => {
    const BITBUCKET: PullRequestProviderTarget = {
      provider: 'bitbucket', providerName: 'Bitbucket', itemNoun: 'pull request', itemNounPlural: 'pull requests',
      itemNounTitle: 'Pull Requests', repoLabel: 'ws/slug',
      bitbucket: { workspace: 'ws', repoSlug: 'slug' } as PullRequestProviderTarget['bitbucket'],
    };

    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      if (command === 'list_gitlab_merge_requests') {
        if (!args.page || args.page === 1) {
          return Array.from({ length: 100 }, (_, idx) => ({
            iid: 100 + idx, title: `MR ${idx}`, sourceBranch: `other-${idx}`, targetBranch: 'main',
            draft: false, webUrl: `https://gl/mr/${100 + idx}`, author: { name: 'me' }, mergeStatus: 'can_be_merged',
          }));
        }
        return [{
          iid: 301, title: 'MR 301', sourceBranch: 'feat-a', targetBranch: 'main',
          draft: false, webUrl: 'https://gl/mr/301', author: { name: 'me' }, mergeStatus: 'can_be_merged',
        }];
      }
      if (command === 'list_bitbucket_pull_requests') {
        expect(args.pagelen).to.be.at.most(50);
        if (!args.page || args.page === 1) {
          return Array.from({ length: 50 }, (_, idx) => ({
            id: 100 + idx, title: `PR ${idx}`, sourceBranch: `other-${idx}`, destinationBranch: 'main',
            url: `https://bb/pr/${100 + idx}`, author: { displayName: 'me' },
          }));
        }
        return [{
          id: 401, title: 'PR 401', sourceBranch: 'feat-a', destinationBranch: 'main',
          url: 'https://bb/pr/401', author: { displayName: 'me' },
        }];
      }
      if (command === 'list_ado_pull_requests') {
        if (!args.skip) {
          return Array.from({ length: 100 }, (_, idx) => ({
            pullRequestId: 100 + idx, title: `PR ${idx}`, sourceRefName: `refs/heads/other-${idx}`, targetRefName: 'refs/heads/main',
            isDraft: false, url: `https://ado/pr/${100 + idx}`, createdBy: { displayName: 'me' },
          }));
        }
        return [{
          pullRequestId: 501, title: 'PR 501', sourceRefName: 'refs/heads/feat-a', targetRefName: 'refs/heads/main',
          isDraft: false, url: 'https://ado/pr/501', createdBy: { displayName: 'me' },
        }];
      }
      return null;
    };

    const glPlan = (await planStackPullRequests(STACK, BRANCHES, GITLAB, 'tok')).data!;
    expect(glPlan[0].existing?.number).to.equal(301);

    const bbPlan = (await planStackPullRequests(STACK, BRANCHES, BITBUCKET, 'tok')).data!;
    expect(bbPlan[0].existing?.number).to.equal(401);

    const adoPlan = (await planStackPullRequests(STACK, BRANCHES, ADO, 'tok')).data!;
    expect(adoPlan[0].existing?.number).to.equal(501);
  });

  it('listRecentMergedPullRequests normalises merged/closed PRs across GitHub, GitLab, Bitbucket, and Azure DevOps', async () => {
    const { listRecentMergedPullRequests } = await import('../pull-request.service.ts');
    const GITLAB: PullRequestProviderTarget = {
      provider: 'gitlab', providerName: 'GitLab', itemNoun: 'merge request', itemNounPlural: 'merge requests',
      itemNounTitle: 'Merge Requests', repoLabel: 'grp/proj',
      gitlab: { instanceUrl: 'https://gitlab.com', projectPath: 'grp/proj' } as PullRequestProviderTarget['gitlab'],
    };
    const ADO: PullRequestProviderTarget = {
      provider: 'azure-devops', providerName: 'Azure DevOps', itemNoun: 'pull request', itemNounPlural: 'pull requests',
      itemNounTitle: 'Pull Requests', repoLabel: 'org/proj/repo',
      ado: { organization: 'org', project: 'proj', repository: 'repo' } as PullRequestProviderTarget['ado'],
    };
    const BITBUCKET: PullRequestProviderTarget = {
      provider: 'bitbucket', providerName: 'Bitbucket', itemNoun: 'pull request', itemNounPlural: 'pull requests',
      itemNounTitle: 'Pull Requests', repoLabel: 'ws/slug',
      bitbucket: { workspace: 'ws', repoSlug: 'slug' } as PullRequestProviderTarget['bitbucket'],
    };

    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any
      if (command === 'list_pull_requests') {
        expect(args.state).to.equal('closed');
        return [
          {
            number: 10, title: 'GH merged', headRef: 'feat-gh', baseRef: 'main',
            headSha: 'abc123', draft: false, htmlUrl: 'https://gh/10',
            mergedAt: '2026-01-01T00:00:00Z', user: { login: 'alice' },
          },
          {
            number: 11, title: 'GH closed', headRef: 'feat-closed', baseRef: 'main',
            headSha: 'def456', draft: false, htmlUrl: 'https://gh/11',
            mergedAt: null, user: { name: 'Bob' },
          },
        ];
      }
      if (command === 'list_gitlab_merge_requests') {
        expect(args.state).to.equal('merged');
        return [{
          iid: 20, title: 'GL merged', sourceBranch: 'feat-gl', targetBranch: 'main',
          draft: false, webUrl: 'https://gl/20', author: { username: 'carol' },
        }];
      }
      if (command === 'list_bitbucket_pull_requests') {
        expect(args.state).to.equal('MERGED');
        return [{
          id: 30, title: 'BB merged', sourceBranch: 'feat-bb', destinationBranch: 'main',
          url: 'https://bb/30', author: { username: 'dave' },
        }];
      }
      if (command === 'list_ado_pull_requests') {
        expect(args.status).to.equal('completed');
        return [{
          pullRequestId: 40, title: 'ADO merged', sourceRefName: 'refs/heads/feat-ado',
          targetRefName: 'refs/heads/main', isDraft: false, url: 'https://ado/40',
          createdBy: { displayName: 'Eve' },
        }];
      }
      return null;
    };

    const gh = await listRecentMergedPullRequests(GITHUB, 'tok');
    expect(gh.success).to.be.true;
    expect(gh.data?.[0].state).to.equal('merged');
    expect(gh.data?.[0].headSha).to.equal('abc123');
    expect(gh.data?.[1].state).to.equal('closed');

    const gl = await listRecentMergedPullRequests(GITLAB, 'tok');
    expect(gl.data?.[0].state).to.equal('merged');
    expect(gl.data?.[0].sourceBranch).to.equal('feat-gl');

    const bb = await listRecentMergedPullRequests(BITBUCKET, 'tok');
    expect(bb.data?.[0].state).to.equal('merged');
    expect(bb.data?.[0].sourceBranch).to.equal('feat-bb');

    const ado = await listRecentMergedPullRequests(ADO, 'tok');
    expect(ado.data?.[0].state).to.equal('merged');
    expect(ado.data?.[0].sourceBranch).to.equal('feat-ado');
  });

  it('getProviderToken never sends a GitLab or ADO token to a different instance or organization', async () => {
    const { getProviderToken } = await import('../pull-request.service.ts');
    const { unifiedProfileStore } = await import('../../stores/unified-profile.store.ts');
    const prevState = unifiedProfileStore.getState();

    unifiedProfileStore.setState({
      accounts: [
        {
          id: 'gl-public',
          name: 'GitLab.com',
          integrationType: 'gitlab',
          isDefault: true,
          cachedUser: null,
          color: null,
          urlPatterns: [],
          config: { type: 'gitlab', instanceUrl: 'https://gitlab.com' },
        },
        {
          id: 'ado-org-a',
          name: 'ADO Org A',
          integrationType: 'azure-devops',
          isDefault: true,
          cachedUser: null,
          color: null,
          urlPatterns: [],
          config: { type: 'azure-devops', organization: 'org-a' },
        },
      ],
      profiles: [],
    });

    mockInvoke = async (command, raw) => {
      const args = (raw ?? {}) as Record<string, unknown>;
      if (command === 'get_keyring_token') {
        if (args.key === 'gitlab_token_gl-public') return 'gl-public-token';
        if (args.key === 'azure-devops_token_ado-org-a') return 'ado-org-a-token';
      }
      return null;
    };

    try {
      const foreignGitLab: PullRequestProviderTarget = {
        provider: 'gitlab', providerName: 'GitLab', itemNoun: 'merge request', itemNounPlural: 'merge requests',
        itemNounTitle: 'Merge Requests', repoLabel: 'grp/proj',
        gitlab: { instanceUrl: 'https://gitlab.corp.local', projectPath: 'grp/proj' } as PullRequestProviderTarget['gitlab'],
      };
      expect(await getProviderToken(foreignGitLab)).to.be.null;

      const matchingGitLab: PullRequestProviderTarget = {
        ...foreignGitLab,
        gitlab: { instanceUrl: 'https://gitlab.com/', projectPath: 'grp/proj' } as PullRequestProviderTarget['gitlab'],
      };
      expect(await getProviderToken(matchingGitLab)).to.equal('gl-public-token');

      const foreignAdo: PullRequestProviderTarget = {
        provider: 'azure-devops', providerName: 'Azure DevOps', itemNoun: 'pull request', itemNounPlural: 'pull requests',
        itemNounTitle: 'Pull Requests', repoLabel: 'org-b/proj/repo',
        ado: { organization: 'org-b', project: 'proj', repository: 'repo' } as PullRequestProviderTarget['ado'],
      };
      expect(await getProviderToken(foreignAdo)).to.be.null;

      const matchingAdo: PullRequestProviderTarget = {
        ...foreignAdo,
        ado: { organization: 'ORG-A', project: 'proj', repository: 'repo' } as PullRequestProviderTarget['ado'],
      };
      expect(await getProviderToken(matchingAdo)).to.equal('ado-org-a-token');

      // Exact org match must beat a preferred blank-org account
      unifiedProfileStore.setState({
        accounts: [
          {
            id: 'ado-unscoped',
            name: 'ADO Unscoped',
            integrationType: 'azure-devops',
            isDefault: true,
            cachedUser: null,
            color: null,
            urlPatterns: [],
            config: { type: 'azure-devops', organization: '' },
          },
          {
            id: 'ado-org-a',
            name: 'ADO Org A',
            integrationType: 'azure-devops',
            isDefault: false,
            cachedUser: null,
            color: null,
            urlPatterns: [],
            config: { type: 'azure-devops', organization: 'org-a' },
          },
        ],
        profiles: [],
      });
      expect(await getProviderToken(matchingAdo)).to.equal('ado-org-a-token');
    } finally {
      unifiedProfileStore.setState(prevState);
    }
  });

  describe('after the bottom of a stack merges', () => {
    const merged = (number: number, head: string, sha: string) =>
      ({ ...ghPr(number, head, 'main'), state: 'closed', mergedAt: '2026-01-01T00:00:00Z', headSha: sha });
    const listing = (open: unknown[], closed: unknown[]) => async (command: string, raw?: unknown) => {
      const args = (raw ?? {}) as Record<string, unknown>;
      if (command === 'list_pull_requests') return args.state === 'open' ? open : closed;
      if (command === 'get_pull_request') return { body: '' };
      return null;
    };

    it('collapses merged branches, however deep, and leaves the declared stack alone', () => {
      const result = withoutMergedBranches(STACK, new Set(['feat-a', 'feat-b']));
      expect(result.branches.map((b) => [b.name, b.parent, b.depth])).to.deep.equal([['feat-c', 'main', 1]]);
      expect(STACK.branches).to.have.length(3);
      expect(withoutMergedBranches(STACK, new Set())).to.equal(STACK);
    });

    it('retargets onto the base instead of opening the merged request again', async () => {
      mockInvoke = listing([ghPr(12, 'feat-b', 'feat-a'), ghPr(13, 'feat-c', 'feat-b')], [merged(11, 'feat-a', 'feat-a-oid')]);
      const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(plan.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'skip', 'main'], ['feat-b', 'retarget', 'main'], ['feat-c', 'refresh', 'feat-b'],
      ]);

      calls.length = 0;
      const outcomes = await syncStackPullRequests('/repo', STACK, BRANCHES, plan, GITHUB, 'tok');
      expect(outcomes.every((o) => o.ok)).to.be.true;
      expect(calls.some((c) => c.command === 'create_pull_request')).to.be.false;
      const update = calls.find((c) => c.command === 'update_pull_request')!.args.input as { base: string; body: string };
      expect(update.base).to.equal('main');
      expect(update.body).to.contain('feat-c').and.not.contain('feat-a');
    });

    it('opens a new request for a branch that has moved on since its last one merged', async () => {
      mockInvoke = listing([], [merged(11, 'feat-a', 'older-oid')]);
      const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(plan[0].action).to.equal('create');
    });

    it('does not treat a PR merged into a different target branch as landing onto the stack base', async () => {
      const mergedIntoRelease = {
        ...merged(11, 'feat-a', 'feat-a-oid'),
        baseRef: 'release',
      };
      mockInvoke = listing([ghPr(12, 'feat-b', 'feat-a')], [mergedIntoRelease]);
      const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(plan.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'create', 'main'],
        ['feat-b', 'refresh', 'feat-a'],
        ['feat-c', 'create', 'feat-b'],
      ]);
    });

    it('does not collapse a child PR merged into an intermediate branch without proof it reached base', async () => {
      const mergedB = {
        ...merged(12, 'feat-b', 'feat-b-oid'),
        baseRef: 'feat-a',
        mergedAt: '2026-01-01T10:00:00Z',
      };
      const mergedA = {
        ...merged(11, 'feat-a', 'feat-a-oid'),
        baseRef: 'main',
        mergedAt: '2026-01-02T10:00:00Z',
      };
      mockInvoke = listing([ghPr(13, 'feat-c', 'feat-b')], [mergedA, mergedB]);
      const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(plan.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'skip', 'main'],
        ['feat-b', 'create', 'main'],
        ['feat-c', 'refresh', 'feat-b'],
      ]);
    });

    it('does not collapse a child PR merged into its parent after that parent already landed', async () => {
      const mergedA = {
        ...merged(11, 'feat-a', 'feat-a-oid'),
        baseRef: 'main',
        mergedAt: '2026-01-01T10:00:00Z',
      };
      const mergedB = {
        ...merged(12, 'feat-b', 'feat-b-oid'),
        baseRef: 'feat-a',
        mergedAt: '2026-01-02T10:00:00Z',
      };
      mockInvoke = listing([ghPr(13, 'feat-c', 'feat-b')], [mergedA, mergedB]);
      const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(plan.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'skip', 'main'],
        ['feat-b', 'create', 'main'],
        ['feat-c', 'refresh', 'feat-b'],
      ]);
    });

    it('does not collapse a branch merged into an open intermediate parent so pre-merge and post-merge plans agree', async () => {
      const mergedB = {
        ...merged(12, 'feat-b', 'feat-b-oid'),
        baseRef: 'feat-a',
      };
      mockInvoke = listing([ghPr(11, 'feat-a', 'main'), ghPr(13, 'feat-c', 'feat-b')], [mergedB]);
      const preMerge = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(preMerge.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'refresh', 'main'],
        ['feat-b', 'create', 'feat-a'],
        ['feat-c', 'refresh', 'feat-b'],
      ]);
      const postMerge = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok', 'feat-a')).data!;
      expect(postMerge.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'skip', 'main'],
        ['feat-b', 'create', 'main'],
        ['feat-c', 'refresh', 'feat-b'],
      ]);
    });

    it('paginates closed pull requests past the first 50 and fails closed when truncated', async () => {
      const noise = (page: number) =>
        Array.from({ length: 50 }, (_, i) => ({
          ...ghPr(1000 + page * 50 + i, `other-${page}-${i}`, 'main'),
          state: 'closed',
          mergedAt: null,
          headSha: `other-sha-${page}-${i}`,
        }));

      // Page 1 has 50 unrelated closed PRs; feat-a is on page 2.
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command !== 'list_pull_requests') return null;
        if (args.state === 'open') return [ghPr(12, 'feat-b', 'main'), ghPr(13, 'feat-c', 'feat-b')];
        return args.page === 1 ? noise(1) : [merged(11, 'feat-a', 'feat-a-oid')];
      };
      const foundOnPage2 = await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok');
      expect(foundOnPage2.success).to.be.true;
      expect(foundOnPage2.data!.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'skip', 'main'],
        ['feat-b', 'refresh', 'main'],
        ['feat-c', 'refresh', 'feat-b'],
      ]);

      // Every page up to the pagination cap is full of unrelated closed PRs -> fail closed.
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command !== 'list_pull_requests') return null;
        if (args.state === 'open') return [ghPr(12, 'feat-b', 'main'), ghPr(13, 'feat-c', 'feat-b')];
        return noise(Number(args.page ?? 1));
      };
      const truncated = await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok');
      expect(truncated.success).to.be.false;
      expect(truncated.error?.message).to.contain('feat-a');
    });

    it('filters merged-PR lookups by sourceBranch and skips branches blocked by an open parent PR', async () => {
      const closedQueries: Array<string | undefined> = [];
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command !== 'list_pull_requests') return null;
        if (args.state === 'open') return [ghPr(11, 'feat-a', 'main')];
        closedQueries.push(args.sourceBranch as string | undefined);
        return [];
      };
      // feat-a is open, so feat-b and feat-c cannot collapse to main and must not be queried
      const openParent = await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok');
      expect(openParent.success).to.be.true;
      expect(closedQueries).to.deep.equal([]);
      expect(openParent.data!.map((s) => [s.branch, s.action])).to.deep.equal([
        ['feat-a', 'refresh'],
        ['feat-b', 'create'],
        ['feat-c', 'create'],
      ]);

      // Brand-new bottom branch queries with sourceBranch='feat-a' and succeeds in 1 call
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command !== 'list_pull_requests') return null;
        if (args.state === 'open') return [];
        closedQueries.push(args.sourceBranch as string | undefined);
        return [];
      };
      const freshStack = await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok');
      expect(freshStack.success).to.be.true;
      expect(closedQueries).to.deep.equal(['feat-a']);
      expect(freshStack.data!.map((s) => [s.branch, s.action])).to.deep.equal([
        ['feat-a', 'create'],
        ['feat-b', 'create'],
        ['feat-c', 'create'],
      ]);
    });

    it('asks every provider for the closed requests of that one branch', async () => {
      for (const [target, command] of [
        [GITHUB, 'list_pull_requests'],
        [GITLAB, 'list_gitlab_merge_requests'],
        [BITBUCKET, 'list_bitbucket_pull_requests'],
        [ADO, 'list_ado_pull_requests'],
      ] as const) {
        const branchesAsked: unknown[] = [];
        mockInvoke = async (name, raw) => {
          if (name === command) branchesAsked.push((raw as Record<string, unknown>).sourceBranch);
          return [];
        };
        const plan = await planStackPullRequests(STACK, BRANCHES, target, 'tok');
        expect(plan.success, command).to.equal(true);
        // The open requests are listed as a whole, the closed ones per branch
        expect(branchesAsked, command).to.deep.equal([undefined, 'feat-a']);
      }
    });

    it('stops rather than guess when the merged requests cannot be read', async () => {
      mockInvoke = async (_command, raw) => {
        if ((raw as { state?: string }).state === 'closed') throw 'rate limited';
        return [];
      };
      const plan = await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok');
      expect(plan.success).to.be.false;
    });

    it('trusts the caller over a listing that has not caught up, and creates nothing', async () => {
      mockInvoke = listing([ghPr(11, 'feat-a', 'main'), ghPr(12, 'feat-b', 'feat-a')], []);
      const before = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(bottomRequests(STACK, before).map((s) => s.branch)).to.deep.equal(['feat-a']);

      const after = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok', 'feat-a')).data!;
      expect(after.map((s) => s.action)).to.deep.equal(['skip', 'retarget', 'create']);
      expect(withoutCreating(after, 'pull request')[2]).to.include({ action: 'skip', reason: 'it has no pull request yet' });
    });

    it('matches abbreviated 12-char Bitbucket merged hashes against 40-char local tips', async () => {
      const fullOid = 'abcdef1234567890abcdef1234567890abcdef12';
      const bbBranches = new Map(BRANCHES);
      bbBranches.set('feat-a', { ...BRANCHES.get('feat-a')!, targetOid: fullOid });
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command === 'list_bitbucket_pull_requests') {
          if (args.state === 'OPEN') {
            return [{
              id: 12, title: 'B', sourceBranch: 'feat-b', destinationBranch: 'feat-a',
              url: 'https://bb/12', author: { username: 'a' },
            }];
          }
          return [{
            id: 11, title: 'A', sourceBranch: 'feat-a', destinationBranch: 'main',
            url: 'https://bb/11', author: { username: 'a' }, headSha: 'abcdef123456',
          }];
        }
        return null;
      };
      const plan = (await planStackPullRequests(STACK, bbBranches, BITBUCKET, 'tok')).data!;
      expect(plan.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'skip', 'main'],
        ['feat-b', 'retarget', 'main'],
        ['feat-c', 'create', 'feat-b'],
      ]);
    });

    it('ignores declined Bitbucket PRs returned in merged-PR queries', async () => {
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command === 'list_bitbucket_pull_requests') {
          if (args.state === 'OPEN') return [];
          return [{
            id: 11, title: 'A', state: 'DECLINED', sourceBranch: 'feat-a', destinationBranch: 'main',
            url: 'https://bb/11', author: { username: 'a' }, headSha: 'feat-a-oid',
          }];
        }
        return null;
      };
      const plan = (await planStackPullRequests(STACK, BRANCHES, BITBUCKET, 'tok')).data!;
      expect(plan.map((s) => [s.branch, s.action, s.base])).to.deep.equal([
        ['feat-a', 'create', 'main'],
        ['feat-b', 'create', 'feat-a'],
        ['feat-c', 'create', 'feat-b'],
      ]);
    });

    it('falls back to per-branch open-PR lookup when global open-PR listing is truncated and fails closed if filtered lookup is also truncated', async () => {
      const openNoise = (page: number) =>
        Array.from({ length: 100 }, (_, i) => ghPr(2000 + page * 100 + i, `other-${page}-${i}`, 'main'));
      const openSourceQueries: Array<string | undefined> = [];

      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command !== 'list_pull_requests') return null;
        if (args.state === 'open') {
          if (!args.sourceBranch) return openNoise(Number(args.page ?? 1));
          openSourceQueries.push(args.sourceBranch as string);
          if (args.sourceBranch === 'feat-a') return [ghPr(11, 'feat-a', 'main')];
          if (args.sourceBranch === 'feat-b') return [ghPr(12, 'feat-b', 'feat-a')];
          return [];
        }
        return [];
      };

      const recovered = await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok');
      expect(recovered.success).to.be.true;
      expect(openSourceQueries).to.deep.equal(['feat-a', 'feat-b', 'feat-c']);
      expect(recovered.data!.map((s) => [s.branch, s.action, s.existing?.number])).to.deep.equal([
        ['feat-a', 'refresh', 11],
        ['feat-b', 'refresh', 12],
        ['feat-c', 'create', undefined],
      ]);

      // If a per-branch filtered open-PR lookup is itself truncated, fail closed
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command === 'list_pull_requests' && args.state === 'open') {
          return openNoise(Number(args.page ?? 1));
        }
        return [];
      };
      const stillTruncated = await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok');
      expect(stillTruncated.success).to.be.false;
      expect(stillTruncated.error?.message).to.contain('feat-a');
    });

    it('excludes cross-repository fork PRs (open and merged) across all four providers', async () => {
      // GitHub open + merged fork PRs
      const forkPr = { ...ghPr(99, 'feat-a', 'main'), isCrossRepository: true };
      const ownPr = { ...ghPr(11, 'feat-a', 'main'), isCrossRepository: false };
      mockInvoke = listing([forkPr, ownPr], []);
      const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(plan[0].existing?.number).to.equal(11);

      const mergedForkPr = { ...ghPr(88, 'feat-a', 'main'), state: 'closed', mergedAt: '2026-01-01', headSha: 'feat-a-oid', isCrossRepository: true };
      mockInvoke = listing([forkPr], [mergedForkPr]);
      const withoutOwn = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      expect(withoutOwn[0].action).to.equal('create');
      expect(withoutOwn[0].existing).to.be.undefined;

      // GitLab fork MR excluded
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command === 'list_gitlab_merge_requests' && args.state === 'opened') {
          return [{
            iid: 77, title: 'Fork A', sourceBranch: 'feat-a', targetBranch: 'main',
            webUrl: 'https://gl/77', draft: false, author: { username: 'forker' },
            mergeStatus: 'can_be_merged', isCrossRepository: true,
          }];
        }
        return [];
      };
      const glPlan = (await planStackPullRequests(STACK, BRANCHES, GITLAB, 'tok')).data!;
      expect(glPlan[0].action).to.equal('create');
      expect(glPlan[0].existing).to.be.undefined;

      // Bitbucket fork PR excluded
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command === 'list_bitbucket_pull_requests' && args.state === 'OPEN') {
          return [{
            id: 77, title: 'Fork A', sourceBranch: 'feat-a', destinationBranch: 'main',
            url: 'https://bb/77', author: { username: 'forker' }, isCrossRepository: true,
          }];
        }
        return [];
      };
      const bbPlan = (await planStackPullRequests(STACK, BRANCHES, BITBUCKET, 'tok')).data!;
      expect(bbPlan[0].action).to.equal('create');
      expect(bbPlan[0].existing).to.be.undefined;

      // Azure DevOps fork PR excluded
      const ADO: PullRequestProviderTarget = {
        provider: 'azure-devops', providerName: 'Azure DevOps', itemNoun: 'pull request',
        itemNounPlural: 'pull requests', itemNounTitle: 'Pull Requests', repoLabel: 'org/proj/app',
        ado: { organization: 'org', project: 'proj', repository: 'app' } as PullRequestProviderTarget['ado'],
      };
      mockInvoke = async (command, raw) => {
        const args = (raw ?? {}) as Record<string, unknown>;
        if (command === 'list_ado_pull_requests' && args.status === 'active') {
          return [{
            pullRequestId: 77, title: 'Fork A', sourceRefName: 'refs/heads/feat-a', targetRefName: 'refs/heads/main',
            url: 'https://ado/77', isDraft: false, createdBy: { displayName: 'forker' }, isCrossRepository: true,
          }];
        }
        return [];
      };
      const adoPlan = (await planStackPullRequests(STACK, BRANCHES, ADO, 'tok')).data!;
      expect(adoPlan[0].action).to.equal('create');
      expect(adoPlan[0].existing).to.be.undefined;
    });

    it('marks ambiguous multi-PR dependent branches as incomplete during sync', async () => {
      const mergedA = { ...ghPr(1, 'feat-a', 'main'), state: 'closed', mergedAt: '2026-01-01', headSha: 'feat-a-oid' };
      const dupB1 = ghPr(2, 'feat-b', 'feat-a');
      const dupB2 = ghPr(3, 'feat-b', 'main');
      mockInvoke = listing([dupB1, dupB2], [mergedA]);
      const plan = (await planStackPullRequests(STACK, BRANCHES, GITHUB, 'tok')).data!;
      const stepB = plan.find((s) => s.branch === 'feat-b')!;
      expect(stepB.action).to.equal('skip');
      expect(stepB.ambiguous).to.equal(true);
      const outcomes = await syncStackPullRequests('/repo', STACK, BRANCHES, withoutCreating(plan, 'pull request'), GITHUB, 'tok');
      const outcomeB = outcomes.find((o) => o.branch === 'feat-b')!;
      expect(outcomeB.ok).to.equal(false);
      expect(outcomeB.error).to.contain('multiple open');
    });
  });
});
