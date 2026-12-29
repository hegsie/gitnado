import { expect, fixture, html, oneEvent, waitUntil } from '@open-wc/testing';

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

import '../gn-launchpad-dialog.ts';
import type { GnLaunchpadDialog } from '../gn-launchpad-dialog.ts';
import { CredentialKeys } from '../../../services/credential.service.ts';
import { repositoryStore } from '../../../stores/repository.store.ts';
import { settingsStore } from '../../../stores/settings.store.ts';
import { unifiedProfileStore } from '../../../stores/unified-profile.store.ts';
import type { IntegrationAccount, IntegrationConfig } from '../../../types/unified-profile.types.ts';

const account = (id: string, name: string, config: IntegrationConfig): IntegrationAccount => ({
  id, name, integrationType: config.type, urlPatterns: [], isDefault: true, color: null, config,
  cachedUser: null,
});
const GITHUB = account('gh', 'Work', { type: 'github' });
const GITLAB = account('gl', 'Home', { type: 'gitlab', instanceUrl: 'https://gitlab.com' });

/** Accounts are signed in; nothing is left from before accounts existed. */
const LEGACY_KEYS: string[] = Object.values(CredentialKeys);
const accountToken = ({ key }: Args) =>
  LEGACY_KEYS.includes(String(key)) || String(key).endsWith('_oauth') ? null : 'token';

const review = {
  url: 'https://github.com/octo/app/pull/1', repository: 'octo/app', number: 1,
  title: 'Please review', author: 'ada', draft: false, updatedAt: '2026-01-02T00:00:00Z',
  reviewRequested: true, failingChecks: [],
};
const failing = {
  url: 'https://gitlab.com/g/p/-/merge_requests/2', repository: 'g/p', number: 2,
  title: 'My broken one', author: 'me', draft: false, updatedAt: '2026-01-01T00:00:00Z',
  reviewRequested: false,
  failingChecks: [{ name: 'Pipeline #9', url: 'https://gitlab.com/p/9' }],
};
const ready = (...items: unknown[]) => () => ({ items, warnings: [] });

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}
const open = () =>
  fixture<GnLaunchpadDialog>(html`<gn-launchpad-dialog .open=${true}></gn-launchpad-dialog>`);
const $ = (el: GnLaunchpadDialog, sel: string) => el.shadowRoot!.querySelector<HTMLElement>(sel);
const text = (el: GnLaunchpadDialog, sel: string) =>
  $(el, sel)?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
const titles = (el: GnLaunchpadDialog) =>
  [...el.shadowRoot!.querySelectorAll('.title')].map((n) => n.textContent);

