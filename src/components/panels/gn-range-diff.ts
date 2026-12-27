import { LitElement, css, html, nothing, type PropertyValues } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { sharedStyles } from '../../styles/shared-styles.ts';
import * as git from '../../services/git.service.ts';
import type { RangeDiffEntry } from '../../services/git.service.ts';

@customElement('gn-range-diff')
export class GnRangeDiff extends LitElement {
  static styles = [sharedStyles, css`
    .ranges { display: flex; gap: var(--spacing-sm); }
    label { display: flex; flex: 1; flex-direction: column; gap: var(--spacing-xs); min-width: 0; }
    input { min-width: 0; padding: var(--spacing-sm); color: var(--color-text-primary);
      background: var(--color-bg-primary); border: 1px solid var(--color-border); border-radius: var(--radius-md); }
    .actions { margin: var(--spacing-sm) 0; }
    .entry { border-top: 1px solid var(--color-border); padding: var(--spacing-sm) 0; }
    .correspondence { display: flex; gap: var(--spacing-sm); align-items: baseline; }
    .oid { font-family: var(--font-family-mono); color: var(--color-text-secondary); }
    pre { overflow: auto; white-space: pre; background: var(--color-bg-secondary); padding: var(--spacing-sm); }
    .error { color: var(--color-error); }
  `];

  @property() repositoryPath = '';
  @property() baseRef = '';
  @property() compareRef = '';
  @state() private oldRange = '';
  @state() private newRange = '';
  @state() private loading = false;
  @state() private error = '';
  @state() private entries: RangeDiffEntry[] | null = null;
  private generation = 0;

  protected willUpdate(changed: PropertyValues<this>): void {
    if (changed.has('repositoryPath') || changed.has('baseRef') || changed.has('compareRef')) {
      this.generation++;
      this.oldRange = `${this.baseRef}..${this.compareRef}@{1}`;
      this.newRange = `${this.baseRef}..${this.compareRef}`;
      this.loading = false;
      this.entries = null;
      this.error = '';
    }
  }

  disconnectedCallback(): void {
    this.generation++;
    super.disconnectedCallback();
  }

  private changeRange(which: 'old' | 'new', event: Event): void {
    const value = (event.target as HTMLInputElement).value;
    if (which === 'old') this.oldRange = value;
    else this.newRange = value;
    this.generation++;
    this.loading = false;
    this.entries = null;
    this.error = '';
  }

  private async compare(): Promise<void> {
    if (!this.repositoryPath || !this.oldRange.trim() || !this.newRange.trim() || this.loading) return;
    const generation = ++this.generation;
    this.loading = true;
    this.error = '';
    this.entries = null;
    try {
      const result = await git.compareRanges(this.repositoryPath, this.oldRange.trim(), this.newRange.trim());
      if (generation !== this.generation) return;
      if (result.success && result.data) this.entries = result.data;
      else this.error = result.error?.message ?? 'Could not compare commit ranges';
    } catch (error) {
      if (generation !== this.generation) return;
      this.error = error instanceof Error ? error.message : 'Could not compare commit ranges';
    } finally {
      if (generation === this.generation) this.loading = false;
    }
  }

  private renderEntry(entry: RangeDiffEntry) {
    const labels = { '=': 'Unchanged', '!': 'Modified', '<': 'Removed', '>': 'Added' };
    return html`
      <div class="entry">
        <div class="correspondence">
          <span class="oid">${entry.old ? `${entry.old.position}: ${entry.old.oid}` : '—'}</span>
          <span title=${labels[entry.change]}>${entry.change} ${labels[entry.change]}</span>
          <span class="oid">${entry.new ? `${entry.new.position}: ${entry.new.oid}` : '—'}</span>
          <span>${entry.subject}</span>
        </div>
        ${entry.metaDiff ? html`<pre>${entry.metaDiff}</pre>` : nothing}
      </div>
    `;
  }

  render() {
    return html`
      <section aria-label="Compare commit series">
        <div class="ranges">
          <label>Old range <input aria-label="Old range" .value=${this.oldRange}
            @input=${(e: Event) => this.changeRange('old', e)} placeholder="base..old-tip"></label>
          <label>New range <input aria-label="New range" .value=${this.newRange}
            @input=${(e: Event) => this.changeRange('new', e)} placeholder="base..new-tip"></label>
        </div>
        <div class="actions">
          <button class="btn btn-secondary" type="button" @click=${this.compare}
            ?disabled=${this.loading || !this.oldRange.trim() || !this.newRange.trim()}>
            ${this.loading ? 'Comparing…' : 'Compare commit series'}
          </button>
        </div>
        ${this.error ? html`<div class="error" role="alert">${this.error}</div>` : nothing}
        ${this.entries?.length === 0 ? html`<p>No commits in either range.</p>` : nothing}
        ${this.entries?.map((entry) => this.renderEntry(entry))}
      </section>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-range-diff': GnRangeDiff;
  }
}
