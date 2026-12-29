/**
 * Places declared stacks (`branch.<name>.gitnado-parent`, read by `get_stacks`)
 * on the loaded history, so the graph can draw each one as a single lane.
 *
 * Only presentation is decided here. Which commits exist, who their parents
 * are and in which order they appear is never touched: a commit is claimed for
 * a stack when it is on the first-parent line of one of the stack's branches
 * and not already part of whatever that branch is stacked on.
 */

import type { RefsByCommit, Stack } from '../types/git.types.ts';

export type StackSegmentStatus = 'current' | 'needs-restack' | 'parent-missing';

/** One branch of a stack: the commits between its parent and its tip. */
export interface StackSegment {
  branch: string;
  parent: string;
  status: StackSegmentStatus;
  /** The branch tip, or undefined when it is not in the loaded refs */
  tipOid?: string;
  /** Claimed commits, newest first. Empty when there is nothing to claim */
  oids: string[];
}

export interface StackLane {
  /** The branch the whole stack sits on; identifies the stack */
  base: string;
  /** Bottom to top, in branch-list order */
  segments: StackSegment[];
  /** Commits of this stack may still be missing below the loaded history */
  open: boolean;
}

export interface StackLanes {
  lanes: StackLane[];
  /** Commit OID to the index of the lane that claimed it */
  claims: ReadonlyMap<string, number>;
  /**
   * Where the mainline starts. This is HEAD, except when HEAD is on a stack:
   * then the stack keeps its own lane and the mainline is the branch the stack
   * sits on, so moving up and down a stack does not reshuffle the graph.
   */
  mainlineOid?: string;
}

interface CommitLinks {
  oid: string;
  parentIds: string[];
}

