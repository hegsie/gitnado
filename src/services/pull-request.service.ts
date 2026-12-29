/**
 * Shared hosting-provider pull/merge request access for the sidebar.
 *
 * The four provider dialogs (`gn-github-dialog` and friends) each own a full
 * account picker, connection flow and create form. This module is deliberately
 * NOT another copy of that: it is the thin, read-only slice the sidebar needs —
 * "which provider is this repository on", "what token do we have for it", and
 * "list its open requests" — normalised into one shape so the sidebar renders
 * one list instead of four.
 *
 * Everything here routes through `git.service`, so the provider network calls
 * stay behind the same offline-mode / allowlist gate as every other provider
 * call (see `invokeProviderCommand`). The `detect_*_repo` commands are NOT
 * gated: they only read the repository's own remote configuration and make no
 * network call.
 */

import * as gitService from './git.service.ts';
import type {
  DetectedAdoRepo,
  DetectedBitbucketRepo,
  DetectedGitHubRepo,
  DetectedGitLabRepo,
  ExpectedPullRequest,
  ProviderUserStatus,
  PullRequestMergeInfo,
  PullRequestMergeResult,
} from './git.service.ts';
import type { CommandResult } from '../types/api.types.ts';
import * as credentialService from './credential.service.ts';
import {
  getAccountById,
  getActiveProfilePreferredAccount,
  unifiedProfileStore,
} from '../stores/unified-profile.store.ts';
import * as unifiedProfileService from './unified-profile.service.ts';

/** The hosting providers that can back the sidebar's request list. */
export type PullRequestProviderId = 'github' | 'gitlab' | 'bitbucket' | 'azure-devops';

/** A detected provider plus the coordinates its API calls need. */
export interface PullRequestProviderTarget {
  provider: PullRequestProviderId;
  /** Display name, e.g. "GitLab". */
  providerName: string;
  /** "pull request" everywhere except GitLab, which calls them merge requests. */
  itemNoun: string;
  /** Plural of {@link itemNoun}. */
  itemNounPlural: string;
  /** Title-case plural used for headings, e.g. "Merge Requests". */
  itemNounTitle: string;
  /** Human label for the detected repository, e.g. "owner/repo". */
  repoLabel: string;
  github?: DetectedGitHubRepo;
  gitlab?: DetectedGitLabRepo;
  bitbucket?: DetectedBitbucketRepo;
  ado?: DetectedAdoRepo;
}

/** One open request, normalised across the four providers. */
export interface SidebarPullRequest {
  /** Stable identity for list keying: provider id + number. */
  key: string;
  /** The number the provider shows the user (`number` / `iid` / `id`). */
  number: number;
  title: string;
  /** Display name or login of whoever opened it; empty when unknown. */
  author: string;
  /** Web URL, opened in the browser on click. */
  url: string;
  sourceBranch: string;
  targetBranch: string;
  draft: boolean;
  /** Optional head commit SHA when provided by the hosting API. */
  headSha?: string;
  /** True when the source branch lives in a fork rather than the target repo. */
  isCrossRepository?: boolean;
  /** Optional normalized PR state ('open' | 'closed' | 'merged'). */
  state?: 'open' | 'closed' | 'merged';
  /** ISO-8601 timestamp when a merged PR landed, when provided by the API. */
  mergedAt?: string;
  /**
   * Short merge/review status, ONLY where the provider's existing list command
   * already returns one (GitHub's `mergeable`, GitLab's `mergeStatus`). Null
   * everywhere else rather than invented — the alternative would be a second
   * API round trip per row.
   */
  status: string | null;
}

/** Number of open requests fetched for the sidebar list. */
const SIDEBAR_PAGE_SIZE = 30;

/**
 * Provider detection cache, keyed by repository path.
 *
 * Detection reads the repo's remotes over IPC (four commands), and both the
 * sidebar list and the branch context menu need the answer. Caching it keeps
 * the context menu's "Create pull request…" entry from having to resolve
 * asynchronously under the user's cursor, and keeps an expanded list section
 * from re-detecting on every refresh.
 */
const detectionCache = new Map<string, PullRequestProviderTarget | null>();
/** In-flight detections, so concurrent callers share one round of IPC. */
const detectionInFlight = new Map<string, Promise<PullRequestProviderTarget | null>>();

