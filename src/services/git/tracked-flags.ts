import { invokeCommand } from '../tauri-api.ts';
import type { CommandResult } from '../../types/api.types.ts';

export interface TrackedFileFlags {
  path: string;
  skipWorktree: boolean;
  assumeUnchanged: boolean;
}

export type TrackedFlag = 'skipWorktree' | 'assumeUnchanged';

export function trackedFlagUpdateError(error?: { message?: string }): string {
  return error?.message ?? 'Could not update tracked file flags';
}

export function listTrackedFlags(path: string): Promise<CommandResult<TrackedFileFlags[]>> {
  return invokeCommand('list_tracked_flags', { path });
}

export function setTrackedFlag(
  path: string,
  filePath: string,
  flag: TrackedFlag,
  enabled: boolean,
): Promise<CommandResult<void>> {
  return invokeCommand('set_tracked_flag', { path, filePath, flag, enabled });
}