export function resolveStackLanes(
  stacks: readonly Stack[],
  refsByCommit: RefsByCommit,
  commits: ReadonlyMap<string, CommitLinks>,
  headOid?: string,
): StackLanes {
  const lanes: StackLane[] = [];
  const claims = new Map<string, number>();
  if (stacks.length === 0) return { lanes, claims, mainlineOid: headOid };

  const tips = new Map<string, string>();
  for (const [oid, refs] of Object.entries(refsByCommit)) {
    for (const ref of refs) if (ref.refType === 'localBranch') tips.set(ref.shorthand, oid);
  }

  /** Add everything reachable from `oid` to `into`, skipping what is there or in `stop`. */
  const addAncestry = (
    oid: string | undefined,
    into: Set<string>,
    stop?: ReadonlySet<string>,
  ): void => {
    const pending = oid === undefined ? [] : [oid];
    while (pending.length > 0) {
      const next = pending.pop()!;
      if (into.has(next) || stop?.has(next)) continue;
      into.add(next);
      pending.push(...(commits.get(next)?.parentIds ?? []));
    }
  };

  for (const stack of stacks) {
    const lane: StackLane = { base: stack.base, segments: [], open: false };
    // Walk stack.base ancestry once per stack (O(V)), then index the declared
    // stack tree with Euler-tour intervals (tin/tout) so ancestor checks are O(1)
    // and each branch walk stops immediately at commits already owned by a
    // declared ancestor (O(N) total across deep linear stacks while keeping
    // cross-sibling merges isolated).
    const baseAncestry = new Set<string>();
    addAncestry(tips.get(stack.base), baseAncestry);

    const childrenOf = new Map<string, string[]>();
    const branchSet = new Set(stack.branches.map((b) => b.name));
    for (const b of stack.branches) {
      const list = childrenOf.get(b.parent) ?? [];
      list.push(b.name);
      childrenOf.set(b.parent, list);
    }

    const tin = new Map<string, number>();
    const toutByTin: number[] = [0];
    const preorder: string[] = [];
    let clock = 0;
    const visitTree = (root: string): void => {
      const stackFrames: Array<{ name: string; entered: boolean }> = [
        { name: root, entered: false },
      ];
      while (stackFrames.length > 0) {
        const frame = stackFrames.pop()!;
        if (frame.entered) {
          toutByTin[tin.get(frame.name)!] = clock;
          continue;
        }
        if (tin.has(frame.name)) continue;
        const entryTime = ++clock;
        tin.set(frame.name, entryTime);
        toutByTin[entryTime] = entryTime;
        if (branchSet.has(frame.name)) preorder.push(frame.name);
        stackFrames.push({ name: frame.name, entered: true });
        const kids = childrenOf.get(frame.name);
        if (kids) {
          for (let i = kids.length - 1; i >= 0; i--) {
            if (!tin.has(kids[i])) stackFrames.push({ name: kids[i], entered: false });
          }
        }
      }
    };
    visitTree(stack.base);
    for (const b of stack.branches) {
      if (!tin.has(b.name)) visitTree(b.name);
    }

    // Only branches that act as a declared parent (or ancestor of one) can ever
    // bound a segment walk.
    const parentOf = new Map(stack.branches.map((b) => [b.name, b.parent]));
    const neededParents = new Set<string>();
    for (const b of stack.branches) {
      if (b.parentMissing || !tips.has(b.name)) continue;
      let cur: string | undefined = b.parent;
      while (cur !== undefined && cur !== stack.base && !neededParents.has(cur)) {
        neededParents.add(cur);
        cur = parentOf.get(cur);
      }
    }

    // Merge two sorted, pairwise-disjoint minimal Euler-tour tin arrays in O(|a| + |b|).
    const mergeMinimalOwners = (a: number[], b: number[]): number[] => {
      if (a === b) return a;
      const merged: number[] = [];
      let i = 0;
      let j = 0;
      while (i < a.length || j < b.length) {
        let nextTin: number;
        if (j >= b.length || (i < a.length && a[i] < b[j])) {
          nextTin = a[i++];
        } else if (i >= a.length || b[j] < a[i]) {
          nextTin = b[j++];
        } else {
          nextTin = a[i++];
          j++;
        }
        const last = merged[merged.length - 1];
        if (last !== undefined && toutByTin[last] >= toutByTin[nextTin]) continue;
        merged.push(nextTin);
      }
      return merged;
    };

    // Map each commit reachable from neededParents (above baseAncestry) to its
    // minimal sorted Euler-tour owner set in a single topological DAG pass so
    // shared chains reuse the same array reference in O(1) per commit.
    const ownersOf = new Map<string, number[]>();
    const reachable = new Set<string>();
    const inDegree = new Map<string, number>();
    const bfsQueue: string[] = [];

    for (const branchName of preorder) {
      if (!neededParents.has(branchName)) continue;
      const tip = tips.get(branchName);
      const bTin = tin.get(branchName);
      if (tip === undefined || bTin === undefined || baseAncestry.has(tip)) continue;
      const existing = ownersOf.get(tip);
      if (!existing) {
        ownersOf.set(tip, [bTin]);
      } else {
        const last = existing[existing.length - 1];
        if (toutByTin[last] < toutByTin[bTin]) existing.push(bTin);
      }
      if (!reachable.has(tip)) {
        reachable.add(tip);
        inDegree.set(tip, 0);
        bfsQueue.push(tip);
      }
    }

    for (let head = 0; head < bfsQueue.length; head++) {
      const u = bfsQueue[head];
      const parentIds = commits.get(u)?.parentIds;
      if (!parentIds) continue;
      for (const p of parentIds) {
        if (baseAncestry.has(p)) continue;
        if (!reachable.has(p)) {
          reachable.add(p);
          inDegree.set(p, 1);
          bfsQueue.push(p);
        } else {
          inDegree.set(p, (inDegree.get(p) ?? 0) + 1);
        }
      }
    }

    const topoQueue: string[] = [];
    for (const v of reachable) {
      if ((inDegree.get(v) ?? 0) === 0) topoQueue.push(v);
    }

    for (let head = 0; head < topoQueue.length; head++) {
      const u = topoQueue[head];
      const uOwners = ownersOf.get(u);
      const parentIds = commits.get(u)?.parentIds;
      if (!uOwners || !parentIds) continue;
      for (const p of parentIds) {
        if (baseAncestry.has(p)) continue;
        const pOwners = ownersOf.get(p);
        if (pOwners === undefined) {
          ownersOf.set(p, uOwners);
        } else if (pOwners !== uOwners) {
          ownersOf.set(p, mergeMinimalOwners(pOwners, uOwners));
        }
        const rem = (inDegree.get(p) ?? 1) - 1;
        inDegree.set(p, rem);
        if (rem === 0) topoQueue.push(p);
      }
    }

    const hasAncestorOwner = (oid: string, branch: string): boolean => {
      const owners = ownersOf.get(oid);
      if (!owners) return false;
      const dTin = tin.get(branch);
      if (dTin === undefined) return false;
      let lo = 0;
      let hi = owners.length - 1;
      let idx = -1;
      while (lo <= hi) {
        const mid = (lo + hi) >>> 1;
        if (owners[mid] <= dTin) {
          idx = mid;
          lo = mid + 1;
        } else {
          hi = mid - 1;
        }
      }
      return idx >= 0 && toutByTin[dTin] <= toutByTin[owners[idx]];
    };

    const inBound = (oid: string, parentName: string): boolean =>
      baseAncestry.has(oid) || hasAncestorOwner(oid, parentName);

    for (const entry of stack.branches) {
      const tipOid = tips.get(entry.name);
      const segment: StackSegment = {
        branch: entry.name,
        parent: entry.parent,
        status: entry.parentMissing ? 'parent-missing' : entry.behind > 0 ? 'needs-restack' : 'current',
        ...(tipOid !== undefined ? { tipOid } : {}),
        oids: [],
      };
      lane.segments.push(segment);

      // Without a parent there is nothing to measure the branch against, so it
      // is only marked, and its commits keep the lanes they would have anyway
      if (tipOid !== undefined && !entry.parentMissing) {
        // The parent tip bounds the walk. When it is not loaded, the number of
        // commits the backend counted on top of it is the only bound there is
        const parentTip = tips.get(entry.parent);
        const parentLoaded = parentTip !== undefined && commits.has(parentTip);
        let budget = parentLoaded ? Infinity : entry.ahead;
        let oid: string | undefined = tipOid;
        while (oid !== undefined && !claims.has(oid) && !inBound(oid, entry.parent) && budget-- > 0) {
          const commit = commits.get(oid);
          if (!commit) {
            lane.open = true;
            break;
          }
          segment.oids.push(oid);
          claims.set(oid, lanes.length);
          oid = commit.parentIds[0];
        }
      }
    }
    lanes.push(lane);
  }

  return { lanes, claims, mainlineOid: mainlineFor(lanes, claims, tips, commits, headOid) };
}

function mainlineFor(
  lanes: StackLane[],
  claims: ReadonlyMap<string, number>,
  tips: ReadonlyMap<string, string>,
  commits: ReadonlyMap<string, CommitLinks>,
  headOid: string | undefined,
): string | undefined {
  const claimedBy = headOid === undefined ? undefined : claims.get(headOid);
  if (claimedBy === undefined) return headOid;
  const base = tips.get(lanes[claimedBy].base);
  if (base !== undefined && !claims.has(base)) return base;
  // The base is gone or not loaded: use the history the stack grew from
  let oid = headOid;
  while (oid !== undefined && claims.has(oid)) oid = commits.get(oid)?.parentIds[0];
  return oid;
}

/** The stack and branch a commit belongs to: its claimed segment, or its tip. */
export function stackBranchOf(
  lanes: readonly StackLane[],
  oid: string | undefined,
): { lane: StackLane; segment: StackSegment } | undefined {
  if (oid === undefined) return undefined;
  let tip: { lane: StackLane; segment: StackSegment } | undefined;
  for (const lane of lanes) {
    for (const segment of lane.segments) {
      if (segment.oids.includes(oid)) return { lane, segment };
      if (segment.tipOid === oid) tip ??= { lane, segment };
    }
  }
  return tip;
}
