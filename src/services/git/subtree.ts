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

  const result = await invokeCommand<string | void>(`${operation}_subtree`, {
    path,
    prefix,
    remote,
    branch,
    ...(operation === 'push' ? {} : { squash }),
    expectedUrl,
    token: null,
    tokenUrl: null,
  });
  return surfaceBackendRefusal(result);
}
