type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;
let mockInvoke: MockInvoke = async () => [];
const calls: Array<{ command: string; args?: unknown }> = [];
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: unknown) => {
    calls.push({ command, args });
    return mockInvoke(command, args);
  },
  transformCallback: () => 1,
};

import { expect, fixture, html } from '@open-wc/testing';
import type { GnLineHistoryDialog } from '../gn-line-history-dialog.ts';
import '../gn-line-history-dialog.ts';

const target = {
  path: '/repo', filePath: 'code.c', revision: 'abc123', source: 'commit' as const,
  startLine: 3, endLine: 4,
};

async function settle(el: GnLineHistoryDialog): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await el.updateComplete;
}

function change(el: GnLineHistoryDialog, selector: string, value: string): void {
  const field = el.shadowRoot!.querySelector(selector) as HTMLInputElement;
  field.value = value;
  field.dispatchEvent(new Event('input'));
}

describe('gn-line-history-dialog', () => {
  beforeEach(() => {
    calls.length = 0;
    mockInvoke = async () => [];
  });

  it('loads the selected range and renders commit patches', async () => {
    mockInvoke = async () => [{ oid: '1234567890', author: 'Ada', date: '2025-01-01', subject: 'Change', patch: '-old\n+new' }];
    const el = await fixture<GnLineHistoryDialog>(html`<gn-line-history-dialog .target=${target}></gn-line-history-dialog>`);
    await settle(el);
    expect(calls.find((call) => call.command === 'get_line_history')?.args).to.deep.equal({
      path: '/repo', filePath: 'code.c', revision: 'abc123', source: 'commit',
      startLine: 3, endLine: 4, function: null,
    });
    expect(el.shadowRoot!.textContent).to.include('Change').and.include('Ada').and.include('12345678');
    expect(el.shadowRoot!.querySelector('pre')!.textContent).to.equal('-old\n+new');
  });

  it('validates ranges and searches functions instead of line numbers', async () => {
    const el = await fixture<GnLineHistoryDialog>(html`<gn-line-history-dialog .target=${target}></gn-line-history-dialog>`);
    await settle(el);
    change(el, 'input[type=number]', '0');
    await el.updateComplete;
    (el.shadowRoot!.querySelector('.btn-primary') as HTMLButtonElement).click();
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('valid line range');
    change(el, 'input:not([type=number])', ' hello ');
    await el.updateComplete;
    (el.shadowRoot!.querySelector('.btn-primary') as HTMLButtonElement).click();
    await settle(el);
    expect(calls.at(-1)?.args).to.deep.equal({
      path: '/repo', filePath: 'code.c', revision: 'abc123', source: 'commit',
      startLine: null, endLine: null, function: 'hello',
    });
    expect(el.shadowRoot!.textContent).to.include('No history found');
  });

  it('shows errors and ignores stale requests after input, target changes, and removal', async () => {
    let resolve!: (value: unknown) => void;
    mockInvoke = () => new Promise((done) => { resolve = done; });
    const el = await fixture<GnLineHistoryDialog>(html`<gn-line-history-dialog .target=${target}></gn-line-history-dialog>`);
    change(el, 'input[type=number]', '2');
    resolve([{ oid: 'x', author: '', date: '', subject: 'stale', patch: '' }]);
    await settle(el);
    expect(el.shadowRoot!.textContent).not.to.include('stale');
    mockInvoke = async () => { throw { code: 'GIT_ERROR', message: 'No such function' }; };
    (el.shadowRoot!.querySelector('.btn-primary') as HTMLButtonElement).click();
    await settle(el);
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('No such function');
    mockInvoke = async () => null;
    (el.shadowRoot!.querySelector('.btn-primary') as HTMLButtonElement).click();
    await settle(el);
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('Could not load line history');
    mockInvoke = () => new Promise((done) => { resolve = done; });
    (el.shadowRoot!.querySelector('.btn-primary') as HTMLButtonElement).click();
    await el.updateComplete;
    el.target = null;
    await el.updateComplete;
    resolve([]);
    await settle(el);
    expect(el.shadowRoot!.textContent).not.to.include('No history found');
    el.target = target;
    await el.updateComplete;
    el.remove();
    resolve([]);
    await settle(el);
    expect(el.shadowRoot!.textContent).not.to.include('No history found');
  });

  it('emits one close event when the modal closes', async () => {
    const el = await fixture<GnLineHistoryDialog>(html`<gn-line-history-dialog .target=${target}></gn-line-history-dialog>`);
    await settle(el);
    let closes = 0;
    el.addEventListener('close', () => closes++);
    el.shadowRoot!.querySelector('gn-modal')!.close();
    expect(closes).to.equal(1);
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('gn-modal')!.open).to.equal(false);
    el.target = null;
    await el.updateComplete;
    el.target = target;
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('gn-modal')!.open).to.equal(true);
  });

  it('handles unexpected failures and ignores searches without a target or while loading', async () => {
    let failure: unknown;
    const failingTarget = {
      ...target,
      get path(): string {
        if (failure) throw failure;
        return '/repo';
      },
    };
    const el = await fixture<GnLineHistoryDialog>(html`<gn-line-history-dialog .target=${failingTarget}></gn-line-history-dialog>`);
    await settle(el);
    const search = () => (el as unknown as { search: () => Promise<void> }).search();
    for (const [thrown, message] of [[new Error('Unexpected'), 'Unexpected'], ['failure', 'Could not load line history']] as const) {
      failure = thrown;
      await search();
      failure = null;
      await el.updateComplete;
      expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include(message);
    }
    let reject!: (error: unknown) => void;
    mockInvoke = () => new Promise((_done, fail) => { reject = fail; });
    const stale = search();
    (el as unknown as { invalidate: () => void }).invalidate();
    reject({ get message() { throw new Error('Stale failure'); } });
    await stale;
    await el.updateComplete;
    expect(el.shadowRoot!.textContent).not.to.include('Stale failure');
    let resolve!: (value: unknown) => void;
    mockInvoke = () => new Promise((done) => { resolve = done; });
    const pending = search();
    const count = calls.length;
    await search();
    expect(calls.length).to.equal(count);
    el.target = null;
    await el.updateComplete;
    await search();
    resolve([]);
    await pending;
    expect(calls.length).to.equal(count);
  });
});
