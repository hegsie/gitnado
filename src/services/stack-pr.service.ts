/**
 * Stacked pull requests (roadmap 4.3, #616): one request per level of a stack,
 * each based on the branch below it, each carrying a stack table that links
 * the whole stack.
 *
 * Planning is read-only (it lists the provider's open requests). Syncing then
 * creates the missing requests bottom-up, retargets any whose base no longer
 * matches the stack (e.g. after the bottom one merged and a restack moved the
 * next branch onto `main`), and rewrites the stack table in every one.
 */
import * as gitService from './git.service.ts';
import {
  createPullRequestFor,
  getPullRequestBody,
  listOpenPullRequestsWithCoverage,
  listMergedPullRequestsWithCoverage,
  updatePullRequestFor,
  type PullRequestProviderTarget,
  type SidebarPullRequest,
} from './pull-request.service.ts';
import { renderStackSection, spliceStackSection, type StackPrRef } from '../utils/stack-pr-table.ts';
import { withoutMergedBranches } from '../utils/stack-navigation.ts';
import type { Branch, Stack } from '../types/git.types.ts';
import type { CommandResult } from '../types/api.types.ts';

export type StackPrAction = 'create' | 'retarget' | 'refresh' | 'skip';

export interface StackPrStep {
  branch: string;
  /** The base the request should have: the branch's stack parent. */
  base: string;
  action: StackPrAction;
  /** The existing request, when there is one. */
  existing?: SidebarPullRequest;
  /** Why a branch is skipped. */
  reason?: string;
  /** Skipped because its request landed; the branches on it move down. */
  merged?: boolean;
  /** Skipped because multiple open requests matched this branch. */
  ambiguous?: boolean;
}

/** How many recently landed requests are searched for a branch without one. */
const MERGED_LOOKUP_SIZE = 50;

/** Minimum length for an abbreviated commit SHA (Bitbucket returns 12-char hashes). */
const MIN_SHORT_SHA_LEN = 12;

/**
 * Compare two commit SHAs, accepting a prefix match when one side is an
 * abbreviated hash of at least 12 characters (as Bitbucket returns).
 */
export function commitsMatch(a: string | undefined, b: string | undefined): boolean {
  if (!a || !b) return false;
  const left = a.toLowerCase();
  const right = b.toLowerCase();
  if (left === right) return true;
  const shorter = left.length < right.length ? left : right;
  const longer = left.length < right.length ? right : left;
  return shorter.length >= MIN_SHORT_SHA_LEN && longer.startsWith(shorter);
}

export interface StackPrOutcome {
  branch: string;
  action: StackPrAction;
  ok: boolean;
  number?: number;
  url?: string;
  error?: string;
}

function remoteName(target: PullRequestProviderTarget): string | undefined {
  return (target.github ?? target.gitlab ?? target.bitbucket ?? target.ado)?.remoteName;
}

function tracksTarget(branch: Branch | undefined, target: PullRequestProviderTarget): boolean {
  const remote = remoteName(target);
  return !!branch?.upstream && (!remote || branch.upstream === `${remote}/${branch.shorthand}`);
}

/**
 * Branches whose request already landed. A branch counts only when a merged
 * request's head is the very commit the branch points at: one that has moved on
 * since holds new work and gets a request of its own.
 */
async function findMergedBranches(
  stack: Stack,
  branches: Map<string, Branch>,
  requests: SidebarPullRequest[],
  target: PullRequestProviderTarget,
  token: string | null,
  justMerged: string | null = null,
): Promise<CommandResult<Set<string>>> {
  const merged = new Set<string>();
  const unknownSet = new Set(
    stack.branches
      .filter(
        (entry) =>
          entry.name !== justMerged &&
          tracksTarget(branches.get(entry.name), target) &&
          !requests.some((r) => r.sourceBranch === entry.name),
      )
      .map((entry) => entry.name),
  );
  if (unknownSet.size === 0) {
    if (justMerged) merged.add(justMerged);
    return { success: true, data: merged };
  }
  const parentOf = new Map(stack.branches.map((b) => [b.name, b.parent]));
  const resolved = new Set<string>();
  if (justMerged) resolved.add(justMerged);

  const effectiveBaseOf = (name: string): string => {
    let parent = parentOf.get(name) ?? stack.base;
    const seen = new Set<string>([name]);
    while (resolved.has(parent) && !seen.has(parent)) {
      seen.add(parent);
      parent = parentOf.get(parent) ?? stack.base;
    }
    return parent;
  };

  // Query each eligible branch individually using the provider's source-branch
  // filter. Branches blocked by a non-merged ancestor (e.g. an open parent PR)
  // cannot collapse to `stack.base` and are never queried, and new branches in
  // large repos return an empty first page instead of scanning repo history.
  const checked = new Set<string>();
  let progressed = true;
  while (progressed) {
    progressed = false;
    for (const entry of stack.branches) {
      if (!unknownSet.has(entry.name) || checked.has(entry.name)) continue;
      const tip = branches.get(entry.name)?.targetOid;
      if (effectiveBaseOf(entry.name) !== stack.base || !tip) continue;
      checked.add(entry.name);
      const matchesTip = (items: SidebarPullRequest[]): boolean =>
        items.some(
          (r) =>
            !r.isCrossRepository &&
            r.state === 'merged' &&
            r.sourceBranch === entry.name &&
            r.targetBranch === stack.base &&
            commitsMatch(r.headSha, tip),
        );
      const landed = await listMergedPullRequestsWithCoverage(
        target,
        token,
        MERGED_LOOKUP_SIZE,
        true,
        matchesTip,
        entry.name,
      );
      if (!landed.success) return { success: false, error: landed.error };
      if (matchesTip(landed.data?.items ?? [])) {
        resolved.add(entry.name);
        progressed = true;
      } else if (landed.data?.truncated) {
        return {
          success: false,
          error: {
            code: 'OPERATION_FAILED',
            message: `Could not verify whether ${entry.name} has merged because the provider returned more closed ${target.itemNounPlural} than the lookup limit.`,
          },
        };
      }
    }
  }
  return { success: true, data: resolved };
}

