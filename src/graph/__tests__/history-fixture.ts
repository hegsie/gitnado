import type { Commit } from '../../types/git.types.ts';

// Deliberately collide on short IDs so a view cannot use them as keys.
export function oid(id: number): string {
  return id.toString(16).padStart(40, '0');
}

export function commit(id: number, ...parents: number[]): Commit {
  const timestamp = 1700000000 - id;
  const author = { name: 'A', email: 'a@example.com', timestamp };
  const summary = [9, 14, 20].includes(id) ? 'Same change' : `Commit ${id}`;
  return {
    oid: oid(id),
    shortId: oid(id).slice(0, 7),
    parentIds: parents.map(oid),
    message: summary,
    summary,
    body: null,
    author,
    committer: author,
    timestamp,
  };
}

/** Synthetic a38c477..34d0eb1 plus the base, with skewed clocks. */
export function nestedHistory(): Commit[] {
  return [
    commit(22, 15, 21), // 34d0eb1
    commit(21, 19, 20), // baee6cb
    commit(20, 17), // 75d2b6c
    commit(19, 18),
    commit(18, 17),
    commit(17, 16),
    commit(16, 1),
    commit(15, 12, 14), // 286c558
    commit(14, 13), // fab9281
    commit(13, 1),
    commit(12, 6, 11), // ccddf59
    commit(11, 10),
    commit(10, 9),
    commit(9, 8), // 5272724
    commit(8, 7),
    commit(7, 1),
    commit(6, 5),
    commit(5, 4),
    commit(4, 3),
    commit(3, 2),
    commit(2, 1),
    commit(1),
  ];
}
