import { expect, test } from '@playwright/test';
import { defaultMockData, setupOpenRepository } from '../fixtures/tauri-mock';
import { startCommandCaptureWithMocks } from '../fixtures/test-helpers';

test('offers history actions only for shallow repositories', async ({ page }) => {
  const repository = { ...defaultMockData.repository, isShallow: true };
  await setupOpenRepository(page, { repository });
  await startCommandCaptureWithMocks(page, {
    get_history_fetch_target: defaultMockData.remotes[0],
    deepen_repository_with_progress: null,
    unshallow_repository_with_progress: null,
  });

  const banner = page.locator('gn-shallow-history');
  await expect(banner).toBeVisible();
  await banner.locator('input').fill('12');
  await banner.getByRole('button', { name: 'Deepen' }).click();
  await expect.poll(async () => page.evaluate(() => {
    const calls = (window as unknown as {
      __INVOKED_COMMANDS__: { command: string; args: Record<string, unknown> }[];
    }).__INVOKED_COMMANDS__;
    return calls.find((call) => call.command === 'deepen_repository_with_progress')?.args;
  })).toMatchObject({ path: '/tmp/test-repo', depth: 12 });
  await expect(page.getByText('Fetched additional history')).toBeVisible();

  await banner.getByRole('button', { name: 'Fetch full history' }).click();
  await expect.poll(async () => page.evaluate(() => {
    const calls = (window as unknown as {
      __INVOKED_COMMANDS__: { command: string; args: Record<string, unknown> }[];
    }).__INVOKED_COMMANDS__;
    return calls.some((call) => call.command === 'unshallow_repository_with_progress');
  })).toBe(true);
});

test('does not show shallow actions for a full repository', async ({ page }) => {
  await setupOpenRepository(page);
  await expect(page.locator('gn-shallow-history')).toHaveCount(0);
});
