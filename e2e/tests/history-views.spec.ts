import { test, expect } from '@playwright/test';
import { setupOpenRepository } from '../fixtures/tauri-mock';
import { getCapturedCommands, startCommandCaptureWithMocks } from '../fixtures/test-helpers';
import { nestedHistory, oid } from '../../src/graph/__tests__/history-fixture';

const history = nestedHistory();
const audit = 'src-tauri/.cargo/audit.toml';

test('typed toolbar searches publish one filter that survives mode changes', async ({ page }) => {
  await setupOpenRepository(page, { commits: history });
  await startCommandCaptureWithMocks(page, { search_commits: [history[2]] });
  await page.locator('button[title*="Search commits"]').click();
  const input = page.getByRole('textbox', { name: 'Search commits', exact: true });
  await input.fill('Same change');
  const graph = page.locator('gn-graph-canvas');
  await expect
    .poll(
      async () =>
        (await getCapturedCommands(page)).filter((c) => c.command === 'search_commits').length,
    )
    .toBe(1);
  await graph.evaluate((el) =>
    (el as HTMLElement & { historyCommand(mode: string): void }).historyCommand('metro'),
  );
  await expect(input).toHaveValue('Same change');
  await expect(graph).toHaveJSProperty('searchFilter', {
    query: 'Same change',
    author: '',
    branch: '',
    dateFrom: '',
    dateTo: '',
    filePath: '',
    searchMode: 'keyword',
  });
  await expect(graph.locator('gn-history-map option').filter({ hasText: '★' })).toHaveCount(1);
});

test('follow one object from Atlas to Metro to River to Classic without another history load', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1680, height: 940 });
  const errors: string[] = [];
  page.on('pageerror', (error) => errors.push(error.message));
  await setupOpenRepository(page, { commits: history });
  await startCommandCaptureWithMocks(page, {
    get_refs_by_commit: {
      [oid(22)]: [
        { name: 'refs/heads/trunk', shorthand: 'trunk', isHead: true, refType: 'localBranch' },
      ],
    },
    get_history_insights: history.map((c) => ({
      oid: c.oid,
      paths: [c.oid === oid(20) ? audit : 'src/index.ts'],
      patchId: null,
      truncated: false,
    })),
    get_commit_files: [{ path: audit, status: 'added', additions: 5, deletions: 0 }],
    get_commit_total: history.length,
  });
  const graph = page.locator('gn-graph-canvas');
  await graph.evaluate((el) => (el as HTMLElement & { refresh(): void }).refresh());
  await expect
    .poll(() => graph.evaluate((el) => (el as HTMLElement & { getHeadOid(): string }).getHeadOid()))
    .toBe(oid(22));
  const initial = (await getCapturedCommands(page)).length;
  await graph.getByRole('radio', { name: 'Atlas' }).click();
  const map = graph.locator('gn-history-map');
  await map.getByRole('button', { name: 'Folders' }).click();
  await map.getByRole('combobox', { name: 'Region' }).selectOption(':src-tauri/');
  await map.getByRole('combobox', { name: 'Commits' }).selectOption(oid(20));
  await map.getByText('Why here?', { exact: false }).click();
  await map.getByRole('button', { name: `Highlight path: ${audit}` }).click();
  await map.getByRole('button', { name: 'Trace to target' }).click();
  await expect(graph).toHaveJSProperty('historyMode', 'metro');
  await expect(map.locator('.route button')).toHaveCount(3);
  expect(
    await map
      .locator('.route button')
      .evaluateAll((buttons) => buttons.map((b) => b.getAttribute('title')!.split(' ')[0])),
  ).toEqual([20, 21, 22].map(oid));
  await graph.getByRole('radio', { name: 'River' }).click();
  await map.getByRole('button', { name: 'Overview' }).click();
  await graph.getByRole('radio', { name: 'Classic' }).click();
  await expect(graph.locator('[role=option][aria-selected=true]')).toContainText('Same change');
  await expect(page.locator('gn-commit-details .file-item')).toContainText('audit.toml');
  const commands = (await getCapturedCommands(page)).slice(initial);
  expect(
    commands.filter(({ command }) =>
      /^(get_commit_history|checkout|stage_|unstage_|reset|fetch)/.test(command),
    ),
  ).toEqual([]);
  expect(errors).toEqual([]);
});

test('compact switcher and keyboard keep the active renderer focused at high scaling', async ({
  page,
}) => {
  await page.setViewportSize({ width: 980, height: 650 });
  await page.emulateMedia({ forcedColors: 'active', reducedMotion: 'reduce' });
  await setupOpenRepository(page, { commits: history });
  const graph = page.locator('gn-graph-canvas');
  const picker = graph.getByRole('combobox', { name: 'History view' });
  await expect(picker).toBeVisible();
  await picker.focus();
  await picker.press('ArrowDown');
  await expect(graph).toHaveJSProperty('historyMode', 'river');
  const drawing = graph.locator('canvas[role=img]');
  await expect(drawing).toBeFocused();
  await drawing.press('ArrowDown');
  await drawing.press('Alt+ArrowRight');
  await drawing.press('+');
  await drawing.press('4');
  await expect(graph).toHaveJSProperty('historyMode', 'metro');
  await expect(drawing).toBeFocused();
  await setupOpenRepository(page, { commits: history });
  await expect(graph).toHaveJSProperty('historyMode', 'metro');
});
