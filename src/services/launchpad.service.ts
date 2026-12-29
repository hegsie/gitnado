/**
 * The Launchpad inbox: review requests and failing checks of every connected
 * account, put together on this machine.
 *
 * Accounts load side by side and independently. One that is slow, blocked,
 * signed out or rate limited is reported as such and never holds up or hides
 * what the others found.
 */
import * as credentialService from './credential.service.ts';
import * as unifiedProfileService from './unified-profile.service.ts';
import { listAdoOrganizations } from './git/providers.ts';
import {
  getAdoLaunchpad,
  getBitbucketLaunchpad,
  getGitHubLaunchpad,
  getGitLabLaunchpad,
  type LaunchpadItem,
  type LaunchpadResult,
} from './git/launchpad.ts';
import { unifiedProfileStore } from '../stores/unified-profile.store.ts';
import type { CommandResult } from '../types/api.types.ts';
import type { IntegrationAccount } from '../types/unified-profile.types.ts';
import { getAccountDisplayLabel } from '../types/unified-profile.types.ts';
import type { PullRequestProviderId } from './pull-request.service.ts';

export const LAUNCHPAD_PROVIDER_NAMES: Record<PullRequestProviderId, string> = {
  github: 'GitHub',
  gitlab: 'GitLab',
  bitbucket: 'Bitbucket',
  'azure-devops': 'Azure DevOps',
};

/** One account that can have something waiting for it. */
export interface LaunchpadSource {
  id: string;
  provider: PullRequestProviderId;
  /** What the user calls the account. */
  label: string;
  /** Null for the GitHub token of an install from before accounts existed. */
  account: IntegrationAccount | null;
}

export type LaunchpadOutcome =
  | { status: 'ready'; items: LaunchpadItem[]; warnings: string[] }
  /** No token, or one the provider no longer accepts. */
  | { status: 'disconnected' }
  /** Offline mode or the allowlist refused it. */
  | { status: 'blocked' }
  | { status: 'error'; message: string };

/** An item of the merged inbox. */
export interface InboxItem extends LaunchpadItem {
  provider: PullRequestProviderId;
  /** Labels of every account it was found through. */
  accounts: string[];
}

function isProvider(type: string): type is PullRequestProviderId {
  return type in LAUNCHPAD_PROVIDER_NAMES;
}

export async function listLaunchpadSources(): Promise<LaunchpadSource[]> {
  if (unifiedProfileStore.getState().accounts.length === 0) {
    await unifiedProfileService.loadUnifiedProfiles();
  }
  const { accounts, error } = unifiedProfileStore.getState();
  const sources: LaunchpadSource[] = [];
  for (const account of accounts) {
    if (!isProvider(account.integrationType)) continue;
    sources.push({
      id: account.id,
      provider: account.integrationType,
      label: getAccountDisplayLabel(account),
      account,
    });
  }
  if (sources.length === 0 && error) throw new Error(error);
  if (!sources.some((s) => s.provider === 'github')) {
    try {
      if (await credentialService.GitHubCredentials.getToken()) {
        sources.push({ id: 'github-legacy', provider: 'github', label: 'GitHub', account: null });
      }
    } catch (e) {
      if (sources.length === 0) throw e;
    }
  }
  return sources;
}

async function tokenOf(source: LaunchpadSource): Promise<string | null> {
  const { account } = source;
  if (!account) return credentialService.GitHubCredentials.getToken();
  switch (account.config.type) {
    case 'gitlab':
      return credentialService.getFreshAccountToken(
        'gitlab',
        account.id,
        'gitlab',
        account.config.instanceUrl || undefined,
      );
    case 'azure-devops':
      return credentialService.getFreshAccountToken('azure-devops', account.id, 'azure');
    case 'bitbucket':
      return credentialService.getFreshAccountToken('bitbucket', account.id, 'bitbucket');
    default:
      return credentialService.getFreshAccountToken('github', account.id, 'github');
  }
}

/** An Azure DevOps account without an organization covers all of its own. */
async function fetchAllAdo(
  token: string,
  directReviewsOnly?: boolean,
  projects?: readonly string[],
): Promise<CommandResult<LaunchpadResult>> {
  const organizations = await listAdoOrganizations(token);
  if (!organizations.success || !organizations.data) {
    return { success: false, error: organizations.error };
  }
  const names = organizations.data.map((o) => o.name);
  const results = await Promise.all(
    names.map((name) => getAdoLaunchpad(name, token, directReviewsOnly, projects)),
  );
  if (results.length > 0 && results.every((r) => !r.success)) return results[0];
  const all: LaunchpadResult = { items: [], warnings: [] };
  results.forEach((result, i) => {
    if (result.success && result.data) {
      all.items.push(...result.data.items);
      all.warnings.push(...result.data.warnings.map((w) => `${names[i]}: ${w}`));
    } else {
      all.warnings.push(`${names[i]}: ${result.error?.message ?? 'Unknown error'}`);
    }
  });
  return { success: true, data: all };
}

