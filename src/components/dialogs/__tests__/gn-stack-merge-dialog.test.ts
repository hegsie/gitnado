/**
 * Merging the bottom request of a stack (#796). Only Tauri invoke is mocked,
 * so every provider goes through its real command mapping.
 */

type MockInvoke = (command: string, args: Record<string, unknown>) => unknown;
const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
let cbId = 0;
let mockInvoke: MockInvoke = () => null;

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: async (command: string, args?: unknown) => {
    const a = (args ?? {}) as Record<string, unknown>;
    calls.push({ command, args: a });
    return mockInvoke(command, a);
  },
  transformCallback: () => cbId++,
};

import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import '../gn-stack-merge-dialog.ts';
import type { GnStackMergeDialog } from '../gn-stack-merge-dialog.ts';
import type { PullRequestProviderTarget } from '../../../services/pull-request.service.ts';
import { unifiedProfileStore } from '../../../stores/unified-profile.store.ts';
import type { Branch, Stack } from '../../../types/git.types.ts';

const entry = (name: string, parent: string, depth: number) => ({
  name, parent, depth, ahead: 1, behind: 0, isHead: false, parentMissing: false,
});
const STACK: Stack = {
  base: 'main',
  branches: [entry('feat-a', 'main', 1), entry('feat-b', 'feat-a', 2), entry('feat-c', 'feat-b', 3)],
};
const BRANCHES = new Map(
  ['feat-a', 'feat-b', 'feat-c'].map((name) => [
    name,
    { name, shorthand: name, upstream: `origin/${name}`, targetOid: `${name}-oid` } as unknown as Branch,
  ]),
);

const names = { itemNoun: 'pull request', itemNounPlural: 'pull requests', itemNounTitle: 'Pull Requests' };
const TARGETS: Record<string, PullRequestProviderTarget> = {
  github: {
    provider: 'github', providerName: 'GitHub', ...names, repoLabel: 'octo/app',
    github: { owner: 'octo', repo: 'app', remoteName: 'origin' },
  },
  gitlab: {
    provider: 'gitlab', providerName: 'GitLab', repoLabel: 'grp/app',
    itemNoun: 'merge request', itemNounPlural: 'merge requests', itemNounTitle: 'Merge Requests',
    gitlab: { instanceUrl: 'https://gitlab.com', projectPath: 'grp/app', remoteName: 'origin' },
  },
  bitbucket: {
    provider: 'bitbucket', providerName: 'Bitbucket', ...names, repoLabel: 'ws/app',
    bitbucket: { workspace: 'ws', repoSlug: 'app', remoteName: 'origin' },
  },
  'azure-devops': {
    provider: 'azure-devops', providerName: 'Azure DevOps', ...names, repoLabel: 'proj/app',
    ado: { organization: 'org', project: 'proj', repository: 'app', remoteName: 'origin' },
  },
};

const info = (change: Record<string, unknown> = {}) => ({
  number: 11, title: 'Add A', url: 'https://host/11', state: 'open',
  sourceBranch: 'feat-a', targetBranch: 'main', headSha: 'feat-a-oid', baseSha: 'main-oid',
  methods: [{ id: 'squash', label: 'Squash and merge' }, { id: 'merge', label: 'Merge commit' }],
  blockers: [], warnings: [], ...change,
});

/** One request in whichever shape the provider's listing uses. */
const listed = (number: number, head: string, base: string) => ({
  number, iid: number, id: number, pullRequestId: number, title: `PR ${number}`,
  headSha: `${head}-oid`, headRef: head, sourceBranch: head, sourceRefName: `refs/heads/${head}`,
  baseRef: base, targetBranch: base, destinationBranch: base, targetRefName: `refs/heads/${base}`,
  htmlUrl: `https://host/${number}`, webUrl: `https://host/${number}`, url: `https://host/${number}`,
  user: { login: 'me' }, author: { name: 'me' }, createdBy: { displayName: 'me' }, draft: false, isDraft: false,
});

let respond: Record<string, (args: Record<string, unknown>) => unknown>;
const is = (command: string, kind: 'info' | 'merge' | 'update' | 'list') =>
  ({ info: /_merge_info$/, merge: /^merge_/, update: /^update_/, list: /^list_/ })[kind].test(command);