/**
 * What syncing would do, without changing anything on the provider.
 *
 * `justMerged` names a branch whose request the caller has just merged, so the
 * plan does not depend on the provider's listings having caught up.
 */
export async function planStackPullRequests(
  stack: Stack,
  branches: Map<string, Branch>,
  target: PullRequestProviderTarget,
  token: string | null,
  justMerged: string | null = null,
): Promise<CommandResult<StackPrStep[]>> {
  const open = await listOpenPullRequestsWithCoverage(target, token, 100, true);
  if (!open.success) return { success: false, error: open.error };
  let openItems = open.data?.items ?? [];
  if (open.data?.truncated) {
    // When the repo has more open requests than the global page cap, query
    // each stack branch directly by source branch so unseen PRs are not missed.
    const byKey = new Map<string, SidebarPullRequest>();
    for (const entry of stack.branches) {
      if (entry.name === justMerged || !tracksTarget(branches.get(entry.name), target)) continue;
      const filtered = await listOpenPullRequestsWithCoverage(target, token, 100, true, entry.name);
      if (!filtered.success) return { success: false, error: filtered.error };
      if (filtered.data?.truncated) {
        return {
          success: false,
          error: {
            code: 'OPERATION_FAILED',
            message: `Could not list all open ${target.itemNounPlural} for ${entry.name} because the provider returned more results than the lookup limit.`,
          },
        };
      }
      for (const item of filtered.data?.items ?? []) {
        byKey.set(item.key, item);
      }
    }
    openItems = [...byKey.values()];
  }
  const requests = openItems.filter(
    (r) => !r.isCrossRepository && r.sourceBranch !== justMerged,
  );

  const landed = await findMergedBranches(stack, branches, requests, target, token, justMerged);
  if (!landed.success) return { success: false, error: landed.error };
  const merged = landed.data ?? new Set<string>();
  if (justMerged) merged.add(justMerged);
  const remaining = new Map(withoutMergedBranches(stack, merged).branches.map((b) => [b.name, b]));

  const skipped = new Set<string>();
  const steps = stack.branches.map((declared): StackPrStep => {
    const entry = remaining.get(declared.name);
    if (!entry) {
      return { branch: declared.name, base: declared.parent, action: 'skip', reason: 'it is already merged', merged: true };
    }
    const skip = (reason: string): StackPrStep => {
      skipped.add(entry.name);
      return { branch: entry.name, base: entry.parent, action: 'skip', reason };
    };
    if (entry.parentMissing) return skip(`its parent ${entry.parent} no longer exists`);
    if (skipped.has(entry.parent)) return skip(`${entry.parent} below it has no ${target.itemNoun}`);
    if (!branches.get(entry.name)?.upstream) return skip('it has not been pushed yet');
    if (!tracksTarget(branches.get(entry.name), target)) {
      return skip(`it does not track ${remoteName(target)}/${entry.name}`);
    }
    const matches = requests.filter((r) => r.sourceBranch === entry.name);
    if (matches.length > 1) {
      skipped.add(entry.name);
      return {
        branch: entry.name,
        base: entry.parent,
        action: 'skip',
        reason: `multiple open ${target.itemNoun}s exist for ${entry.name}`,
        ambiguous: true,
      };
    }
    const existing = matches[0];
    if (!existing) return { branch: entry.name, base: entry.parent, action: 'create' };
    return {
      branch: entry.name,
      base: entry.parent,
      action: existing.targetBranch === entry.parent ? 'refresh' : 'retarget',
      existing,
    };
  });
  return { success: true, data: steps };
}

/** The open requests at the bottom of a stack: the only ones to merge next. */
export function bottomRequests(stack: Stack, steps: StackPrStep[]): StackPrStep[] {
  return steps.filter((s) => s.base === stack.base && s.existing);
}

