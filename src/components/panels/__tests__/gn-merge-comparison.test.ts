import { expect, fixture, html, oneEvent, waitUntil } from '@open-wc/testing';
import { commit, oid } from '../../../graph/__tests__/history-fixture.ts';
import '../gn-commit-details.ts';
import '../gn-diff-view.ts';
import type { GnCommitDetails } from '../gn-commit-details.ts';
import type { GnDiffView } from '../gn-diff-view.ts';

const merge = commit(10, 3, 1, 2);
const file = { path: 'f.txt', status: 'modified', additions: 1, deletions: 1 };
const target = { commitOid: merge.oid, filePath: file.path };
const calls: { command: string; args: Record<string, string> }[] = [];
let invoke: (command: string, args: Record<string, string>) => Promise<unknown>;
let callbackId = 0;

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args: Record<string, string>) => {
    calls.push({ command, args });
    return invoke(command, args);
  },
  transformCallback: () => callbackId++,
};

function requests(name: string) {
  return calls.filter(({ command }) => command === name).map(({ args }) => args);
}

async function details() {
  return fixture<GnCommitDetails>(
    html`<gn-commit-details repositoryPath="/one" .commit=${merge}></gn-commit-details>`,
  );
}

async function choose(el: GnCommitDetails, value: string) {
  const select = el.shadowRoot!.querySelector('select')!;
  select.value = value;
  select.dispatchEvent(new Event('change'));
  await el.updateComplete;
}

