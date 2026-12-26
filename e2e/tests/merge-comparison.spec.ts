import { expect, test } from '@playwright/test';
import { setupOpenRepository } from '../fixtures/tauri-mock';
import { findCommand, startCommandCaptureWithMocks } from '../fixtures/test-helpers';
import { commit, oid } from '../../src/graph/__tests__/history-fixture';

test('a merge keeps its chosen parent and opened patch through every history transition', async ({
  page,
}) => {
  const merge = commit(4, 3, 1, 2);
  await setupOpenRepository(page, { commits: [merge, commit(3), commit(1), commit(2)] });
  const file = { path: 'readme.txt', status: 'modified', additions: 1, deletions: 0 };
  await startCommandCaptureWithMocks(page, {
    get_commit_files: [file],
    get_commit_file_diff: {
      ...file,
      hunks: [
        {
          header: '@@ -0,0 +1 @@',
          oldStart: 0,
          oldLines: 0,
          newStart: 1,
          newLines: 1,
          lines: [{ content: 'merge result', origin: 'addition', oldLineNo: null, newLineNo: 1 }],
        },
      ],
    },
  });
  const graph = page.locator('gn-graph-canvas');
  await expect
    .poll(() =>
      graph.evaluate(
        (el, sha) => (el as HTMLElement & { selectCommit(oid: string): boolean }).selectCommit(sha),
        merge.oid,
      ),
    )
    .toBe(true);

  const parent = page.getByRole('combobox', { name: 'Compare against' });
  await expect(parent).toHaveValue(oid(3));
  await parent.selectOption(oid(1));
  await page.locator('gn-commit-details .file-item').click();
  const patch = page.locator('gn-diff-view .line.code-addition');
  await expect(patch).toContainText('merge result');
  const args = { commitOid: merge.oid, parentOid: oid(1) };
  expect((await findCommand(page, 'get_commit_files')).at(-1)?.args).toMatchObject(args);
  expect((await findCommand(page, 'get_commit_file_diff')).at(-1)?.args).toMatchObject(args);
  const setPanel = (visible: boolean) =>
    page.locator('gn-app-shell').evaluate((el, value) => {
      (el as HTMLElement & { rightPanelVisible: boolean }).rightPanelVisible = value;
    }, visible);
  await setPanel(false);
  await expect(parent).toHaveCount(0);
  await setPanel(true);
  await expect(parent).toHaveValue(oid(1));

  // The diff covers the toolbar; use the same command as the palette.
  for (const mode of [
    'river',
    'classic',
    'atlas',
    'classic',
    'metro',
    'river',
    'atlas',
    'river',
    'metro',
    'atlas',
    'metro',
    'classic',
  ]) {
    await graph.evaluate(
      (el, name) =>
        (el as HTMLElement & { historyCommand(command: string): void }).historyCommand(name),
      mode,
    );
    await expect(graph).toHaveJSProperty('historyMode', mode);
    await expect(page.locator('gn-graph-canvas:focus-within')).toHaveCount(0);
    await expect(parent).toHaveValue(oid(1));
    await expect(patch).toContainText('merge result');
  }
  expect(await findCommand(page, 'get_commit_file_diff')).toHaveLength(1);

  await parent.selectOption(oid(2));
  await expect
    .poll(async () => (await findCommand(page, 'get_commit_file_diff')).at(-1)?.args)
    .toMatchObject({ ...args, parentOid: oid(2), filePath: file.path });
  await expect(patch).toContainText('merge result');
});