/**
 * The plan for after a merge: the same sync, minus opening requests. The user
 * confirmed a merge and what it moves, not new requests for branches above it.
 */
export function withoutCreating(steps: StackPrStep[], noun: string): StackPrStep[] {
  return steps.map((s) =>
    s.action === 'create' ? { ...s, action: 'skip', reason: `it has no ${noun} yet` } : s,
  );
}

async function titleFor(repoPath: string, branch: Branch | undefined, fallback: string): Promise<string> {
  if (!branch?.targetOid) return fallback;
  const commit = await gitService.getCommit(repoPath, branch.targetOid);
  return commit.success && commit.data?.summary ? commit.data.summary : fallback;
}

/** Carry out a plan: create, retarget and refresh the stack table everywhere. */
export async function syncStackPullRequests(
  repoPath: string,
  declaredStack: Stack,
  branches: Map<string, Branch>,
  steps: StackPrStep[],
  target: PullRequestProviderTarget,
  token: string | null,
): Promise<StackPrOutcome[]> {
  const refPrefix = target.provider === 'gitlab' ? '!' : '#';
  const stack = withoutMergedBranches(
    declaredStack,
    new Set(steps.filter((s) => s.merged).map((s) => s.branch)),
  );
  const known = new Map<string, StackPrRef & { title: string }>();
  for (const s of steps) {
    if (s.existing) known.set(s.branch, { number: s.existing.number, url: s.existing.url, title: s.existing.title });
  }
  const outcomes = new Map<string, StackPrOutcome>();

  // 1. Create the missing requests bottom-up, so each one's base exists.
  for (const s of steps) {
    if (s.action === 'skip') {
      outcomes.set(s.branch, { branch: s.branch, action: 'skip', ok: !s.ambiguous, error: s.reason });
      continue;
    }
    if (s.action !== 'create') continue;
    const title = await titleFor(repoPath, branches.get(s.branch), s.branch);
    const created = await createPullRequestFor(target, token, {
      head: s.branch,
      base: s.base,
      title,
      body: renderStackSection(stack, known, s.branch, refPrefix),
    });
    if (created.success && created.data) {
      known.set(s.branch, { ...created.data, title });
      outcomes.set(s.branch, { branch: s.branch, action: 'create', ok: true, ...created.data });
    } else {
      outcomes.set(s.branch, { branch: s.branch, action: 'create', ok: false, error: created.error?.message ?? 'Unknown error' });
    }
  }

  // 2. Every request now known gets the complete table; existing ones also
  //    get their base corrected.
  for (const s of steps) {
    const pr = known.get(s.branch);
    if (!pr || s.action === 'skip') continue;
    const prior = outcomes.get(s.branch);
    if (prior && !prior.ok) continue;
    const current = await getPullRequestBody(target, token, pr.number);
    const fail = (message: string) =>
      outcomes.set(s.branch, { branch: s.branch, action: s.action, ok: false, number: pr.number, url: pr.url, error: message });
    if (!current.success) {
      fail(current.error?.message ?? 'Could not read the description');
      continue;
    }
    const body = spliceStackSection(current.data, renderStackSection(stack, known, s.branch, refPrefix));
    const updated = await updatePullRequestFor(target, token, pr, {
      body,
      base: s.action === 'retarget' ? s.base : undefined,
    });
    if (!updated.success) {
      fail(updated.error?.message ?? 'Unknown error');
      continue;
    }
    if (!prior) outcomes.set(s.branch, { branch: s.branch, action: s.action, ok: true, number: pr.number, url: pr.url });
  }

  return steps.map((s) => outcomes.get(s.branch) ?? { branch: s.branch, action: s.action, ok: true });
}

/** One-line summary of a sync for a toast. */
export function summarizeStackSync(outcomes: StackPrOutcome[], noun: string): { message: string; ok: boolean } {
  const count = (a: StackPrAction) => outcomes.filter((o) => o.ok && o.action === a).length;
  const failed = outcomes.filter((o) => !o.ok);
  const skipped = outcomes.filter((o) => o.ok && o.action === 'skip');
  const parts: string[] = [];
  const created = count('create');
  const retargeted = count('retarget');
  const refreshed = count('refresh');
  const plural = (n: number) => `${n} ${noun}${n === 1 ? '' : 's'}`;
  if (created) parts.push(`created ${plural(created)}`);
  if (retargeted) parts.push(`retargeted ${plural(retargeted)}`);
  if (refreshed) parts.push(`updated ${plural(refreshed)}`);
  if (skipped.length) parts.push(`skipped ${skipped.map((o) => `${o.branch} (${o.error})`).join(', ')}`);
  if (failed.length) parts.push(`failed: ${failed.map((o) => `${o.branch}: ${o.error}`).join('; ')}`);
  const text = parts.length ? parts.join(', ') : 'nothing to do';
  return { message: `Stack ${noun}s: ${text}`, ok: failed.length === 0 };
}
