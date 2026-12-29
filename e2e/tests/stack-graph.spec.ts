import { test, expect, type Page } from '@playwright/test';
import { setupOpenRepository } from '../fixtures/tauri-mock';
import {
  startCommandCaptureWithMocks,
  findCommand,
  autoConfirmDialogs,
} from '../fixtures/test-helpers';

/**
 * A declared stack in the history views: one lane, one bar to move along it,
 * and a selection that the graph and the branch list agree on.
 */

const branch = (name: string, targetOid: string, isHead = false) => ({
  name, shorthand: name, isHead, isRemote: false, upstream: null, targetOid, isStale: false,
});
const commit = (oid: string, parentIds: string[], minute: number) => {
  const timestamp = 1_700_000_000 + minute * 60;
  const who = { name: 'Sam', email: 'sam@example.com', timestamp };
  return { oid, shortId: oid.slice(0, 7), message: oid, summary: oid, body: '', author: who, committer: who, parentIds, timestamp };
};
const ref = (name: string, isHead = false) => ({
  name: `refs/heads/${name}`, shorthand: name, refType: 'localBranch', isHead,
});
const entry = (name: string, parent: string, depth: number, behind: number, isHead = false) => ({
  name, parent, depth, ahead: 2, behind, isHead, parentMissing: false,
});

/** main moved on (m3) after feat-a branched off m1. */
const MOVED = {
  get_commit_history: [
    commit('main-3', ['main-2'], 60), commit('b-2', ['b-1'], 50), commit('loose-1', ['main-2'], 45),
    commit('b-1', ['a-2'], 40), commit('main-2', ['main-1'], 35), commit('a-2', ['a-1'], 30),
    commit('a-1', ['main-1'], 20), commit('main-1', [], 10),
  ],
  get_refs_by_commit: {
    'main-3': [ref('main', true)], 'a-2': [ref('feat-a')], 'b-2': [ref('feat-b')], 'loose-1': [ref('loose')],
  },
  get_stacks: [{ base: 'main', branches: [entry('feat-a', 'main', 1, 2), entry('feat-b', 'feat-a', 2, 0)] }],
};

/** The same stack after a restack: every commit rewritten on top of main-3. */
const RESTACKED = {
  get_commit_history: [
    commit('b-2x', ['b-1x'], 90), commit('b-1x', ['a-2x'], 85), commit('a-2x', ['a-1x'], 80),
    commit('a-1x', ['main-3'], 75), commit('main-3', ['main-2'], 60), commit('loose-1', ['main-2'], 45),
    commit('main-2', ['main-1'], 35), commit('main-1', [], 10),
  ],
  get_refs_by_commit: {
    'main-3': [ref('main', true)], 'a-2x': [ref('feat-a')], 'b-2x': [ref('feat-b')], 'loose-1': [ref('loose')],
  },
  get_stacks: [{ base: 'main', branches: [entry('feat-a', 'main', 1, 0), entry('feat-b', 'feat-a', 2, 0)] }],
};
const PLAN = {
  base: 'main', canApply: true, hasChanges: true,
  steps: ['feat-a', 'feat-b'].map((name, i) => ({
    branch: name, onto: i ? 'feat-a' : 'main', status: 'restacked', commits: 2, conflictFiles: [], conflictCommit: null,
  })),
};

const refresh = (page: Page) =>
  page.evaluate(() => window.dispatchEvent(new CustomEvent('repository-refresh')));

const lastCheckout = async (page: Page) =>
  JSON.stringify((await findCommand(page, 'checkout_with_autostash')).at(-1)?.args ?? null);

const graph = (page: Page) => page.locator('gn-graph-canvas').evaluate((el) => {
  const { layout, selectedNode } = el as unknown as {
    layout: { nodes: Map<string, { lane: number }> };
    selectedNode: { oid: string } | null;
  };
  return {
    selected: selectedNode?.oid ?? null,
    lanes: Object.fromEntries([...layout.nodes].map(([oid, n]) => [oid, n.lane])) as Record<string, number>,
  };
});

