/**
 * Launchpad provider calls (roadmap 4.5, issue #793): one per account. Each
 * goes through the provider gate, so offline mode and the allowlist apply.
 */

import type { CommandResult } from '../../types/api.types.ts';
import { invokeProviderCommand } from './shared.ts';

export interface FailingCheck {
  name: string;
  url: string;
}

export interface LaunchpadItem {
  url: string;
  repository: string;
  number: number;
  title: string;
  author: string;
  draft: boolean;
  /** ISO 8601; the opening date on Azure DevOps, which reports no update. */
  updatedAt: string;
  reviewRequested: boolean;
  /** True when the signed-in account opened this request. */
  authoredByMe?: boolean;
  /** Source branch name (without `refs/heads/`), when reported by the provider. */
  headRef?: string;
  /** Target/base branch name (without `refs/heads/`), when reported by the provider. */
  baseRef?: string;
  /** Only filled for the account's own requests. */
  failingChecks: FailingCheck[];
}

export interface LaunchpadResult {
  items: LaunchpadItem[];
  /** What is missing from `items`, and why. */
  warnings: string[];
}

export async function getGitHubLaunchpad(token: string): Promise<CommandResult<LaunchpadResult>> {
  return invokeProviderCommand<LaunchpadResult>('get_github_launchpad', { token });
}

export async function getGitLabLaunchpad(
  instanceUrl: string,
  token: string,
): Promise<CommandResult<LaunchpadResult>> {
  return invokeProviderCommand<LaunchpadResult>('get_gitlab_launchpad', { instanceUrl, token });
}

export async function getBitbucketLaunchpad(
  workspace: string,
  token: string,
): Promise<CommandResult<LaunchpadResult>> {
  return invokeProviderCommand<LaunchpadResult>('get_bitbucket_launchpad', { workspace, token });
}

export async function getAdoLaunchpad(
  organization: string,
  token: string,
  directReviewsOnly?: boolean,
  projects?: readonly string[],
): Promise<CommandResult<LaunchpadResult>> {
  const args: Record<string, unknown> = { organization, token };
  if (directReviewsOnly !== undefined) {
    args.directReviewsOnly = directReviewsOnly;
  }
  if (projects && projects.length > 0) {
    args.projects = projects;
  }
  return invokeProviderCommand<LaunchpadResult>('get_ado_launchpad', args);
}
