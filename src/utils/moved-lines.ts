import type { DiffHunk, DiffLine } from '../types/git.types.ts';

export interface MovedLine {
  direction: 'from' | 'to';
  stripe: 'even' | 'odd';
}

/**
 * Pair exact deleted and added lines in linear time, then retain contiguous
 * blocks with at least 20 alphanumeric characters, like Git's zebra mode.
 */
export function findMovedLines(hunks: DiffHunk[]): Map<DiffLine, MovedLine> {
  const additions = new Map<string, { lines: DiffLine[]; next: number }>();
  const deletions: DiffLine[] = [];
  for (const hunk of hunks) {
    for (const line of hunk.lines) {
      if (line.origin === 'addition' && line.newLineNo !== null) {
        const bucket = additions.get(line.content) ?? { lines: [], next: 0 };
        bucket.lines.push(line);
        additions.set(line.content, bucket);
      } else if (line.origin === 'deletion' && line.oldLineNo !== null) {
        deletions.push(line);
      }
    }
  }

  const moved = new Map<DiffLine, MovedLine>();
  let block: Array<[DiffLine, DiffLine]> = [];
  let characters = 0;
  let blocks = 0;
  const finish = () => {
    if (characters >= 20) {
      const stripe = blocks++ % 2 === 0 ? 'even' : 'odd';
      for (const [from, to] of block) {
        moved.set(from, { direction: 'from', stripe });
        moved.set(to, { direction: 'to', stripe });
      }
    }
    block = [];
    characters = 0;
  };

  for (const from of deletions) {
    const bucket = additions.get(from.content);
    const to = bucket?.lines[bucket.next++];
    if (!to || from.oldLineNo === to.newLineNo) {
      finish();
      continue;
    }
    const previous = block[block.length - 1];
    if (previous && (from.oldLineNo !== previous[0].oldLineNo! + 1
      || to.newLineNo !== previous[1].newLineNo! + 1)) finish();
    block.push([from, to]);
    characters += (from.content.match(/[\p{L}\p{N}]/gu) ?? []).length;
  }
  finish();
  return moved;
}
