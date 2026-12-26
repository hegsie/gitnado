/**
 * Unit tests for gn-file-history component.
 *
 * Verifies:
 *   - diff and blame actions use the path the file had AT THAT COMMIT, which
 *     differs from the file's current path for entries older than a rename.
 *   - the historical path is surfaced on those rows.
 *   - a failed history load shows an error and lists nothing.
 *   - clipboard copy failures show an error toast instead of failing silently.
 */

// ── Tauri mock (must be set before any imports) ────────────────────────────
type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;

let cbId = 0;
let mockInvoke: MockInvoke = () => Promise.resolve(null);

/** Every invoke made during a test, so a restore can be asserted end to end. */
const invokeHistory: Array<{ command: string; args?: unknown }> = [];
/** Button label the mocked confirm resolves with. 'Ok' means accepted. */
let confirmAnswer = 'Ok';

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: unknown) => {
    invokeHistory.push({ command, args });
    // plugin-dialog 2.x routes confirm() through `message` and reads true only
    // from the OK button label.
    if (command === 'plugin:dialog|message') return Promise.resolve(confirmAnswer);
    return mockInvoke(command, args);
  },
  transformCallback: () => cbId++,
};

// ── Imports (after Tauri mock) ─────────────────────────────────────────────
import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import { uiStore } from '../../../stores/ui.store.ts';
import type { Commit, FileHistoryEntry } from '../../../types/git.types.ts';
import type { GnFileHistory } from '../gn-file-history.ts';
import '../gn-file-history.ts';
import { resetRefOpLocks } from '../../../utils/ref-lock.ts';

const REPO_PATH = '/test/repo';
const CURRENT_PATH = 'src/main.ts';
const OLD_PATH = 'src/old-main.ts';

const now = Math.floor(Date.now() / 1000);

function commit(oid: string, shortId: string, summary: string): Commit {
  return {
    oid,
    shortId,
    summary,
    message: summary,
    body: null,
    timestamp: now,
    author: { name: 'Test User', email: 'test@example.com', timestamp: now },
    committer: { name: 'Test User', email: 'test@example.com', timestamp: now },
    parentIds: [],
  };
}

/** Entry from after the rename — its path is the file's current path. */
const postRename: FileHistoryEntry = {
  commit: commit('aaa111', 'aaa111a', 'Edit after rename'),
  pathAtCommit: CURRENT_PATH,
};

/** Entry from before the rename — the file lived under a different name. */
const preRename: FileHistoryEntry = {
  commit: commit('bbb222', 'bbb222b', 'Add original'),
  pathAtCommit: OLD_PATH,
};

async function renderHistory(): Promise<GnFileHistory> {
  const el = await fixture<GnFileHistory>(
    html`<gn-file-history
      .repositoryPath=${REPO_PATH}
      .filePath=${CURRENT_PATH}
    ></gn-file-history>`
  );
  await waitUntil(
    () => el.shadowRoot!.querySelectorAll('.commit-item').length === 2,
    'file history entries never rendered'
  );
  return el;
}

