import { test, expect } from '@playwright/test';
import { emptyRepository, setupOpenRepository, setupTauriMocks } from '../fixtures/tauri-mock';

test('settings is a reusable center-pane tab alongside a repository', async ({ page }) => {
  await setupOpenRepository(page);
  const toolbar = page.locator('gn-toolbar');
  const repository = toolbar.locator('.tab').first();
  await toolbar.getByRole('button', { name: 'Settings', exact: true }).click();

  const settings = page.locator('gn-settings-dialog');
  const settingsTab = toolbar.getByRole('tab', { name: /Settings/ });
  await expect(settings).toBeVisible();
  await expect(settingsTab).toHaveAttribute('aria-selected', 'true');
  await expect(page.locator('gn-modal gn-settings-dialog')).toHaveCount(0);
  await expect(page.locator('main.settings-pane')).toBeVisible();

  await repository.click();
  await expect(settings).toBeHidden();
  await expect(repository).toHaveAttribute('aria-selected', 'true');
  await settingsTab.click();
  await expect(settings).toBeVisible();
  await toolbar.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(settingsTab).toHaveCount(1);
  await settingsTab.getByRole('button', { name: 'Close Settings tab' }).click();
  await expect(settings).toHaveCount(0);
  await expect(repository).toHaveAttribute('aria-selected', 'true');
});

test('settings opens and closes without a repository', async ({ page }) => {
  await setupTauriMocks(page, emptyRepository());
  await page.goto('/');
  await expect(page.locator('gn-welcome')).toBeVisible();
  await page.locator('gn-toolbar').getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page.locator('main.settings-pane gn-settings-dialog')).toBeVisible();
  await page.locator('gn-settings-dialog').getByRole('button', { name: 'Done' }).click();
  await expect(page.locator('gn-welcome')).toBeVisible();
});

test('tab shortcuts switch between settings and the repository without closing settings', async ({ page }) => {
  await setupOpenRepository(page);
  const toolbar = page.locator('gn-toolbar');
  await toolbar.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.locator('gn-settings-dialog');
  await expect(settings).toBeVisible();
  await page.keyboard.press('Control+Tab');
  await expect(settings).toBeHidden();
  await page.keyboard.press('Control+Tab');
  await expect(settings).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(settings).toHaveCount(0);
});

test('settings controls have accessible names', async ({ page }) => {
  await setupOpenRepository(page);
  await page.locator('gn-toolbar').getByRole('button', { name: 'Settings', exact: true }).click();
  const unnamed = await page.locator('gn-settings-dialog').evaluate((host) => {
    const root = host.shadowRoot!;
    return Array.from(root.querySelectorAll('input, select'))
      .filter((element) => !element.hasAttribute('aria-label') &&
        !element.hasAttribute('aria-labelledby') && !element.closest('label'))
      .map((element) => element.outerHTML);
  });
  expect(unnamed).toEqual([]);
});

