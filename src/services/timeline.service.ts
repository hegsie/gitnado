/**
 * Merges the timeline's sources into one newest-first list, page by page.
 *
 * An entry is only handed out once every other source has shown that it has
 * nothing newer, so a later page never has to be inserted above what is
 * already on screen. Sources that cannot be read are reported and left out.
 */
import {
  getTimelinePage,
  releaseTimelinePages,
  type TimelineEntry,
  type TimelineSource,
} from './git/timeline.ts';

/** Also the order in which entries with the same timestamp are listed. */
export const TIMELINE_SOURCES: readonly TimelineSource[] = [
  'undo',
  'reflog',
  'stash',
  'checkpoint',
];

export const TIMELINE_PAGE_SIZE = 50;

export interface TimelineProblem {
  source: TimelineSource;
  message: string;
  /** The rest of this source is missing, not just parts of it. */
  failed: boolean;
}

interface SourceState {
  source: TimelineSource;
  buffer: TimelineEntry[];
  cursor?: string;
  done: boolean;
}

export class TimelineFeed {
  private disposed = false;
  private readonly states: SourceState[];
  private readonly found = new Map<string, TimelineProblem>();

  constructor(
    private readonly path: string,
    sources: readonly TimelineSource[] = TIMELINE_SOURCES,
    private readonly pageSize = TIMELINE_PAGE_SIZE,
  ) {
    this.states = TIMELINE_SOURCES.filter((s) => sources.includes(s)).map((source) => ({
      source,
      buffer: [],
      done: false,
    }));
  }

  dispose(): void {
    this.disposed = true;
    const cursors = this.states.flatMap((s) => s.cursor ? [s.cursor] : []);
    if (cursors.length) void releaseTimelinePages(this.path, cursors);
  }

  get problems(): TimelineProblem[] {
    return [...this.found.values()];
  }

  get hasMore(): boolean {
    return this.states.some((s) => !s.done || s.buffer.length > 0);
  }

  /** The next entries of the merged list, at most one page of them. */
  async next(): Promise<TimelineEntry[]> {
    const page: TimelineEntry[] = [];
    while (!this.disposed && page.length < this.pageSize) {
      await Promise.all(
        this.states.filter((s) => !s.done && s.buffer.length === 0).map((s) => this.fill(s)),
      );
      let newest: SourceState | null = null;
      for (const state of this.states) {
        if (state.buffer.length === 0) continue;
        // Strictly newer, so that ties go to the earlier source. Within one
        // source its own order stands: a reflog is a sequence even when the
        // clock was not.
        if (!newest || time(state.buffer[0]) > time(newest.buffer[0])) newest = state;
      }
      if (!newest) break;
      page.push(newest.buffer.shift()!);
    }
    return page;
  }

  private async fill(state: SourceState): Promise<void> {
    const result = await getTimelinePage(this.path, state.source, state.cursor, this.pageSize);
    if (this.disposed) {
      if (result.data?.nextCursor) void releaseTimelinePages(this.path, [result.data.nextCursor]);
      return;
    }
    if (!result.success || !result.data) {
      state.done = true;
      this.found.set(state.source, {
        source: state.source,
        message: result.error?.message ?? 'Unknown error',
        failed: true,
      });
      return;
    }
    const { entries, hasMore, nextCursor, warning } = result.data;
    state.buffer = [...entries];
    state.cursor = nextCursor ?? undefined;
    state.done = !hasMore || !nextCursor || entries.length === 0;
    if (warning) {
      this.found.set(state.source, { source: state.source, message: warning, failed: false });
    }
  }
}

/** Entries whose time is unknown go last rather than to 1970 or the top. */
function time(entry: TimelineEntry): number {
  return entry.timestamp ?? -Infinity;
}
