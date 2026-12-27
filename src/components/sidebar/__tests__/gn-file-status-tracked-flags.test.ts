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
import type { GnFileStatus } from '../gn-file-status.ts';
import type { StatusEntry } from '../../../types/git.types.ts';
import { uiStore } from '../../../stores/ui.store.ts';
import { isRefOpRunning, tryAcquireRefOp, releaseRefOp } from '../../../utils/ref-lock.ts';
import { trackedFlagUpdateError } from '../../../services/git/tracked-flags.ts';
import '../gn-file-status.ts';

const repo = '/tracked-flags-repo';
const file: StatusEntry = { path: 'config.env', status: 'modified', isStaged: false, isConflicted: false };
let entries: StatusEntry[];
let flags: Array<{ path: string; skipWorktree: boolean; assumeUnchanged: boolean }>;

async function settle(el: GnFileStatus): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 20));
  await el.updateComplete;
}

async function render(): Promise<GnFileStatus> {
  const el = await fixture<GnFileStatus>(html`<gn-file-status .repositoryPath=${repo}></gn-file-status>`);
  await settle(el);
  return el;
}

function openMenu(el: GnFileStatus, selected: StatusEntry): Promise<unknown> {
  (el as unknown as { contextMenu: unknown }).contextMenu = {
    visible: true, x: 0, y: 0, file: selected, isStaged: selected.isStaged,
  };
  return el.updateComplete;
}

function menuButton(el: GnFileStatus, label: string): HTMLButtonElement | undefined {
  return [...el.shadowRoot!.querySelectorAll<HTMLButtonElement>('.context-menu-item')]
    .find((button) => button.textContent?.includes(label));
}

