import { invokeCommand } from '../tauri-api.ts';
import type { CommandResult } from '../../types/api.types.ts';
import { blockedResult, checkNetworkPermission, surfaceBackendRefusal } from './shared.ts';

export type SubtreeOperation = 'add' | 'pull' | 'push' | 'split';

export interface SubtreeRequest {
  path: string;
  prefix: string;
  remote: string;
  branch: string;
  squash: boolean;
}

export async function runSubtree(
  operation: SubtreeOperation,
  request: SubtreeRequest,
): Promise<CommandResult<string | void>> {
  if (!['add', 'pull', 'push', 'split'].includes(operation)) {
    return { success: false, error: { code: 'COMMAND_ERROR', message: 'Invalid subtree operation' } };
  }
  const { path, prefix, remote, branch, squash } = request;
  if (operation === 'split') {
    return invokeCommand<string>('split_subtree', { path, prefix });
  }

  const resolved = await invokeCommand<string>('get_subtree_remote_url', {
    path,
    remote,
    push: operation === 'push',
  });
  if (!resolved.success || !resolved.data) {
    return {
      success: false,
      error: resolved.error ?? { code: 'COMMAND_ERROR', message: 'Subtree remote has no URL' },
    };
  }
  const expectedUrl = resolved.data;
  if (!await checkNetworkPermission(`subtree ${operation}`, path, remote, expectedUrl)) {
    return blockedResult();
  }

  const args = {
    path,
    prefix,
    remote,
    branch,
    expectedUrl,
    token: null,
    tokenUrl: null,
  };
  if (operation === 'push') {
    return surfaceBackendRefusal(await invokeCommand<string>('push_subtree', args));
  }
  const result = operation === 'add'
    ? await invokeCommand<void>('add_subtree', { ...args, squash })
    : await invokeCommand<void>('pull_subtree', { ...args, squash });
  return surfaceBackendRefusal(result);
}
