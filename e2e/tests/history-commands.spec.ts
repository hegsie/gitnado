import { expect, test } from '@playwright/test';
import { setupOpenRepository } from '../fixtures/tauri-mock';
import {
  emitBackendEvent,
  getCapturedCommands,
  startCommandCapture,
} from '../fixtures/test-helpers';

test('history menu, palette and shortcuts navigate the same view without changing Git', async ({
  page,
}) => {
  await setupOpenRepository(page);
  const graph = page.locator('gn-graph-canvas');
  await expect(graph).toHaveJSProperty('historyMode', 'classic');
  await startCommandCapture(page);
  await emitBackendEvent(page, 'app-menu-action', 'history-river');
  await expect(graph).toHaveJSProperty('historyMode', 'river');

  await page.keyboard.press('Control+p');
  const palette = page.locator('gn-command-palette[open]');
  const input = palette.locator('input');
  await expect(input).toBeFocused();
  await expect(palette.getByText('History view: River (current)')).toBeVisible();
  await input.pressSequentially('3');
  await expect(graph).toHaveJSProperty('historyMode', 'river');
  await input.fill('History view: Atlas');
  await input.press('Enter');
  await expect(palette).not.toBeVisible();
  await expect(graph).toHaveJSProperty('historyMode', 'atlas');
  await expect(page.locator('gn-graph-canvas:focus-within')).toBeVisible();

  for (const [key, mode] of [
    ['n', 'metro'],
    [',', 'atlas'],
    ['.', 'metro'],
    ['p', 'atlas'],
    ['0', 'classic'],
  ]) {
    await page.keyboard.press(key);
    await expect(graph).toHaveJSProperty('historyMode', mode);
  }
  const commands = await getCapturedCommands(page);
  expect(
    commands.filter(({ command }) => /^(checkout|stage_|unstage_|reset|fetch)/.test(command)),
  ).toEqual([]);
});
