import { expect } from '@open-wc/testing';

type Args = Record<string, unknown>;
let handlers: Record<string, (args: Args) => unknown> = {};
let calls: { command: string; args: Args }[] = [];
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: async (command: string, args: Args) => {
    calls.push({ command, args });
    return handlers[command]?.(args) ?? null;
  },
  transformCallback: () => 0,
};

import {
  groupInboxStacks,
  launchpadScopeOf,
  listLaunchpadSources,
  loadLaunchpadSource,
  matchesOpenRepository,
  mergeInbox,
  type LaunchpadSource,
} from '../launchpad.service.ts';
import type { LaunchpadItem } from '../git/launchpad.ts';
import { unifiedProfileStore } from '../../stores/unified-profile.store.ts';
import { settingsStore } from '../../stores/settings.store.ts';
import type { IntegrationAccount, IntegrationConfig } from '../../types/unified-profile.types.ts';

const account = (id: string, config: IntegrationConfig): IntegrationAccount => ({
  id,
  name: `Work ${id}`,
  integrationType: config.type,
  urlPatterns: [],
  isDefault: true,
  color: null,
  config,
  cachedUser: null,
});
const source = (id: string, config: IntegrationConfig = { type: 'github' }): LaunchpadSource => ({
  id,
  provider: config.type as LaunchpadSource['provider'],
  label: `Work ${id}`,
  account: account(id, config),
});
const item = (url: string, extra: Partial<LaunchpadItem> = {}): LaunchpadItem => ({
  url,
  repository: 'octo/app',
  number: 1,
  title: url,
  author: 'ada',
  draft: false,
  updatedAt: '2026-01-01T00:00:00Z',
  reviewRequested: true,
  failingChecks: [],
  ...extra,
});
const answer = { items: [item('https://x.test/1')], warnings: [] };
const launchpadCalls = () => calls.filter((c) => c.command.endsWith('_launchpad'));