describe('gn-file-history', () => {
  beforeEach(() => {
    uiStore.setState({ toasts: [] });
    invokeHistory.length = 0;
    confirmAnswer = 'Ok';
    resetRefOpLocks();
    mockInvoke = async (command: string) => {
      if (command === 'get_file_history') return [postRename, preRename];
      return null;
    };
  });

  afterEach(() => {
    resetRefOpLocks();
  });

  describe('view-diff event', () => {
    it('dispatches view-diff with the path the file had at that commit', async () => {
      const el = await renderHistory();

      let received: { commitOid: string; filePath: string } | null = null;
      el.addEventListener('view-diff', (e) => {
        received = (e as CustomEvent).detail;
      });

      const buttons = el.shadowRoot!.querySelectorAll<HTMLButtonElement>('.view-diff-btn');
      buttons[1].click();

      expect(received).to.not.be.null;
      expect(received!.commitOid).to.equal(preRename.commit.oid);
      expect(received!.filePath).to.equal(OLD_PATH);
    });

    it('uses the current path for an entry that was not renamed', async () => {
      const el = await renderHistory();

      let received: { commitOid: string; filePath: string } | null = null;
      el.addEventListener('view-diff', (e) => {
        received = (e as CustomEvent).detail;
      });

      const buttons = el.shadowRoot!.querySelectorAll<HTMLButtonElement>('.view-diff-btn');
      buttons[0].click();

      expect(received).to.not.be.null;
      expect(received!.filePath).to.equal(CURRENT_PATH);
    });
  });

  describe('show-blame event', () => {
    it('dispatches show-blame with the path the file had at that commit', async () => {
      const el = await renderHistory();

      let received: { filePath: string; commitOid: string } | null = null;
      el.addEventListener('show-blame', (e) => {
        received = (e as CustomEvent).detail;
      });

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).contextMenu = { visible: true, x: 0, y: 0, entry: preRename };
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).handleContextViewBlame();

      expect(received).to.not.be.null;
      expect(received!.filePath).to.equal(OLD_PATH);
      expect(received!.commitOid).to.equal(preRename.commit.oid);
    });

    it('uses the current path when the file was not renamed', async () => {
      const el = await renderHistory();

      let received: { filePath: string; commitOid: string } | null = null;
      el.addEventListener('show-blame', (e) => {
        received = (e as CustomEvent).detail;
      });

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).contextMenu = { visible: true, x: 0, y: 0, entry: postRename };
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).handleContextViewBlame();

      expect(received).to.not.be.null;
      expect(received!.filePath).to.equal(CURRENT_PATH);
      expect(received!.commitOid).to.equal(postRename.commit.oid);
    });
  });

  describe('historical path display', () => {
    it('shows the historical path only on entries whose path differs', async () => {
      const el = await renderHistory();

      const items = el.shadowRoot!.querySelectorAll('.commit-item');
      expect(items[0].querySelector('.commit-path')).to.be.null;

      const historical = items[1].querySelector('.commit-path');
      expect(historical).to.not.be.null;
      expect(historical!.textContent!.trim()).to.equal(OLD_PATH);
    });
  });

  describe('error handling', () => {
    it('shows the error message and no entries when history fails', async () => {
      mockInvoke = async (command: string) => {
        if (command === 'get_file_history') throw new Error('boom');
        return null;
      };

      const el = await fixture<GnFileHistory>(
        html`<gn-file-history
          .repositoryPath=${REPO_PATH}
          .filePath=${CURRENT_PATH}
        ></gn-file-history>`
      );
      await waitUntil(
        () => el.shadowRoot!.querySelector('.error') !== null,
        'error state never rendered'
      );

      expect(el.shadowRoot!.querySelectorAll('.commit-item').length).to.equal(0);
      expect(el.shadowRoot!.querySelector('.error')!.textContent).to.contain('boom');
    });
  });

  describe('clipboard error feedback', () => {
    it('shows an error toast when copying a hash fails', async () => {
      const el = await renderHistory();

      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText: () => Promise.reject(new Error('denied')) },
      });

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).contextMenu = { visible: true, x: 0, y: 0, entry: postRename };
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      await (el as any).handleContextCopyHash();

      const toasts = uiStore.getState().toasts;
      expect(toasts.some((t) => t.type === 'error' && /copy hash/i.test(t.message))).to.be.true;
    });

    it('shows a success toast when copying a hash succeeds', async () => {
      const el = await renderHistory();

      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText: () => Promise.resolve() },
      });

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).contextMenu = { visible: true, x: 0, y: 0, entry: postRename };
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      await (el as any).handleContextCopyHash();

      const toasts = uiStore.getState().toasts;
      expect(
        toasts.some((t) => t.type === 'success' && t.message.includes(postRename.commit.shortId))
      ).to.be.true;
    });

    it('clears entries and selectedCommit when filePath is cleared', async () => {
      const el = await renderHistory();
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).selectedCommit = postRename.commit.oid;

      el.filePath = '';
      await el.updateComplete;

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).entries).to.deep.equal([]);
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).selectedCommit).to.be.null;
    });
  });
  describe('restore this version', () => {
    const RESTORE_LABEL = /restore this version/i;

    async function openMenu(el: GnFileHistory, rowIndex = 0): Promise<HTMLButtonElement[]> {
      const rows = el.shadowRoot!.querySelectorAll('.commit-item');
      expect(rows.length, 'no commit row rendered').to.be.greaterThan(rowIndex);
      rows[rowIndex].dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true }));
      await el.updateComplete;
      return Array.from(el.shadowRoot!.querySelectorAll('.context-menu .context-menu-item'));
    }

    function restoreCalls(): Array<{ command: string; args?: unknown }> {
      return invokeHistory.filter((c) => c.command === 'checkout_file_from_commit');
    }

    it("restores the panel's file from the right-clicked commit", async () => {
      const el = await renderHistory();

      const items = await openMenu(el, 0);
      const restore = items.find((i) => RESTORE_LABEL.test(i.textContent ?? ''));
      expect(restore, 'the commit menu offers a restore').to.not.be.undefined;
      restore!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 0));

      // The path comes from the entry the user right-clicked, the version
      // from that entry's commit.
      const calls = restoreCalls();
      expect(calls).to.have.lengthOf(1);
      expect(calls[0].args).to.deep.equal({
        path: REPO_PATH,
        filePath: CURRENT_PATH,
        commit: postRename.commit.oid,
      });
      expect(
        uiStore.getState().toasts.some((t) => t.type === 'success' && t.message.includes(CURRENT_PATH))
      ).to.be.true;
    });

    it('reports a commit that does not contain the file', async () => {
      const el = await renderHistory();
      mockInvoke = async (command: string) => {
        if (command === 'checkout_file_from_commit') {
          throw {
            code: 'COMMAND_ERROR',
            message: `File '${CURRENT_PATH}' not found in commit ${postRename.commit.shortId}`,
          };
        }
        return command === 'get_file_history' ? [postRename, preRename] : null;
      };

      const items = await openMenu(el, 0);
      items.find((i) => RESTORE_LABEL.test(i.textContent ?? ''))!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 0));

      const toasts = uiStore.getState().toasts;
      expect(toasts.some((t) => t.type === 'error' && /not found in commit/.test(t.message))).to.be
        .true;
    });

    it('stops Escape propagation when dismissing context menu or clearing filter', async () => {
      const el = await renderHistory();
      let leaked = false;
      const parent = el.parentElement!;
      const onParentKey = () => {
        leaked = true;
      };
      parent.addEventListener('keydown', onParentKey);
      try {
        await openMenu(el, 0);
        el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
        await el.updateComplete;
        expect(leaked).to.be.false;

        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        (el as any).filterQuery = 'rename';
        await el.updateComplete;
        el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
        await el.updateComplete;
        expect(leaked).to.be.false;
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
        expect((el as any).filterQuery).to.equal('');
      } finally {
        parent.removeEventListener('keydown', onParentKey);
      }
    });

    it('preserves loaded entries and offers retry when Load more fails', async () => {
      const fullPage = Array.from({ length: 100 }, (_, i) => ({
        ...postRename,
        commit: { ...postRename.commit, oid: String(i).padStart(40, 'a'), shortId: `aaa${i}` },
      }));
      let failNext = false;
      mockInvoke = async (command: string) => {
        if (command === 'get_file_history') {
          if (failNext) throw new Error('temporary failure');
          return fullPage;
        }
        return null;
      };
      const el = await fixture<GnFileHistory>(
        html`<gn-file-history
          .repositoryPath=${REPO_PATH}
          .filePath=${CURRENT_PATH}
        ></gn-file-history>`
      );
      await waitUntil(
        () => el.shadowRoot!.querySelectorAll('.commit-item').length === 100,
        '100 file history entries never rendered'
      );

      failNext = true;
      const btn = el.shadowRoot!.querySelector('.load-more-btn') as HTMLButtonElement;
      expect(btn).to.not.be.null;
      btn.click();
      await waitUntil(
        () => el.shadowRoot!.querySelector('.load-more-row .error') !== null,
        'inline load-more error never rendered'
      );

      // Previously loaded entries remain visible and limit was NOT bumped
      expect(el.shadowRoot!.querySelectorAll('.commit-item').length).to.equal(100);
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).limit).to.equal(100);
      expect(el.shadowRoot!.querySelector('.load-more-btn')!.textContent).to.contain('Retry');
    });

    it('restores a pre-rename commit under the path the file had then', async () => {
      // The panel loads with follow=true, so rows from before a rename hold the
      // file under its OLD name — the current name is not in those trees at
      // all, and restoring it could only fail.
      const el = await renderHistory();

      const items = await openMenu(el, 1);
      items.find((i) => RESTORE_LABEL.test(i.textContent ?? ''))!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 0));

      const calls = restoreCalls();
      expect(calls).to.have.lengthOf(1);
      expect(calls[0].args).to.deep.equal({
        path: REPO_PATH,
        filePath: OLD_PATH,
        commit: preRename.commit.oid,
      });
      expect(
        uiStore
          .getState()
          .toasts.some((t) => t.type === 'success' && t.message.includes(OLD_PATH))
      ).to.be.true;
    });

    it('does nothing when the confirm is declined', async () => {
      const el = await renderHistory();
      confirmAnswer = 'Cancel';

      const items = await openMenu(el, 0);
      items.find((i) => RESTORE_LABEL.test(i.textContent ?? ''))!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 0));

      expect(restoreCalls()).to.have.lengthOf(0);
      expect(uiStore.getState().toasts).to.have.lengthOf(0);
    });
  });

  describe('inline filter, keyboard navigation, and load-more pagination', () => {
    it('filters entries by message, author, SHA, or historical path and clears via button or Escape', async () => {
      const el = await renderHistory();
      const input = el.shadowRoot!.querySelector<HTMLInputElement>('.filter-input')!;
      expect(input).to.not.be.null;

      // Filter by historical path
      input.value = 'old-main';
      input.dispatchEvent(new Event('input'));
      await el.updateComplete;

      let items = el.shadowRoot!.querySelectorAll('.commit-item');
      expect(items.length).to.equal(1);
      expect(el.shadowRoot!.querySelector('.commit-count')!.textContent!.trim()).to.equal(
        '1 / 2 commits'
      );

      // Filter with no matches shows empty state
      input.value = 'nonexistent-query';
      input.dispatchEvent(new Event('input'));
      await el.updateComplete;
      expect(el.shadowRoot!.querySelector('.empty')!.textContent).to.include('No commits match');

      // Clear via Clear button
      const clearBtn = el.shadowRoot!.querySelector<HTMLButtonElement>('.filter-clear-btn')!;
      clearBtn.click();
      await el.updateComplete;
      items = el.shadowRoot!.querySelectorAll('.commit-item');
      expect(items.length).to.equal(2);

      // Re-apply filter and clear via Escape
      input.value = 'aaa111';
      input.dispatchEvent(new Event('input'));
      await el.updateComplete;
      expect(el.shadowRoot!.querySelectorAll('.commit-item').length).to.equal(1);

      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      await el.updateComplete;
      expect(el.shadowRoot!.querySelectorAll('.commit-item').length).to.equal(2);
    });

    it('navigates commits with j/k/Arrow keys and dispatches view-diff on Enter and show-blame on b', async () => {
      const el = await renderHistory();
      const selected: string[] = [];
      let diffDetail: { commitOid: string; filePath: string } | null = null;
      let blameDetail: { commitOid: string; filePath: string } | null = null;

      el.addEventListener('commit-selected', (e) => {
        selected.push((e as CustomEvent).detail.commit.oid);
      });
      el.addEventListener('view-diff', (e) => {
        diffDetail = (e as CustomEvent).detail;
      });
      el.addEventListener('show-blame', (e) => {
        blameDetail = (e as CustomEvent).detail;
      });

      // Press 'j' -> selects first commit (postRename)
      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'j', bubbles: true }));
      await el.updateComplete;
      expect(selected[selected.length - 1]).to.equal(postRename.commit.oid);

      // Press 'ArrowDown' -> selects second commit (preRename)
      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
      await el.updateComplete;
      expect(selected[selected.length - 1]).to.equal(preRename.commit.oid);

      // Press 'Enter' -> dispatches view-diff for preRename
      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      expect(diffDetail).to.deep.equal({
        commitOid: preRename.commit.oid,
        filePath: OLD_PATH,
      });

      // Press 'b' -> dispatches show-blame for preRename
      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', bubbles: true }));
      expect(blameDetail).to.deep.equal({
        commitOid: preRename.commit.oid,
        filePath: OLD_PATH,
      });

      // Press 'k' -> selects first commit (postRename)
      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', bubbles: true }));
      await el.updateComplete;
      expect(selected[selected.length - 1]).to.equal(postRename.commit.oid);
    });

    it('loads more commits when entries reach the current limit and supports context menu View diff / Show commit', async () => {
      const hundredEntries: FileHistoryEntry[] = Array.from({ length: 100 }, (_, i) => ({
        commit: commit(`oid-${i}`, `oid-${i}`, `Commit ${i}`),
        pathAtCommit: CURRENT_PATH,
      }));
      let requestedLimit = 0;
      mockInvoke = async (command: string, args?: unknown) => {
        if (command === 'get_file_history') {
          requestedLimit = (args as { limit: number }).limit;
          return hundredEntries;
        }
        return null;
      };

      const el = await fixture<GnFileHistory>(
        html`<gn-file-history
          .repositoryPath=${REPO_PATH}
          .filePath=${CURRENT_PATH}
        ></gn-file-history>`
      );
      await waitUntil(
        () => el.shadowRoot!.querySelectorAll('.commit-item').length === 100,
        '100 entries never rendered'
      );

      const loadMoreBtn = el.shadowRoot!.querySelector<HTMLButtonElement>('.load-more-btn');
      expect(loadMoreBtn).to.not.be.null;
      loadMoreBtn!.click();
      await waitUntil(() => requestedLimit === 200, 'limit never increased to 200');
      await el.updateComplete;

      // Context menu View diff & Show commit details & Escape close
      const firstRow = el.shadowRoot!.querySelector('.commit-item')!;
      firstRow.dispatchEvent(
        new MouseEvent('contextmenu', { clientX: 9999, clientY: 9999, bubbles: true })
      );
      await el.updateComplete;
      const menuItems = el.shadowRoot!.querySelectorAll<HTMLButtonElement>('.context-menu-item');
      expect(menuItems.length).to.be.greaterThan(2);
      menuItems[0].click(); // View diff
      await el.updateComplete;

      firstRow.dispatchEvent(
        new MouseEvent('contextmenu', { clientX: 10, clientY: 10, bubbles: true })
      );
      await el.updateComplete;
      el.shadowRoot!.querySelectorAll<HTMLButtonElement>('.context-menu-item')[1].click(); // Show commit details
      await el.updateComplete;

      firstRow.dispatchEvent(
        new MouseEvent('contextmenu', { clientX: 10, clientY: 10, bubbles: true })
      );
      await el.updateComplete;
      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      await el.updateComplete;
      expect(el.shadowRoot!.querySelector('.context-menu')).to.be.null;
    });
  });
});
