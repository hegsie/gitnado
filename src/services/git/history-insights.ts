import type { CommandResult } from '../../types/api.types.ts';
import { invokeCommand } from '../tauri-api.ts';

export interface HistoryInsight {
  oid: string;
  paths: string[];
  truncated: boolean;
  patchId: string | null;
}

/**
 * First-parent summaries for up to 100 full OIDs, omitting unavailable rows.
 * Request patch IDs only for explicit comparisons; ineligible rows return null.
 */
export async function getHistoryInsights(
  path: string,
  commitOids: string[],
  patchIds: boolean,
): Promise<CommandResult<HistoryInsight[]>> {
  return invokeCommand<HistoryInsight[]>('get_history_insights', { path, commitOids, patchIds });
}