describe('launchpad.service', () => {
  beforeEach(() => {
    calls = [];
    handlers = {
      get_keyring_token: ({ key }) => (String(key).endsWith('_oauth') ? null : `token:${key}`),
    };
    settingsStore.setState({ offlineMode: false, remoteAllowlist: [] });
    unifiedProfileStore.setState({ accounts: [], error: null });
  });
  after(() => {
    settingsStore.setState({ offlineMode: false, remoteAllowlist: [] });
    unifiedProfileStore.setState({ accounts: [], error: null });
  });

  it('covers every hosting account and no other kind', async () => {
    handlers.get_keyring_token = () => null;
    unifiedProfileStore.setState({
      accounts: [
        account('gh', { type: 'github' }),
        account('gh2', { type: 'github' }),
        account('gl', { type: 'gitlab', instanceUrl: 'https://git.corp.test' }),
        account('sso', { type: 'oidc', issuerUrl: 'https://i.test', clientId: 'c' }),
      ],
    });
    const sources = await listLaunchpadSources();
    expect(sources.map((s) => s.id)).to.deep.equal(['gh', 'gh2', 'gl']);
    expect(sources[2].label).to.include('git.corp.test');
  });

  it('isolates legacy keyring errors when healthy accounts exist, but rethrows when no accounts exist', async () => {
    handlers.get_keyring_token = () => {
      throw new Error('keyring locked');
    };
    unifiedProfileStore.setState({
      accounts: [account('gl', { type: 'gitlab', instanceUrl: 'https://gitlab.com' })],
    });
    const sources = await listLaunchpadSources();
    expect(sources.map((s) => s.id)).to.deep.equal(['gl']);

    unifiedProfileStore.setState({ accounts: [] });
    handlers.get_unified_profiles_config = () => ({
      version: 3, profiles: [], accounts: [], repositoryAssignments: {},
    });
    let threw = false;
    try {
      await listLaunchpadSources();
    } catch (e) {
      threw = String(e).includes('keyring locked');
    }
    expect(threw).to.equal(true);
  });

  it('uses a GitHub token from before accounts existed', async () => {
    handlers.get_unified_profiles_config = () => ({
      version: 3, profiles: [], accounts: [], repositoryAssignments: {},
    });
    handlers.get_keyring_token = ({ key }) => (key === 'github_token' ? 'gh-legacy' : null);
    expect((await listLaunchpadSources()).map((s) => s.id)).to.deep.equal(['github-legacy']);
    handlers.get_keyring_token = () => null;
    expect(await listLaunchpadSources()).to.deep.equal([]);
  });

  it('asks each provider with its own coordinates and token', async () => {
    for (const command of ['github', 'gitlab', 'bitbucket', 'ado']) {
      handlers[`get_${command}_launchpad`] = () => answer;
    }
    const sources = [
      source('gh'),
      source('gl', { type: 'gitlab', instanceUrl: 'https://git.corp.test' }),
      source('gl0', { type: 'gitlab', instanceUrl: '' }),
      source('bb', { type: 'bitbucket', workspace: 'team' }),
      source('az', { type: 'azure-devops', organization: 'org' }),
    ];
    for (const s of sources) {
      expect(await loadLaunchpadSource(s)).to.deep.equal({ status: 'ready', ...answer });
    }
    const sent = launchpadCalls().map(({ command, args: { token, ...rest } }) => {
      expect(String(token)).to.match(/^token:/);
      return [command, rest];
    });
    expect(sent).to.deep.equal([
      ['get_github_launchpad', {}],
      ['get_gitlab_launchpad', { instanceUrl: 'https://git.corp.test' }],
      ['get_gitlab_launchpad', { instanceUrl: 'https://gitlab.com' }],
      ['get_bitbucket_launchpad', { workspace: 'team' }],
      ['get_ado_launchpad', { organization: 'org' }],
    ]);
  });

  it('covers every organization of an Azure DevOps account without one', async () => {
    handlers.list_ado_organizations = () => [{ name: 'one' }, { name: 'two' }];
    handlers.get_ado_launchpad = ({ organization }) => {
      if (organization === 'two') throw { code: 'OPERATION_FAILED', message: 'no access' };
      return answer;
    };
    const outcome = await loadLaunchpadSource(
      source('az', { type: 'azure-devops', organization: '' }),
    );
    expect(outcome.status).to.equal('ready');
    if (outcome.status !== 'ready') return;
    expect(outcome.items).to.have.length(1);
    expect(outcome.warnings).to.deep.equal(['two: no access']);
  });

  it('contacts nobody in offline mode or outside the allowlist', async () => {
    handlers.get_github_launchpad = () => answer;
    handlers.get_gitlab_launchpad = () => answer;
    settingsStore.setState({ offlineMode: true });
    expect(await loadLaunchpadSource(source('gh'))).to.deep.equal({ status: 'blocked' });
    settingsStore.setState({ offlineMode: false, remoteAllowlist: ['gitlab.com'] });
    expect(await loadLaunchpadSource(source('gh'))).to.deep.equal({ status: 'blocked' });
    expect(launchpadCalls()).to.deep.equal([]);
    const gitlab = source('gl', { type: 'gitlab', instanceUrl: 'https://gitlab.com' });
    expect((await loadLaunchpadSource(gitlab)).status).to.equal('ready');
  });

  it('tells signed out, expired and failed apart', async () => {
    handlers.get_github_launchpad = () => {
      throw { code: 'AUTH_REQUIRED', message: 'Authentication required' };
    };
    expect(await loadLaunchpadSource(source('gh'))).to.deep.equal({ status: 'disconnected' });
    handlers.get_github_launchpad = () => {
      throw { code: 'OPERATION_FAILED', message: 'GitHub rate limit exceeded' };
    };
    expect(await loadLaunchpadSource(source('gh'))).to.deep.equal({
      status: 'error',
      message: 'GitHub rate limit exceeded',
    });
    calls = [];
    handlers.get_keyring_token = () => null;
    expect(await loadLaunchpadSource(source('gh'))).to.deep.equal({ status: 'disconnected' });
    expect(launchpadCalls()).to.deep.equal([]);
  });

  it('lists a request found twice once, with everything known about it', () => {
    const check = { name: 'test', url: 'https://x.test/run' };
    const merged = mergeInbox([
      { source: source('a'), items: [item('https://x.test/o/r/pull/1')] },
      {
        source: source('b'),
        items: [
          item('https://X.test/o/r/pull/1/', { reviewRequested: false, failingChecks: [check] }),
          item('https://x.test/o/r/pull/1', { reviewRequested: false, authoredByMe: true, failingChecks: [check] }),
          item('https://x.test/o/r/pull/10'),
        ],
      },
    ]);
    expect(merged.map((i) => i.url)).to.deep.equal([
      'https://x.test/o/r/pull/1',
      'https://x.test/o/r/pull/10',
    ]);
    expect(merged[0].accounts).to.deep.equal(['Work a', 'Work b']);
    expect(merged[0].reviewRequested).to.equal(true);
    expect(merged[0].authoredByMe).to.equal(true);
    expect(merged[0].failingChecks).to.deep.equal([check]);
  });

  it('puts the newest first across date formats', () => {
    const merged = mergeInbox([
      {
        source: source('a'),
        items: [
          item('https://x.test/none', { updatedAt: '' }),
          item('https://x.test/old', { updatedAt: '2026-01-01T10:00:00Z' }),
          // Bitbucket writes an offset; this is an hour earlier than it looks
          item('https://x.test/new', { updatedAt: '2026-01-01T12:00:00.123456+01:00' }),
        ],
      },
    ]);
    expect(merged.map((i) => i.url.split('/').pop())).to.deep.equal(['new', 'old', 'none']);
  });

  it('extracts project/owner scopes and matches open repositories across providers', () => {
    expect(launchpadScopeOf({ repository: 'Trading Core/client' })).to.equal('Trading Core');
    expect(launchpadScopeOf({ repository: 'hegsie/gitnado' })).to.equal('hegsie');
    expect(launchpadScopeOf({ repository: 'org/sub/service' })).to.equal('org/sub');
    expect(launchpadScopeOf({ repository: 'solo' })).to.equal('solo');

    const openRepos = [
      {
        repository: { name: 'dorc' },
        remotes: [
          { url: 'https://dev.azure.com/sefe/Deployment%20Orchestrator/_git/dorc' },
        ],
      },
      {
        repository: { name: 'gitnado' },
        remotes: [{ url: 'git@github.com:hegsie/gitnado.git' }],
      },
    ];
    expect(matchesOpenRepository({ repository: 'Deployment Orchestrator/dorc' }, openRepos)).to.equal(true);
    expect(matchesOpenRepository({ repository: 'hegsie/gitnado' }, openRepos)).to.equal(true);
    expect(matchesOpenRepository({ repository: 'ETRMs/UploadersDownloaders' }, openRepos)).to.equal(false);
  });

  it('forwards directReviewsOnly and projects to Azure DevOps launchpad calls when specified', async () => {
    handlers.get_ado_launchpad = () => ({ items: [], warnings: [] });
    await loadLaunchpadSource(source('ado', { type: 'azure-devops', organization: 'sefe' }), {
      directReviewsOnly: false,
      projects: ['Deployment Orchestrator', 'Trading Core'],
    });
    expect(launchpadCalls()).to.deep.equal([
      {
        command: 'get_ado_launchpad',
        args: {
          organization: 'sefe',
          token: 'token:azure-devops_token_ado',
          directReviewsOnly: false,
          projects: ['Deployment Orchestrator', 'Trading Core'],
        },
      },
    ]);
  });

  it('groups chained PRs by baseRef -> headRef into bottom-to-top stacks', () => {
    const merged = mergeInbox([
      {
        source: source('gh'),
        items: [
          item('https://github.com/sefe/dorc/pull/900', {
            repository: 'sefe/dorc',
            updatedAt: '2026-01-03T00:00:00Z',
            headRef: 'feat/s008',
            baseRef: 'feat/s006',
          }),
          item('https://github.com/sefe/dorc/pull/899', {
            repository: 'sefe/dorc',
            updatedAt: '2026-01-02T00:00:00Z',
            headRef: 'feat/s006',
            baseRef: 'feat/s005',
          }),
          item('https://github.com/sefe/dorc/pull/898', {
            repository: 'sefe/dorc',
            updatedAt: '2026-01-01T00:00:00Z',
            headRef: 'feat/s005',
            baseRef: 'main',
          }),
          item('https://github.com/sefe/dorc/pull/1038', {
            repository: 'sefe/dorc',
            updatedAt: '2026-01-04T00:00:00Z',
            headRef: 'chore/sdk',
            baseRef: 'main',
          }),
        ],
      },
    ]);
    const entries = groupInboxStacks(merged);
    expect(entries.length).to.equal(2);
    expect(entries[0].kind).to.equal('single');
    expect(entries[1].kind).to.equal('stack');
    if (entries[1].kind === 'stack') {
      expect(entries[1].base).to.equal('main');
      expect(entries[1].items.map((i) => i.headRef)).to.deep.equal([
        'feat/s005',
        'feat/s006',
        'feat/s008',
      ]);
    }
  });
});
