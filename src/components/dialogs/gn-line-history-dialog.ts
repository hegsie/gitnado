import { LitElement, css, html, nothing, type PropertyValues } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { sharedStyles } from '../../styles/shared-styles.ts';
import { getLineHistory, type LineHistoryEntry, type LineHistoryTarget } from '../../services/git.service.ts';
import './gn-modal.ts';

@customElement('gn-line-history-dialog')
export class GnLineHistoryDialog extends LitElement {
  static styles = [sharedStyles, css`
    .body { width: 760px; max-width: 100%; }
    .inputs { display: flex; flex-wrap: wrap; align-items: end; gap: var(--spacing-sm); }
    label { display: flex; flex-direction: column; gap: var(--spacing-xs); }
    input { padding: var(--spacing-sm); color: var(--color-text-primary); background: var(--color-bg-primary);
      border: 1px solid var(--color-border); border-radius: var(--radius-md); }
    input[type=number] { width: 7em; }
    .results { max-height: 55vh; overflow: auto; margin-top: var(--spacing-md); }
    .entry { padding: var(--spacing-sm); border-top: 1px solid var(--color-border); }
    .meta { color: var(--color-text-secondary); font-size: var(--font-size-xs); }
    pre { overflow: auto; white-space: pre; padding: var(--spacing-sm); background: var(--color-bg-secondary); }
    .error { color: var(--color-error); }
  `];

  @property({ attribute: false }) target: LineHistoryTarget | null = null;
  @state() private startLine = 1;
  @state() private endLine = 1;
  @state() private functionName = '';
  @state() private entries: LineHistoryEntry[] | null = null;
  @state() private error = '';
  @state() private loading = false;
  @state() private isOpen = false;
  private generation = 0;

  protected willUpdate(changed: PropertyValues<this>): void {
    if (changed.has('target')) {
      this.generation++;
      this.isOpen = !!this.target;
      this.startLine = this.target?.startLine ?? 1;
      this.endLine = this.target?.endLine ?? 1;
      this.functionName = '';
      this.entries = null;
      this.error = '';
      this.loading = false;
    }
  }

  protected updated(changed: PropertyValues<this>): void {
    if (changed.has('target') && this.target) void this.search();
  }

  disconnectedCallback(): void {
    this.generation++;
    super.disconnectedCallback();
  }

  private invalidate(): void {
    this.generation++;
    this.loading = false;
    this.entries = null;
    this.error = '';
  }

  private async search(): Promise<void> {
    const target = this.target;
    const name = this.functionName.trim();
    if (!target || this.loading) return;
    if (!name && (!Number.isSafeInteger(this.startLine) || !Number.isSafeInteger(this.endLine)
      || this.startLine < 1 || this.endLine < this.startLine)) {
      this.error = 'Enter a valid line range';
      return;
    }
    const generation = ++this.generation;
    this.loading = true;
    this.error = '';
    this.entries = null;
    try {
      const result = await getLineHistory({ ...target, startLine: this.startLine, endLine: this.endLine }, name || undefined);
      if (generation !== this.generation) return;
      if (result.success && result.data) this.entries = result.data;
      else this.error = result.error?.message ?? 'Could not load line history';
    } catch (error) {
      if (generation !== this.generation) return;
      this.error = error instanceof Error ? error.message : 'Could not load line history';
    } finally {
      if (generation === this.generation) this.loading = false;
    }
  }

  private close(): void {
    this.invalidate();
    this.isOpen = false;
    this.dispatchEvent(new CustomEvent('close', { bubbles: true, composed: true }));
  }

  render() {
    return html`
      <gn-modal modalTitle="Line and function history" .open=${this.isOpen}
        @close=${(event: Event) => { event.stopPropagation(); this.close(); }}>
        <div class="body">
          <p>${this.target?.filePath} at ${this.target?.revision ?? 'HEAD'}</p>
          <div class="inputs">
            <label>Start line <input type="number" min="1" .value=${String(this.startLine)}
              @input=${(e: Event) => { this.startLine = Number((e.target as HTMLInputElement).value); this.invalidate(); }}></label>
            <label>End line <input type="number" min="1" .value=${String(this.endLine)}
              @input=${(e: Event) => { this.endLine = Number((e.target as HTMLInputElement).value); this.invalidate(); }}></label>
            <label>Function pattern (optional) <input .value=${this.functionName}
              @input=${(e: Event) => { this.functionName = (e.target as HTMLInputElement).value; this.invalidate(); }}></label>
            <button type="button" class="btn btn-primary" @click=${this.search} ?disabled=${this.loading}>Search</button>
          </div>
          ${this.loading ? html`<p>Loading history…</p>` : nothing}
          ${this.error ? html`<p class="error" role="alert">${this.error}</p>` : nothing}
          <div class="results">
            ${this.entries?.length === 0 ? html`<p>No history found.</p>` : nothing}
            ${this.entries?.map((entry) => html`
              <article class="entry">
                <strong>${entry.subject}</strong>
                <div class="meta">${entry.oid.slice(0, 8)} · ${entry.author} · ${entry.date}</div>
                <pre>${entry.patch}</pre>
              </article>
            `)}
          </div>
        </div>
        <button slot="footer" type="button" class="btn btn-secondary" @click=${this.close}>Close</button>
      </gn-modal>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-line-history-dialog': GnLineHistoryDialog;
  }
}