export interface LaunchpadLoadOptions {
  /** Exclude team/group-only review requests on providers that support it (ADO). */
  directReviewsOnly?: boolean;
  /** Restrict server-side Azure DevOps queries to matching project names. */
  projects?: readonly string[];
}

function fetchItems(
  source: LaunchpadSource,
  token: string,
  options?: LaunchpadLoadOptions,
): Promise<CommandResult<LaunchpadResult>> {
  const config = source.account?.config;
  switch (config?.type) {
    case 'gitlab':
      return getGitLabLaunchpad(config.instanceUrl || 'https://gitlab.com', token);
    case 'bitbucket':
      return getBitbucketLaunchpad(config.workspace ?? '', token);
    case 'azure-devops':
      return config.organization
        ? getAdoLaunchpad(
            config.organization,
            token,
            options?.directReviewsOnly,
            options?.projects,
          )
        : fetchAllAdo(token, options?.directReviewsOnly, options?.projects);
    default:
      return getGitHubLaunchpad(token);
  }
}

/** Never rejects: every way of failing is an outcome of this one account. */
export async function loadLaunchpadSource(
  source: LaunchpadSource,
  options?: LaunchpadLoadOptions,
): Promise<LaunchpadOutcome> {
  try {
    const token = await tokenOf(source);
    if (!token) return { status: 'disconnected' };
    const result = await fetchItems(source, token, options);
    if (result.success && result.data) return { status: 'ready', ...result.data };
    switch (result.error?.code) {
      case 'BLOCKED':
        return { status: 'blocked' };
      case 'AUTH_REQUIRED':
        return { status: 'disconnected' };
      default:
        return { status: 'error', message: result.error?.message ?? 'Unknown error' };
    }
  } catch (e) {
    return { status: 'error', message: e instanceof Error ? e.message : String(e) };
  }
}

