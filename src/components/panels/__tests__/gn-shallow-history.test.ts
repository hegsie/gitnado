type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
let invoke: Invoke = async () => null;
let callback = 0;
const url = 'https://github.com/example/history.git';

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: async (command: string, args?: Record<string, unknown>) => {
    const response = await invoke(command, args);
    if (response === null && command === 'get_history_fetch_target') return { name: 'upstream', url };
    return response;
  },
  transformCallback: () => callback++,
};

import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import { settingsStore } from '../../../stores/settings.store.ts';
import { uiStore } from '../../../stores/ui.store.ts';
import { progressService } from '../../../services/progress.service.ts';
import { deepenRepository, unshallowRepository } from '../../../services/git.service.ts';
import type { GnShallowHistory } from '../gn-shallow-history.ts';
import '../gn-shallow-history.ts';

describe('shallow history actions', () => {
  beforeEach(() => {
    settingsStore.setState({ offlineMode: false, confirmNetworkOps: false, remoteAllowlist: [], networkOperationTimeout: 17 });
    uiStore.setState({ toasts: [] });
    invoke = async () => null;
  });

  it('validates the depth and refreshes the repository after deepening', async () => {
    const calls: Array<{ command: string; args?: Record<string, unknown> }> = [];
    invoke = async (command, args) => {
      calls.push({ command, args });
      if (command === 'get_keyring_token') return 'history-test-token';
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
      expect(call?.args).to.include({
        path: '/repo', depth: 13, remote: 'upstream', remoteUrl: url, timeoutSecs: 17, token: 'history-test-token',
      });
      expect(call?.args?.operationId).to.be.a('string');
      expect(refreshed).to.deep.equal(['/repo']);
      expect(progressService.getOperations()).to.have.length(0);
    } finally {
      window.removeEventListener('repository-refresh', listener);
    }
  });

  it('does not invoke a fetch if the selected remote disappears', async () => {
    invoke = async () => { throw new Error('No fetch remote'); };
    expect((await deepenRepository('/repo', 2)).success).to.be.false;
    invoke = async () => '';
    expect((await unshallowRepository('/repo')).success).to.be.false;
    invoke = async () => ({ name: 'upstream', url: '' });
    expect((await unshallowRepository('/repo')).error?.code).to.equal('REMOTE_NOT_FOUND');
  });

  it('pins the remote for both non-progress commands without a token or deadline', async () => {
    const calls: string[] = [];
    settingsStore.setState({ networkOperationTimeout: 0 });
    invoke = async (command, args) => {
      if (command.endsWith('_repository')) {
        calls.push(command);
        expect(args).to.include({ remote: 'upstream', remoteUrl: url, timeoutSecs: 0, token: undefined });
      }
      return null;
    };
    expect((await deepenRepository('/repo', 1)).success).to.be.true;
    expect((await unshallowRepository('/repo')).success).to.be.true;
    expect(calls).to.deep.equal(['deepen_repository', 'unshallow_repository']);
  });

  it('never sends an origin token to a different fetch host', async () => {
    const mirror = 'https://mirror.example.test/history.git';
    let fetch: Record<string, unknown> | undefined;
    invoke = async (command, args) => {
      if (command === 'get_history_fetch_target') return { name: 'upstream', url: mirror };
      if (command === 'get_keyring_token') return 'origin-test-token';
      if (command === 'unshallow_repository') fetch = args;
      return null;
    };
    expect((await unshallowRepository('/repo')).success).to.be.true;
    expect(fetch).to.include({ remote: 'upstream', remoteUrl: mirror, token: undefined });
  });

  it('confirms and authenticates the first effective URL even when git2 reports a different one', async () => {
    settingsStore.setState({ confirmNetworkOps: true, remoteAllowlist: ['github.com'] });
    const calls: Array<{ command: string; args?: Record<string, unknown> }> = [];
    invoke = async (command, args) => {
      calls.push({ command, args });
      if (command === 'get_history_fetch_target') return { name: 'work', url };
      if (command === 'get_remotes') return [{ name: 'work', url: 'https://other.example/repo.git' }];
      if (command === 'plugin:dialog|message') return 'Ok';
      if (command === 'get_repository_preferred_account') {
        return { id: 'work', integrationType: 'github', config: { type: 'github' } };
      }
      if (args?.key === 'github_token_work') return 'work-token';
      return null;
    };
    expect((await deepenRepository('/repo', 1)).success).to.be.true;
    const args = (name: string) => calls.find(({ command }) => command === name)?.args;
    expect(JSON.stringify(args('plugin:dialog|message'))).to.contain(url);
    expect(args('get_repository_preferred_account')?.repoUrl).to.equal(url);
    expect(args('deepen_repository')).to.include({ remote: 'work', remoteUrl: url, token: 'work-token' });
    expect(calls.map(({ command }) => command)).not.to.include('get_remotes');
  });

  for (const [target, provider, config, token] of [
    ['/backup', 'github', { type: 'github' }, undefined],
    ['http://github.com/org/project', 'github', { type: 'github' }, undefined],
    ['https://bitbucket.org/team/project', 'bitbucket', { type: 'bitbucket' }, 'account-token'],
    ['https://api.bitbucket.org/team/project', 'bitbucket', { type: 'bitbucket' }, 'account-token'],
    ['https://gitlab.example/org/project', 'github', { type: 'github' }, undefined],
    ['https://gitlab.example/org/project', 'gitlab', { type: 'github' }, undefined],
    ['https://gitlab.example/org/project', 'gitlab', { type: 'gitlab', instanceUrl: 'https://else.example' }, undefined],
    ['https://gitlab.example/org/project', 'gitlab', { type: 'gitlab', instanceUrl: 'https://gitlab.example' }, 'account-token'],
    ['https://dev.azure.com/acme/project', 'azure-devops', { type: 'azure-devops', organization: 'other' }, undefined],
    ['https://ssh.dev.azure.com/v3/acme/project', 'azure-devops', { type: 'azure-devops', organization: 'ACME' }, 'account-token'],
    ['https://acme.visualstudio.com/project', 'azure-devops', { type: 'azure-devops', organization: 'acme' }, 'account-token'],
    ['https://dev.azure.com/', 'azure-devops', { type: 'azure-devops', organization: 'acme' }, undefined],
    [url, 'github', { type: 'github' }, undefined],
  ] as const) {
    it(`scopes ${provider} credentials to ${target} with ${JSON.stringify(config)}`, async () => {
      let args: Record<string, unknown> | undefined;
      invoke = async (command, request) => {
        if (command === 'get_history_fetch_target') return { name: 'work', url: target };
        if (command === 'get_repository_preferred_account') return { id: 'work', integrationType: provider, config };
        if (request?.key === `${provider}_token_work` && target !== url) return 'account-token';
        if (command === 'unshallow_repository') args = request;
        return null;
      };
      expect((await unshallowRepository('/repo')).success).to.be.true;
      expect(args).to.include({ remoteUrl: target, token });
    });
  }

  for (const during of ['get_history_fetch_target', 'get_repository_preferred_account']) {
    it(`honours cancellation during ${during} and releases the claim`, async () => {
      const calls: string[] = [];
      invoke = async (command) => {
        calls.push(command);
        if (command === during && !calls.includes('cancel_operation')) {
          const [operation] = progressService.getOperations();
          expect(operation.cancellable).to.be.true;
          progressService.cancelOperation(operation.id);
        }
        return null;
      };
      const el = await fixture<GnShallowHistory>(
        html`<gn-shallow-history .repositoryPath=${'/repo'}></gn-shallow-history>`,
      );
      el.shadowRoot!.querySelector('button')!.click();
      await waitUntil(() => uiStore.getState().toasts.some((toast) => toast.message === 'Fetch cancelled'));
      expect(calls).to.include('cancel_operation');
      expect(calls).not.to.include('deepen_repository_with_progress');
      expect(el.shadowRoot!.querySelector('button')!.disabled).to.be.false;
    });
  }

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
