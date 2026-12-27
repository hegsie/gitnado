import { elementUpdated, expect, fixture, fixtureCleanup, html, waitUntil } from '@open-wc/testing';
import { settingsStore } from '../../../stores/settings.store.ts';
import { resetRefOpLocks, tryAcquireRefOp } from '../../../utils/ref-lock.ts';
import '../gn-subtree-dialog.ts';
import type { GnSubtreeDialog } from '../gn-subtree-dialog.ts';

const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
let failure = false;
let pending: Promise<unknown> | undefined;
let remoteUrl = '/remote/repo';

(globalThis as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
  invoke: async (command: string, args: Record<string, unknown>) => {
    calls.push({ command, args });
    if (command === 'get_subtree_remote_url') return remoteUrl;
    if (failure) throw new Error('Transfer failed');
    if (pending) return pending;
    return command === 'split_subtree' ? 'abc123' : null;
  },
  transformCallback: () => 0,
};

async function openDialog(): Promise<GnSubtreeDialog> {
  const dialog = await fixture<GnSubtreeDialog>(
    html`<gn-subtree-dialog .repositoryPath=${'/repo'} .open=${true}></gn-subtree-dialog>`,
  );
  await elementUpdated(dialog);
  return dialog;
}

function input(dialog: GnSubtreeDialog, name: string, value: string): void {
  const element = dialog.shadowRoot!.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
  element.value = value;
  element.dispatchEvent(new Event('input'));
}

async function select(dialog: GnSubtreeDialog, value: string): Promise<void> {
  const element = dialog.shadowRoot!.querySelector<HTMLSelectElement>('[name="operation"]')!;
  element.value = value;
  element.dispatchEvent(new Event('change'));
  await elementUpdated(dialog);
}

function submit(dialog: GnSubtreeDialog): void {
  dialog.shadowRoot!.querySelector('form')!.dispatchEvent(new Event('submit', { cancelable: true }));
}

