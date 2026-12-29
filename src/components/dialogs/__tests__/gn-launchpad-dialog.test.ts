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
    expect(text(el, '[data-filter="reviews"]')).to.equal('Review requests (1)');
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

  it('renders inline as a center-pane view without a modal and closes from its header button', async () => {
    const el = await open();
    await waitUntil(() => titles(el).length === 2);
    expect($(el, 'gn-modal')).to.equal(null);
    setTimeout(() => $(el, '.close-btn')!.click());
    await oneEvent(el, 'close');
    expect(el.open).to.equal(false);
  });
});
