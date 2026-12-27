type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;
let invoke: MockInvoke = async () => null;
const calls: Array<{ command: string; args?: unknown }> = [];
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: unknown) => {
    calls.push({ command, args });
    return invoke(command, args);
  },
  transformCallback: () => 1,
};

import { expect, fixture, html } from '@open-wc/testing';
import type { GnRepositoryHealthDialog } from '../gn-repository-health-dialog.ts';
import { resetMaintenanceLocks, tryAcquireMaintenance, releaseMaintenance } from '../../../utils/maintenance-confirms.ts';
import { isRefOpRunning, subscribeRefOps } from '../../../utils/ref-lock.ts';
import { rerereUpdateError } from '../gn-repository-health-dialog.ts';

const repo = '/repo-a';
const state = {
  commonDir: '/repo-a/.git',
  enabled: true,
  autoUpdate: false,
  paths: ['src/conflict.ts'],
  resolutions: [{ id: '0123456789', resolved: true }, { id: '9876543210', resolved: false }],
  diff: '-old\n+new',
};

async function settle(el: GnRepositoryHealthDialog): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await el.updateComplete;
}

async function render(): Promise<GnRepositoryHealthDialog> {
  const el = await fixture<GnRepositoryHealthDialog>(
    html`<gn-repository-health-dialog .repositoryPath=${repo}></gn-repository-health-dialog>`,
  );
  await settle(el);
  return el;
}

function button(el: GnRepositoryHealthDialog, text: string): HTMLButtonElement {
  return [...el.shadowRoot!.querySelectorAll('button')].find((item) => item.textContent?.includes(text))!;
}