describe('subtree dialog', () => {
  beforeEach(() => {
    calls.length = 0;
    failure = false;
    pending = undefined;
    remoteUrl = '/remote/repo';
    resetRefOpLocks();
    settingsStore.setState({ offlineMode: false, confirmNetworkOps: false, remoteAllowlist: [] });
  });

  afterEach(() => {
    fixtureCleanup();
    resetRefOpLocks();
    settingsStore.setState({ offlineMode: false, confirmNetworkOps: false, remoteAllowlist: [] });
  });

  it('validates required fields before invoking Git', async () => {
    const dialog = await openDialog();
    submit(dialog);
    await elementUpdated(dialog);
    expect(dialog.shadowRoot!.querySelector('[role="alert"]')!.textContent).to.contain('prefix');
    expect(calls).to.deep.equal([]);
    input(dialog, 'prefix', 'vendor/lib');
    input(dialog, 'remote', '');
    submit(dialog);
    expect(calls).to.deep.equal([]);
  });

  it('runs a local split and displays the resulting commit', async () => {
    const dialog = await openDialog();
    await select(dialog, 'split');
    input(dialog, 'prefix', 'vendor/lib');
    submit(dialog);
    await waitUntil(() => dialog.shadowRoot!.querySelector('[role="status"]') !== null);
    expect(dialog.shadowRoot!.querySelector('[role="status"]')!.textContent).to.contain('abc123');
    expect(calls.map((call) => call.command)).to.deep.equal(['split_subtree']);
  });

  it('pins the repository and reports successful mutations to it', async () => {
    const dialog = await openDialog();
    const changed: string[] = [];
    dialog.addEventListener('subtrees-changed', (event) => {
      changed.push((event as CustomEvent<{ repositoryPath: string }>).detail.repositoryPath);
    });
    dialog.repositoryPath = '/other';
    await elementUpdated(dialog);
    expect(dialog.pinnedRepositoryPathIfOpen).to.equal('/repo');
    input(dialog, 'prefix', 'vendor/lib');
    input(dialog, 'branch', 'stable');
    const checkbox = dialog.shadowRoot!.querySelector<HTMLInputElement>('[type="checkbox"]')!;
    checkbox.checked = false;
    checkbox.dispatchEvent(new Event('change'));
    submit(dialog);
    await waitUntil(() => changed.length === 1);
    expect(changed).to.deep.equal(['/repo']);
    expect(calls[1].args).to.include({ path: '/repo', branch: 'stable', squash: false });
    dialog.open = false;
    await elementUpdated(dialog);
    expect(dialog.pinnedRepositoryPathIfOpen).to.equal(null);
  });

  it('refreshes the pinned repository after a conflicting pull and successful push', async () => {
    const dialog = await openDialog();
    const changed: string[] = [];
    dialog.addEventListener('subtrees-changed', (event) => {
      changed.push((event as CustomEvent<{ repositoryPath: string }>).detail.repositoryPath);
    });
    input(dialog, 'prefix', 'vendor/lib');
    await select(dialog, 'pull');
    dialog.repositoryPath = '/other';
    (dialog as unknown as { executeSubtree: () => Promise<unknown> }).executeSubtree =
      async () => ({ success: false, error: { message: 'Merge conflict' } });
    submit(dialog);
    await waitUntil(() => dialog.shadowRoot!.querySelector('[role="alert"]') !== null);
    expect(changed).to.deep.equal(['/repo']);
    await select(dialog, 'push');
    (dialog as unknown as { executeSubtree: () => Promise<unknown> }).executeSubtree =
      async () => ({ success: true });
    submit(dialog);
    await waitUntil(() => !dialog.operationInFlight);
    expect(changed).to.deep.equal(['/repo', '/repo']);
  });

  it('reports transfer errors and leaves policy refusals to the gate', async () => {
    const dialog = await openDialog();
    input(dialog, 'prefix', 'vendor/lib');
    failure = true;
    submit(dialog);
    await waitUntil(() => dialog.shadowRoot!.querySelector('[role="alert"]') !== null);
    expect(dialog.shadowRoot!.querySelector('[role="alert"]')!.textContent).to.contain('Transfer failed');
    failure = false;
    remoteUrl = 'ssh://git@example.test/repo';
    settingsStore.setState({ offlineMode: true });
    await select(dialog, 'push');
    submit(dialog);
    await waitUntil(() => !dialog.operationInFlight);
    await elementUpdated(dialog);
    expect(dialog.shadowRoot!.querySelector('[role="alert"]')).to.equal(null);
  });

  it('reports unexpected failures and releases the repository lock', async () => {
    for (const [result, message] of [
      [{ success: false }, 'Subtree operation failed.'],
      [new Error('Unexpected error'), 'Unexpected error'],
      ['unexpected rejection', 'Subtree operation failed.'],
    ] as const) {
      const dialog = await openDialog();
      input(dialog, 'prefix', 'vendor/lib');
      (dialog as unknown as { executeSubtree: () => Promise<unknown> }).executeSubtree =
        async () => {
          if (result instanceof Error || typeof result === 'string') throw result;
          return result;
        };
      submit(dialog);
      await waitUntil(() => dialog.shadowRoot!.querySelector('[role="alert"]') !== null);
      expect(dialog.shadowRoot!.querySelector('[role="alert"]')!.textContent).to.contain(message);
      expect(tryAcquireRefOp('/repo')).to.equal(true);
      resetRefOpLocks();
      dialog.remove();
    }
  });

  it('serializes operations and refuses to close while one is running', async () => {
    const dialog = await openDialog();
    input(dialog, 'prefix', 'vendor/lib');
    tryAcquireRefOp('/repo');
    submit(dialog);
    expect(calls).to.deep.equal([]);
    resetRefOpLocks();
    let finish!: (value: unknown) => void;
    pending = new Promise((resolve) => { finish = resolve; });
    let closed = 0;
    dialog.addEventListener('close', () => { closed++; });
    submit(dialog);
    await waitUntil(() => calls.some((call) => call.command === 'add_subtree'));
    submit(dialog);
    const modal = dialog.shadowRoot!.querySelector('gn-modal')!;
    modal.close();
    await elementUpdated(modal);
    expect(modal.open).to.equal(true);
    expect(closed).to.equal(0);
    finish(null);
    await waitUntil(() => !dialog.operationInFlight);
    modal.close();
    expect(closed).to.equal(1);
  });
});
