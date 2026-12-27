import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { setTimeout as sleep } from 'node:timers/promises';

function currentJobs() {
  const { GITHUB_REPOSITORY, GITHUB_RUN_ID } = process.env;
  const endpoint = `repos/${GITHUB_REPOSITORY}/actions/runs/${GITHUB_RUN_ID}/jobs?filter=latest&per_page=100`;
  return JSON.parse(execFileSync('gh', ['api', endpoint], {
    encoding: 'utf8',
    timeout: 30000,
  })).jobs;
}

// Only the current workflow run can authorize bundling. The latest jobs view
// also includes successful shards retained when retrying failed jobs.
export async function waitForReleaseTests(readJobs = currentJobs, pause = sleep) {
  for (let attempt = 0; attempt < 60; attempt++) {
    const gate = readJobs().find(job => job.name === 'Release E2E passed');
    if (gate?.status === 'completed') {
      if (gate.conclusion !== 'success') {
        throw new Error(`Release E2E gate: ${gate.conclusion}`);
      }
      return;
    }
    await pause(15000);
  }
  throw new Error('Timed out waiting for release E2E tests');
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) await waitForReleaseTests();
