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
import type { GnRangeDiff } from '../gn-range-diff.ts';
import '../gn-range-diff.ts';

async function renderRangeDiff(): Promise<GnRangeDiff> {
  return fixture(html`<gn-range-diff .repositoryPath=${'/repo'}
    .baseRef=${'main'} .compareRef=${'feature'}></gn-range-diff>`);
}

function input(el: GnRangeDiff, label: string, value: string): void {
  const field = el.shadowRoot!.querySelector(`input[aria-label="${label}"]`) as HTMLInputElement;
  field.value = value;
  field.dispatchEvent(new Event('input'));
}

async function settle(el: GnRangeDiff): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await el.updateComplete;
}

describe('gn-range-diff', () => {
  beforeEach(() => {
    calls.length = 0;
    mockInvoke = async () => [];
  });

  it('compares edited ranges and renders all correspondence types and meta-diffs', async () => {
    mockInvoke = async () => [
      { old: { position: 1, oid: 'aaa' }, new: { position: 1, oid: 'bbb' }, change: '=', subject: 'Same', metaDiff: '' },
      { old: { position: 2, oid: 'ccc' }, new: { position: 2, oid: 'ddd' }, change: '!', subject: 'Changed', metaDiff: '-before\n+after\n' },
      { old: { position: 3, oid: 'eee' }, new: null, change: '<', subject: 'Removed', metaDiff: '' },
      { old: null, new: { position: 3, oid: 'fff' }, change: '>', subject: 'Added', metaDiff: '' },
    ];
    const el = await renderRangeDiff();
    expect((el.shadowRoot!.querySelector('input') as HTMLInputElement).value).to.equal('main..feature@{1}');
    input(el, 'Old range', ' main..old ');
    input(el, 'New range', ' main..new ');
    await el.updateComplete;
    (el.shadowRoot!.querySelector('button') as HTMLButtonElement).click();
    await settle(el);
    expect(calls.find((call) => call.command === 'compare_ranges')?.args).to.deep.equal({
      path: '/repo', oldRange: 'main..old', newRange: 'main..new',
    });
    expect(el.shadowRoot!.querySelectorAll('.entry')).to.have.length(4);
    expect(el.shadowRoot!.textContent).to.include('Unchanged').and.include('Modified')
      .and.include('Removed').and.include('Added');
    expect(el.shadowRoot!.querySelector('pre')!.textContent).to.equal('-before\n+after\n');
  });

  it('shows empty results, disables empty inputs, and surfaces backend errors', async () => {
    const el = await renderRangeDiff();
    const button = el.shadowRoot!.querySelector('button') as HTMLButtonElement;
    button.click();
    await settle(el);
    expect(el.shadowRoot!.textContent).to.include('No commits in either range');
    input(el, 'Old range', '');
    await el.updateComplete;
    expect(button.disabled).to.be.true;
    expect(el.shadowRoot!.textContent).not.to.include('No commits in either range');
    input(el, 'Old range', 'bad..ref');
    mockInvoke = async () => { throw { code: 'GIT_ERROR', message: 'Unknown revision' }; };
    await el.updateComplete;
    button.click();
    await settle(el);
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('Unknown revision');
    mockInvoke = async () => null;
    button.click();
    await settle(el);
    expect(el.shadowRoot!.querySelector('[role=alert]')!.textContent).to.include('Could not compare commit ranges');
  });

  it('ignores stale requests after input or repository changes and removal', async () => {
    let resolve!: (value: unknown) => void;
    mockInvoke = () => new Promise((done) => { resolve = done; });
    const el = await renderRangeDiff();
    (el.shadowRoot!.querySelector('button') as HTMLButtonElement).click();
    await el.updateComplete;
    expect((el.shadowRoot!.querySelector('button') as HTMLButtonElement).disabled).to.be.true;
    input(el, 'New range', 'main..updated');
    resolve([{ old: null, new: { position: 1, oid: 'aaa' }, change: '>', subject: 'stale', metaDiff: '' }]);
    await settle(el);
    expect(el.shadowRoot!.textContent).not.to.include('stale');
    expect((el.shadowRoot!.querySelector('button') as HTMLButtonElement).disabled).to.be.false;
    (el.shadowRoot!.querySelector('button') as HTMLButtonElement).click();
    await el.updateComplete;
    el.compareRef = 'other';
    await el.updateComplete;
    resolve([]);
    await settle(el);
    expect((el.shadowRoot!.querySelectorAll('input')[1] as HTMLInputElement).value).to.equal('main..other');
    expect(el.shadowRoot!.textContent).not.to.include('No commits in either range');
    (el.shadowRoot!.querySelector('button') as HTMLButtonElement).click();
    await el.updateComplete;
    el.remove();
    resolve([]);
    await settle(el);
    expect(el.shadowRoot!.textContent).not.to.include('No commits in either range');
  });

  it('guards invalid calls and shows unexpected errors', async () => {
    const el = await renderRangeDiff();
    const compare = (el as unknown as { compare: () => Promise<void> }).compare.bind(el);
    el.repositoryPath = '';
    await compare();
    expect(calls).to.have.length(0);
    el.repositoryPath = '/repo';
    await el.updateComplete;
    const originalNow = Date.now;
    try {
      Date.now = () => { throw new Error('Unexpected error'); };
      await compare();
    } finally {
      Date.now = originalNow;
    }
    await el.updateComplete;
    expect(el.shadowRoot!.textContent).to.include('Unexpected error');
    try {
      Date.now = () => { throw 'unexpected'; };
      await compare();
    } finally {
      Date.now = originalNow;
    }
    await el.updateComplete;
    expect(el.shadowRoot!.textContent).to.include('Could not compare commit ranges');
    try {
      Date.now = () => { throw new Error('stale failure'); };
      const request = compare();
      input(el, 'Old range', 'main..changed');
      await request;
    } finally {
      Date.now = originalNow;
    }
    await el.updateComplete;
    expect(el.shadowRoot!.textContent).not.to.include('stale failure');
  });
});
