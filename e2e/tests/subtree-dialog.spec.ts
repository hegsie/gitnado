import { expect, test } from '@playwright/test';
import { setupOpenRepository } from '../fixtures/tauri-mock';
import {
  findCommand,
  injectCommandError,
  openViaCommandPalette,
  startCommandCaptureWithMocks,
  waitForCommand,
} from '../fixtures/test-helpers';

test.beforeEach(async ({ page }) => {
  await setupOpenRepository(page);
});

test('splits a subtree from the command palette', async ({ page }) => {
  await startCommandCaptureWithMocks(page, { split_subtree: 'abc123' });
  await openViaCommandPalette(page, 'subtree');
  const dialog = page.locator('gn-subtree-dialog');
  await expect(dialog.getByText('Manage Subtrees')).toBeVisible();
  await dialog.locator('[name="operation"]').selectOption('split');
  await expect(dialog.locator('[name="remote"]')).toHaveCount(0);
  await dialog.locator('[name="prefix"]').fill('vendor/library');
  await dialog.getByRole('button', { name: 'Run' }).click();
  await waitForCommand(page, 'split_subtree');
  await expect(dialog.getByRole('status')).toContainText('abc123');
  expect((await findCommand(page, 'split_subtree'))[0].args).toMatchObject({
    prefix: 'vendor/library',
  });
});

test('pins the remote destination for an add', async ({ page }) => {
  await startCommandCaptureWithMocks(page, {
    get_subtree_remote_url: '/remote/repo',
    add_subtree: null,
  });
  await openViaCommandPalette(page, 'subtree');
  const dialog = page.locator('gn-subtree-dialog');
  await dialog.locator('[name="prefix"]').fill('vendor/library');
  await dialog.getByRole('button', { name: 'Run' }).click();
  await waitForCommand(page, 'add_subtree');
  await expect(dialog.getByRole('status')).toContainText('completed');
  expect((await findCommand(page, 'add_subtree'))[0].args).toMatchObject({
    prefix: 'vendor/library',
    remote: 'origin',
    branch: 'main',
    expectedUrl: '/remote/repo',
  });
});

test('shows a transfer refusal', async ({ page }) => {
  await startCommandCaptureWithMocks(page, { get_subtree_remote_url: '/remote/repo' });
  await injectCommandError(page, 'add_subtree', 'Subtree HTTP transfers are unavailable');
  await openViaCommandPalette(page, 'subtree');
  const dialog = page.locator('gn-subtree-dialog');
  await dialog.locator('[name="prefix"]').fill('vendor/library');
  await dialog.getByRole('button', { name: 'Run' }).click();
  await expect(dialog.getByRole('alert')).toContainText('Subtree HTTP transfers are unavailable');
});