describe('repository health rerere', () => {
  it('uses a fallback when an update error has no message', () => {
    expect(rerereUpdateError(undefined)).to.equal('Could not update recorded resolutions');
    expect(rerereUpdateError({})).to.equal('Could not update recorded resolutions');
    expect(rerereUpdateError({ message: 'detail' })).to.equal('detail');
    expect(rerereUpdateError({ message: '' })).to.equal('');
  });

  beforeEach(() => {
    calls.length = 0;
    resetMaintenanceLocks();
    invoke = async (command) => {
      if (command === 'get_rerere_state') return state;
      if (command === 'plugin:dialog|message') return 'Ok';
      return null;
    };
  });
  afterEach(() => resetMaintenanceLocks());

  it('renders state, updates both settings, and stays pinned to its original repository', async () => {
    const el = await render();
    expect(el.shadowRoot!.textContent).to.include('Recorded conflicts: 2').and.include('src/conflict.ts')
      .and.include('Resolved').and.include('Unresolved').and.include('+new');
    el.repositoryPath = '/repo-b';
    const checkboxes = el.shadowRoot!.querySelectorAll<HTMLInputElement>('input[type=checkbox]');
    expect(checkboxes[0].checked).to.equal(true);
    checkboxes[0].click();
    await settle(el);
    checkboxes[1].click();
    await settle(el);
    expect(calls.filter((call) => call.command === 'set_rerere_setting').map((call) => call.args)).to.deep.equal([
      { path: repo, autoUpdate: false, enabled: false },
      { path: repo, autoUpdate: true, enabled: true },
    ]);
  });

  it('confirms destructive actions and sends only the selected conflict path', async () => {
    const el = await render();
    for (const [label, action, filePath] of [
      ['Forget', 'forget', 'src/conflict.ts'],
      ['Clear current', 'clear', null],
      ['Remove expired', 'gc', null],
    ] as const) {
      button(el, label).click();
      await settle(el);
      expect(calls.filter((call) => call.command === 'run_rerere_action').at(-1)?.args)
        .to.deep.equal({ path: repo, action, filePath });
    }
    expect(calls.filter((call) => call.command === 'plugin:dialog|message')).to.have.length(3);
    invoke = async (command) => command === 'plugin:dialog|message' ? 'Cancel' : state;
    button(el, 'Forget').click();
    await settle(el);
    expect(calls.filter((call) => call.command === 'run_rerere_action')).to.have.length(3);
  });

  it('reverts a failed toggle and reports loading errors without exposing stale actions', async () => {
    const el = await render();
    invoke = async (command) => {
      if (command === 'set_rerere_setting') throw { message: 'Cannot update setting' };
      if (command === 'get_rerere_state') throw { message: 'Cannot load state' };
      return null;
    };
    const checkbox = el.shadowRoot!.querySelector<HTMLInputElement>('input[type=checkbox]')!;
    checkbox.click();
    await settle(el);
    expect(checkbox.checked).to.equal(true);
    const component = el as unknown as { loadRerere: () => Promise<void> };
    await component.loadRerere();
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('Cannot load state');
    expect(button(el, 'Forget')).to.equal(undefined);
  });

  it('handles an empty diff and missing state', async () => {
    invoke = async (command) => command === 'get_rerere_state' ? { ...state, diff: '' } : null;
    const el = await render();
    expect(el.shadowRoot!.querySelector('.rerere-diff')).to.equal(null);
    invoke = async () => null;
    await (el as unknown as { loadRerere: () => Promise<void> }).loadRerere();
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('Could not load recorded resolutions');
    expect(button(el, 'Forget')).to.equal(undefined);
  });

  it('does not execute after its repository closes during confirmation', async () => {
    let answer!: (value: unknown) => void;
    invoke = async (command) => {
      if (command === 'get_rerere_state') return state;
      if (command === 'plugin:dialog|message') return new Promise((resolve) => { answer = resolve; });
      return null;
    };
    const el = await render();
    let closed = 0;
    el.addEventListener('close', () => { closed++; });
    button(el, 'Forget').click();
    await settle(el);
    expect(el.isRunning).to.equal(true);
    el.closeWhenIdle();
    answer('Ok');
    await settle(el);
    expect(closed).to.equal(1);
    expect(calls.filter((call) => call.command === 'run_rerere_action')).to.have.length(0);
  });

  it('does not mutate while another operation owns the repository lock', async () => {
    const el = await render();
    expect(tryAcquireMaintenance(repo)).to.equal(true);
    await el.updateComplete;
    expect(button(el, 'Forget').disabled).to.equal(true);
    await (el as unknown as { changeRerere: (change: object) => Promise<void> })
      .changeRerere({ autoUpdate: false, enabled: false });
    expect(calls.filter((call) => call.command === 'set_rerere_setting')).to.have.length(0);
    releaseMaintenance(repo);
  });

  it('ignores stale state loads and catches unexpected transport failures', async () => {
    const el = await render();
    const internal = el as unknown as {
      pinnedRepoPath: string;
      loadRerere: () => Promise<void>;
      toggleRerere: (event: Event, autoUpdate: boolean) => void;
    };
    let resolve!: (value: unknown) => void;
    invoke = () => new Promise((done) => { resolve = done; });
    const older = internal.loadRerere();
    invoke = async () => ({ ...state, paths: ['newer.txt'] });
    await internal.loadRerere();
    resolve({ ...state, paths: ['stale.txt'] });
    await older;
    await el.updateComplete;
    expect(el.shadowRoot!.textContent).to.include('newer.txt').and.not.include('stale.txt');
    invoke = async () => { throw { get message() { throw new Error('Unexpected load failure'); } }; };
    await internal.loadRerere();
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('Unexpected load failure');
    invoke = async () => { throw { get message() { throw 'unavailable'; } }; };
    await internal.loadRerere();
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('Could not load recorded resolutions');
    internal.toggleRerere(new Event('change'), false);
    internal.pinnedRepoPath = '';
    await internal.loadRerere();
  });

  it('honors a lost lock race after confirmation', async () => {
    let answer!: (value: unknown) => void;
    invoke = async (command) => {
      if (command === 'get_rerere_state') return state;
      if (command === 'plugin:dialog|message') return new Promise((resolve) => { answer = resolve; });
      return null;
    };
    const el = await render();
    button(el, 'Forget').click();
    await settle(el);
    expect(tryAcquireMaintenance(repo)).to.equal(true);
    answer('Ok');
    await settle(el);
    expect(calls.filter((call) => call.command === 'run_rerere_action')).to.have.length(0);
    releaseMaintenance(repo);
  });

  it('keeps the operation lock through a running setting update and defers close', async () => {
    let resolve!: (value: unknown) => void;
    invoke = async (command) => {
      if (command === 'get_rerere_state') return state;
      if (command === 'set_rerere_setting') return new Promise((done) => { resolve = done; });
      return null;
    };
    const el = await render();
    let closed = 0;
    el.addEventListener('close', () => { closed++; });
    el.shadowRoot!.querySelector<HTMLInputElement>('input[type=checkbox]')!.click();
    await settle(el);
    expect(el.isRunning).to.equal(true);
    const change = (el as unknown as { changeRerere: (change: object) => Promise<void> }).changeRerere.bind(el);
    await change({ autoUpdate: false, enabled: false });
    el.closeWhenIdle();
    resolve(null);
    await settle(el);
    expect(closed).to.equal(1);
    expect(calls.filter((call) => call.command === 'set_rerere_setting')).to.have.length(1);
  });

  it('disables rerere actions across linked worktrees until the shared claim is released', async () => {
    let resolve!: (value: unknown) => void;
    invoke = async (command) => {
      if (command === 'get_rerere_state') return state;
      if (command === 'set_rerere_setting') return new Promise((done) => { resolve = done; });
      return null;
    };
    const first = await render();
    const second = await fixture<GnRepositoryHealthDialog>(
      html`<gn-repository-health-dialog .repositoryPath=${'/repo-b'}></gn-repository-health-dialog>`,
    );
    await settle(second);
    first.shadowRoot!.querySelector<HTMLInputElement>('input[type=checkbox]')!.click();
    await settle(first);
    await second.updateComplete;
    expect(button(second, 'Forget').disabled).to.equal(true);
    resolve(null);
    await settle(first);
    await second.updateComplete;
    expect(button(second, 'Forget').disabled).to.equal(false);
  });

  it('releases the worktree claim if another operation wins the common-directory claim', async () => {
    const el = await render();
    let won = false;
    const unsubscribe = subscribeRefOps(() => {
      if (!won && isRefOpRunning(repo)) {
        won = true;
        expect(tryAcquireMaintenance(state.commonDir)).to.equal(true);
      }
    });
    try {
      el.shadowRoot!.querySelector<HTMLInputElement>('input[type=checkbox]')!.click();
      await settle(el);
      expect(won).to.equal(true);
      expect(calls.filter((call) => call.command === 'set_rerere_setting')).to.have.length(0);
      expect(isRefOpRunning(repo)).to.equal(false);
    } finally {
      unsubscribe();
      releaseMaintenance(state.commonDir);
    }
  });

  it('clears the running state after an unexpected action failure', async () => {
    const el = await render();
    invoke = async () => { throw { get message() { throw new Error('Unexpected update failure'); } }; };
    await (el as unknown as { changeRerere: (change: object) => Promise<void> })
      .changeRerere({ autoUpdate: false, enabled: false });
    expect(el.isRunning).to.equal(false);
    invoke = async () => { throw { get message() { throw 'unavailable'; } }; };
    await (el as unknown as { changeRerere: (change: object) => Promise<void> })
      .changeRerere({ autoUpdate: false, enabled: false });
    expect(el.isRunning).to.equal(false);
    expect(tryAcquireMaintenance(repo)).to.equal(true);
    releaseMaintenance(repo);
  });
});