describe('gn-launchpad-dialog', () => {
  beforeEach(() => {
    calls = [];
    handlers = {
      get_keyring_token: accountToken,
      get_github_launchpad: ready(review),
      get_gitlab_launchpad: ready(failing),
    };
    unifiedProfileStore.setState({ accounts: [GITHUB, GITLAB], error: null });
  });
  after(() => unifiedProfileStore.setState({ accounts: [], error: null }));

  it('names provider, repository and account, and filters by kind', async () => {
    const el = await open();
    await waitUntil(() => titles(el).length === 2);
    expect(text(el, '.item')).to.include('GitHub').and.include('octo/app #1').and.include('via Work');
    $(el, '[data-filter="checks"]')!.click();
    await el.updateComplete;
    expect(titles(el)).to.deep.equal(['My broken one']);
    expect(text(el, '[data-filter="reviews"]')).to.equal('Review requests 1');
  });

  it('opens the review and the check', async () => {
    const el = await open();
    await waitUntil(() => titles(el).length === 2);
    const opened = () =>
      calls.filter((c) => c.command === 'plugin:shell|open').map((c) => c.args.path);
    $(el, '.open-btn')!.click();
    await waitUntil(() => opened().length === 1);
    $(el, '.check-btn')!.click();
    await waitUntil(() => opened().length === 2);
    expect(opened()).to.deep.equal([review.url, 'https://gitlab.com/p/9']);
  });

  it('shows one account while another is loading', async () => {
    const slow = deferred<unknown>();
    handlers.get_gitlab_launchpad = () => slow.promise;
    const el = await open();
    await waitUntil(() => titles(el).length === 1);
    expect(text(el, '.loading')).to.include('GitLab (Home)').and.not.include('Work');
    slow.resolve({ items: [failing], warnings: [] });
    await waitUntil(() => titles(el).length === 2 && !$(el, '.loading'));
  });

  it('keeps the rest when an account hits its rate limit, and retries only that one', async () => {
    handlers.get_gitlab_launchpad = () => {
      throw { code: 'OPERATION_FAILED', message: 'GitLab rate limit exceeded' };
    };
    const el = await open();
    await waitUntil(() => $(el, '.notice'));
    await waitUntil(() => titles(el).length === 1);
    expect(text(el, '.notice')).to.include('GitLab rate limit exceeded');
    calls = [];
    handlers.get_gitlab_launchpad = ready(failing);
    $(el, '.retry-btn')!.click();
    await waitUntil(() => titles(el).length === 2 && !$(el, '.notice'));
    expect(calls.some((c) => c.command === 'get_github_launchpad')).to.equal(false);
  });

  it('only says all clear when everything was checked', async () => {
    handlers.get_github_launchpad = ready();
    handlers.get_gitlab_launchpad = ready();
    const el = await open();
    await waitUntil(() => text(el, '.empty').startsWith('All clear'));
    handlers.get_gitlab_launchpad = () => ({ items: [], warnings: ['Pipelines not read (1)'] });
    $(el, '.refresh-btn')!.click();
    await waitUntil(() => text(el, '.empty').includes('not everything could be checked'));
    expect(text(el, '.notice')).to.include('Pipelines not read');
  });

  it('offers to connect when there is no account, or a sign-in expired', async () => {
    handlers.get_keyring_token = () => null;
    const signedOut = await open();
    await waitUntil(() => $(signedOut, '[data-status="disconnected"]'));

    unifiedProfileStore.setState({ accounts: [] });
    handlers.get_unified_profiles_config = () => ({
      version: 3, profiles: [], accounts: [], repositoryAssignments: {},
    });
    const el = await open();
    await waitUntil(() => $(el, '.connect-btn'));
    setTimeout(() => $(el, '.connect-btn')!.click());
    await oneEvent(el, 'open-profile-manager');
    expect(el.open).to.equal(false);
  });

  it('ignores answers that arrive after it was closed and reopened', async () => {
    const stale = deferred<unknown>();
    unifiedProfileStore.setState({ accounts: [GITHUB] });
    handlers.get_github_launchpad = () => stale.promise;
    const el = await open();
    await waitUntil(() => calls.some((c) => c.command === 'get_github_launchpad'));
    el.open = false;
    await el.updateComplete;
    handlers.get_github_launchpad = ready({ ...review, title: 'Fresh' });
    el.open = true;
    await waitUntil(() => titles(el).length === 1);
    stale.resolve({ items: [{ ...review, title: 'Stale' }], warnings: [] });
    await new Promise((r) => setTimeout(r, 20));
    expect(titles(el)).to.deep.equal(['Fresh']);
  });

  it('shows the account-list error alert even when stale items are already displayed', async () => {
    unifiedProfileStore.setState({ accounts: [GITHUB] });
    handlers.get_github_launchpad = ready({ ...review, title: 'Loaded review' });
    const el = await open();
    await waitUntil(() => titles(el).length === 1);

    unifiedProfileStore.setState({ accounts: [] });
    handlers.get_unified_profiles_config = () => {
      throw new Error('profile store unreadable');
    };
    $(el, '.refresh-btn')!.click();
    await waitUntil(() => Boolean($(el, '[role="alert"]')));
    expect(text(el, '[role="alert"]')).to.include('profile store unreadable').and.include('previous refresh');
    expect(text(el, '[data-refresh-time]')).to.include('Last refresh');
  });

  it('renders inline as a center-pane view without a modal or duplicate header', async () => {
    const el = await open();
    await waitUntil(() => titles(el).length === 2);
    expect($(el, 'gn-modal')).to.equal(null);
    expect($(el, '.launchpad-header')).to.equal(null);
    expect($(el, '.close-btn')).to.equal(null);
    setTimeout(() => el.close());
    await oneEvent(el, 'close');
    expect(el.open).to.equal(false);
  });

  it('filters by persisted project/owner scope pills and open-repos toggle', async () => {
    settingsStore.getState().setLaunchpadSelectedScopes([]);
    settingsStore.getState().setLaunchpadOpenReposOnly(false);
    settingsStore.getState().setLaunchpadDirectReviewsOnly(true);
    repositoryStore.getState().reset();
    repositoryStore.getState().addRepository({
      path: '/repo/app',
      name: 'app',
      isValid: true,
      isBare: false,
      headRef: 'main',
      detachedHeadOid: null,
      state: 'clean',
      isShallow: false,
      isPartialClone: false,
      cloneFilter: null,
    });
    repositoryStore.getState().updateRepoData('/repo/app', {
      remotes: [{ name: 'origin', url: 'https://github.com/octo/app.git', pushUrl: null }],
    });

    const el = await open();
    await waitUntil(() => titles(el).length === 2);

    // Scope pills for 'octo' and 'g' appear and filter the list
    $(el, '.scope-pill[data-scope="octo"]')!.click();
    await el.updateComplete;
    expect(titles(el)).to.deep.equal(['Please review']);
    expect(settingsStore.getState().launchpadSelectedScopes).to.deep.equal(['octo']);

    // Clear restores all items
    $(el, '.scope-clear')!.click();
    await el.updateComplete;
    expect(titles(el)).to.deep.equal(['Please review', 'My broken one']);

    // Open repos only keeps only octo/app
    $(el, '[data-toggle="open-repos"]')!.click();
    await el.updateComplete;
    expect(titles(el)).to.deep.equal(['Please review']);
    expect(settingsStore.getState().launchpadOpenReposOnly).to.equal(true);

    // Direct reviews toggle persists and triggers a refresh
    const callsBefore = calls.filter((c) => c.command === 'get_github_launchpad').length;
    $(el, '[data-toggle="direct-reviews"]')!.click();
    await waitUntil(() => calls.filter((c) => c.command === 'get_github_launchpad').length > callsBefore);
    expect(settingsStore.getState().launchpadDirectReviewsOnly).to.equal(false);

    // Clean up store state
    settingsStore.getState().setLaunchpadSelectedScopes([]);
    settingsStore.getState().setLaunchpadOpenReposOnly(false);
    settingsStore.getState().setLaunchpadDirectReviewsOnly(true);
    repositoryStore.getState().reset();
  });

  it('filters authored PRs via the Authored card and instant search', async () => {
    unifiedProfileStore.getState().setAccounts([GITHUB]);
    handlers.get_github_launchpad = ready(
      { ...review, authoredByMe: false },
      {
        ...review,
        url: 'https://github.com/octo/app/pull/2',
        number: 2,
        title: 'Migrate worker installer',
        reviewRequested: false,
        authoredByMe: true,
      },
    );

    const el = await open();
    await waitUntil(() => titles(el).length === 2);

    $(el, '.filter[data-filter="mine"]')!.click();
    await el.updateComplete;
    expect(titles(el)).to.deep.equal(['Migrate worker installer']);

    $(el, '.filter[data-filter="all"]')!.click();
    await el.updateComplete;
    const input = $(el, '.search-input') as HTMLInputElement;
    input.value = 'worker';
    input.dispatchEvent(new Event('input'));
    await el.updateComplete;
    expect(titles(el)).to.deep.equal(['Migrate worker installer']);
  });

  it('renders chained PRs inside a connected stack group', async () => {
    unifiedProfileStore.getState().setAccounts([GITHUB]);
    handlers.get_github_launchpad = ready(
      {
        ...review,
        url: 'https://github.com/sefe/dorc/pull/900',
        repository: 'sefe/dorc',
        number: 900,
        title: 'S-008: MSI installer wiring',
        headRef: 'feat/423-s008',
        baseRef: 'feat/423-s006',
        updatedAt: '2026-01-03T00:00:00Z',
      },
      {
        ...review,
        url: 'https://github.com/sefe/dorc/pull/899',
        repository: 'sefe/dorc',
        number: 899,
        title: 'S-006: Move password reset',
        headRef: 'feat/423-s006',
        baseRef: 'main',
        updatedAt: '2026-01-02T00:00:00Z',
      },
    );

    const el = await open();
    await waitUntil(() => el.shadowRoot!.querySelectorAll('.stack-group').length === 1);
    const group = el.shadowRoot!.querySelector('.stack-group') as HTMLElement;
    expect(getComputedStyle(group).flexShrink).to.equal('0');
    expect(group.getBoundingClientRect().height).to.be.greaterThan(40);
    expect(text(el, '.stack-header')).to.include('Stack').and.include('sefe/dorc').and.include('2 PRs');
    expect(titles(el)).to.deep.equal(['S-006: Move password reset', 'S-008: MSI installer wiring']);
  });
});
