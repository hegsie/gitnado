import type { Commit, RefInfo, RefsByCommit } from '../types/git.types.ts';

export interface HistorySelection {
  commit: Commit | null;
  commits: Commit[];
  refs: RefInfo[];
}

/** Loaded history for one host, independent of visible rows and layout coordinates. */
export class HistoryIndex {
  private readonly records = new Map<string, Commit>();
  private children: Map<string, string[]> | undefined;
  private refs: RefsByCommit = {};
  private generation = 0;

  get byOid(): ReadonlyMap<string, Commit> {
    return this.records;
  }

  get refsByCommit(): RefsByCommit {
    return this.refs;
  }

  get revision(): number {
    return this.generation;
  }

  replace(commits: readonly Commit[], refs: RefsByCommit): void {
    this.records.clear();
    this.refs = refs;
    this.append(commits);
  }

  append(commits: readonly Commit[]): void {
    for (const commit of commits) {
      this.records.set(commit.oid, commit);
    }
    this.children = undefined;
    this.generation++;
  }

  get headOid(): string | undefined {
    for (const [oid, refs] of Object.entries(this.refs)) {
      if (refs.some((ref) => ref.isHead)) return oid;
    }
    return undefined;
  }

  /** Build reverse edges only when a view needs them, including at page boundaries. */
  childrenOf(oid: string): readonly string[] {
    if (!this.children) {
      this.children = new Map();
      for (const commit of this.records.values()) {
        for (const parent of commit.parentIds) {
          const children = this.children.get(parent);
          if (children) children.push(commit.oid);
          else this.children.set(parent, [commit.oid]);
        }
      }
    }
    return this.children.get(oid) ?? [];
  }

  /** Inclusive walk. Missing tips or parents are boundaries, not roots. */
  ancestry(tips: readonly string[]): { loaded: Set<string>; missing: Set<string> } {
    const loaded = new Set<string>();
    const missing = new Set<string>();
    const stack = [...tips];
    while (stack.length) {
      const oid = stack.pop()!;
      if (loaded.has(oid)) continue;
      const commit = this.records.get(oid);
      if (!commit) {
        missing.add(oid);
        continue;
      }
      loaded.add(oid);
      for (const parent of commit.shallowParentIds ?? []) missing.add(parent);
      for (const parent of commit.parentIds) stack.push(parent);
    }
    return { loaded, missing };
  }

  /** Loaded contributions only. A boundary on either side makes the result provisional. */
  mergeAncestry(
    oid: string,
  ): { incoming: Set<string>; shared: Set<string>; missing: Set<string> } | null {
    const merge = this.records.get(oid);
    if (!merge || merge.parentIds.length < 2) return null;

    const [first, ...others] = merge.parentIds;
    const mainline = this.ancestry([first]);
    const incoming = this.ancestry(others);
    const shared = new Set<string>();
    for (const candidate of incoming.loaded) {
      if (mainline.loaded.has(candidate)) {
        shared.add(candidate);
        incoming.loaded.delete(candidate);
      }
    }
    return {
      incoming: incoming.loaded,
      shared,
      missing: new Set([...mainline.missing, ...incoming.missing]),
    };
  }

  /** null means no restriction; an empty set means no visible loaded commits. */
  visibleOids(hiddenBranches: ReadonlySet<string>): ReadonlySet<string> | null {
    if (!hiddenBranches.size) return null;
    const tips = new Set<string>();
    let hasBranches = false;
    for (const [oid, refs] of Object.entries(this.refs)) {
      for (const ref of refs) {
        const branch = ref.refType === 'localBranch' || ref.refType === 'remoteBranch';
        if (branch) hasBranches = true;
        if (ref.isHead || ref.refType === 'tag' || (branch && !hiddenBranches.has(ref.shorthand))) {
          tips.add(oid);
        }
      }
    }
    return hasBranches ? this.ancestry([...tips]).loaded : null;
  }

  resolveSelection(
    primaryOid: string | undefined,
    selectedOids: ReadonlySet<string>,
  ): HistorySelection {
    const commits: Commit[] = [];
    for (const oid of selectedOids) {
      const commit = this.records.get(oid);
      if (commit) commits.push(commit);
    }
    const primary = primaryOid === undefined ? undefined : this.records.get(primaryOid);
    return {
      commit: primary ?? null,
      commits,
      refs: primary ? (this.refs[primary.oid] ?? []) : [],
    };
  }
}