test.describe('Stack lane in the graph', () => {
  const step = (page: Page, name: string) => page.locator(`gn-graph-canvas .stack-step[data-branch="${name}"]`);
  const row = (page: Page, name: string) => page.locator(`gn-branch-list .stack-branch[data-branch="${name}"]`);

  test.beforeEach(async ({ page }) => {
    await setupOpenRepository(page, {
      branches: [
        branch('main', 'main-3', true), branch('feat-a', 'a-2'), branch('feat-b', 'b-2'), branch('loose', 'loose-1'),
      ],
    });
    await startCommandCaptureWithMocks(page, { ...MOVED, preview_restack: PLAN, restack: PLAN });
    await autoConfirmDialogs(page);
    await refresh(page);
    await expect(step(page, 'feat-b')).toBeVisible();
  });

  test('keeps the stack in one lane, apart from the base and other branches', async ({ page }) => {
    const { lanes } = await graph(page);
    const stack = new Set(['b-2', 'b-1', 'a-2', 'a-1'].map((oid) => lanes[oid]));
    expect(stack.size).toBe(1);
    expect(stack.has(lanes['main-3'])).toBe(false);
    expect(stack.has(lanes['loose-1'])).toBe(false);
    await expect(step(page, 'feat-a')).toContainText('needs restack');
  });

  test('selection, stack bar and branch list agree in every history view', async ({ page }) => {
    await step(page, 'feat-a').click();
    for (const mode of ['River', 'Atlas', 'Metro', 'Classic']) {
      await page.locator('gn-graph-canvas .view-compact').selectOption(mode.toLowerCase());
      await expect(step(page, 'feat-a')).toHaveAttribute('aria-current', 'true');
      await expect(row(page, 'feat-a')).toHaveAttribute('aria-current', 'true');
      expect((await graph(page)).selected).toBe('a-2');
    }
    // And the other way round: from the branch list to the graph
    await row(page, 'feat-b').click();
    await expect(step(page, 'feat-b')).toHaveAttribute('aria-current', 'true');
    await expect(row(page, 'feat-a')).toHaveAttribute('aria-current', 'false');
    expect((await graph(page)).selected).toBe('b-2');
  });

  test('restacks after the base moved, then navigates up and down the new commits', async ({ page }) => {
    await startCommandCaptureWithMocks(page, { ...RESTACKED, preview_restack: PLAN, restack: PLAN });
    await page.locator('gn-branch-list .restack-btn', { hasText: 'Restack' }).click();
    await expect(step(page, 'feat-a')).not.toContainText('needs restack');

    // Moving up checks out feat-a and takes the selection to its new tip
    await page.locator('gn-graph-canvas .stack-up').click();
    await expect.poll(() => lastCheckout(page)).toContain('feat-a');
    await expect(step(page, 'feat-a')).toHaveAttribute('aria-current', 'true');
    await expect(row(page, 'feat-a')).toHaveAttribute('aria-current', 'true');
    expect((await graph(page)).selected).toBe('a-2x');

    await page.locator('gn-graph-canvas .stack-down').click();
    await expect.poll(() => lastCheckout(page)).toContain('main');
    await expect.poll(async () => (await graph(page)).selected).toBe('main-3');
    await expect(row(page, 'feat-a')).toHaveAttribute('aria-current', 'false');
  });

  test('a failed checkout is reported and leaves the selection alone', async ({ page }) => {
    await step(page, 'feat-b').click();
    await startCommandCaptureWithMocks(page, {
      ...MOVED,
      checkout_with_autostash: { success: false, stashed: false, stashApplied: false, stashConflict: false, message: 'local changes would be overwritten' },
    });
    await page.locator('gn-graph-canvas .stack-up').click();
    await expect(page.locator('.toast', { hasText: 'local changes would be overwritten' })).toBeVisible();
    expect((await graph(page)).selected).toBe('b-2');
  });
});
