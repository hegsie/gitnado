import { expect } from '@open-wc/testing';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { getHistoryInsights, type HistoryInsight } from '../git/history-insights.ts';

describe('getHistoryInsights', () => {
  afterEach(clearMocks);

  it('requests local summaries without patch IDs and preserves omitted rows', async () => {
    const commitOids = ['a'.repeat(40), 'b'.repeat(40)];
    const rows: HistoryInsight[] = [
      { oid: commitOids[1], paths: ['docs/α.md'], truncated: true, patchId: null },
    ];
    mockIPC((command, args) => {
      expect(command).to.equal('get_history_insights');
      expect(args).to.deep.equal({ path: '/repo', commitOids, patchIds: false });
      return rows;
    });
    expect(await getHistoryInsights('/repo', commitOids, false)).to.deep.equal({
      success: true,
      data: rows,
    });
  });

  it('requests patch IDs explicitly and keeps matching commits distinct', async () => {
    const commitOids = ['c'.repeat(40), 'd'.repeat(40)];
    const rows = commitOids.map((oid) => ({
      oid,
      paths: ['a.txt'],
      truncated: false,
      patchId: '1'.repeat(40),
    }));
    mockIPC((command, args) => {
      expect(command).to.equal('get_history_insights');
      expect(args).to.deep.equal({ path: '/other', commitOids, patchIds: true });
      return rows;
    });
    expect(await getHistoryInsights('/other', commitOids, true)).to.deep.equal({
      success: true,
      data: rows,
    });
  });

  it('distinguishes an IPC failure from a successful empty batch', async () => {
    const error = { code: 'OPERATION_FAILED', message: 'Batch too large' };
    mockIPC(() => Promise.reject(error));
    expect(await getHistoryInsights('/repo', Array(101).fill('a'.repeat(40)), false)).to.deep.equal(
      { success: false, error },
    );
  });
});
