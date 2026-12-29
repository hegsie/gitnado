import { test, expect } from '@playwright/test';
import { setupOpenRepository } from '../fixtures/tauri-mock';
import {
  getCapturedCommands,
  injectCommandError,
  openViaCommandPalette,
  startCommandCaptureWithMocks,
} from '../fixtures/test-helpers';

/**
 * E2E tests for the operation timeline (roadmap 4.6, issue #797).
 */

const now = Math.floor(Date.now() / 1000);
const undoEntry = {
  id: 'HEAD@2',
  source: 'undo',
  title: 'Reset: moving to HEAD~1',
  timestamp: now - 300,
  author: 'Test User',
  refName: 'HEAD',
  worktree: 'repo',
  sessionId: null,
  oid: 'b'.repeat(40),
  baseOid: 'a'.repeat(40),
};
const lines = [
  { content: 'before\n', origin: 'deletion', oldLineNo: 1, newLineNo: null },
  { content: 'after\n', origin: 'addition', oldLineNo: null, newLineNo: 1 },
];
const file = { path: 'src/main.ts', oldPath: null, status: 'modified', additions: 1, deletions: 1 };
const mocks = {
  // The mock answers every source alike, so the entry shows up once per source
  get_timeline_page: { entries: [undoEntry], hasMore: false, warning: null },
  get_timeline_preview: { files: [file], totalFiles: 1, unavailable: null },
  get_timeline_file_diff: {
    ...file,
    isBinary: false,
    isImage: false,
    imageType: null,
    hunks: [{ header: '@@ -1 +1 @@', oldStart: 1, oldLines: 1, newStart: 1, newLines: 1, lines }],
  },
};
const dialog = (page: import('@playwright/test').Page) => page.locator('gn-timeline-dialog');

test.describe('Operation timeline', () => {
  test.beforeEach(async ({ page }) => {
    await setupOpenRepository(page);
  });

  test('previews what an entry changed without running anything else', async ({ page }) => {
    await startCommandCaptureWithMocks(page, mocks);
    await openViaCommandPalette(page, 'Operation Timeline');

    const entry = dialog(page).locator('.entry-btn').first();
    await expect(entry).toContainText('Reset: moving to HEAD~1');
    await expect(entry).toContainText('HEAD');
    await entry.click();
    await dialog(page).getByRole('button', { name: /src\/main\.ts/ }).click();
    await expect(dialog(page).locator('.line.deletion')).toHaveText('-before');
    await expect(dialog(page).locator('.line.addition')).toHaveText('+after');
    // Looking is all there is to do here
    await expect(dialog(page).getByRole('button', { name: /restore|reset to|undo this/i })).toHaveCount(0);
    const invoked = (await getCapturedCommands(page)).map((c) => c.command);
    expect(invoked).toContain('get_timeline_page');
    expect(invoked).toContain('get_timeline_preview');
    expect(invoked).toContain('get_timeline_file_diff');
    const mutating = invoked.filter(
      (cmd) => /^(reset|checkout|restore|revert|stash_apply|stash_pop|stash_drop|undo|redo|commit|rebase|merge|cherry_pick)/i.test(cmd),
    );
    expect(mutating).toEqual([]);

    await page.keyboard.press('Escape');
    await expect(dialog(page).locator('.entry-btn')).toHaveCount(0);
  });

  test('explains an entry without a diff', async ({ page }) => {
    await startCommandCaptureWithMocks(page, {
      ...mocks,
      get_timeline_preview: {
        files: [],
        totalFiles: 0,
        unavailable: 'Commit aaaaaaa is no longer in this repository.',
      },
    });
    await openViaCommandPalette(page, 'Operation Timeline');
    await dialog(page).locator('.entry-btn').first().click();
    await expect(dialog(page).locator('.unavailable')).toContainText('no longer in this repository');
  });

  test('reports sources that cannot be read', async ({ page }) => {
    await injectCommandError(page, 'get_timeline_page', 'could not read refs');
    await openViaCommandPalette(page, 'Operation Timeline');
    await expect(dialog(page).locator('.problem').first()).toContainText('could not read refs');
  });
});
