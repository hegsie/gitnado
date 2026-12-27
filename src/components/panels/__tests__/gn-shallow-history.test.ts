type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
let invoke: Invoke = async () => null;
let callback = 0;

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: Record<string, unknown>) => invoke(command, args),
  transformCallback: () => callback++,
};

import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import { settingsStore } from '../../../stores/settings.store.ts';
import { uiStore } from '../../../stores/ui.store.ts';
import { progressService } from '../../../services/progress.service.ts';
import type { GnShallowHistory } from '../gn-shallow-history.ts';
import '../gn-shallow-history.ts';

describe('shallow history actions', () => {
  beforeEach(() => {
    settingsStore.setState({ offlineMode: false, remoteAllowlist: [] });
    uiStore.setState({ toasts: [] });
    invoke = async () => null;
  });

  it('validates the depth and refreshes the repository after deepening', async () => {
    const calls: Array<{ command: string; args?: Record<string, unknown> }> = [];
    invoke = async (command, args) => {
      calls.push({ command, args });
      return null;
    };
    const refreshed: string[] = [];
    const listener = (event: Event) => refreshed.push((event as CustomEvent).detail.repoPath);
    window.addEventListener('repository-refresh', listener);
    try {
      const el = await fixture<GnShallowHistory>(
        html`<gn-shallow-history .repositoryPath=${'/repo'}></gn-shallow-history>`,
      );
      const input = el.shadowRoot!.querySelector('input')!;
      const [deepen, full] = [...el.shadowRoot!.querySelectorAll('button')];
      input.value = '0';
      input.dispatchEvent(new Event('input'));
      await el.updateComplete;
      expect(deepen.disabled).to.be.true;
      expect(full.disabled).to.be.false;
      input.value = '13';
      input.dispatchEvent(new Event('input'));
      await el.updateComplete;
      deepen.click();
      await waitUntil(() => refreshed.length === 1);
      const call = calls.find(({ command }) => command === 'deepen_repository_with_progress');
      expect(call?.args).to.include({ path: '/repo', depth: 13 });
      expect(call?.args?.operationId).to.be.a('string');
      expect(refreshed).to.deep.equal(['/repo']);
      expect(progressService.getOperations()).to.have.length(0);
    } finally {
      window.removeEventListener('repository-refresh', listener);
    }
  });

  it('disables actions during a fetch and reports a failure', async () => {
    let rejectFetch: (reason: unknown) => void = () => {};
    invoke = async (command) => {
      if (command === 'unshallow_repository_with_progress') {
        return new Promise((_resolve, reject) => { rejectFetch = reject; });
      }
      return null;
    };
    const el = await fixture<GnShallowHistory>(
      html`<gn-shallow-history .repositoryPath=${'/repo'}></gn-shallow-history>`,
    );
    const buttons = [...el.shadowRoot!.querySelectorAll('button')];
    buttons[1].click();
    await waitUntil(() => progressService.getOperations().length === 1);
    await el.updateComplete;
    expect(buttons.every((button) => button.disabled)).to.be.true;
    rejectFetch({ code: 'OPERATION_FAILED', message: 'Remote unavailable' });
    await waitUntil(() => uiStore.getState().toasts.some((toast) => toast.message === 'Remote unavailable'));
    await el.updateComplete;
    expect(buttons.every((button) => !button.disabled)).to.be.true;
    expect(progressService.getOperations()).to.have.length(0);
  });

  it('respects the offline gate without starting a fetch', async () => {
    settingsStore.setState({ offlineMode: true });
    const calls: string[] = [];
    invoke = async (command) => {
      calls.push(command);
      return command === 'get_remotes' ? [] : null;
    };
    const el = await fixture<GnShallowHistory>(
      html`<gn-shallow-history .repositoryPath=${'/repo'}></gn-shallow-history>`,
    );
    el.shadowRoot!.querySelectorAll('button')[1].click();
    await waitUntil(() => uiStore.getState().toasts.some((toast) => /offline/i.test(toast.message)));
    expect(calls).not.to.include('unshallow_repository_with_progress');
    await waitUntil(() => progressService.getOperations().length === 0);
  });

  it('fetches full history and gives a fallback for an empty error', async () => {
    const el = await fixture<GnShallowHistory>(
      html`<gn-shallow-history .repositoryPath=${'/repo'}></gn-shallow-history>`,
    );
    const full = el.shadowRoot!.querySelectorAll('button')[1];
    full.click();
    await waitUntil(() => uiStore.getState().toasts.some((toast) => toast.message === 'Fetched available history'));
    invoke = async (command) => {
      if (command === 'unshallow_repository_with_progress') throw '';
      return null;
    };
    full.click();
    await waitUntil(() => uiStore.getState().toasts.some((toast) => toast.message === 'Could not fetch history'));
  });

  it('refuses missing paths, invalid depths, and duplicate requests', async () => {
    let calls = 0;
    let finishFetch: () => void = () => {};
    invoke = async (command) => {
      if (command === 'deepen_repository_with_progress') {
        calls++;
        return new Promise((resolve) => { finishFetch = () => resolve(null); });
      }
      return null;
    };
    const el = await fixture<GnShallowHistory>(html`<gn-shallow-history></gn-shallow-history>`);
    const fetchHistory = (el as unknown as { fetchHistory: (deepen: boolean) => Promise<void> })
      .fetchHistory.bind(el);
    await fetchHistory(true);
    el.repositoryPath = '/repo';
    const input = el.shadowRoot!.querySelector('input')!;
    input.value = '0';
    input.dispatchEvent(new Event('input'));
    await fetchHistory(true);
    expect(calls).to.equal(0);
    input.value = '2';
    input.dispatchEvent(new Event('input'));
    const pending = fetchHistory(true);
    await waitUntil(() => calls === 1);
    await fetchHistory(true);
    expect(calls).to.equal(1);
    finishFetch();
    await pending;
  });

  it('keeps the shared remote lock when the banner is recreated', async () => {
    let finishFetch: () => void = () => {};
    invoke = async (command) => {
      if (command === 'deepen_repository_with_progress') {
        return new Promise((resolve) => { finishFetch = () => resolve(null); });
      }
      return null;
    };
    const first = await fixture<GnShallowHistory>(
      html`<gn-shallow-history .repositoryPath=${'/repo'}></gn-shallow-history>`,
    );
    first.shadowRoot!.querySelector('button')!.click();
    await waitUntil(() => progressService.getOperations().length === 1);
    first.remove();
    const second = await fixture<GnShallowHistory>(
      html`<gn-shallow-history .repositoryPath=${'/repo'}></gn-shallow-history>`,
    );
    expect([...second.shadowRoot!.querySelectorAll('button')].every((button) => button.disabled)).to.be.true;
    finishFetch();
    await waitUntil(() => progressService.getOperations().length === 0);
    await second.updateComplete;
    expect([...second.shadowRoot!.querySelectorAll('button')].every((button) => !button.disabled)).to.be.true;
  });
});
