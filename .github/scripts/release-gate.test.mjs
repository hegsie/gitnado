import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { test } from 'node:test';
import { waitForReleaseTests } from './release-gate.mjs';

const gate = { name: 'Release E2E passed', status: 'completed', conclusion: 'success' };

test('the bundle hook queries the current run and accepts a passing gate', () => {
  const stub = `
    import assert from 'node:assert/strict';
    import childProcess from 'node:child_process';
    import { syncBuiltinESMExports } from 'node:module';
    childProcess.execFileSync = (cmd, [method, endpoint]) => {
      assert.equal(cmd, 'gh');
      assert.equal(method, 'api');
      assert.ok(endpoint.startsWith('repos/example/app/actions/runs/123/jobs?'));
      console.log('gate checked');
      return JSON.stringify({ jobs: [${JSON.stringify(gate)}] });
    };
    syncBuiltinESMExports();
  `;
  const output = execFileSync(process.execPath, [
    '--import', `data:text/javascript,${encodeURIComponent(stub)}`, '.github/scripts/release-gate.mjs',
  ], {
    encoding: 'utf8',
    env: { ...process.env, GITHUB_REPOSITORY: 'example/app', GITHUB_RUN_ID: '123' },
  });
  assert.equal(output.trim(), 'gate checked');
});

test('waits for the aggregate release gate, not a successful shard', async () => {
  const responses = [
    [{ ...gate, name: 'E2E Tests (1/4)' }],
    [{ ...gate, status: 'in_progress', conclusion: null }],
    [gate],
  ];
  await waitForReleaseTests(() => responses.shift(), async () => {});
  assert.equal(responses.length, 0);
});

for (const conclusion of ['failure', 'skipped', 'cancelled']) {
  test(`blocks bundling when the release gate reports ${conclusion}`, async () => {
    await assert.rejects(waitForReleaseTests(() => [{ ...gate, conclusion }]), new RegExp(conclusion));
  });
}

test('fails closed if the gate never appears', async () => {
  await assert.rejects(waitForReleaseTests(() => [], async () => {}), /Timed out/);
});
