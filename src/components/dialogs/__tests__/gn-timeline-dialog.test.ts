import { expect, fixture, html, waitUntil } from '@open-wc/testing';

type Args = Record<string, unknown>;
type Handler = (args: Args) => unknown;
let handlers: Record<string, Handler> = {};
let calls: { command: string; args: Args }[] = [];
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: async (command: string, args: Args) => {
    calls.push({ command, args });
    return handlers[command]?.(args) ?? null;
  },
  transformCallback: () => 0,
};

import '../gn-timeline-dialog.ts';
import type { GnTimelineDialog } from '../gn-timeline-dialog.ts';

const EMPTY = { entries: [], hasMore: false, warning: null };
const entry = (source: string, title: string, extra: Args = {}) => ({
  id: `${source}:${title}`,
  source,
  title,
  timestamp: 1_700_000_000,
  author: 'Ada',
  refName: 'HEAD',
  worktree: null,
  sessionId: null,
  oid: 'b'.repeat(40),
  baseOid: 'a'.repeat(40),
  ...extra,
});
const file = (path: string) => ({ path, oldPath: null, status: 'modified', additions: 1, deletions: 1 });

const pages = (bySource: Record<string, unknown[]>): Handler => (args) => ({
  ...EMPTY,
  entries: bySource[args.source as string] ?? [],
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

async function open(path = '/repo'): Promise<GnTimelineDialog> {
  const el = await fixture<GnTimelineDialog>(
    html`<gn-timeline-dialog .open=${true} .repositoryPath=${path}></gn-timeline-dialog>`,
  );
  return el;
}
const $ = (el: GnTimelineDialog, sel: string) => el.shadowRoot!.querySelector<HTMLElement>(sel);
const titles = (el: GnTimelineDialog) =>
  [...el.shadowRoot!.querySelectorAll('.entry-title')].map((n) => n.textContent);
const text = (el: GnTimelineDialog, sel: string) => $(el, sel)?.textContent?.replace(/\s+/g, ' ') ?? '';

describe('gn-timeline-dialog', () => {
  beforeEach(() => {
    calls = [];
    handlers = { get_timeline_page: () => EMPTY };
  });

  it('shows source, ref, worktree and session of each entry', async () => {
    handlers.get_timeline_page = pages({
      undo: [entry('undo', 'Commit: work', { worktree: 'main-tree' })],
      checkpoint: [entry('checkpoint', 'Before turn', { refName: 'topic', sessionId: 's-9' })],
    });
    const el = await open();
    await waitUntil(() => titles(el).length === 2);
    const rows = [...el.shadowRoot!.querySelectorAll('.entry-btn')].map((r) => r.textContent!);
    expect(rows[0]).to.include('Undo').and.include('HEAD').and.include('in main-tree');
    expect(rows[1]).to.include('Checkpoint').and.include('topic').and.include('s-9');
  });

  it('previews the files and one diff using only read commands', async () => {
    handlers.get_timeline_page = pages({ undo: [entry('undo', 'Commit: work')] });
    handlers.get_timeline_preview = () => ({ files: [file('a.txt')], totalFiles: 1, unavailable: null });
    handlers.get_timeline_file_diff = () => ({
      ...file('a.txt'),
      isBinary: false,
      hunks: [
        {
          header: '@@ -1 +1 @@\n',
          lines: [
            { content: 'old\n', origin: 'deletion' },
            { content: '<b>new</b>\n', origin: 'addition' },
          ],
        },
      ],
    });
    const el = await open();
    await waitUntil(() => titles(el).length === 1);
    $(el, '.entry-btn')!.click();
    await waitUntil(() => $(el, '.file-btn'));
    $(el, '.file-btn')!.click();
    await waitUntil(() => $(el, 'pre'));
    const lines = [...el.shadowRoot!.querySelectorAll('.line')].map((l) => l.textContent);
    expect(lines).to.deep.equal(['@@ -1 +1 @@', '-old', '+<b>new</b>']);
    expect(new Set(calls.map((c) => c.command))).to.deep.equal(
      new Set(['get_timeline_page', 'get_timeline_preview', 'get_timeline_file_diff']),
    );
  });

  it('says why an entry has no diff', async () => {
    handlers.get_timeline_page = pages({ stash: [entry('stash', 'WIP')] });
    handlers.get_timeline_preview = () => ({
      files: [],
      totalFiles: 0,
      unavailable: 'Commit bbbbbbb is no longer in this repository.',
    });
    const el = await open();
    await waitUntil(() => titles(el).length === 1);
    $(el, '.entry-btn')!.click();
    await waitUntil(() => $(el, '.unavailable'));
    expect(text(el, '.unavailable')).to.include('no longer in this repository');
  });

  it('distinguishes an empty history from one that could not be read', async () => {
    const el = await open();
    await waitUntil(() => $(el, '.empty'));
    expect(text(el, '.empty')).to.include('Nothing has been recorded');

    handlers.get_timeline_page = () => {
      throw new Error('disk on fire');
    };
    $(el, '.reload-btn')!.click();
    await waitUntil(() => el.shadowRoot!.querySelectorAll('.problem').length === 4);
    expect(text(el, '.empty')).to.include('No history could be shown');
  });

  it('keeps the other sources when one fails, and can retry', async () => {
    let broken = true;
    handlers.get_timeline_page = (args) => {
      if (args.source === 'stash' && broken) throw new Error('bad stash');
      return { ...EMPTY, entries: args.source === 'undo' ? [entry('undo', 'Commit')] : [] };
    };
    const el = await open();
    await waitUntil(() => titles(el).length === 1);
    expect(text(el, '.problem')).to.include('Stashes could not be loaded: bad stash');
    broken = false;
    $(el, '.retry-btn')!.click();
    await waitUntil(() => titles(el).length === 1 && !$(el, '.problem'));
  });

  it('discards results of the repository it has left', async () => {
    const slowPage = deferred<unknown>();
    handlers.get_timeline_page = (args) => {
      if (args.source !== 'undo') return EMPTY;
      return args.path === '/one' ? slowPage.promise : { ...EMPTY, entries: [entry('undo', 'two')] };
    };
    const el = await open('/one');
    el.repositoryPath = '/two';
    await waitUntil(() => titles(el).length === 1);
    slowPage.resolve({ ...EMPTY, entries: [entry('undo', 'one')] });
    await new Promise((r) => setTimeout(r, 20));
    expect(titles(el)).to.deep.equal(['two']);
  });

  it('drops a preview that arrives after the repository changed', async () => {
    const slow = deferred<unknown>();
    handlers.get_timeline_page = pages({ undo: [entry('undo', 'Commit')] });
    handlers.get_timeline_preview = () => slow.promise;
    const el = await open('/one');
    await waitUntil(() => titles(el).length === 1);
    $(el, '.entry-btn')!.click();
    await el.updateComplete;
    el.repositoryPath = '/two';
    await el.updateComplete;
    slow.resolve({ files: [file('secret.txt')], totalFiles: 1, unavailable: null });
    await new Promise((r) => setTimeout(r, 20));
    expect($(el, '.file-btn')).to.equal(null);
    expect(text(el, '.preview')).to.include('Select an entry');
  });

  it('shows the preview of the entry clicked last', async () => {
    const first = deferred<unknown>();
    handlers.get_timeline_page = pages({ undo: [entry('undo', 'one'), entry('undo', 'two', { oid: 'c' })] });
    handlers.get_timeline_preview = (args) =>
      args.oid === 'c' ? { files: [file('two.txt')], totalFiles: 1, unavailable: null } : first.promise;
    const el = await open();
    await waitUntil(() => titles(el).length === 2);
    const rows = el.shadowRoot!.querySelectorAll<HTMLElement>('.entry-btn');
    rows[0].click();
    rows[1].click();
    await waitUntil(() => $(el, '.file-btn'));
    first.resolve({ files: [file('one.txt')], totalFiles: 1, unavailable: null });
    await new Promise((r) => setTimeout(r, 20));
    expect(text(el, '.file-path')).to.equal('two.txt');
  });

  it('loads older entries on request and filters by source', async () => {
    const all = Array.from({ length: 60 }, (_, i) => entry('undo', `u${i}`, { timestamp: 1000 - i }));
    handlers.get_timeline_page = ({ source, after }) => {
      if (source !== 'undo') return EMPTY;
      const start = after ? all.findIndex((e) => e.id === after) + 1 : 0;
      return { entries: all.slice(start, start + 50), hasMore: start + 50 < 60, nextCursor: all[start + 49]?.id, warning: null };
    };
    const el = await open();
    await waitUntil(() => titles(el).length === 50);
    $(el, '.more-btn')!.click();
    await waitUntil(() => titles(el).length === 60);
    expect($(el, '.more-btn')).to.equal(null);

    calls = [];
    $(el, 'input[data-source="undo"]')!.click();
    await waitUntil(() => $(el, '.empty'));
    expect(calls.map((c) => c.args.source)).to.deep.equal(['reflog', 'stash', 'checkpoint']);
  });
});
