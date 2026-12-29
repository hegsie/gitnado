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
  if (
    !sources.some((s) => s.provider === 'github') &&
    (await credentialService.GitHubCredentials.getToken())
  ) {
    sources.push({ id: 'github-legacy', provider: 'github', label: 'GitHub', account: null });
  }
  if (
    !sources.some((s) => s.provider === 'gitlab') &&
    (await credentialService.GitLabCredentials.getToken())
  ) {
    sources.push({ id: 'gitlab-legacy', provider: 'gitlab', label: 'GitLab', account: null });
  }
  if (
    !sources.some((s) => s.provider === 'bitbucket') &&
    (await credentialService.BitbucketCredentials.getCredentials())
  ) {
    sources.push({ id: 'bitbucket-legacy', provider: 'bitbucket', label: 'Bitbucket', account: null });
  }
  if (
    !sources.some((s) => s.provider === 'azure-devops') &&
    (await credentialService.AzureDevOpsCredentials.getToken())
  ) {
    sources.push({
      id: 'azure-devops-legacy',
      provider: 'azure-devops',
      label: 'Azure DevOps',
      account: null,
    });
  }
  return sources;
}

async function tokenOf(source: LaunchpadSource): Promise<string | null> {
  const { account } = source;
  if (!account) {
    switch (source.provider) {
      case 'gitlab':
        return credentialService.GitLabCredentials.getToken();
      case 'azure-devops':
        return credentialService.AzureDevOpsCredentials.getToken();
      case 'bitbucket': {
        const creds = await credentialService.BitbucketCredentials.getCredentials();
        return creds ? `bbapp:${creds.username}:${creds.password}` : null;
      }
      default:
        return credentialService.GitHubCredentials.getToken();
    }
  }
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
async function fetchAllAdo(token: string): Promise<CommandResult<LaunchpadResult>> {
  const organizations = await listAdoOrganizations(token);
  if (!organizations.success || !organizations.data) {
    return { success: false, error: organizations.error };
  }
  const names = organizations.data.map((o) => o.name);
  const results = await Promise.all(names.map((name) => getAdoLaunchpad(name, token)));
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

function fetchItems(
  source: LaunchpadSource,
  token: string,
): Promise<CommandResult<LaunchpadResult>> {
  const config = source.account?.config;
  switch (source.provider) {
    case 'gitlab':
      return getGitLabLaunchpad(
        config?.type === 'gitlab' && config.instanceUrl ? config.instanceUrl : 'https://gitlab.com',
        token,
      );
    case 'bitbucket':
      return getBitbucketLaunchpad(
        config?.type === 'bitbucket' ? config.workspace ?? '' : '',
        token,
      );
    case 'azure-devops':
      return config?.type === 'azure-devops' && config.organization
        ? getAdoLaunchpad(config.organization, token)
        : fetchAllAdo(token);
    default:
      return getGitHubLaunchpad(token);
  }
}

/** Never rejects: every way of failing is an outcome of this one account. */
export async function loadLaunchpadSource(source: LaunchpadSource): Promise<LaunchpadOutcome> {
  try {
    const token = await tokenOf(source);
    if (!token) return { status: 'disconnected' };
    const result = await fetchItems(source, token);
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
