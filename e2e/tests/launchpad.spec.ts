import { test, expect, type Page } from '@playwright/test';
import {
  initializeUnifiedProfileStore,
  setupTauriMocks,
  type MockIntegrationAccount,
} from '../fixtures/tauri-mock';
import {
  findCommand,
  injectCommandError,
  openViaCommandPalette,
  startCommandCaptureWithMocks,
  waitForCommand,
} from '../fixtures/test-helpers';

/**
 * E2E tests for the Launchpad inbox (roadmap 4.5, issue #793). No repository
 * is opened: the inbox is about accounts.
 */

const account = (
  id: string,
  name: string,
  config: MockIntegrationAccount['config'],
): MockIntegrationAccount => ({
  id, name, integrationType: config.type as MockIntegrationAccount['integrationType'], config,
  color: null, cachedUser: null, urlPatterns: [], isDefault: true,
});
// One per provider: the keyring mock answers for every key, so a provider without
// an account would show up through its token from before accounts existed.
const ACCOUNTS = [
  account('gh', 'Work', { type: 'github' }),
  account('gl', 'Home', { type: 'gitlab', instanceUrl: 'https://gitlab.com' }),
  account('bb', 'Team', { type: 'bitbucket', workspace: 'team' }),
  account('az', 'Corp', { type: 'azure-devops', organization: 'corp' }),
];
const PROFILE = {
  id: 'p1', name: 'Default', gitName: 'Ada', gitEmail: 'ada@example.com', signingKey: null,
  urlPatterns: [], isDefault: true, color: '#3b82f6', defaultAccounts: {},
};
const REVIEW_URL = 'https://github.com/octo/app/pull/7';
const CHECK_URL = 'https://gitlab.com/group/lib/-/pipelines/90';
const MOCKS = {
  get_keyring_token: 'token',
  'plugin:shell|open': null,
  get_bitbucket_launchpad: { items: [], warnings: [] },
  get_ado_launchpad: { items: [], warnings: [] },
  get_github_launchpad: {
    items: [{
      url: REVIEW_URL, repository: 'octo/app', number: 7, title: 'Add retry to uploads',
      author: 'ada', draft: false, updatedAt: '2026-01-02T00:00:00Z', reviewRequested: true,
      failingChecks: [],
    }],
    warnings: [],
  },
  get_gitlab_launchpad: {
    items: [{
      url: 'https://gitlab.com/group/lib/-/merge_requests/3', repository: 'group/lib', number: 3,
      title: 'Bump the parser', author: 'me', draft: true, updatedAt: '2026-01-01T00:00:00Z',
      reviewRequested: false, failingChecks: [{ name: 'Pipeline #90', url: CHECK_URL }],
    }],
    warnings: [],
  },
};

const dialog = (page: Page) => page.locator('gn-launchpad-dialog');
const item = (page: Page, title: string) => dialog(page).locator('.item', { hasText: title });

async function start(page: Page, accounts = ACCOUNTS): Promise<void> {
  await setupTauriMocks(page);
  await page.goto('/');
  await page.waitForLoadState('domcontentloaded');
  await initializeUnifiedProfileStore(page, { profiles: [PROFILE], accounts });
  await startCommandCaptureWithMocks(page, MOCKS);
}

test.describe('Launchpad', () => {
  test('goes from the inbox to a review and to a failing check', async ({ page }) => {
    await start(page);
    await openViaCommandPalette(page, 'Launchpad');

    await expect(dialog(page).locator('.item')).toHaveCount(2);
    await expect(item(page, 'Add retry')).toContainText('GitHub');
    await expect(item(page, 'Add retry')).toContainText('octo/app #7');
    await expect(item(page, 'Add retry')).toContainText('via Work');

    await item(page, 'Add retry').getByRole('button', { name: /Open review/ }).click();
    await waitForCommand(page, 'plugin:shell|open');
    await item(page, 'Bump the parser').getByRole('button', { name: /Pipeline #90/ }).click();
    await expect
      .poll(async () =>
        (await findCommand(page, 'plugin:shell|open')).map((c) => (c.args as { path: string }).path),
      )
      .toEqual([REVIEW_URL, CHECK_URL]);
  });

  test('an account that fails does not hide the others', async ({ page }) => {
    await start(page);
    await injectCommandError(page, 'get_gitlab_launchpad', 'GitLab rate limit exceeded');
    await openViaCommandPalette(page, 'Launchpad');
    await expect(item(page, 'Add retry')).toBeVisible();
    await expect(dialog(page).locator('.notice')).toContainText('GitLab rate limit exceeded');
  });

  test('without accounts it leads to connecting one', async ({ page }) => {
    await setupTauriMocks(page);
    await page.goto('/');
    await page.waitForLoadState('domcontentloaded');
    await openViaCommandPalette(page, 'Launchpad');
    await dialog(page).getByRole('button', { name: 'Connect Account' }).click();
    await expect(page.locator('gn-profile-manager-dialog')).toHaveAttribute('open', '');
    await expect(dialog(page).locator('.content')).toHaveCount(0);
  });
});
