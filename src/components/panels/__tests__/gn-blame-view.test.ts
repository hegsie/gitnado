/**
 * Unit tests for gn-blame-view component.
 *
 * Renders the REAL gn-blame-view, mocks only the Tauri invoke layer, and
 * verifies:
 *   - a failed CommandResult surfaces the backend error MESSAGE (not a generic
 *     fallback) — the old `typeof result.error === 'string'` check was always
 *     false and discarded the real message.
 *   - clipboard copy failures show an error toast instead of failing silently.
 */

// ── Tauri mock (must be set before any imports) ────────────────────────────
type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;

let cbId = 0;
let mockInvoke: MockInvoke = () => Promise.resolve(null);

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: unknown) => mockInvoke(command, args),
  transformCallback: () => cbId++,
};

// ── Imports (after Tauri mock) ─────────────────────────────────────────────
import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import { uiStore } from '../../../stores/ui.store.ts';
import type { BlameResult } from '../../../types/git.types.ts';
import type { GnBlameView } from '../gn-blame-view.ts';
import '../gn-blame-view.ts';

const REPO_PATH = '/test/repo';

async function renderBlame(): Promise<GnBlameView> {
  const el = await fixture<GnBlameView>(
    html`<gn-blame-view
      .repositoryPath=${REPO_PATH}
      .filePath=${'src/main.ts'}
    ></gn-blame-view>`
  );
  await el.updateComplete;
  const start = Date.now();
  while (Date.now() - start < 2000) {
    await new Promise((r) => setTimeout(r, 50));
    await el.updateComplete;
    if (!(el as unknown as { isLoading: boolean }).isLoading) break;
  }
  await el.updateComplete;
  return el;
}

/** A blame result whose single group is `secondsAgo` old. */
function blameResultAged(secondsAgo: number): BlameResult {
  const timestamp = Math.floor(Date.now() / 1000) - secondsAgo;
  return {
    path: 'src/main.ts',
    lines: [
      {
        lineNumber: 1,
        content: 'const a = 1;',
        commitOid: 'deadbeefdeadbeefdeadbeefdeadbeefdeadbeef',
        commitShortId: 'deadbee',
        authorName: 'Alice',
        authorEmail: 'alice@example.com',
        timestamp,
        summary: 'Add a',
        isBoundary: false,
      },
    ],
    totalLines: 1,
  };
}