/** The same request can be reached through differently written links. */
function identity(url: string): string {
  return url.replace(/[?#].*$/, '').replace(/\/+$/, '').toLowerCase();
}

/**
 * Everything found so far as one list, newest first. A request seen by several
 * accounts, or needing both a review and a fix, is one entry.
 */
export function mergeInbox(
  found: readonly { source: LaunchpadSource; items: readonly LaunchpadItem[] }[],
): InboxItem[] {
  const merged = new Map<string, InboxItem>();
  for (const { source, items } of found) {
    for (const item of items) {
      const key = identity(item.url);
      const known = merged.get(key);
      if (!known) {
        merged.set(key, { ...item, provider: source.provider, accounts: [source.label] });
        continue;
      }
      if (!known.accounts.includes(source.label)) {
        known.accounts = [...known.accounts, source.label];
      }
      known.reviewRequested ||= item.reviewRequested;
      known.authoredByMe = Boolean(known.authoredByMe || item.authoredByMe);
      if (!known.headRef && item.headRef) known.headRef = item.headRef;
      if (!known.baseRef && item.baseRef) known.baseRef = item.baseRef;
      const names = new Set(known.failingChecks.map((c) => `${c.name}\n${c.url}`));
      known.failingChecks = [
        ...known.failingChecks,
        ...item.failingChecks.filter((c) => !names.has(`${c.name}\n${c.url}`)),
      ];
    }
  }
  const time = (item: InboxItem) => Date.parse(item.updatedAt) || 0;
  return [...merged.values()].sort(
    (a, b) => time(b) - time(a) || a.url.localeCompare(b.url),
  );
}

/**
 * Project / owner scope label for a Launchpad item:
 * - Azure DevOps: "Project/Repo" -> "Project"
 * - GitHub / Bitbucket: "owner/repo" -> "owner"
 * - GitLab: "group/subgroup/repo" -> "group/subgroup"
 */
export function launchpadScopeOf(item: Pick<LaunchpadItem, 'repository'>): string {
  const repo = item.repository.trim();
  const lastSlash = repo.lastIndexOf('/');
  return lastSlash > 0 ? repo.slice(0, lastSlash) : repo;
}

/** Extract normalized `scope/repo` tail and repo basename from a Git remote URL. */
function normalizeRemoteCandidates(url: string): string[] {
  const cleaned = url.trim().replace(/\/+$/, '').replace(/\.git$/i, '');
  let path = '';
  try {
    if (cleaned.includes('://')) {
      path = decodeURIComponent(new URL(cleaned).pathname);
    } else if (cleaned.includes(':')) {
      path = decodeURIComponent(cleaned.slice(cleaned.indexOf(':') + 1));
    } else {
      path = cleaned;
    }
  } catch {
    path = cleaned;
  }
  const segments = path
    .split('/')
    .filter((s) => s.length > 0 && s !== '_git');
  if (segments.length === 0) return [];
  const lower = segments.map((s) => s.toLowerCase());
  const out = [lower[lower.length - 1]];
  if (lower.length >= 2) {
    out.push(`${lower[lower.length - 2]}/${lower[lower.length - 1]}`);
  }
  if (lower.length >= 3) {
    out.push(lower.slice(-3).join('/'));
  }
  return out;
}

/**
 * True when a Launchpad item belongs to one of the currently open repositories
 * (matching against each open repository's remote URLs or local folder name).
 */
export function matchesOpenRepository(
  item: Pick<LaunchpadItem, 'repository'>,
  openRepos: readonly { repository: { name: string }; remotes?: readonly { url?: string | null }[] }[],
): boolean {
  if (openRepos.length === 0) return false;
  const itemRepo = item.repository.trim().toLowerCase();
  const itemSegments = itemRepo.split('/').filter(Boolean);
  const itemTail2 =
    itemSegments.length >= 2 ? itemSegments.slice(-2).join('/') : itemRepo;
  const itemLeaf = itemSegments[itemSegments.length - 1] ?? itemRepo;

  for (const open of openRepos) {
    const remotes = open.remotes ?? [];
    for (const remote of remotes) {
      if (!remote.url) continue;
      const candidates = normalizeRemoteCandidates(remote.url);
      if (candidates.includes(itemRepo) || candidates.includes(itemTail2)) {
        return true;
      }
    }
    if (remotes.length === 0 && open.repository.name.trim().toLowerCase() === itemLeaf) {
      return true;
    }
  }
  return false;
}

export type LaunchpadEntry =
  | { kind: 'single'; item: InboxItem }
  | { kind: 'stack'; id: string; repository: string; base: string; items: InboxItem[] };

/**
 * Group chained pull requests (`child.baseRef === parent.headRef` in the same
 * repository) into connected stacks ordered bottom-to-top, leaving standalone
 * PRs as single entries. Preserves newest-first recency ordering across entries.
 */
export function groupInboxStacks(items: readonly InboxItem[]): LaunchpadEntry[] {
  const indexByUrl = new Map<string, number>();
  items.forEach((item, idx) => indexByUrl.set(item.url, idx));

  const byRepo = new Map<string, InboxItem[]>();
  for (const item of items) {
    const key = `${item.provider}:${item.repository.trim().toLowerCase()}`;
    const list = byRepo.get(key);
    if (list) list.push(item);
    else byRepo.set(key, [item]);
  }

  const claimed = new Set<string>();
  const entries: { order: number; entry: LaunchpadEntry }[] = [];

  for (const [repoKey, repoItems] of byRepo) {
    const byHead = new Map<string, InboxItem>();
    for (const item of repoItems) {
      if (item.headRef && !byHead.has(item.headRef)) {
        byHead.set(item.headRef, item);
      }
    }

    const parentOf = new Map<string, InboxItem>();
    for (const item of repoItems) {
      if (!item.baseRef || item.baseRef === item.headRef) continue;
      const parent = byHead.get(item.baseRef);
      if (!parent || parent.url === item.url) continue;
      parentOf.set(item.url, parent);
    }

    // Break any cycle by ignoring parent links that loop back to the node.
    const safeParent = new Map<string, InboxItem>();
    for (const item of repoItems) {
      const parent = parentOf.get(item.url);
      if (!parent) continue;
      const seen = new Set<string>([item.url]);
      let cur: InboxItem | undefined = parent;
      let cyclic = false;
      while (cur) {
        if (seen.has(cur.url)) {
          cyclic = true;
          break;
        }
        seen.add(cur.url);
        cur = parentOf.get(cur.url);
      }
      if (!cyclic) safeParent.set(item.url, parent);
    }

    const childrenOf = new Map<string, InboxItem[]>();
    for (const item of repoItems) {
      const parent = safeParent.get(item.url);
      if (!parent) continue;
      const kids = childrenOf.get(parent.url);
      if (kids) kids.push(item);
      else childrenOf.set(parent.url, [item]);
    }

    for (const item of repoItems) {
      if (safeParent.has(item.url)) continue;
      if (!childrenOf.has(item.url)) continue;
      const stackItems: InboxItem[] = [];
      const walk = (node: InboxItem) => {
        stackItems.push(node);
        claimed.add(node.url);
        for (const child of childrenOf.get(node.url) ?? []) {
          walk(child);
        }
      };
      walk(item);
      const order = Math.min(...stackItems.map((i) => indexByUrl.get(i.url) ?? Number.MAX_SAFE_INTEGER));
      entries.push({
        order,
        entry: {
          kind: 'stack',
          id: `${repoKey}:${item.url}`,
          repository: item.repository,
          base: item.baseRef ?? '',
          items: stackItems,
        },
      });
    }
  }

  for (const item of items) {
    if (claimed.has(item.url)) continue;
    entries.push({
      order: indexByUrl.get(item.url) ?? Number.MAX_SAFE_INTEGER,
      entry: { kind: 'single', item },
    });
  }

  entries.sort((a, b) => a.order - b.order);
  return entries.map((e) => e.entry);
}