/**
 * Forget cached detection. Called when a repository's remotes may have changed
 * (a `repository-refresh`), because adding or re-pointing `origin` changes the
 * answer and a stale "no provider" would silently disable the menu entry.
 */
export function invalidateProviderDetection(repoPath?: string): void {
  if (repoPath) {
    detectionCache.delete(repoPath);
    detectionInFlight.delete(repoPath);
  } else {
    detectionCache.clear();
    detectionInFlight.clear();
  }
}

/** Strip `refs/heads/` from an Azure DevOps ref name for display. */
function shortRef(refName: string): string {
  return refName.replace(/^refs\/heads\//, '');
}

/**
 * Which hosting provider backs this repository, or null when none is detected.
 *
 * Order matches `detectRepositoryIntegration` in git.service so the two never
 * disagree about a repo that somehow matches more than one provider.
 */
export async function detectPullRequestProvider(
  repoPath: string,
  options?: { force?: boolean },
): Promise<PullRequestProviderTarget | null> {
  if (!repoPath) return null;
  if (options?.force) {
    detectionCache.delete(repoPath);
    detectionInFlight.delete(repoPath);
  } else {
    if (detectionCache.has(repoPath)) return detectionCache.get(repoPath) ?? null;
    const pending = detectionInFlight.get(repoPath);
    if (pending) return pending;
  }

  const run = (async (): Promise<PullRequestProviderTarget | null> => {
    const [github, ado, gitlab, bitbucket] = await Promise.all([
      gitService.detectGitHubRepo(repoPath),
      gitService.detectAdoRepo(repoPath),
      gitService.detectGitLabRepo(repoPath),
      gitService.detectBitbucketRepo(repoPath),
    ]);

    let target: PullRequestProviderTarget | null = null;
    if (github.success && github.data) {
      target = {
        provider: 'github',
        providerName: 'GitHub',
        itemNoun: 'pull request',
        itemNounPlural: 'pull requests',
        itemNounTitle: 'Pull Requests',
        repoLabel: `${github.data.owner}/${github.data.repo}`,
        github: github.data,
      };
    } else if (ado.success && ado.data) {
      target = {
        provider: 'azure-devops',
        providerName: 'Azure DevOps',
        itemNoun: 'pull request',
        itemNounPlural: 'pull requests',
        itemNounTitle: 'Pull Requests',
        repoLabel: `${ado.data.project}/${ado.data.repository}`,
        ado: ado.data,
      };
    } else if (gitlab.success && gitlab.data) {
      target = {
        provider: 'gitlab',
        providerName: 'GitLab',
        itemNoun: 'merge request',
        itemNounPlural: 'merge requests',
        itemNounTitle: 'Merge Requests',
        repoLabel: gitlab.data.projectPath,
        gitlab: gitlab.data,
      };
    } else if (bitbucket.success && bitbucket.data) {
      target = {
        provider: 'bitbucket',
        providerName: 'Bitbucket',
        itemNoun: 'pull request',
        itemNounPlural: 'pull requests',
        itemNounTitle: 'Pull Requests',
        repoLabel: `${bitbucket.data.workspace}/${bitbucket.data.repoSlug}`,
        bitbucket: bitbucket.data,
      };
    }

    detectionCache.set(repoPath, target);
    return target;
  })();

  detectionInFlight.set(repoPath, run);
  try {
    return await run;
  } finally {
    detectionInFlight.delete(repoPath);
  }
}

/**
 * The token the sidebar should use for this provider, or null when the user
 * has not connected an account for it.
 *
 * Mirrors each dialog's own `getSelectedAccountToken()`: the profile's
 * preferred account first (falling back to the global default), refreshed when
 * an OAuth access token is near expiry. GitHub and Azure DevOps additionally
 * fall back to their legacy single-account credential, exactly as their dialogs
 * do, so a user who never migrated is not told they are disconnected.
 */
export async function getProviderToken(
  target: PullRequestProviderTarget,
): Promise<string | null> {
  // Every provider dialog loads the unified profiles before reading accounts.
  // The sidebar can ask earlier than that -- before the app's own
  // initialisation has finished, or while a profile migration is pending -- and
  // an unloaded store would report a connected user as "not connected".
  if (unifiedProfileStore.getState().accounts.length === 0) {
    await unifiedProfileService.loadUnifiedProfiles();
  }

  switch (target.provider) {
    case 'github': {
      // getGitHubToken() already resolves account-then-legacy for GitHub.
      const result = await gitService.getGitHubToken();
      return result.success ? (result.data ?? null) : null;
    }
    case 'gitlab': {
      const targetInstance = normalizeProviderUrl(target.gitlab?.instanceUrl);
      const preferred = getActiveProfilePreferredAccount('gitlab');
      const allGitLab = unifiedProfileStore
        .getState()
        .accounts.filter((a) => a.integrationType === 'gitlab');
      const candidates = preferred
        ? [preferred, ...allGitLab.filter((a) => a.id !== preferred.id)]
        : allGitLab;
      // Never send a token configured for one GitLab instance to a different
      // instance host (same guard as gn-gitlab-dialog).
      const matching = candidates.find((candidate) => {
        const stored = getAccountById(candidate.id) ?? candidate;
        const accountInstance =
          stored.config.type === 'gitlab'
            ? normalizeProviderUrl(stored.config.instanceUrl)
            : '';
        if (!targetInstance) return true;
        if (!accountInstance) return targetInstance === 'https://gitlab.com';
        return accountInstance === targetInstance;
      });
      if (!matching) return null;
      const stored = getAccountById(matching.id) ?? matching;
      const instanceUrl =
        stored.config.type === 'gitlab' ? stored.config.instanceUrl : undefined;
      return credentialService.getFreshAccountToken(
        'gitlab',
        matching.id,
        'gitlab',
        instanceUrl || undefined,
      );
    }
    case 'bitbucket': {
      const account = getActiveProfilePreferredAccount('bitbucket');
      if (!account) return null;
      return credentialService.getFreshAccountToken('bitbucket', account.id, 'bitbucket');
    }
    case 'azure-devops': {
      const targetOrg = normalizeProviderOrg(target.ado?.organization);
      const preferred = getActiveProfilePreferredAccount('azure-devops');
      const allAdo = unifiedProfileStore
        .getState()
        .accounts.filter((a) => a.integrationType === 'azure-devops');
      const candidates = preferred
        ? [preferred, ...allAdo.filter((a) => a.id !== preferred.id)]
        : allAdo;
      const getOrg = (candidate: (typeof candidates)[number]): string => {
        const stored = getAccountById(candidate.id) ?? candidate;
        return stored.config.type === 'azure-devops'
          ? normalizeProviderOrg(stored.config.organization)
          : '';
      };
      // Match the dialog's exact priority order:
      // 1. exact organization match (preferred first, then others)
      // 2. unscoped/blank organization account (preferred first, then others)
      const exactMatch = targetOrg
        ? candidates.find((c) => getOrg(c) === targetOrg)
        : undefined;
      const unscopedMatch = candidates.find((c) => !getOrg(c));
      const matching = exactMatch ?? unscopedMatch;
      if (matching) {
        const token = await credentialService.getFreshAccountToken(
          'azure-devops',
          matching.id,
          'azure',
        );
        if (token) return token;
        // Account matched (exact or unscoped) but has no per-account token yet:
        // fall back to legacy global ADO token just like gn-azure-devops-dialog.
        return credentialService.AzureDevOpsCredentials.getToken();
      }
      // Fall back to legacy global ADO token only when no org-scoped accounts
      // exist; if every account belongs to a different org, never leak it.
      if (candidates.length === 0) {
        return credentialService.AzureDevOpsCredentials.getToken();
      }
      return null;
    }
  }
}

function normalizeProviderUrl(url?: string | null): string {
  return (url ?? '').trim().replace(/\/+$/, '').toLowerCase();
}

function normalizeProviderOrg(org?: string | null): string {
  return (org ?? '').trim().toLowerCase();
}

const MAX_PAGINATION_PAGES = 50;
const BITBUCKET_MAX_PAGELEN = 50;

/**
 * Open requests for a detected provider, normalised.
 *
 * Returns the raw `CommandResult` shape so callers can tell the security
 * gate's refusal (`BLOCKED`) apart from a real API failure — the gate stays
 * silent for provider calls, so the caller has to explain it in place.
 */
export async function listOpenPullRequests(
  target: PullRequestProviderTarget,
  token: string | null,
  pageSize: number = SIDEBAR_PAGE_SIZE,
  paginateAll: boolean = false,
): Promise<CommandResult<SidebarPullRequest[]>> {
  const result = await listOpenPullRequestsWithCoverage(target, token, pageSize, paginateAll);
  if (!result.success) return { success: false, error: result.error };
  return { success: true, data: result.data?.items ?? [] };
}

export async function listOpenPullRequestsWithCoverage(
  target: PullRequestProviderTarget,
  token: string | null,
  pageSize: number = SIDEBAR_PAGE_SIZE,
  paginateAll: boolean = false,
  sourceBranch?: string,
): Promise<CommandResult<MergedPullRequestPageResult>> {
  switch (target.provider) {
    case 'github': {
      const repo = target.github!;
      const result = await gitService.listPullRequests(
        repo.owner,
        repo.repo,
        'open',
        pageSize,
        1,
        token,
        sourceBranch,
      );
      if (!result.success) return { success: false, error: result.error };
      const allPrs = [...(result.data ?? [])];
      let page = 1;
      let lastBatchSize = allPrs.length;
      while (paginateAll && lastBatchSize === pageSize && page < MAX_PAGINATION_PAGES) {
        page += 1;
        const next = await gitService.listPullRequests(
          repo.owner,
          repo.repo,
          'open',
          pageSize,
          page,
          token,
          sourceBranch,
        );
        if (!next.success) return { success: false, error: next.error };
        const items = next.data ?? [];
        allPrs.push(...items);
        lastBatchSize = items.length;
      }
      return {
        success: true,
        data: {
          items: allPrs.map((pr) => ({
            key: `github-${pr.number}`,
            number: pr.number,
            title: pr.title,
            author: pr.user?.name || pr.user?.login || '',
            url: pr.htmlUrl,
            sourceBranch: pr.headRef,
            targetBranch: pr.baseRef,
            draft: pr.draft,
            headSha: pr.headSha,
            isCrossRepository: pr.isCrossRepository ?? false,
            // `mergeable` is null until GitHub finishes computing it; only an
            // explicit false is a real conflict signal.
            status: pr.mergeable === false ? 'Conflicts' : null,
          })),
          truncated: paginateAll && lastBatchSize === pageSize && page >= MAX_PAGINATION_PAGES,
        },
      };
    }
    case 'azure-devops': {
      const repo = target.ado!;
      const result = await gitService.listAdoPullRequests(
        repo.organization,
        repo.project,
        repo.repository,
        'active',
        pageSize,
        token,
        undefined,
        sourceBranch,
      );
      if (!result.success) return { success: false, error: result.error };
      const allPrs = [...(result.data ?? [])];
      let page = 1;
      let lastBatchSize = allPrs.length;
      while (paginateAll && lastBatchSize === pageSize && page < MAX_PAGINATION_PAGES) {
        page += 1;
        const next = await gitService.listAdoPullRequests(
          repo.organization,
          repo.project,
          repo.repository,
          'active',
          pageSize,
          token,
          (page - 1) * pageSize,
          sourceBranch,
        );
        if (!next.success) return { success: false, error: next.error };
        const items = next.data ?? [];
        allPrs.push(...items);
        lastBatchSize = items.length;
      }
      return {
        success: true,
        data: {
          items: allPrs.map((pr) => ({
            key: `ado-${pr.pullRequestId}`,
            number: pr.pullRequestId,
            title: pr.title,
            author: pr.createdBy?.displayName || '',
            url: pr.url,
            sourceBranch: shortRef(pr.sourceRefName),
            targetBranch: shortRef(pr.targetRefName),
            draft: pr.isDraft,
            headSha: pr.headSha ?? undefined,
            isCrossRepository: pr.isCrossRepository ?? false,
            status: null,
          })),
          truncated: paginateAll && lastBatchSize === pageSize && page >= MAX_PAGINATION_PAGES,
        },
      };
    }
    case 'gitlab': {
      const repo = target.gitlab!;
      const result = await gitService.listGitLabMergeRequests(
        repo.instanceUrl,
        repo.projectPath,
        'opened',
        pageSize,
        token,
        undefined,
        sourceBranch,
      );
      if (!result.success) return { success: false, error: result.error };
      const allMrs = [...(result.data ?? [])];
      let page = 1;
      let lastBatchSize = allMrs.length;
      while (paginateAll && lastBatchSize === pageSize && page < MAX_PAGINATION_PAGES) {
        page += 1;
        const next = await gitService.listGitLabMergeRequests(
          repo.instanceUrl,
          repo.projectPath,
          'opened',
          pageSize,
          token,
          page,
          sourceBranch,
        );
        if (!next.success) return { success: false, error: next.error };
        const items = next.data ?? [];
        allMrs.push(...items);
        lastBatchSize = items.length;
      }
      return {
        success: true,
        data: {
          items: allMrs.map((mr) => ({
            key: `gitlab-${mr.iid}`,
            number: mr.iid,
            title: mr.title,
            author: mr.author?.name || mr.author?.username || '',
            url: mr.webUrl,
            sourceBranch: mr.sourceBranch,
            targetBranch: mr.targetBranch,
            draft: mr.draft,
            headSha: mr.headSha ?? undefined,
            isCrossRepository: mr.isCrossRepository ?? false,
            status: mr.mergeStatus === 'cannot_be_merged' ? 'Conflicts' : null,
          })),
          truncated: paginateAll && lastBatchSize === pageSize && page >= MAX_PAGINATION_PAGES,
        },
      };
    }
    case 'bitbucket': {
      const repo = target.bitbucket!;
      const effectivePageSize = Math.min(pageSize, BITBUCKET_MAX_PAGELEN);
      const result = await gitService.listBitbucketPullRequests(
        repo.workspace,
        repo.repoSlug,
        'OPEN',
        effectivePageSize,
        token,
        undefined,
        sourceBranch,
      );
      if (!result.success) return { success: false, error: result.error };
      const allPrs = [...(result.data ?? [])];
      let page = 1;
      let lastBatchSize = allPrs.length;
      while (paginateAll && lastBatchSize === effectivePageSize && page < MAX_PAGINATION_PAGES) {
        page += 1;
        const next = await gitService.listBitbucketPullRequests(
          repo.workspace,
          repo.repoSlug,
          'OPEN',
          effectivePageSize,
          token,
          page,
          sourceBranch,
        );
        if (!next.success) return { success: false, error: next.error };
        const items = next.data ?? [];
        allPrs.push(...items);
        lastBatchSize = items.length;
      }
      return {
        success: true,
        data: {
          items: allPrs.map((pr) => ({
            key: `bitbucket-${pr.id}`,
            number: pr.id,
            title: pr.title,
            author: pr.author?.displayName || pr.author?.username || '',
            url: pr.url,
            sourceBranch: pr.sourceBranch,
            targetBranch: pr.destinationBranch,
            draft: false,
            headSha: pr.headSha ?? undefined,
            isCrossRepository: pr.isCrossRepository ?? false,
            status: null,
          })),
          truncated: paginateAll && lastBatchSize === effectivePageSize && page >= MAX_PAGINATION_PAGES,
        },
      };
    }
  }
}

export interface MergedPullRequestPageResult {
  items: SidebarPullRequest[];
  /** True when the lookup hit the pagination cap while pages were still full. */
  truncated: boolean;
}

/**
 * Recently merged requests for a detected provider, normalised for commit-graph badges.
 */
export async function listRecentMergedPullRequests(
  target: PullRequestProviderTarget,
  token: string | null,
  pageSize: number = 20,
): Promise<CommandResult<SidebarPullRequest[]>> {
  const result = await listMergedPullRequestsWithCoverage(target, token, pageSize, false);
  if (!result.success) return { success: false, error: result.error };
  return { success: true, data: result.data?.items ?? [] };
}

/**
 * Fetch merged/closed pull requests with optional multi-page traversal and an
 * early-stop predicate. Reports `truncated: true` when the page cap is reached
 * while the last page was still full, so callers can fail closed instead of
 * treating absence as proof a branch did not land.
 */
export async function listMergedPullRequestsWithCoverage(
  target: PullRequestProviderTarget,
  token: string | null,
  pageSize: number = 50,
  paginateAll: boolean = true,
  stopWhen?: (items: SidebarPullRequest[]) => boolean,
  sourceBranch?: string,
): Promise<CommandResult<MergedPullRequestPageResult>> {
  switch (target.provider) {
    case 'github': {
      const repo = target.github!;
      const allItems: SidebarPullRequest[] = [];
      let page = 1;
      let lastBatchSize = 0;
      while (true) {
        const result = await gitService.listPullRequests(
          repo.owner,
          repo.repo,
          'closed',
          pageSize,
          page,
          token,
          sourceBranch,
        );
        if (!result.success) return { success: false, error: result.error };
        const raw = result.data ?? [];
        lastBatchSize = raw.length;
        allItems.push(
          ...raw.map((pr) => ({
            key: `github-${pr.number}`,
            number: pr.number,
            title: pr.title,
            author: pr.user?.name || pr.user?.login || '',
            url: pr.htmlUrl,
            sourceBranch: pr.headRef,
            targetBranch: pr.baseRef,
            draft: pr.draft,
            headSha: pr.headSha,
            isCrossRepository: pr.isCrossRepository ?? false,
            state: (pr.mergedAt ? 'merged' : 'closed') as 'merged' | 'closed',
            mergedAt: pr.mergedAt ?? undefined,
            status: null,
          })),
        );
        if (stopWhen?.(allItems)) return { success: true, data: { items: allItems, truncated: false } };
        if (!paginateAll || lastBatchSize < pageSize || page >= MAX_PAGINATION_PAGES) break;
        page += 1;
      }
      return {
        success: true,
        data: {
          items: allItems,
          truncated: paginateAll && lastBatchSize === pageSize && page >= MAX_PAGINATION_PAGES,
        },
      };
    }
    case 'azure-devops': {
      const repo = target.ado!;
      const allItems: SidebarPullRequest[] = [];
      let page = 1;
      let lastBatchSize = 0;
      while (true) {
        const result = await gitService.listAdoPullRequests(
          repo.organization,
          repo.project,
          repo.repository,
          'completed',
          pageSize,
          token,
          page === 1 ? undefined : (page - 1) * pageSize,
          sourceBranch,
        );
        if (!result.success) return { success: false, error: result.error };
        const raw = result.data ?? [];
        lastBatchSize = raw.length;
        allItems.push(
          ...raw.map((pr) => ({
            key: `ado-${pr.pullRequestId}`,
            number: pr.pullRequestId,
            title: pr.title,
            author: pr.createdBy?.displayName || '',
            url: pr.url,
            sourceBranch: shortRef(pr.sourceRefName),
            targetBranch: shortRef(pr.targetRefName),
            draft: pr.isDraft,
            headSha: pr.headSha ?? undefined,
            isCrossRepository: pr.isCrossRepository ?? false,
            state: 'merged' as const,
            mergedAt: pr.mergedAt ?? undefined,
            status: null,
          })),
        );
        if (stopWhen?.(allItems)) return { success: true, data: { items: allItems, truncated: false } };
        if (!paginateAll || lastBatchSize < pageSize || page >= MAX_PAGINATION_PAGES) break;
        page += 1;
      }
      return {
        success: true,
        data: {
          items: allItems,
          truncated: paginateAll && lastBatchSize === pageSize && page >= MAX_PAGINATION_PAGES,
        },
      };
    }
    case 'gitlab': {
      const repo = target.gitlab!;
      const allItems: SidebarPullRequest[] = [];
      let page = 1;
      let lastBatchSize = 0;
      while (true) {
        const result = await gitService.listGitLabMergeRequests(
          repo.instanceUrl,
          repo.projectPath,
          'merged',
          pageSize,
          token,
          page === 1 ? undefined : page,
          sourceBranch,
        );
        if (!result.success) return { success: false, error: result.error };
        const raw = result.data ?? [];
        lastBatchSize = raw.length;
        allItems.push(
          ...raw.map((mr) => ({
            key: `gitlab-${mr.iid}`,
            number: mr.iid,
            title: mr.title,
            author: mr.author?.name || mr.author?.username || '',
            url: mr.webUrl,
            sourceBranch: mr.sourceBranch,
            targetBranch: mr.targetBranch,
            draft: mr.draft,
            headSha: mr.headSha ?? undefined,
            isCrossRepository: mr.isCrossRepository ?? false,
            state: 'merged' as const,
            mergedAt: mr.mergedAt ?? undefined,
            status: null,
          })),
        );
        if (stopWhen?.(allItems)) return { success: true, data: { items: allItems, truncated: false } };
        if (!paginateAll || lastBatchSize < pageSize || page >= MAX_PAGINATION_PAGES) break;
        page += 1;
      }
      return {
        success: true,
        data: {
          items: allItems,
          truncated: paginateAll && lastBatchSize === pageSize && page >= MAX_PAGINATION_PAGES,
        },
      };
    }
    case 'bitbucket': {
      const repo = target.bitbucket!;
      const effectivePageSize = Math.min(pageSize, BITBUCKET_MAX_PAGELEN);
      const allItems: SidebarPullRequest[] = [];
      let page = 1;
      let lastBatchSize = 0;
      while (true) {
        const result = await gitService.listBitbucketPullRequests(
          repo.workspace,
          repo.repoSlug,
          'MERGED',
          effectivePageSize,
          token,
          page === 1 ? undefined : page,
          sourceBranch,
        );
        if (!result.success) return { success: false, error: result.error };
        const raw = result.data ?? [];
        lastBatchSize = raw.length;
        allItems.push(
          ...raw.map((pr) => ({
            key: `bitbucket-${pr.id}`,
            number: pr.id,
            title: pr.title,
            author: pr.author?.displayName || pr.author?.username || '',
            url: pr.url,
            sourceBranch: pr.sourceBranch,
            targetBranch: pr.destinationBranch,
            draft: false,
            headSha: pr.headSha ?? undefined,
            isCrossRepository: pr.isCrossRepository ?? false,
            state: (pr.state && pr.state.toUpperCase() !== 'MERGED' ? 'closed' : 'merged') as 'merged' | 'closed',
            mergedAt: pr.mergedAt ?? undefined,
            status: null,
          })),
        );
        if (stopWhen?.(allItems)) return { success: true, data: { items: allItems, truncated: false } };
        if (!paginateAll || lastBatchSize < effectivePageSize || page >= MAX_PAGINATION_PAGES) break;
        page += 1;
      }
      return {
        success: true,
        data: {
          items: allItems,
          truncated: paginateAll && lastBatchSize === effectivePageSize && page >= MAX_PAGINATION_PAGES,
        },
      };
    }
  }
}

/**
 * Check whether a commit author exists and is active in the connected hosting provider.
 */
export async function checkProviderUserStatus(
  target: PullRequestProviderTarget,
  authorName: string | null | undefined,
  authorEmail: string | null | undefined,
  token: string | null,
): Promise<CommandResult<ProviderUserStatus>> {
  switch (target.provider) {
    case 'github':
      return gitService.checkGitHubUserExists(authorName, authorEmail, token);
    case 'azure-devops':
      return gitService.checkAdoUserExists(
        target.ado!.organization,
        authorName,
        authorEmail,
        token,
      );
    case 'gitlab':
      return gitService.checkGitLabUserExists(
        target.gitlab!.instanceUrl,
        authorName,
        authorEmail,
        token,
      );
    case 'bitbucket':
      return gitService.checkBitbucketUserExists(
        target.bitbucket!.workspace,
        authorName,
        authorEmail,
        token,
      );
  }
}

/** What a new request needs, across providers. */
export interface NewPullRequest {
  head: string;
  base: string;
  title: string;
  body: string;
  draft?: boolean;
}

/** A created request's identity, normalised. */
export interface CreatedPullRequest {
  number: number;
  url: string;
}

/** Open a request on the detected provider. */
export async function createPullRequestFor(
  target: PullRequestProviderTarget,
  token: string | null,
  input: NewPullRequest,
): Promise<CommandResult<CreatedPullRequest>> {
  switch (target.provider) {
    case 'github': {
      const r = await gitService.createPullRequest(
        target.github!.owner,
        target.github!.repo,
        { title: input.title, body: input.body, head: input.head, base: input.base, draft: input.draft },
        token,
      );
      return r.success ? { success: true, data: { number: r.data!.number, url: r.data!.htmlUrl } } : { success: false, error: r.error };
    }
    case 'gitlab': {
      const r = await gitService.createGitLabMergeRequest(
        target.gitlab!.instanceUrl,
        target.gitlab!.projectPath,
        { title: input.title, description: input.body, sourceBranch: input.head, targetBranch: input.base, draft: input.draft },
        token,
      );
      return r.success ? { success: true, data: { number: r.data!.iid, url: r.data!.webUrl } } : { success: false, error: r.error };
    }
    case 'bitbucket': {
      const r = await gitService.createBitbucketPullRequest(
        target.bitbucket!.workspace,
        target.bitbucket!.repoSlug,
        { title: input.title, description: input.body, sourceBranch: input.head, destinationBranch: input.base },
        token,
      );
      return r.success ? { success: true, data: { number: r.data!.id, url: r.data!.url } } : { success: false, error: r.error };
    }
    case 'azure-devops': {
      const r = await gitService.createAdoPullRequest(
        target.ado!.organization,
        target.ado!.project,
        target.ado!.repository,
        { title: input.title, description: input.body, sourceRefName: input.head, targetRefName: input.base, isDraft: input.draft },
        token,
      );
      return r.success ? { success: true, data: { number: r.data!.pullRequestId, url: r.data!.url } } : { success: false, error: r.error };
    }
  }
}

/** A request's current description ('' when it has none). */
export async function getPullRequestBody(
  target: PullRequestProviderTarget,
  token: string | null,
  number: number,
): Promise<CommandResult<string>> {
  const done = (r: CommandResult<unknown>, text: string | null | undefined): CommandResult<string> =>
    r.success ? { success: true, data: text ?? '' } : { success: false, error: r.error };
  switch (target.provider) {
    case 'github': {
      const r = await gitService.getPullRequest(target.github!.owner, target.github!.repo, number, token);
      return done(r, r.data?.body);
    }
    case 'gitlab': {
      const r = await gitService.getGitLabMergeRequest(target.gitlab!.instanceUrl, target.gitlab!.projectPath, number, token);
      return done(r, r.data?.description);
    }
    case 'bitbucket': {
      const r = await gitService.getBitbucketPullRequest(target.bitbucket!.workspace, target.bitbucket!.repoSlug, number, token);
      return done(r, r.data?.description);
    }
    case 'azure-devops': {
      const r = await gitService.getAdoPullRequest(target.ado!.organization, target.ado!.project, target.ado!.repository, number, token);
      return done(r, r.data?.description);
    }
  }
}

/** Retarget a request and/or replace its description. */
export async function updatePullRequestFor(
  target: PullRequestProviderTarget,
  token: string | null,
  pr: { number: number; title: string },
  change: { base?: string; body?: string },
): Promise<CommandResult<void>> {
  switch (target.provider) {
    case 'github':
      return gitService.updatePullRequest(target.github!.owner, target.github!.repo, pr.number, { body: change.body, base: change.base }, token);
    case 'gitlab':
      return gitService.updateGitLabMergeRequest(target.gitlab!.instanceUrl, target.gitlab!.projectPath, pr.number, { description: change.body, targetBranch: change.base }, token);
    case 'bitbucket':
      return gitService.updateBitbucketPullRequest(target.bitbucket!.workspace, target.bitbucket!.repoSlug, pr.number, { title: pr.title, description: change.body, destinationBranch: change.base }, token);
    case 'azure-devops':
      return gitService.updateAdoPullRequest(target.ado!.organization, target.ado!.project, target.ado!.repository, pr.number, { description: change.body, targetRefName: change.base }, token);
  }
}

/** What merging a request would involve. Reads only. */
export async function getMergeInfoFor(
  target: PullRequestProviderTarget,
  token: string | null,
  number: number,
): Promise<CommandResult<PullRequestMergeInfo>> {
  switch (target.provider) {
    case 'github':
      return gitService.getGitHubMergeInfo(target.github!.owner, target.github!.repo, number, token);
    case 'gitlab':
      return gitService.getGitLabMergeInfo(target.gitlab!.instanceUrl, target.gitlab!.projectPath, number, token);
    case 'bitbucket':
      return gitService.getBitbucketMergeInfo(target.bitbucket!.workspace, target.bitbucket!.repoSlug, number, token);
    case 'azure-devops':
      return gitService.getAdoMergeInfo(target.ado!.organization, target.ado!.project, target.ado!.repository, number, token);
  }
}

/** Merge a request, provided it is still what `expected` says was confirmed. */
export async function mergePullRequestFor(
  target: PullRequestProviderTarget,
  token: string | null,
  number: number,
  expected: ExpectedPullRequest,
  method: string,
): Promise<CommandResult<PullRequestMergeResult>> {
  switch (target.provider) {
    case 'github':
      return gitService.mergeGitHubPullRequest(target.github!.owner, target.github!.repo, number, expected, method, token);
    case 'gitlab':
      return gitService.mergeGitLabMergeRequest(target.gitlab!.instanceUrl, target.gitlab!.projectPath, number, expected, method, token);
    case 'bitbucket':
      return gitService.mergeBitbucketPullRequest(target.bitbucket!.workspace, target.bitbucket!.repoSlug, number, expected, method, token);
    case 'azure-devops':
      return gitService.mergeAdoPullRequest(target.ado!.organization, target.ado!.project, target.ado!.repository, number, expected, method, token);
  }
}