const sent = (kind: 'info' | 'merge' | 'update') => calls.filter((c) => is(c.command, kind));

async function open(target = TARGETS.github, stack = STACK): Promise<GnStackMergeDialog> {
  const el = await fixture<GnStackMergeDialog>(html`<gn-stack-merge-dialog></gn-stack-merge-dialog>`);
  await el.open({ repositoryPath: '/repo', stack, branches: BRANCHES, target });
  await el.updateComplete;
  return el;
}

const $ = <T extends HTMLElement>(el: GnStackMergeDialog, selector: string) =>
  el.shadowRoot!.querySelector(selector) as T | null;
const text = (el: GnStackMergeDialog) => el.shadowRoot!.querySelector('.body')!.textContent!.replace(/\s+/g, ' ');

describe('gn-stack-merge-dialog', () => {
  beforeEach(() => {
    calls.length = 0;
    unifiedProfileStore.setState({
      accounts: (['gitlab', 'bitbucket', 'azure-devops'] as const).map((type) => ({
        id: `${type}-1`, name: type, integrationType: type, isDefault: true, urlPatterns: [], cachedUser: null,
        config: type === 'gitlab' ? { type, instanceUrl: 'https://gitlab.com' }
          : type === 'azure-devops' ? { type, organization: 'org' } : { type, workspace: 'ws' },
      })) as never,
    });
    let open = [listed(11, 'feat-a', 'main'), listed(12, 'feat-b', 'feat-a')];
    respond = {
      info: () => info(),
      merge: () => {
        open = [listed(12, 'feat-b', 'feat-a')];
        return { status: 'merged', messages: [] };
      },
      update: () => null,
      list: (args) => (['open', 'opened', 'OPEN', 'active'].includes(String(args.state ?? args.status)) ? open : []),
    };
    mockInvoke = (command, args) => {
      if (command === 'get_keyring_token') return 'tok';
      for (const kind of ['info', 'merge', 'update', 'list'] as const) {
        if (is(command, kind)) return respond[kind](args);
      }
      if (/^get_.*(pull|merge)_request$/.test(command)) return { body: '', description: '' };
      return null;
    };
  });

  it('shows what is merged, how, and what moves, before anything is sent', async () => {
    const el = await open();
    const shown = text(el);
    expect(shown).to.contain('#11 Add A').and.contain('GitHub, octo/app');
    expect($(el, '.merge-refs')!.textContent!.replace(/\s+/g, ' ')).to.contain('feat-a (feat-a-') .and.contain('into main');
    expect([...$(el, '#merge-method')!.querySelectorAll('option')].map((o) => o.textContent)).to.deep.equal(['Squash and merge', 'Merge commit']);
    expect($(el, '.dependents')!.textContent!.replace(/\s+/g, ' ')).to.contain('#12 feat-b: retarget from feat-a to main');
    expect(sent('merge')).to.have.length(0);
    expect(sent('update')).to.have.length(0);
  });

  it('sends nothing when cancelled', async () => {
    const el = await open();
    $(el, '.cancel-btn')!.click();
    expect(el.pinnedRepositoryPathIfOpen).to.be.null;
    expect(sent('merge')).to.have.length(0);
  });

  for (const [id, command, field] of [
    ['github', 'merge_github_pull_request', 'base'],
    ['gitlab', 'merge_gitlab_merge_request', 'targetBranch'],
    ['bitbucket', 'merge_bitbucket_pull_request', 'destinationBranch'],
    ['azure-devops', 'merge_ado_pull_request', 'targetRefName'],
  ] as const) {
    it(`merges and retargets on ${id}`, async () => {
      const el = await open(TARGETS[id]);
      let changed = '';
      el.addEventListener('stack-merged', (e) => { changed = (e as CustomEvent).detail.repositoryPath; });
      ($(el, '#merge-method') as HTMLSelectElement).value = 'merge';
      $(el, '#merge-method')!.dispatchEvent(new Event('change'));
      $(el, '.merge-btn')!.click();
      await waitUntil(() => $(el, '.done-btn') !== null);

      expect(sent('merge')).to.have.length(1);
      expect(sent('merge')[0].command).to.equal(command);
      expect(sent('merge')[0].args).to.deep.include({
        number: 11, method: 'merge',
        expected: { headSha: 'feat-a-oid', baseSha: 'main-oid', sourceBranch: 'feat-a', targetBranch: 'main' },
      });
      expect(sent('update')).to.have.length(1);
      expect((sent('update')[0].args.input as Record<string, string>)[field]).to.equal('main');
      expect(calls.some((c) => c.command.startsWith('create_'))).to.be.false;
      expect(changed).to.equal('/repo');
    });
  }

  it('disables the merge and explains when the provider blocks it', async () => {
    respond.info = () => info({ blockers: ['A required approval is missing'], warnings: ['Failing checks: unit'] });
    const el = await open();
    expect(($(el, '.merge-btn') as HTMLButtonElement).disabled).to.be.true;
    expect($(el, '.notice.error')!.textContent).to.contain('A required approval is missing');
    expect($(el, '.notice.warning')!.textContent).to.contain('Failing checks: unit');

    respond.info = () => info();
    $(el, '.reload-btn')!.click();
    await waitUntil(() => $(el, '.merge-btn') !== null && !($(el, '.merge-btn') as HTMLButtonElement).disabled);
  });

  it('refuses a request that does not target the stack base', async () => {
    respond.info = () => info({ targetBranch: 'release' });
    const el = await open();
    expect(($(el, '.merge-btn') as HTMLButtonElement).disabled).to.be.true;
    expect(text(el)).to.contain('It targets release, but this stack is based on main');
  });

  it('blocks when the local branch is not the commit being merged', async () => {
    respond.info = () => info({ headSha: 'pushed-by-someone-else' });
    const el = await open();
    expect(($(el, '.merge-btn') as HTMLButtonElement).disabled).to.be.true;
    expect(text(el)).to.contain('Your local feat-a is not the commit being merged');
  });

  it('asks again with fresh details when the request changed meanwhile', async () => {
    respond.merge = () => ({ status: 'stale', messages: ['New commits were pushed to feat-a'] });
    const el = await open();
    respond.info = () => info({ headSha: 'newer-commit' });
    $(el, '.merge-btn')!.click();
    await waitUntil(() => $(el, '.notice.error') !== null);
    expect($(el, '.notice.error')!.textContent).to.contain('New commits were pushed to feat-a');
    expect($(el, '.merge-refs')!.textContent).to.contain('newer-c');
    expect(sent('merge')).to.have.length(1);
    expect(sent('update')).to.have.length(0);
  });

  it('stays on the request it tried when the merge turns out to have landed', async () => {
    respond.merge = () => ({ status: 'unconfirmed', messages: ['GitHub has not confirmed the merge.'] });
    const el = await open();
    respond.info = (args) => (args.number === 11 ? info({ state: 'merged' }) : info({ number: 12, title: 'Add B' }));
    respond.list = (args) => (args.state === 'open' ? [listed(12, 'feat-b', 'feat-a')]
      : [{ ...listed(11, 'feat-a', 'main'), mergedAt: 'x', headSha: 'feat-a-oid' }]);
    $(el, '.merge-btn')!.click();
    await waitUntil(() => $(el, '.retry-sync-btn') !== null);
    expect(text(el)).to.contain('#11').and.not.contain('Add B');
    expect($(el, '.merge-btn')).to.be.null;
    $(el, '.retry-sync-btn')!.click();
    await waitUntil(() => $(el, '.done-btn') !== null);
    expect(sent('merge')).to.have.length(1);
    expect(sent('update')).to.have.length(1);
    expect((sent('update')[0].args.input as { base?: string }).base).to.equal('main');
  });

  it('retries only the stack update after a partial failure', async () => {
    respond.update = () => { throw 'Validation failed'; };
    const el = await open();
    $(el, '.merge-btn')!.click();
    await waitUntil(() => $(el, '.retry-sync-btn') !== null);
    expect(text(el)).to.contain('#11 is merged into main').and.contain('feat-b: Validation failed');

    respond.update = () => null;
    $(el, '.retry-sync-btn')!.click();
    await waitUntil(() => $(el, '.retry-sync-btn') === null && $(el, '.done-btn') !== null);
    expect(sent('merge')).to.have.length(1);
    expect($(el, '.sync-summary')!.textContent).to.contain('retargeted 1 pull request');
  });

  it('selects the upstream request even if an identical fork branch is listed first', async () => {
    respond.list = (args) => args.state === 'open' ? [
      { ...listed(55, 'feat-a', 'main'), isCrossRepository: true },
      listed(11, 'feat-a', 'main'),
    ] : [];
    respond.info = (args) => info({ number: args.number });
    const el = await open();
    $(el, '.merge-btn')!.click();
    await waitUntil(() => $(el, '.done-btn') !== null);
    expect(sent('merge').map((c) => c.args.number)).to.deep.equal([11]);
  });

  it('shows dependent-review preview when the bottom PR is already merged', async () => {
    respond.info = () => info({ state: 'merged' });
    const el = await open();
    expect(text(el)).to.contain('already merged');
    expect(text(el)).to.contain('Updating the stack will:');
    expect(text(el)).to.contain('#12 feat-b: retarget from feat-a to main');
  });

  it('requires a new plan when the dependent request was replaced', async () => {
    const el = await open();
    respond.list = (args) => args.state === 'open' ? [listed(77, 'feat-b', 'feat-a')] : [];
    $(el, '.merge-btn')!.click();
    await waitUntil(() => $(el, '.done-btn') !== null);
    expect(text(el)).to.contain('changed since confirmation');
    expect(sent('update')).to.have.length(0);
  });

  it('cannot be dismissed while the merge is on its way', async () => {
    let finish: (v: unknown) => void = () => {};
    respond.merge = () => new Promise((r) => { finish = r; });
    const el = await open();
    $(el, '.merge-btn')!.click();
    await waitUntil(() => sent('merge').length === 1);
    expect(el.operationInFlight).to.be.true;
    const modal = el.shadowRoot!.querySelector('gn-modal')!;
    modal.close();
    expect(modal.open).to.be.true;
    finish({ status: 'merged', messages: [] });
    await waitUntil(() => $(el, '.done-btn') !== null);
  });

  it('explains a missing account and a stack without a bottom request', async () => {
    respond.list = () => [];
    expect(text(await open())).to.contain('No open pull request at the bottom of the stack on main');
    const inner = mockInvoke;
    mockInvoke = (command, args) => (command === 'get_keyring_token' ? null : inner(command, args));
    expect(text(await open())).to.contain('Connect a GitHub account');
  });

  it('matches abbreviated 12-char Bitbucket headSha without a false local-tip warning', async () => {
    const fullOid = 'abcdef1234567890abcdef1234567890abcdef12';
    const matchingBranches = new Map(BRANCHES);
    matchingBranches.set('feat-a', { ...BRANCHES.get('feat-a')!, targetOid: fullOid });
    respond.info = () => info({ headSha: 'abcdef123456', baseSha: '111111111111' });
    const el = await fixture<GnStackMergeDialog>(html`<gn-stack-merge-dialog></gn-stack-merge-dialog>`);
    await el.open({ repositoryPath: '/repo', stack: STACK, branches: matchingBranches, target: TARGETS.github });
    await el.updateComplete;
    expect($(el, '.notice.warning')).to.be.null;

    // Differing 12-char hash blocks the merge
    respond.info = () => info({ headSha: '999999999999' });
    const el2 = await fixture<GnStackMergeDialog>(html`<gn-stack-merge-dialog></gn-stack-merge-dialog>`);
    await el2.open({ repositoryPath: '/repo', stack: STACK, branches: matchingBranches, target: TARGETS.github });
    await el2.updateComplete;
    expect($(el2, '.notice.error')!.textContent).to.contain('not the commit being merged');
  });

  it('sends baseSha in expected state and does not bleed refusal after closing/reopening during reload', async () => {
    respond.info = () => info({ baseSha: 'base-sha-1' });
    respond.merge = () => ({ status: 'blocked', messages: ['Blocked by policy'] });
    const req = { repositoryPath: '/repo', stack: STACK, branches: BRANCHES, target: TARGETS.github };
    const el = await fixture<GnStackMergeDialog>(html`<gn-stack-merge-dialog></gn-stack-merge-dialog>`);
    await el.open(req);
    await el.updateComplete;

    let releaseReload: () => void = () => {};
    respond.info = () => new Promise((r) => { releaseReload = () => r(info()); });
    $(el, '.merge-btn')!.click();
    await waitUntil(() => sent('merge').length === 1);
    const mergeArgs = sent('merge')[0].args.expected as { baseSha?: string };
    expect(mergeArgs.baseSha).to.equal('base-sha-1');

    // Close and reopen with the exact same request object while the old reload is in flight
    el.close();
    respond.info = () => info({ baseSha: 'base-sha-2' });
    await el.open(req);
    await el.updateComplete;
    releaseReload();
    await new Promise((r) => setTimeout(r, 20));
    await el.updateComplete;
    expect($(el, '.notice.error')).to.be.null;
  });

  it('only retargets confirmed descendants of the merged bottom PR, not unrelated siblings', async () => {
    const forkedStack: Stack = {
      base: 'main',
      branches: [
        entry('feat-a', 'main', 1),
        entry('feat-b', 'feat-a', 2),
        entry('sibling', 'main', 1),
      ],
    };
    const forkedBranches = new Map([
      ...BRANCHES,
      ['sibling', { name: 'sibling', shorthand: 'sibling', targetOid: 'sib-oid', upstream: 'origin/sibling' } as unknown as Branch],
    ]);
    respond.list = (args) =>
      args.state === 'closed'
        ? []
        : [
            listed(11, 'feat-a', 'main'),
            listed(12, 'feat-b', 'feat-a'),
            listed(99, 'sibling', 'release'),
          ];
    const el = await fixture<GnStackMergeDialog>(html`<gn-stack-merge-dialog></gn-stack-merge-dialog>`);
    await el.open({ repositoryPath: '/repo', stack: forkedStack, branches: forkedBranches, target: TARGETS.github });
    await waitUntil(() => $(el, '.merge-btn'));
    ($(el, '.merge-btn') as HTMLButtonElement).click();
    await waitUntil(() => $(el, '.done-btn') !== null);

    const updates = calls.filter((c) => c.command === 'update_pull_request');
    const featBUpdate = updates.find((c) => c.args.number === 12);
    const siblingUpdate = updates.find((c) => c.args.number === 99);
    expect(featBUpdate).to.not.be.undefined;
    expect(siblingUpdate).to.be.undefined;
    expect((featBUpdate?.args.input as { base?: string })?.base).to.equal('main');
  });

  it('projects post-merge collapsed dependents so Merge Bottom retargets cleanly instead of aborting', async () => {
    const threeStack: Stack = {
      base: 'main',
      branches: [
        entry('feat-a', 'main', 1),
        entry('feat-b', 'feat-a', 2),
        entry('feat-c', 'feat-b', 3),
      ],
    };
    const threeBranches = new Map([
      ...BRANCHES,
      ['feat-c', { name: 'feat-c', shorthand: 'feat-c', targetOid: 'c-oid', upstream: 'origin/feat-c' } as unknown as Branch],
    ]);
    // feat-a -> main (open), feat-b has a previously merged PR to main at its tip, feat-c -> feat-b (open)
    respond.list = (args) => {
      if (args.state === 'closed') {
        if (args.sourceBranch === 'feat-b') {
          return [{ ...listed(12, 'feat-b', 'main'), headSha: 'feat-b-oid', state: 'closed', mergedAt: '2026-01-01T00:00:00Z' }];
        }
        return [];
      }
      return [listed(11, 'feat-a', 'main'), listed(13, 'feat-c', 'feat-b')];
    };
    const el = await fixture<GnStackMergeDialog>(html`<gn-stack-merge-dialog></gn-stack-merge-dialog>`);
    await el.open({ repositoryPath: '/repo', stack: threeStack, branches: threeBranches, target: TARGETS.github });
    await waitUntil(() => $(el, '.merge-btn'));
    // Preview must already project feat-c -> main
    expect(el.shadowRoot!.textContent).to.contain('main');

    ($(el, '.merge-btn') as HTMLButtonElement).click();
    await waitUntil(() => $(el, '.done-btn') !== null);

    expect($(el, '.notice.error')).to.be.null;
    const updates = calls.filter((c) => c.command === 'update_pull_request');
    const featCUpdate = updates.find((c) => c.args.number === 13);
    expect(featCUpdate).to.not.be.undefined;
    expect((featCUpdate?.args.input as { base?: string })?.base).to.equal('main');
  });
});