describe('merge comparisons', () => {
  beforeEach(() => {
    calls.length = 0;
    invoke = async (command) => (command === 'get_commit_files' ? [file] : null);
  });

  it('keeps Git order and a full-OID choice on re-presentation, not across commits or repos', async () => {
    const el = await details();
    const select = el.shadowRoot!.querySelector('.compare-parent select') as HTMLSelectElement;
    expect([...select.options].map((o) => o.value)).to.deep.equal(merge.parentIds);
    expect(select.value).to.equal(oid(3));
    expect(requests('get_commit_files')[0]).to.include({ parentOid: oid(3) });
    await choose(el, oid(2));
    el.commit = { ...merge };
    await el.updateComplete;
    expect(select.value).to.equal(oid(2));
    expect(requests('get_commit_files').map((r) => r.parentOid)).to.deep.equal([oid(3), oid(2)]);
    await waitUntil(() => !!el.shadowRoot!.querySelector('.file-item'));
    const selected = oneEvent(el, 'commit-file-selected');
    el.shadowRoot!.querySelector<HTMLElement>('.file-item')!.click();
    expect((await selected).detail).to.include({ ...target, parentOid: oid(2) });

    el.repositoryPath = '/two';
    await el.updateComplete;
    expect(select.value).to.equal(oid(3));
    expect(requests('get_commit_files').at(-1)).to.include({ path: '/two', parentOid: oid(3) });
    await choose(el, 'not-a-parent');
    expect(requests('get_commit_files')).to.have.length(3);
    el.commit = commit(11, 10);
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('.compare-parent')).to.be.null;
    expect(requests('get_commit_files').at(-1)!.parentOid).to.be.undefined;
  });

  it('ignores stale successes and errors after A → B → A and clearing selection', async () => {
    const pending: ((value: unknown) => void)[] = [];
    invoke = async (command) =>
      command === 'get_commit_files' ? new Promise((resolve) => pending.push(resolve)) : null;
    const el = await details();
    await choose(el, oid(1));
    await choose(el, oid(3));
    pending[2]([file]);
    await waitUntil(() => !!el.shadowRoot!.querySelector('.file-item'));
    pending[0]([{ ...file, path: 'obsolete.txt' }]);
    pending[1](Promise.reject(new Error('late failure')));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(el.shadowRoot!.querySelector('.file-name')!.textContent!.trim()).to.equal('f.txt');
    await choose(el, oid(2));
    el.commit = null;
    await el.updateComplete;
    pending[3]([file]);
    el.commit = merge;
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('.file-item')).to.be.null;
    pending[4]([]);
    await waitUntil(() => el.shadowRoot!.textContent!.includes('No files changed'));
  });

  it('pins patch and renamed image versions to the chosen parent despite a late patch', async () => {
    let finish!: (value: unknown) => void;
    invoke = async (command, args) => {
      if (command === 'get_commit_file_diff') {
        if (args.parentOid === oid(3))
          return new Promise((resolve) => {
            finish = resolve;
          });
        return { ...file, oldPath: 'old.png', hunks: [], isImage: true };
      }
      return null;
    };
    const el = await fixture<GnDiffView>(
      html`<gn-diff-view
        repositoryPath="/one"
        .commitFile=${{ ...target, parentOid: oid(3) }}
      ></gn-diff-view>`,
    );
    await waitUntil(() => !!finish);
    el.commitFile = { ...target, parentOid: oid(2) };
    await waitUntil(() => requests('get_image_versions').length > 0);
    finish({ ...file, hunks: [] });
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(el.shadowRoot!.querySelector('gn-image-diff')).not.to.be.null;
    expect(requests('get_image_versions').at(-1)).to.include({
      ...target,
      parentOid: oid(2),
      oldPath: 'old.png',
    });
    el.repositoryPath = '';
    await el.updateComplete;
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('gn-image-diff')).to.be.null;
  });

  it('passes the same comparison to an external diff tool', async () => {
    invoke = async (command) => {
      if (command === 'get_commit_file_diff') return { ...file, oldPath: 'old.txt', hunks: [] };
      if (command === 'get_diff_tool') return { tool: 'mock' };
      if (command === 'launch_diff_tool') return { success: true };
      return null;
    };
    const el = await fixture<GnDiffView>(
      html`<gn-diff-view
        repositoryPath="/one"
        .commitFile=${{ ...target, parentOid: oid(1) }}
      ></gn-diff-view>`,
    );
    const button = () =>
      el.shadowRoot!.querySelector<HTMLElement>('[title="Open in external diff tool"]');
    await waitUntil(() => !!button());
    button()!.click();
    expect(requests('launch_diff_tool').at(-1)).to.include({
      commit: merge.oid,
      parentOid: oid(1),
      filePath: file.path,
      oldPath: 'old.txt',
    });
  });

  it('does not reuse a prior rename when moving between images of the same parent', async () => {
    invoke = async (command, args) =>
      command === 'get_commit_file_diff'
        ? {
            ...file,
            path: args.filePath,
            oldPath: args.filePath === 'a.png' ? 'before.png' : null,
            isImage: true,
            hunks: [],
          }
        : null;
    const base = { commitOid: merge.oid, parentOid: oid(1) };
    const el = await fixture<GnDiffView>(
      html`<gn-diff-view
        repositoryPath="/one"
        .commitFile=${{ ...base, filePath: 'a.png' }}
      ></gn-diff-view>`,
    );
    await waitUntil(() => requests('get_image_versions').length > 0);
    el.commitFile = { ...base, filePath: 'b.png' };
    await waitUntil(() => requests('get_image_versions').at(-1)?.filePath === 'b.png');
    expect(requests('get_image_versions').at(-1)!.oldPath).to.be.undefined;
    expect(requests('get_image_versions').at(-1)).to.include(base);
  });

  it('reports a missing parent instead of displaying an empty change', async () => {
    invoke = async (command) => {
      if (command === 'get_commit_files') throw new Error('Parent unavailable');
      return null;
    };
    const el = await details();
    await waitUntil(() => el.shadowRoot!.textContent!.includes('Parent unavailable'));
    expect(el.shadowRoot!.querySelector('.file-item')).to.be.null;
  });

  it('skips an obsolete request during language loading and shows an unchanged path as empty', async () => {
    const el = await fixture<GnDiffView>(html`<gn-diff-view></gn-diff-view>`);
    let finish!: () => void;
    el.initCodeLanguage = () =>
      new Promise((resolve) => {
        finish = resolve;
      });
    el.repositoryPath = '/one';
    el.commitFile = { ...target, parentOid: oid(3) };
    await el.updateComplete;
    const releaseFirst = finish;
    el.commitFile = { ...target, parentOid: oid(2) };
    await el.updateComplete;
    releaseFirst();
    finish();
    await waitUntil(() => el.shadowRoot!.textContent!.includes('No changes to display'));
    expect(requests('get_commit_file_diff').map((args) => args.parentOid)).to.deep.equal([oid(2)]);
  });
});
