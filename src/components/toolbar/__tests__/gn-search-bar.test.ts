/**
 * Tests for gn-search-bar preset restore behavior.
 *
 * loadPreset must restore searchMode (stored by savePreset) before emitting
 * the search, otherwise a semantic-mode preset silently runs in keyword mode.
 * Older presets that lack the field must fall back to 'keyword'.
 */

// ── Tauri mock (must be set before any imports) ────────────────────────────
type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;

let cbId = 0;
const mockInvoke: MockInvoke = () => Promise.resolve(null);

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: unknown) => mockInvoke(command, args),
  transformCallback: () => cbId++,
};

// ── Imports (after Tauri mock) ─────────────────────────────────────────────
import { expect, fixture, html, oneEvent } from '@open-wc/testing';
import {
  parseStructuredSearchQuery,
  type GnSearchBar,
  type FilterPreset,
  type SearchFilter,
} from '../gn-search-bar.ts';
import '../gn-search-bar.ts';

// ── Helpers ────────────────────────────────────────────────────────────────
async function createComponent(): Promise<GnSearchBar> {
  const el = await fixture<GnSearchBar>(html`<gn-search-bar></gn-search-bar>`);
  await el.updateComplete;
  return el;
}

function makePreset(searchMode: 'keyword' | 'semantic' | undefined): FilterPreset {
  const filter: Partial<SearchFilter> = {
    query: 'refactor',
    author: '',
    dateFrom: '',
    dateTo: '',
    filePath: '',
    branch: '',
  };
  if (searchMode !== undefined) {
    filter.searchMode = searchMode;
  }
  return { id: 'preset-1', name: 'p1', filter: filter as SearchFilter };
}

// ── Tests ──────────────────────────────────────────────────────────────────
describe('gn-search-bar preset restore', () => {
  it('restores semantic searchMode from a preset before emitting search', async () => {
    const el = await createComponent();

    const listener = oneEvent(el, 'search-change');
    (el as unknown as { loadPreset: (p: FilterPreset) => void }).loadPreset(makePreset('semantic'));
    const { detail } = await listener;

    expect((el as unknown as { searchMode: string }).searchMode).to.equal('semantic');
    expect((detail as SearchFilter).searchMode).to.equal('semantic');
  });

  it('restores keyword searchMode from a preset', async () => {
    const el = await createComponent();
    // Start in semantic to prove it flips back.
    (el as unknown as { searchMode: string }).searchMode = 'semantic';

    (el as unknown as { loadPreset: (p: FilterPreset) => void }).loadPreset(makePreset('keyword'));

    expect((el as unknown as { searchMode: string }).searchMode).to.equal('keyword');
  });

  it('falls back to keyword for legacy presets lacking searchMode', async () => {
    const el = await createComponent();
    (el as unknown as { searchMode: string }).searchMode = 'semantic';

    (el as unknown as { loadPreset: (p: FilterPreset) => void }).loadPreset(makePreset(undefined));

    expect((el as unknown as { searchMode: string }).searchMode).to.equal('keyword');
  });
});

describe('gn-search-bar inline structured operators', () => {
  it('parses unquoted, double-quoted, and single-quoted operators across all 5 filter categories', () => {
    const parsed1 = parseStructuredSearchQuery(
      'author:"Alice Smith" path:src/main.rs branch:feat/ui after:2025-01-01 before:2025-12-31 fix crash',
    );
    expect(parsed1).to.deep.equal({
      query: 'fix crash',
      author: 'Alice Smith',
      filePath: 'src/main.rs',
      branch: 'feat/ui',
      dateFrom: '2025-01-01',
      dateTo: '2025-12-31',
    });

    const parsed2 = parseStructuredSearchQuery(
      "file:'src/lib name.ts' ref:v1.2.0 from:2025-02-01 to:2025-03-01",
    );
    expect(parsed2).to.deep.equal({
      query: '',
      author: '',
      filePath: 'src/lib name.ts',
      branch: 'v1.2.0',
      dateFrom: '2025-02-01',
      dateTo: '2025-03-01',
    });

    const parsed3 = parseStructuredSearchQuery('since:2025-04-01 until:2025-05-01 memory leak');
    expect(parsed3).to.deep.equal({
      query: 'memory leak',
      author: '',
      filePath: '',
      branch: '',
      dateFrom: '2025-04-01',
      dateTo: '2025-05-01',
    });

    const plain = parseStructuredSearchQuery('plain search text');
    expect(plain).to.deep.equal({
      query: 'plain search text',
      author: '',
      filePath: '',
      branch: '',
      dateFrom: '',
      dateTo: '',
    });
  });

  it('emits parsed inline filters from the search input and lets explicit filter panel fields override', async () => {
    const el = await createComponent();
    const input = el.shadowRoot!.querySelector('input[type="text"]') as HTMLInputElement;

    const firstEvent = oneEvent(el, 'search-change');
    input.value = 'author:bob file:README.md branch:develop after:2025-01-01 before:2025-06-01 docs';
    input.dispatchEvent(new InputEvent('input', { bubbles: true }));
    const { detail: firstDetail } = await firstEvent;
    await el.updateComplete;

    expect(firstDetail as SearchFilter).to.deep.equal({
      query: 'docs',
      author: 'bob',
      filePath: 'README.md',
      branch: 'develop',
      dateFrom: '2025-01-01',
      dateTo: '2025-06-01',
      searchMode: 'keyword',
    });
    expect(el.shadowRoot!.querySelector('.filter-btn')!.classList.contains('active')).to.be.true;

    // Explicit panel fields take precedence over inline tokens
    (el as unknown as { author: string; filePath: string; branch: string; dateFrom: string; dateTo: string }).author = 'carol';
    (el as unknown as { filePath: string }).filePath = 'Cargo.toml';
    (el as unknown as { branch: string }).branch = 'main';
    (el as unknown as { dateFrom: string }).dateFrom = '2024-01-01';
    (el as unknown as { dateTo: string }).dateTo = '2024-12-31';

    const secondEvent = oneEvent(el, 'search-change');
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    const { detail: secondDetail } = await secondEvent;

    expect(secondDetail as SearchFilter).to.deep.equal({
      query: 'docs',
      author: 'carol',
      filePath: 'Cargo.toml',
      branch: 'main',
      dateFrom: '2024-01-01',
      dateTo: '2024-12-31',
      searchMode: 'keyword',
    });
  });

  it('leaves unparseable after/before/since/until tokens as literal query text', () => {
    const parsed = parseStructuredSearchQuery('since:yesterday until:2w author:bob');
    expect(parsed).to.deep.equal({
      query: 'since:yesterday until:2w',
      author: 'bob',
      filePath: '',
      branch: '',
      dateFrom: '',
      dateTo: '',
    });
  });
});
