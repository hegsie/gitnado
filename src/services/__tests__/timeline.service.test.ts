import { expect } from '@open-wc/testing';

type Args = { path: string; source: string; after?: string; limit: number };
let handler: (args: Args) => unknown = () => ({ entries: [], hasMore: false, warning: null });
let calls: Args[] = [];
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: async (command: string, args: Args) => {
    if (command !== 'get_timeline_page') return null;
    calls.push(args);
    return handler(args);
  },
  transformCallback: () => 0,
};

import { TimelineFeed } from '../timeline.service.ts';
import type { TimelineEntry, TimelineSource } from '../git/timeline.ts';

const entry = (source: TimelineSource, id: string, timestamp: number | null): TimelineEntry => ({
  id,
  source,
  title: id,
  timestamp,
  author: null,
  refName: null,
  worktree: null,
  sessionId: null,
  oid: id,
  baseOid: null,
});

/** Serves whole histories page by page the way the backend does. */
function serve(histories: Partial<Record<TimelineSource, TimelineEntry[]>>): void {
  handler = ({ source, after, limit }) => {
    const all = histories[source as TimelineSource] ?? [];
    const start = after ? Number(after) : 0;
    return {
      entries: all.slice(start, start + limit),
      hasMore: all.length > start + limit,
      nextCursor: String(start + limit),
      warning: null,
    };
  };
}

async function drain(feed: TimelineFeed): Promise<string[]> {
  const ids: string[] = [];
  while (feed.hasMore) ids.push(...(await feed.next()).map((e) => e.id));
  return ids;
}

describe('TimelineFeed', () => {
  beforeEach(() => {
    calls = [];
  });

  it('merges sources newest first across page boundaries', async () => {
    serve({
      undo: [entry('undo', 'u9', 9), entry('undo', 'u5', 5), entry('undo', 'u1', 1)],
      stash: [entry('stash', 's8', 8), entry('stash', 's7', 7), entry('stash', 's6', 6)],
      checkpoint: [entry('checkpoint', 'c2', 2)],
    });
    const feed = new TimelineFeed('/repo', undefined, 2);
    expect(await drain(feed)).to.deep.equal(['u9', 's8', 's7', 's6', 'u5', 'c2', 'u1']);
  });

  it('only reads as much as a page needs', async () => {
    const many = Array.from({ length: 100 }, (_, i) => entry('undo', `u${i}`, 1000 - i));
    serve({ undo: many });
    const feed = new TimelineFeed('/repo', ['undo'], 10);
    expect((await feed.next()).length).to.equal(10);
    expect(calls.map((c) => [c.after, c.limit])).to.deep.equal([[undefined, 10]]);
    expect(feed.hasMore).to.equal(true);
    await feed.next();
    expect(calls[1].after).to.equal('10');
  });

  it('breaks ties by source and keeps the order inside one', async () => {
    serve({
      checkpoint: [entry('checkpoint', 'c', 5)],
      stash: [entry('stash', 's', 5)],
      reflog: [entry('reflog', 'r', 5)],
      undo: [entry('undo', 'u-new', 5), entry('undo', 'u-old', 5)],
    });
    const expected = ['u-new', 'u-old', 'r', 's', 'c'];
    expect(await drain(new TimelineFeed('/repo', undefined, 2))).to.deep.equal(expected);
    expect(await drain(new TimelineFeed('/repo', undefined, 50))).to.deep.equal(expected);
  });

  it('lists entries without a time last', async () => {
    serve({
      undo: [entry('undo', 'u', 1)],
      checkpoint: [entry('checkpoint', 'c', null)],
    });
    expect(await drain(new TimelineFeed('/repo'))).to.deep.equal(['u', 'c']);
  });

  it('carries on without a source that fails, also halfway', async () => {
    serve({
      undo: [entry('undo', 'u3', 3), entry('undo', 'u2', 2), entry('undo', 'u1', 1)],
      stash: [entry('stash', 's', 2)],
    });
    const good = handler;
    handler = (args) => {
      if (args.source === 'reflog') throw new Error('bad ref');
      if (args.source === 'undo' && args.after) throw new Error('log changed');
      return good(args);
    };
    const feed = new TimelineFeed('/repo', undefined, 2);
    expect(await drain(feed)).to.deep.equal(['u3', 'u2', 's']);
    expect(feed.problems.map((p) => [p.source, p.failed])).to.deep.equal([
      ['reflog', true],
      ['undo', true],
    ]);
  });

  it('ends at once when nothing was recorded', async () => {
    serve({});
    const feed = new TimelineFeed('/repo');
    expect(await feed.next()).to.deep.equal([]);
    expect(feed.hasMore).to.equal(false);
    expect(feed.problems).to.deep.equal([]);
  });
});
