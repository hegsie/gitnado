/**
 * Operation timeline (roadmap 4.6, issue #797).
 *
 * Read-only views over the local records of what happened to a repository.
 * Nothing here contacts a provider or changes anything on disk.
 */

import type { CommandResult } from '../../types/api.types.ts';
import type { CommitFileEntry, DiffFile } from '../../types/git.types.ts';
import { invokeCommand } from '../tauri-api.ts';

export type TimelineSource = 'undo' | 'reflog' | 'stash' | 'checkpoint';

export interface TimelineEntry {
  id: string;
  source: TimelineSource;
  title: string;
  /** Unix timestamp (seconds), or null when it could not be read. */
  timestamp: number | null;
  author: string | null;
  /** `HEAD`, a branch, or `stash@{n}`. */
  refName: string | null;
  worktree: string | null;
  sessionId: string | null;
  oid: string;
  baseOid: string | null;
}

export interface TimelinePage {
  entries: TimelineEntry[];
  hasMore: boolean;
  nextCursor: string | null;
  /** Set when parts of the source could not be read. */
  warning: string | null;
}

export interface TimelinePreview {
  files: CommitFileEntry[];
  totalFiles: number;
  /** Why there is nothing to compare; null when `files` is the answer. */
  unavailable: string | null;
}

export async function getTimelinePage(
  path: string,
  source: TimelineSource,
  after?: string,
  limit?: number,
): Promise<CommandResult<TimelinePage>> {
  return invokeCommand<TimelinePage>('get_timeline_page', { path, source, after, limit });
}

export async function releaseTimelinePages(path: string, cursors: string[]): Promise<CommandResult<void>> {
  return invokeCommand<void>('release_timeline_pages', { path, cursors });
}

export async function getTimelinePreview(
  path: string,
  entry: Pick<TimelineEntry, 'source' | 'oid' | 'baseOid'>,
): Promise<CommandResult<TimelinePreview>> {
  return invokeCommand<TimelinePreview>('get_timeline_preview', {
    path,
    source: entry.source,
    oid: entry.oid,
    baseOid: entry.baseOid ?? undefined,
  });
}

export async function getTimelineFileDiff(
  path: string,
  entry: Pick<TimelineEntry, 'source' | 'oid' | 'baseOid'>,
  filePath: string,
  maxLines?: number,
): Promise<CommandResult<DiffFile | null>> {
  return invokeCommand<DiffFile | null>('get_timeline_file_diff', {
    path,
    source: entry.source,
    oid: entry.oid,
    baseOid: entry.baseOid ?? undefined,
    filePath,
    maxLines,
  });
}
