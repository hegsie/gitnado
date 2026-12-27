import { expect } from '@open-wc/testing';
import { settingsStore } from '../../stores/settings.store.ts';
import { runSubtree, type SubtreeOperation } from '../git/subtree.ts';

const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
let destination: string | null = 'ssh://git@example.test/repo';
let resolutionError = false;

(globalThis as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
  invoke: async (command: string, args: Record<string, unknown>) => {
    calls.push({ command, args });
    if (command === 'get_subtree_remote_url') {
      if (resolutionError) throw new Error('Remote not found');
      return destination;
    }
    return command === 'split_subtree' ? 'split-oid' : null;
  },
  transformCallback: () => 0,
};

const request = {
  path: '/repo',
  prefix: 'vendor/lib',
  remote: 'origin',
  branch: 'main',
  squash: true,
};

describe('subtree operations', () => {
  beforeEach(() => {
    calls.length = 0;
    destination = 'ssh://git@example.test/repo';
    resolutionError = false;
    settingsStore.setState({ offlineMode: false, confirmNetworkOps: false, remoteAllowlist: [] });
  });

  afterEach(() => {
    settingsStore.setState({ offlineMode: false, confirmNetworkOps: false, remoteAllowlist: [] });
  });

  it('splits locally without resolving a remote', async () => {
    const result = await runSubtree('split', request);
    expect(result.data).to.equal('split-oid');
    expect(calls.map((call) => call.command)).to.deep.equal(['split_subtree']);
  });

  it('refuses an unknown operation before invoking Git', async () => {
    const result = await runSubtree('unknown' as SubtreeOperation, request);
    expect(result.error?.message).to.equal('Invalid subtree operation');
    expect(calls).to.deep.equal([]);
  });

  for (const operation of ['add', 'pull', 'push'] as SubtreeOperation[]) {
    it(`gates and pins the destination for ${operation}`, async () => {
      const result = await runSubtree(operation, request);
      expect(result.success).to.equal(true);
      expect(calls.map((call) => call.command)).to.deep.equal([
        'get_subtree_remote_url',
        `${operation}_subtree`,
      ]);
      expect(calls[0].args.push).to.equal(operation === 'push');
      expect(calls[1].args.expectedUrl).to.equal(destination);
      expect(calls[1].args.token).to.equal(null);
      expect(calls[1].args.squash).to.equal(operation === 'push' ? undefined : true);
    });
  }

  it('does not contact a disallowed destination', async () => {
    settingsStore.setState({ offlineMode: true });
    const result = await runSubtree('pull', request);
    expect(result.error?.code).to.equal('BLOCKED');
    expect(calls.map((call) => call.command)).to.deep.equal(['get_subtree_remote_url']);
  });

  it('reports a failed or empty remote resolution', async () => {
    resolutionError = true;
    expect((await runSubtree('add', request)).error?.message).to.equal('Remote not found');
    resolutionError = false;
    destination = null;
    expect((await runSubtree('push', request)).error?.message).to.equal('Subtree remote has no URL');
    expect(calls.every((call) => call.command === 'get_subtree_remote_url')).to.equal(true);
  });
});
