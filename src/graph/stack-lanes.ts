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

  // Compute topological post-order ranks once across all loaded commits so
  // every child has strictly greater rank than all its parents. Each stack
  // then computes `ancestors(stackTips) \ ancestors(baseTip)` via a max-rank
  // frontier walk (like `git rev-list`), stopping as soon as all stack tips
  // reach the base instead of re-scanning shared repo history per stack.
  const topoRank = new Map<string, number>();
  let nextRank = 0;
  for (const oid of commits.keys()) {
    if (topoRank.has(oid)) continue;
    const dfs: Array<{ oid: string; expanded: boolean }> = [{ oid, expanded: false }];
    while (dfs.length > 0) {
      const frame = dfs.pop()!;
      if (frame.expanded) {
        if (topoRank.get(frame.oid) === 0) {
          topoRank.set(frame.oid, ++nextRank);
        }
        continue;
      }
      if (topoRank.has(frame.oid)) continue;
      topoRank.set(frame.oid, 0);
      dfs.push({ oid: frame.oid, expanded: true });
      const parents = commits.get(frame.oid)?.parentIds;
      if (parents) {
        for (const p of parents) {
          if (!topoRank.has(p)) dfs.push({ oid: p, expanded: false });
        }
      }
    }
  }

  const rankOf = (oid: string): number => topoRank.get(oid) ?? 0;

  const commitsAboveBase = (
    firstParentTips: string[],
    fullAncestryTips: string[],
    baseTip: string | undefined,
  ): Set<string> => {
    const above = new Set<string>();
    const INTERESTING_FIRST = 1;
    const INTERESTING_FULL = 2;
    const UNINTERESTING = 3;
    const state = new Map<string, number>();
    const heap: string[] = [];
    const pushHeap = (oid: string): void => {
      let i = heap.length;
      heap.push(oid);
      const r = rankOf(oid);
      while (i > 0) {
        const parent = (i - 1) >> 1;
        if (rankOf(heap[parent]) >= r) break;
        heap[i] = heap[parent];
        i = parent;
      }
      heap[i] = oid;
    };
    const popHeap = (): string => {
      const top = heap[0];
      const last = heap.pop()!;
      if (heap.length > 0) {
        let i = 0;
        const r = rankOf(last);
        const len = heap.length;
        while (true) {
          const left = i * 2 + 1;
          const right = left + 1;
          let best = i;
          let bestRank = r;
          if (left < len && rankOf(heap[left]) > bestRank) {
            best = left;
            bestRank = rankOf(heap[left]);
          }
          if (right < len && rankOf(heap[right]) > bestRank) {
            best = right;
          }
          if (best === i) break;
          heap[i] = heap[best];
          i = best;
        }
        heap[i] = last;
      }
      return top;
    };

    let interestingCount = 0;
    if (baseTip !== undefined) {
      state.set(baseTip, UNINTERESTING);
      pushHeap(baseTip);
    }
    for (const tip of fullAncestryTips) {
      const existing = state.get(tip);
      if (existing === UNINTERESTING || existing === INTERESTING_FULL) continue;
      state.set(tip, INTERESTING_FULL);
      if (existing === undefined) {
        interestingCount += 1;
        pushHeap(tip);
      }
    }
    for (const tip of firstParentTips) {
      if (state.has(tip)) continue;
      state.set(tip, INTERESTING_FIRST);
      interestingCount += 1;
      pushHeap(tip);
    }

    while (interestingCount > 0 && heap.length > 0) {
      const u = popHeap();
      const s = state.get(u);
      const parents = commits.get(u)?.parentIds;
      if (s === UNINTERESTING) {
        if (!parents) continue;
        for (const p of parents) {
          const ps = state.get(p);
          if (ps === INTERESTING_FIRST || ps === INTERESTING_FULL) {
            interestingCount -= 1;
            state.set(p, UNINTERESTING);
          } else if (ps === undefined) {
            state.set(p, UNINTERESTING);
            pushHeap(p);
          }
        }
      } else if (s === INTERESTING_FULL) {
        interestingCount -= 1;
        above.add(u);
        if (!parents) continue;
        for (const p of parents) {
          const ps = state.get(p);
          if (ps === INTERESTING_FIRST) {
            state.set(p, INTERESTING_FULL);
          } else if (ps === undefined) {
            state.set(p, INTERESTING_FULL);
            interestingCount += 1;
            pushHeap(p);
          }
        }
      } else if (s === INTERESTING_FIRST) {
        interestingCount -= 1;
        above.add(u);
        const fp = parents?.[0];
        if (fp !== undefined && !state.has(fp)) {
          state.set(fp, INTERESTING_FIRST);
          interestingCount += 1;
          pushHeap(fp);
        }
      }
    }
    return above;
  };

  for (const stack of stacks) {
    const lane: StackLane = { base: stack.base, segments: [], open: false };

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

    const firstParentTips: string[] = [];
    const fullAncestryTips: string[] = [];
    for (const b of stack.branches) {
      const t = tips.get(b.name);
      if (t === undefined) continue;
      firstParentTips.push(t);
      if (neededParents.has(b.name)) fullAncestryTips.push(t);
    }
    const aboveBase = commitsAboveBase(
      firstParentTips,
      fullAncestryTips,
      tips.get(stack.base),
    );

    // Persistent treap of minimal, pairwise-disjoint Euler-tour [tin, tout]
    // intervals. Reference-preserving splits and sharing-aware treap union skip
    // identical shared subtrees in O(1), keeping single-fork, staggered fan-in,
    // and reconverging-diamond histories O(N log K) in time and memory.
    interface OwnerNode {
      readonly tin: number;
      readonly tout: number;
      readonly prio: number;
      readonly left: OwnerNode | null;
      readonly right: OwnerNode | null;
    }

    const ownerPrio = (k: number): number => {
      let h = Math.imul(k ^ 0x9e3779b9, 0x85ebca6b);
      h = Math.imul(h ^ (h >>> 13), 0xc2b2ae35);
      return (h ^ (h >>> 16)) >>> 0;
    };

    const makeOwnerNode = (
      t: number,
      out: number,
      prio: number,
      left: OwnerNode | null,
      right: OwnerNode | null,
    ): OwnerNode => ({
      tin: t,
      tout: out,
      prio,
      left,
      right,
    });

    const hasAncestorInTree = (
      root: OwnerNode | null,
      dTin: number,
      dTout: number,
    ): boolean => {
      let best: OwnerNode | null = null;
      let cur = root;
      while (cur !== null) {
        if (cur.tin <= dTin) {
          best = cur;
          cur = cur.right;
        } else {
          cur = cur.left;
        }
      }
      return best !== null && dTout <= best.tout;
    };

    const splitLt = (
      node: OwnerNode | null,
      key: number,
    ): [OwnerNode | null, OwnerNode | null] => {
      if (node === null) return [null, null];
      if (node.tin < key) {
        const [rl, rr] = splitLt(node.right, key);
        return [
          rl === node.right ? node : makeOwnerNode(node.tin, node.tout, node.prio, node.left, rl),
          rr,
        ];
      }
      const [ll, lr] = splitLt(node.left, key);
      return [
        ll,
        lr === node.left ? node : makeOwnerNode(node.tin, node.tout, node.prio, lr, node.right),
      ];
    };

    const splitLe = (
      node: OwnerNode | null,
      key: number,
    ): [OwnerNode | null, OwnerNode | null] => {
      if (node === null) return [null, null];
      if (node.tin <= key) {
        const [rl, rr] = splitLe(node.right, key);
        return [
          rl === node.right ? node : makeOwnerNode(node.tin, node.tout, node.prio, node.left, rl),
          rr,
        ];
      }
      const [ll, lr] = splitLe(node.left, key);
      return [
        ll,
        lr === node.left ? node : makeOwnerNode(node.tin, node.tout, node.prio, lr, node.right),
      ];
    };

    const joinTrees = (a: OwnerNode | null, b: OwnerNode | null): OwnerNode | null => {
      if (a === null) return b;
      if (b === null) return a;
      if (a.prio >= b.prio) {
        const right = joinTrees(a.right, b);
        return right === a.right ? a : makeOwnerNode(a.tin, a.tout, a.prio, a.left, right);
      }
      const left = joinTrees(a, b.left);
      return left === b.left ? b : makeOwnerNode(b.tin, b.tout, b.prio, left, b.right);
    };

    const insertOwner = (
      root: OwnerNode | null,
      bTin: number,
      bTout: number,
    ): OwnerNode => {
      if (root !== null && hasAncestorInTree(root, bTin, bTout)) return root;
      const [left, rest] = splitLt(root, bTin);
      const [, right] = splitLe(rest, bTout);
      const fresh = makeOwnerNode(bTin, bTout, ownerPrio(bTin), null, null);
      return joinTrees(joinTrees(left, fresh), right)!;
    };

    const hasStrictAncestorInTree = (
      root: OwnerNode | null,
      dTin: number,
      dTout: number,
    ): boolean => {
      let cur = root;
      let best: OwnerNode | null = null;
      while (cur !== null) {
        if (cur.tin <= dTin) {
          best = cur;
          cur = cur.right;
        } else {
          cur = cur.left;
        }
      }
      return best !== null && dTout <= best.tout && (best.tin < dTin || best.tout > dTout);
    };

    const unionOwnerTrees = (
      a: OwnerNode | null,
      b: OwnerNode | null,
    ): OwnerNode | null => {
      if (a === null) return b;
      if (b === null || a === b) return a;
      if (a.tin === b.tin) {
        // The same branch heads both trees. Taking it out and joining the rest
        // would copy the nodes around it and hide the subtrees they share
        const left = unionOwnerTrees(a.left, b.left);
        const right = unionOwnerTrees(a.right, b.right);
        if (left === a.left && right === a.right) return a;
        if (left === b.left && right === b.right) return b;
        return makeOwnerNode(a.tin, a.tout, a.prio, left, right);
      }
      if (a.prio < b.prio) {
        const tmp = a;
        a = b;
        b = tmp;
      }
      // Only drop `a` when `b` holds a strict ancestor interval; for an
      // identical interval, splitLt/splitLe discards `b`'s duplicate root
      // while preserving shared left/right subtrees by reference (O(1) skip).
      if (hasStrictAncestorInTree(b, a.tin, a.tout)) {
        return unionOwnerTrees(joinTrees(a.left, a.right), b);
      }
      const [bLeft, bRest] = splitLt(b, a.tin);
      const [, bRight] = splitLe(bRest, a.tout);
      const left = unionOwnerTrees(a.left, bLeft);
      const right = unionOwnerTrees(a.right, bRight);
      if (left === a.left && right === a.right) return a;
      return makeOwnerNode(a.tin, a.tout, a.prio, left, right);
    };

    // Map each commit reachable from neededParents (above baseAncestry) to its
    // minimal persistent Euler-tour owner tree in a single topological DAG pass.
    const ownersOf = new Map<string, OwnerNode>();
    const reachable = new Set<string>();
    const inDegree = new Map<string, number>();
    const bfsQueue: string[] = [];

    for (const branchName of preorder) {
      if (!neededParents.has(branchName)) continue;
      const tip = tips.get(branchName);
      const bTin = tin.get(branchName);
      if (tip === undefined || bTin === undefined || !aboveBase.has(tip)) continue;
      ownersOf.set(tip, insertOwner(ownersOf.get(tip) ?? null, bTin, toutByTin[bTin]));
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
        if (!aboveBase.has(p)) continue;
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
        if (!aboveBase.has(p)) continue;
        const pOwners = ownersOf.get(p);
        if (pOwners === undefined) {
          ownersOf.set(p, uOwners);
        } else if (pOwners !== uOwners) {
          ownersOf.set(p, unionOwnerTrees(pOwners, uOwners)!);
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
      return hasAncestorInTree(owners, dTin, toutByTin[dTin]);
    };

    const inBound = (oid: string, parentName: string): boolean =>
      !aboveBase.has(oid) || hasAncestorOwner(oid, parentName);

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
