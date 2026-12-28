import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';

const workflow = (file) =>
  readFileSync(new URL(`../workflows/${file}`, import.meta.url), 'utf8');

/** The shell script of the workflow's last step, run here as GitHub would run it. */
const SCRIPT = workflow('native-changes.yml')
  .split(/^ {8}run: \|\n/m)[1]
  .replace(/^ {10}/gm, '');

/** Runs the script on a merge commit that changes `files`, and returns its outputs. */
function scope(files, { event = 'pull_request' } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'native-changes-'));
  try {
    const git = (...args) =>
      execFileSync(
        'git',
        ['-c', 'user.name=test', '-c', 'user.email=test@example.com', '-c', 'commit.gpgsign=false', ...args],
        { cwd: dir, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] },
      ).trim();
    git('init', '-b', 'main');
    git('commit', '--allow-empty', '-m', 'base');
    const base = git('rev-parse', 'HEAD');
    git('checkout', '-b', 'topic');
    for (const file of files) {
      mkdirSync(join(dir, dirname(file)), { recursive: true });
      writeFileSync(join(dir, file), 'changed\n');
    }
    git('add', '.');
    git('commit', '-m', 'change');
    git('checkout', 'main');
    git('merge', '--no-ff', '-m', 'merge', 'topic');

    const output = join(dir, '.git', 'github-output');
    execFileSync('bash', ['-eo', 'pipefail', '-c', SCRIPT], {
      cwd: dir,
      env: { ...process.env, BASE: event === 'pull_request' ? base : '', GITHUB_OUTPUT: output },
    });
    return Object.fromEntries(
      readFileSync(output, 'utf8').trim().split('\n').map((line) => line.split('=')),
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const CARGO = ['src-tauri/Cargo.toml', 'src-tauri/Cargo.lock'];

test('a Rust dependency update skips the Rust scan but still tests the backend', () => {
  for (const files of [CARGO, ['src-tauri/Cargo.lock'], [...CARGO, 'package.json', 'package-lock.json']]) {
    const outputs = scope(files);
    assert.equal(outputs.rust_scan, 'false', files.join(', '));
    assert.equal(outputs.backend, 'true', files.join(', '));
    assert.equal(outputs.required, 'true', files.join(', '));
  }
});

test('anything else that can affect the backend is scanned', () => {
  for (const file of [
    'src-tauri/src/lib.rs',
    'src-tauri/build.rs',
    'src-tauri/.cargo/config.toml',
    'src-tauri/other/Cargo.toml',
    '.github/workflows/codeql.yml',
  ]) {
    assert.equal(scope([...CARGO, file]).rust_scan, 'true', file);
  }
});

test('a frontend change skips the Rust scan', () => {
  assert.equal(scope(['src/main.ts']).rust_scan, 'false');
});

test('a run that is not for a pull request scans even a dependency update', () => {
  assert.equal(scope(CARGO, { event: 'push' }).rust_scan, 'true');
});

test('CodeQL uses the scan output', () => {
  assert.match(workflow('codeql.yml'), /^ {4}if: needs\.native\.outputs\.rust_scan != 'false'$/m);
});