describe('tracked file flags', () => {
  beforeEach(() => {
    calls.length = 0;
    entries = [file];
    flags = [];
    invoke = async (command) => {
      if (command === 'get_status') return entries;
      if (command === 'list_tracked_flags') return flags;
      if (command === 'plugin:dialog|message') return 'Ok';
      return null;
    };
    const state = uiStore.getState();
    state.toasts.forEach((toast) => state.removeToast(toast.id));
  });

  it('describes failures even when an error message is unavailable', () => {
    expect(trackedFlagUpdateError()).to.equal('Could not update tracked file flags');
    expect(trackedFlagUpdateError({})).to.equal('Could not update tracked file flags');
    expect(trackedFlagUpdateError({ message: 'Cannot write index' })).to.equal('Cannot write index');
  });

  it('only offers flags for tracked, non-conflicted files and confirms enabling them', async () => {
    const el = await render();
    for (const selected of [
      { ...file, status: 'untracked' as const },
      { ...file, status: 'renamed' as const },
      { ...file, status: 'copied' as const },
      { ...file, status: 'new' as const },
      { ...file, status: 'deleted' as const, isStaged: true },
      { ...file, isConflicted: true },
    ]) {
      await openMenu(el, selected);
      expect(menuButton(el, 'Mark skip-worktree')).to.equal(undefined);
    }
    await openMenu(el, file);
    menuButton(el, 'Mark skip-worktree')!.click();
    await settle(el);
    expect(calls.filter((call) => call.command === 'set_tracked_flag').at(-1)?.args).to.deep.equal({
      path: repo, filePath: file.path, flag: 'skipWorktree', enabled: true,
    });
    await openMenu(el, file);
    menuButton(el, 'Mark assume-unchanged')!.click();
    await settle(el);
    expect(calls.filter((call) => call.command === 'set_tracked_flag').at(-1)?.args).to.deep.equal({
      path: repo, filePath: file.path, flag: 'assumeUnchanged', enabled: true,
    });
    expect(calls.filter((call) => call.command === 'plugin:dialog|message')).to.have.length(2);
  });

  it('shows and clears both flags even when the working tree is clean', async () => {
    entries = [];
    flags = [{ path: file.path, skipWorktree: true, assumeUnchanged: true }];
    const el = await render();
    expect(el.shadowRoot!.textContent).to.include('Working tree clean').and.include('Hidden tracked files');
    const clear = el.shadowRoot!.querySelector<HTMLButtonElement>('[aria-label="Clear skip-worktree for config.env"]')!;
    clear.click();
    await settle(el);
    expect(calls.filter((call) => call.command === 'set_tracked_flag').at(-1)?.args).to.deep.equal({
      path: repo, filePath: file.path, flag: 'skipWorktree', enabled: false,
    });
    el.shadowRoot!.querySelector<HTMLButtonElement>('[aria-label="Clear assume-unchanged for config.env"]')!.click();
    await settle(el);
    expect(calls.filter((call) => call.command === 'set_tracked_flag').at(-1)?.args).to.deep.equal({
      path: repo, filePath: file.path, flag: 'assumeUnchanged', enabled: false,
    });
    expect(calls.filter((call) => call.command === 'plugin:dialog|message')).to.have.length(0);
  });

  it('only offers the clear action for flags each file actually has', async () => {
    entries = [];
    flags = [
      { path: 'skip.txt', skipWorktree: true, assumeUnchanged: false },
      { path: 'assume.txt', skipWorktree: false, assumeUnchanged: true },
    ];
    const el = await render();
    expect(el.shadowRoot!.querySelector('[aria-label="Clear skip-worktree for skip.txt"]')).to.exist;
    expect(el.shadowRoot!.querySelector('[aria-label="Clear assume-unchanged for skip.txt"]')).not.to.exist;
    expect(el.shadowRoot!.querySelector('[aria-label="Clear assume-unchanged for assume.txt"]')).to.exist;
    expect(el.shadowRoot!.querySelector('[aria-label="Clear skip-worktree for assume.txt"]')).not.to.exist;
  });

  it('does not change flags after cancellation or a repository switch', async () => {
    let answer!: (value: unknown) => void;
    const el = await render();
    invoke = async (command) => command === 'plugin:dialog|message'
      ? new Promise((resolve) => { answer = resolve; })
      : command === 'get_status' ? entries : flags;
    await openMenu(el, file);
    menuButton(el, 'Mark skip-worktree')!.click();
    await settle(el);
    answer('Cancel');
    await settle(el);
    await openMenu(el, file);
    menuButton(el, 'Mark skip-worktree')!.click();
    await settle(el);
    el.repositoryPath = '/another-repo';
    await el.updateComplete;
    answer('Ok');
    await settle(el);
    expect(calls.filter((call) => call.command === 'set_tracked_flag')).to.have.length(0);
  });

  it('invalidates a pending confirmation after a same-repository refresh or reconnect', async () => {
    const el = await render();
    let answer!: (value: unknown) => void;
    invoke = async (command) => command === 'plugin:dialog|message'
      ? new Promise((resolve) => { answer = resolve; })
      : command === 'get_status' ? entries : flags;
    for (const refresh of [false, true]) {
      await openMenu(el, file);
      menuButton(el, 'Mark skip-worktree')!.click();
      await settle(el);
      expect(isRefOpRunning(repo)).to.equal(true);
      if (refresh) {
        entries = [];
        await el.loadStatus();
      } else {
        const parent = el.parentNode!;
        el.remove();
        parent.appendChild(el);
      }
      answer('Ok');
      await settle(el);
      expect(isRefOpRunning(repo)).to.equal(false);
    }
    expect(calls.filter((call) => call.command === 'set_tracked_flag')).to.have.length(0);
  });

  it('does not refresh the new repository when an update finishes after switching tabs', async () => {
    const el = await render();
    let finish!: () => void;
    invoke = async (command) => {
      if (command === 'set_tracked_flag') return new Promise<void>((resolve) => { finish = resolve; });
      if (command === 'plugin:dialog|message') return 'Ok';
      return [];
    };
    await openMenu(el, file);
    menuButton(el, 'Mark skip-worktree')!.click();
    await settle(el);
    el.repositoryPath = '/another-repo';
    await settle(el);
    calls.length = 0;
    finish();
    await settle(el);
    expect(calls.some(({ command }) => command === 'get_status')).to.equal(false);
    expect(isRefOpRunning(repo)).to.equal(false);
  });

  it('surfaces list and update failures and respects repository locks', async () => {
    const el = await render();
    invoke = async (command) => {
      if (command === 'list_tracked_flags') throw new Error('Cannot read index');
      if (command === 'set_tracked_flag') throw new Error('Cannot write index');
      if (command === 'get_status') return entries;
      if (command === 'plugin:dialog|message') return 'Ok';
      return null;
    };
    await el.loadStatus();
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('Cannot read index');
    await openMenu(el, file);
    menuButton(el, 'Mark skip-worktree')!.click();
    await settle(el);
    expect(uiStore.getState().toasts.some((toast) => toast.message.includes('Cannot write index'))).to.equal(true);
    expect(tryAcquireRefOp(repo)).to.equal(true);
    try {
      await openMenu(el, file);
      menuButton(el, 'Mark skip-worktree')!.click();
      await settle(el);
      expect(calls.filter((call) => call.command === 'set_tracked_flag')).to.have.length(1);
    } finally {
      releaseRefOp(repo);
    }
  });

  it('ignores reentrant updates and catches unexpected transport failures', async () => {
    const el = await render();
    const internal = el as unknown as {
      flagsBusy: boolean;
      changeTrackedFlag: (path: string, flag: string, enabled: boolean) => Promise<void>;
    };
    internal.flagsBusy = true;
    await internal.changeTrackedFlag(file.path, 'skipWorktree', false);
    expect(calls.filter((call) => call.command === 'set_tracked_flag')).to.have.length(0);
    internal.flagsBusy = false;
    invoke = async () => { throw { get message() { throw new Error('Unexpected index failure'); } }; };
    await internal.changeTrackedFlag(file.path, 'skipWorktree', false);
    expect(uiStore.getState().toasts.some((toast) => toast.message.includes('Unexpected index failure'))).to.equal(true);
    expect(internal.flagsBusy).to.equal(false);
    invoke = async () => { throw { get message() { throw 'unexpected'; } }; };
    await internal.changeTrackedFlag(file.path, 'skipWorktree', false);
    expect(uiStore.getState().toasts.some((toast) => toast.message.includes('Could not update tracked file flags'))).to.equal(true);
    expect(internal.flagsBusy).to.equal(false);
  });
});
