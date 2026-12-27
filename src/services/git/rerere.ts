import { invokeCommand } from '../tauri-api.ts';
import type { CommandResult } from '../../types/api.types.ts';

export interface RecordedResolution {
  id: string;
  resolved: boolean;
}

export interface RerereState {
  commonDir: string;
  enabled: boolean;
  autoUpdate: boolean;
  paths: string[];
  resolutions: RecordedResolution[];
  diff: string;
}

export type RerereAction = 'forget' | 'clear' | 'gc';

export function getRerereState(path: string): Promise<CommandResult<RerereState>> {
  return invokeCommand('get_rerere_state', { path });
}

export function setRerereSetting(path: string, autoUpdate: boolean, enabled: boolean): Promise<CommandResult<void>> {
  return invokeCommand('set_rerere_setting', { path, autoUpdate, enabled });
}

export function runRerereAction(path: string, action: RerereAction, filePath: string | null): Promise<CommandResult<void>> {
  return invokeCommand('run_rerere_action', { path, action, filePath });
}