describe('gn-blame-view', () => {
  beforeEach(() => {
    uiStore.setState({ toasts: [] });
  });

  it('opens line history against the current blame snapshot', async () => {
    mockInvoke = async (command) => command === 'get_file_blame' ? blameResultAged(10) : [];
    const el = await renderBlame();
    const openHistory = async () => {
      el.shadowRoot!.querySelector<HTMLElement>('.blame-line')!
        .dispatchEvent(new MouseEvent('contextmenu', { bubbles: true }));
      await el.updateComplete;
      [...el.shadowRoot!.querySelectorAll<HTMLButtonElement>('.context-menu-item')]
        .find((button) => button.textContent?.includes('Show line history'))!.click();
      await el.updateComplete;
      return el.shadowRoot!.querySelector('gn-line-history-dialog')!;
    };
    expect((await openHistory()).target).to.deep.equal({
      path: REPO_PATH, filePath: 'src/main.ts', revision: null, source: 'worktree', startLine: 1, endLine: 1,
    });
    el.commitOid = 'deadbeef';
    await el.updateComplete;
    await new Promise((resolve) => setTimeout(resolve, 50));
    await el.updateComplete;
    expect((await openHistory()).target).to.deep.equal({
      path: REPO_PATH, filePath: 'src/main.ts', revision: 'deadbeef', source: 'commit', startLine: 1, endLine: 1,
    });
    let blameCloses = 0;
    el.addEventListener('close', () => blameCloses++);
    const history = el.shadowRoot!.querySelector('gn-line-history-dialog')!;
    history.shadowRoot!.querySelector<HTMLButtonElement>('button[slot="footer"]')!.click();
    await el.updateComplete;
    expect(blameCloses).to.equal(0);
    expect(el.shadowRoot!.querySelector('gn-line-history-dialog')!.target).to.equal(null);
    el.shadowRoot!.querySelector<HTMLButtonElement>('.close-btn')!.click();
    expect(blameCloses).to.equal(1);
    const view = el as unknown as { contextMenu: { line: null }; handleLineHistory: () => void };
    view.contextMenu = { ...view.contextMenu, line: null };
    view.handleLineHistory();
    expect(el.shadowRoot!.querySelector('gn-line-history-dialog')!.target).to.equal(null);
  });

  describe('ignored revisions', () => {
    it('toggles ignored revisions and can recover from a Git error', async () => {
      const calls: string[] = [];
      let failIgnored = false;
      mockInvoke = async (command: string) => {
        calls.push(command);
        if (command === 'get_file_blame_ignoring_revisions' && failIgnored) {
          throw { code: 'BLAME_ERROR', message: 'Bad ignore file' };
        }
        return blameResultAged(10);
      };
      const el = await renderBlame();
      el.shadowRoot!.querySelector<HTMLInputElement>('.ignore-revisions-toggle input')!.click();
      await waitUntil(() => calls.includes('get_file_blame_ignoring_revisions'));
      await waitUntil(() => !(el as unknown as { isLoading: boolean }).isLoading);
      await el.updateComplete;
      expect(el.shadowRoot!.querySelector<HTMLInputElement>('.ignore-revisions-toggle input')!.checked).to.be.true;
      failIgnored = true;
      el.shadowRoot!.querySelector<HTMLInputElement>('.ignore-revisions-toggle input')!.click();
      await waitUntil(() => calls.filter((c) => c === 'get_file_blame').length === 2);
      await waitUntil(() => !(el as unknown as { isLoading: boolean }).isLoading);
      await el.updateComplete;
      el.shadowRoot!.querySelector<HTMLInputElement>('.ignore-revisions-toggle input')!.click();
      await waitUntil(() => Boolean(el.shadowRoot!.querySelector('.error')));
      expect(el.shadowRoot!.querySelector('.error')!.textContent).to.include('Bad ignore file');
      el.shadowRoot!.querySelector<HTMLInputElement>('.ignore-revisions-toggle input')!.click();
      await waitUntil(() => Boolean(el.shadowRoot!.querySelector('.blame-line')));
      expect(calls.filter((c) => c === 'get_file_blame').length).to.equal(3);
    });

    for (const added of [true, false]) {
      it(added ? 'adds a commit and reloads ignored blame' : 'reports an already ignored commit', async () => {
        const calls: Array<{ command: string; args: unknown }> = [];
        mockInvoke = async (command: string, args?: unknown) => {
          calls.push({ command, args });
          return command === 'add_blame_ignored_revision' ? added : blameResultAged(10);
        };
        const el = await renderBlame();
        el.shadowRoot!.querySelector<HTMLElement>('.blame-line')!
          .dispatchEvent(new MouseEvent('contextmenu', { bubbles: true }));
        await el.updateComplete;
        el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-ignore-menu-item')!.click();
        await waitUntil(() => calls.some((call) => call.command === 'get_file_blame_ignoring_revisions'));
        const addedCall = calls.find((call) => call.command === 'add_blame_ignored_revision');
        expect(addedCall?.args).to.deep.equal({
          path: REPO_PATH,
          commitOid: 'deadbeefdeadbeefdeadbeefdeadbeefdeadbeef',
        });
        expect(uiStore.getState().toasts.some((toast) =>
          toast.type === 'success' && toast.message.includes(added ? 'Added commit' : 'already ignored')
        )).to.be.true;
      });
    }

    it('reports add failures without enabling the toggle', async () => {
      mockInvoke = async (command: string) => {
        if (command === 'add_blame_ignored_revision') {
          throw { code: 'ERROR', message: 'Cannot write ignore file' };
        }
        return blameResultAged(10);
      };
      const el = await renderBlame();
      el.shadowRoot!.querySelector<HTMLElement>('.blame-line')!
        .dispatchEvent(new MouseEvent('contextmenu', { bubbles: true }));
      await el.updateComplete;
      el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-ignore-menu-item')!.click();
      await waitUntil(() => uiStore.getState().toasts.some((toast) => toast.type === 'error'));
      expect(uiStore.getState().toasts[0].message).to.include('Cannot write ignore file');
      expect(el.shadowRoot!.querySelector<HTMLInputElement>('.ignore-revisions-toggle input')!.checked).to.be.false;
    });

    it('does not offer ignoring uncommitted lines', async () => {
      let additions = 0;
      mockInvoke = async () => {
        const result = blameResultAged(10);
        result.lines[0].commitOid = '0'.repeat(40);
        return result;
      };
      const el = await renderBlame();
      el.shadowRoot!.querySelector<HTMLElement>('.blame-line')!
        .dispatchEvent(new MouseEvent('contextmenu', { bubbles: true }));
      await el.updateComplete;
      expect(el.shadowRoot!.querySelector('.blame-ignore-menu-item')).to.be.null;
      const state = el as unknown as {
        contextMenu: { group: unknown };
        groups: unknown[];
        handleContextIgnoreCommit: () => Promise<void>;
      };
      mockInvoke = async () => { additions++; return true; };
      state.contextMenu = { group: null };
      await state.handleContextIgnoreCommit();
      state.contextMenu = { group: state.groups[0] };
      await state.handleContextIgnoreCommit();
      expect(additions).to.equal(0);
    });

    it('does not reload or notify the wrong repository after an add finishes', async () => {
      let finishAdd: (value: unknown) => void = () => {};
      let ignoredLoads = 0;
      mockInvoke = async (command: string) => {
        if (command === 'add_blame_ignored_revision') {
          return new Promise((resolve) => { finishAdd = resolve; });
        }
        if (command === 'get_file_blame_ignoring_revisions') ignoredLoads++;
        return blameResultAged(10);
      };
      const el = await renderBlame();
      el.shadowRoot!.querySelector<HTMLElement>('.blame-line')!
        .dispatchEvent(new MouseEvent('contextmenu', { bubbles: true }));
      await el.updateComplete;
      el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-ignore-menu-item')!.click();
      el.repositoryPath = '/another/repo';
      await el.updateComplete;
      finishAdd(true);
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(ignoredLoads).to.equal(0);
      expect(uiStore.getState().toasts).to.deep.equal([]);
    });
  });

  describe('error handling', () => {
    it('surfaces the backend error message from a failed CommandResult', async () => {
      mockInvoke = async (command: string) => {
        if (command === 'get_file_blame') {
          throw { code: 'BLAME_ERROR', message: 'Cannot blame a binary file' };
        }
        return null;
      };

      const el = await renderBlame();

      const errorDiv = el.shadowRoot!.querySelector('.error');
      expect(errorDiv).to.not.be.null;
      expect(errorDiv!.textContent).to.include('Cannot blame a binary file');
    });

  });

  describe('clipboard error feedback', () => {
    it('shows an error toast when copying a hash fails', async () => {
      mockInvoke = async () => null;
      const el = await renderBlame();

      // Force clipboard write to reject (clipboard is a read-only accessor).
      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText: () => Promise.reject(new Error('denied')) },
      });

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).contextMenu = { visible: true, x: 0, y: 0, group: { commitOid: 'deadbeef' }, line: null };
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      await (el as any).handleContextCopyHash();

      const toasts = uiStore.getState().toasts;
      expect(toasts.some((t) => t.type === 'error' && /copy hash/i.test(t.message))).to.be.true;
    });

    it('shows a success toast when copying a hash or line succeeds', async () => {
      mockInvoke = async () => blameResultAged(10);
      const el = await renderBlame();

      Object.defineProperty(navigator, 'clipboard', {
        configurable: true,
        value: { writeText: () => Promise.resolve() },
      });

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).contextMenu = {
        visible: true,
        x: 0,
        y: 0,
        group: { commitOid: 'deadbeefdeadbeef', commitShortId: 'deadbee' },
        line: { content: 'const a = 1;' },
      };
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      await (el as any).handleContextCopyHash();

      expect(
        uiStore.getState().toasts.some((t) => t.type === 'success' && t.message.includes('deadbee'))
      ).to.be.true;

      uiStore.setState({ toasts: [] });
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).contextMenu = {
        visible: true,
        x: 0,
        y: 0,
        group: null,
        line: { content: 'const a = 1;' },
      };
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      await (el as any).handleContextCopyLine();

      expect(
        uiStore.getState().toasts.some((t) => t.type === 'success' && /copied line/i.test(t.message))
      ).to.be.true;
    });

    it('clears stale lines and groups when a subsequent blame load fails', async () => {
      mockInvoke = async (command: string) => {
        if (command === 'get_file_blame') return blameResultAged(10);
        return null;
      };
      const el = await renderBlame();
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).groups.length).to.equal(1);

      mockInvoke = async (command: string) => {
        if (command === 'get_file_blame') {
          throw { code: 'BLAME_ERROR', message: 'File deleted' };
        }
        return null;
      };
      el.filePath = 'src/other.ts';
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).lines).to.deep.equal([]);
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).groups).to.deep.equal([]);
      expect(el.shadowRoot!.querySelector('.error')?.textContent).to.include('File deleted');
    });
  });

  // ── Relative dates ───────────────────────────────────────────────────────
  describe('commit age', () => {
    it('shows a real age for an old commit, not "just now"', async () => {
      // BlameLine.timestamp is Unix SECONDS, and formatRelativeTime multiplies
      // by 1000 itself. Passing milliseconds made every diff hugely negative, so
      // "seconds < 60" always won and every group read "just now" — defeating
      // the whole point of blame.
      const threeYears = 3 * 365 * 24 * 60 * 60;
      mockInvoke = async (command: string) => {
        if (command === 'get_file_blame') return blameResultAged(threeYears);
        return null;
      };

      const el = await renderBlame();
      const date = el.shadowRoot!.querySelector('.commit-date');
      expect(date, 'a blame group should render').to.not.be.null;

      const text = date!.textContent!.trim();
      expect(text, `a three-year-old commit rendered as "${text}"`).to.not.equal('just now');
      expect(text, 'should read as years old').to.match(/\b3\s*y(ears?)?\b/);
    });

    it('still says "just now" for a commit made seconds ago', async () => {
      mockInvoke = async (command: string) => {
        if (command === 'get_file_blame') return blameResultAged(5);
        return null;
      };

      const el = await renderBlame();
      const date = el.shadowRoot!.querySelector('.commit-date');
      expect(date!.textContent!.trim()).to.equal('just now');
    });

    it('agrees with the tooltip on the same group', async () => {
      const oneYear = 365 * 24 * 60 * 60;
      mockInvoke = async (command: string) => {
        if (command === 'get_file_blame') return blameResultAged(oneYear);
        return null;
      };

      const el = await renderBlame();
      const info = el.shadowRoot!.querySelector('.group-info')!;

      // Compared against the component's OWN formatting rather than a bare year
      // string: toLocaleString() can render digits in a non-Latin numbering
      // system depending on the environment's locale, which would make a
      // String(year) check flaky.
      const shownTimestamp = (el as unknown as { groups: Array<{ timestamp: number }> })
        .groups[0].timestamp;
      const expectedTooltipDate = new Date(shownTimestamp * 1000).toLocaleString();

      // The tooltip always formatted the timestamp correctly; the header did not.
      expect(info.getAttribute('title')).to.contain(expectedTooltipDate);
      expect(el.shadowRoot!.querySelector('.commit-date')!.textContent!.trim()).to.not.equal(
        'just now',
      );
    });
  });

  describe('blame prior commit & history stepping', () => {
    it('steps to <oid>~1 via the ^ button and supports Back and Latest navigation', async () => {
      const requestedCommits: Array<string | undefined> = [];
      mockInvoke = async (command: string, args?: unknown) => {
        if (command === 'get_file_blame') {
          const params = args as { commitOid?: string };
          requestedCommits.push(params?.commitOid);
          return blameResultAged(120);
        }
        return null;
      };

      const el = await renderBlame();
      expect(requestedCommits).to.deep.equal([undefined]);

      const priorBtn = el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-prior-btn');
      expect(priorBtn).to.not.be.null;
      priorBtn!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;

      // Public commitOid prop stays unmutated while internal activeCommitOid tracks navigation
      expect(el.commitOid).to.be.null;
      expect(requestedCommits).to.deep.equal([undefined, 'deadbeefdeadbeefdeadbeefdeadbeefdeadbeef~1']);
      expect(el.shadowRoot!.querySelector('.commit-badge code')?.textContent).to.equal('deadbee~1');

      // Step back a second time via context menu
      const lineEl = el.shadowRoot!.querySelector<HTMLElement>('.blame-line')!;
      lineEl.dispatchEvent(
        new MouseEvent('contextmenu', { bubbles: true, clientX: 99999, clientY: 99999 })
      );
      await el.updateComplete;

      // Verify coordinates were clamped to viewport bounds
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).contextMenu.x).to.be.at.most(window.innerWidth);
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).contextMenu.y).to.be.at.most(window.innerHeight);

      const menuPriorBtn = el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-prior-menu-item');
      expect(menuPriorBtn).to.not.be.null;
      menuPriorBtn!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;

      // Back button returns to the previous stepped revision
      const backBtn = el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-back-btn');
      expect(backBtn).to.not.be.null;
      backBtn!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;
      expect(requestedCommits[requestedCommits.length - 1]).to.equal(
        'deadbeefdeadbeefdeadbeefdeadbeefdeadbeef~1'
      );
      expect(el.shadowRoot!.querySelector('.commit-badge code')?.textContent).to.equal('deadbee~1');

      // Latest button resets history and returns to null activeCommitOid
      const resetBtn = el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-reset-btn');
      expect(resetBtn).to.not.be.null;
      resetBtn!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;
      expect(requestedCommits[requestedCommits.length - 1]).to.be.undefined;
      expect(el.shadowRoot!.querySelector('.commit-badge')).to.be.null;
      expect(el.shadowRoot!.querySelector('.blame-back-btn')).to.be.null;
    });

    it('clears blameHistory when switching to a different filePath and formats plain commitOid badge', async () => {
      mockInvoke = async (command: string) => {
        if (command === 'get_file_blame') return blameResultAged(60);
        return null;
      };

      const el = await renderBlame();
      el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-prior-btn')!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).blameHistory.length).to.equal(1);

      // Switching filePath resets history; setting a plain 40-char commitOid formats as 7 chars
      el.filePath = 'src/second.ts';
      el.commitOid = '1234567890abcdef1234567890abcdef12345678';
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      expect((el as any).blameHistory).to.deep.equal([]);
      expect(el.shadowRoot!.querySelector('.commit-badge code')?.textContent).to.equal('1234567');
    });

    it('hides prior-commit stepping on boundary commits and handles uncommitted zero-OID rows gracefully', async () => {
      mockInvoke = async (command: string) => {
        if (command === 'get_file_blame') {
          return {
            path: 'src/main.ts',
            lines: [
              {
                lineNumber: 1,
                content: 'uncommitted line',
                commitOid: '0000000000000000000000000000000000000000',
                commitShortId: '0000000',
                authorName: 'Not Committed Yet',
                authorEmail: '',
                timestamp: 0,
                summary: '',
                isBoundary: false,
              },
              {
                lineNumber: 2,
                content: 'root line',
                commitOid: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                commitShortId: 'aaaaaaa',
                authorName: 'Bob',
                authorEmail: 'bob@example.com',
                timestamp: Math.floor(Date.now() / 1000) - 300,
                summary: 'Initial commit',
                isBoundary: true,
              },
            ],
            totalLines: 2,
          };
        }
        return null;
      };

      const el = await renderBlame();
      let clickedOid: string | null = null;
      el.addEventListener('commit-click', ((e: CustomEvent<{ oid: string }>) => {
        clickedOid = e.detail.oid;
      }) as EventListener);

      const groupInfos = el.shadowRoot!.querySelectorAll<HTMLElement>('.group-info');
      expect(groupInfos.length).to.equal(2);

      // Uncommitted group shows Working Tree / Uncommitted and does not emit commit-click
      expect(groupInfos[0].classList.contains('uncommitted')).to.be.true;
      expect(groupInfos[0].querySelector('.commit-hash')?.textContent).to.equal('Working Tree');
      expect(groupInfos[0].querySelector('.commit-date')?.textContent).to.equal('Uncommitted');
      expect(groupInfos[0].querySelector('.blame-prior-btn')).to.be.null;
      groupInfos[0].click();
      expect(clickedOid).to.be.null;

      // Boundary group does not render ^ button, but clicking it emits commit-click
      expect(groupInfos[1].querySelector('.blame-prior-btn')).to.be.null;
      groupInfos[1].click();
      expect(clickedOid).to.equal('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa');

      // Guard methods are no-ops on uncommitted/boundary groups and empty history
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).handleBlameBack();
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).handleBlamePriorCommit((el as any).groups[0]);
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).handleBlamePriorCommit((el as any).groups[1]);
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).contextMenu = { visible: true, x: 0, y: 0, group: (el as any).groups[0], line: null };
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).handleContextShowCommit();
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (el as any).handleContextBlamePrior();
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      await (el as any).handleContextCopyHash();
      expect(el.commitOid).to.be.null;
    });

    it('follows file renames via origPath and backend-resolved path and restores filePath on Back/Latest', async () => {
      const requestedCalls: Array<{ filePath: string; commitOid?: string }> = [];
      mockInvoke = async (command: string, args?: unknown) => {
        if (command === 'get_file_blame') {
          const params = args as { filePath: string; commitOid?: string };
          requestedCalls.push({ filePath: params.filePath, commitOid: params.commitOid });
          if (!params.commitOid) {
            return {
              path: 'src/main.ts',
              lines: [
                {
                  lineNumber: 1,
                  content: 'const x = 1;',
                  commitOid: '1111111111111111111111111111111111111111',
                  commitShortId: '1111111',
                  authorName: 'Alice',
                  authorEmail: 'alice@example.com',
                  timestamp: Math.floor(Date.now() / 1000) - 60,
                  summary: 'Rename old to main',
                  isBoundary: false,
                  origPath: 'src/old.ts',
                },
              ],
              totalLines: 1,
            };
          }
          // Simulate backend resolving another rename at parent commit
          return {
            path: 'src/ancient.ts',
            lines: [
              {
                lineNumber: 1,
                content: 'const x = 0;',
                commitOid: '2222222222222222222222222222222222222222',
                commitShortId: '2222222',
                authorName: 'Alice',
                authorEmail: 'alice@example.com',
                timestamp: Math.floor(Date.now() / 1000) - 120,
                summary: 'Initial ancient',
                isBoundary: false,
              },
            ],
            totalLines: 1,
          };
        }
        return null;
      };

      const el = await renderBlame();
      expect(el.filePath).to.equal('src/main.ts');

      // Click ^ on the group with origPath = 'src/old.ts'; backend further resolves to 'src/ancient.ts'
      el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-prior-btn')!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;

      expect(requestedCalls[1]).to.deep.equal({
        filePath: 'src/old.ts',
        commitOid: '1111111111111111111111111111111111111111~1',
      });
      // Public filePath prop stays bound to parent value while rendered activeFilePath reflects rename
      expect(el.filePath).to.equal('src/main.ts');
      expect(el.shadowRoot!.querySelector('.file-path')?.getAttribute('title')).to.equal('src/ancient.ts');

      // Step once more so we can test both Back and Latest restoring activeFilePath
      el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-prior-btn')!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;

      // Back restores 'src/ancient.ts'
      el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-back-btn')!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;
      expect(el.shadowRoot!.querySelector('.file-path')?.getAttribute('title')).to.equal('src/ancient.ts');

      // Latest restores original 'src/main.ts' and clears activeCommitOid
      el.shadowRoot!.querySelector<HTMLButtonElement>('.blame-reset-btn')!.click();
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 50));
      await el.updateComplete;
      expect(el.filePath).to.equal('src/main.ts');
      expect(el.commitOid).to.be.null;
    });
  });
});
