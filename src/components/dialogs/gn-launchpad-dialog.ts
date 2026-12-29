/**
 * Launchpad (roadmap 4.5, issue #793).
 *
 * One inbox for the reviews waiting for the user and their own requests with
 * failing checks, from every connected hosting account. Needs no repository to
 * be open, and asks the providers directly.
 */
import { LitElement, html, css, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { sharedStyles, buttonStyles } from '../../styles/shared-styles.ts';
import {
  LAUNCHPAD_PROVIDER_NAMES,
  listLaunchpadSources,
  loadLaunchpadSource,
  mergeInbox,
  type InboxItem,
  type LaunchpadOutcome,
  type LaunchpadSource,
} from '../../services/launchpad.service.ts';
import { openExternalUrl } from '../../utils/external-link.ts';
import { formatRelativeTime } from '../../utils/format.ts';

type Filter = 'all' | 'reviews' | 'checks';

const FILTERS: Record<Filter, { label: string; keep: (item: InboxItem) => boolean }> = {
  all: { label: 'All', keep: () => true },
  reviews: { label: 'Review requests', keep: (item) => item.reviewRequested },
  checks: { label: 'Failing checks', keep: (item) => item.failingChecks.length > 0 },
};

/** Check buttons shown per item; the request itself lists the rest. */
const MAX_CHECKS = 3;

@customElement('gn-launchpad-dialog')
export class GnLaunchpadDialog extends LitElement {
  static styles = [
    sharedStyles,
    buttonStyles,
    css`
      :host {
        display: flex;
        flex-direction: column;
        box-sizing: border-box;
        width: 100%;
        height: 100%;
        overflow: hidden;
        background: var(--color-bg-primary);
      }
      .launchpad-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: var(--spacing-md);
        padding: 16px 24px;
        border-bottom: 1px solid var(--color-border);
        flex-shrink: 0;
      }
      .launchpad-title-group {
        display: flex;
        flex-direction: column;
        gap: 2px;
        min-width: 0;
      }
      .launchpad-header h1 {
        margin: 0;
        font-size: var(--font-size-lg);
        font-weight: var(--font-weight-semibold);
        color: var(--color-text-primary);
      }
      .launchpad-subtitle {
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
      }
      .close-btn {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 28px;
        height: 28px;
        padding: 0;
        border: none;
        border-radius: var(--radius-sm);
        background: transparent;
        color: var(--color-text-secondary);
        font-size: 18px;
        line-height: 1;
        cursor: pointer;
        flex-shrink: 0;
      }
      .close-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }
      .content {
        flex: 1;
        min-height: 0;
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
        padding: 16px 24px;
        overflow: hidden;
      }
      .toolbar {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: var(--spacing-xs);
      }
      .filter {
        padding: var(--spacing-xs) var(--spacing-md);
        border: 1px solid transparent;
        border-radius: var(--radius-sm);
        background: none;
        color: var(--color-text-secondary);
        font-size: var(--font-size-sm);
        cursor: pointer;
      }
      .filter:hover {
        background: var(--color-bg-hover);
      }
      .filter[aria-pressed='true'] {
        background: var(--color-bg-selected);
        border-color: var(--color-border);
        color: var(--color-text-primary);
      }
      .refresh-btn {
        margin-left: auto;
      }
      .notice {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-xs) var(--spacing-sm);
        border: 1px solid var(--color-warning);
        border-radius: var(--radius-sm);
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
      }
      .notice span {
        flex: 1;
        min-width: 0;
        overflow-wrap: anywhere;
      }
      .notices {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        max-height: 30%;
        overflow-y: auto;
        flex-shrink: 0;
      }
      .loading, [data-refresh-time] {
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
      }
      .list {
        flex: 1;
        min-height: 0;
        overflow-y: auto;
        margin: 0;
        padding: 0;
        list-style: none;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
      }
      .item {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        padding: var(--spacing-sm);
        border-bottom: 1px solid var(--color-border);
      }
      .item:last-child {
        border-bottom: none;
      }
      .title {
        font-size: var(--font-size-sm);
        font-weight: var(--font-weight-medium);
        color: var(--color-text-primary);
        overflow-wrap: anywhere;
      }
      .meta {
        display: flex;
        flex-wrap: wrap;
        gap: 0 var(--spacing-sm);
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
      }
      .provider {
        font-weight: var(--font-weight-medium);
        color: var(--color-text-secondary);
      }
      .actions {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: var(--spacing-xs);
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
      }
      .actions .btn {
        padding: 2px 10px;
        font-size: var(--font-size-xs);
      }
      .check-btn {
        max-width: 280px;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        color: var(--color-error);
      }
      .empty {
        flex: 1;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-md);
        text-align: center;
        font-size: var(--font-size-sm);
        color: var(--color-text-muted);
      }
    `,
  ];

  @property({ type: Boolean, reflect: true }) open = false;

  @state() private sources: LaunchpadSource[] = [];
  @state() private listing = false;
  @state() private refreshedAt: Date | null = null;
  @state() private listError: string | null = null;
  @state() private filter: Filter = 'all';
  /** The last answer of each account; kept on screen while it is asked again. */
  @state() private outcomes: ReadonlyMap<string, LaunchpadOutcome> = new Map();
  @state() private pending: ReadonlySet<string> = new Set();

  /** Answers to anything but the latest run are dropped. */
  private run = 0;

  override willUpdate(changed: Map<string, unknown>): void {
    if (!changed.has('open')) return;
    // Closing cancels; opening starts over, as accounts may have changed
    this.run++;
    this.sources = [];
    this.outcomes = new Map();
    this.pending = new Set();
    this.listError = null;
    this.listing = this.open;
    this.refreshedAt = null;
    if (this.open) this.filter = 'all';
  }

  override updated(changed: Map<string, unknown>): void {
    if (changed.has('open') && this.open) void this.refresh();
  }

  close(): void {
    this.open = false;
    this.dispatchEvent(new CustomEvent('close', { bubbles: true, composed: true }));
  }

  private async refresh(): Promise<void> {
    const run = ++this.run;
    this.listing = true;
    this.listError = null;
    this.pending = new Set();
    try {
      const sources = await listLaunchpadSources();
      if (run !== this.run) return;
      this.sources = sources;
      this.outcomes = new Map(
        [...this.outcomes].filter(([id]) => sources.some((s) => s.id === id)),
      );
    } catch (e) {
      if (run !== this.run) return;
      this.listError = e instanceof Error ? e.message : String(e);
      return;
    } finally {
      if (run === this.run) this.listing = false;
    }
    for (const source of this.sources) void this.load(source, run);
  }

  private async load(source: LaunchpadSource, run = this.run): Promise<void> {
    if (this.pending.has(source.id)) return;
    this.pending = new Set([...this.pending, source.id]);
    const outcome = await loadLaunchpadSource(source);
    if (run !== this.run) return;
    this.outcomes = new Map([...this.outcomes, [source.id, outcome]]);
    this.pending = new Set([...this.pending].filter((id) => id !== source.id));
    if (this.pending.size === 0 && !this.listError) this.refreshedAt = new Date();
  }

  private connectAccounts(): void {
    this.close();
    this.dispatchEvent(
      new CustomEvent('open-profile-manager', { bubbles: true, composed: true }),
    );
  }

  private sourceName(source: LaunchpadSource): string {
    const provider = LAUNCHPAD_PROVIDER_NAMES[source.provider];
    return source.label.includes(provider) ? source.label : `${provider} (${source.label})`;
  }

  private renderNotice(source: LaunchpadSource) {
    const outcome = this.outcomes.get(source.id);
    if (!outcome) return nothing;
    const name = this.sourceName(source);
    let message: string;
    let connect = false;
    switch (outcome.status) {
      case 'ready':
        if (outcome.warnings.length === 0) return nothing;
        message = `${name} is incomplete. ${outcome.warnings.join(' ')}`;
        break;
      case 'disconnected':
        message = `${name} is not signed in, or its sign-in has expired.`;
        connect = true;
        break;
      case 'blocked':
        message = `${name} was not contacted: offline mode or the remote allowlist does not permit it.`;
        break;
      case 'error':
        message = `${name} could not be read: ${outcome.message}`;
        break;
    }
    return html`
      <div class="notice" role="status" data-source=${source.id} data-status=${outcome.status}>
        <span>${message}</span>
        ${connect
          ? html`<button class="btn btn-secondary" @click=${() => this.connectAccounts()}>Accounts…</button>`
          : nothing}
        <button
          class="btn btn-secondary retry-btn"
          aria-label="Retry ${name}"
          ?disabled=${this.pending.has(source.id)}
          @click=${() => void this.load(source)}
        >Retry</button>
      </div>
    `;
  }

  private renderItem(item: InboxItem) {
    const time = Date.parse(item.updatedAt);
    const rest = item.failingChecks.length - MAX_CHECKS;
    return html`
      <li class="item" data-url=${item.url}>
        <span class="title">${item.title}</span>
        <span class="meta">
          <span class="provider">${LAUNCHPAD_PROVIDER_NAMES[item.provider]}</span>
          <span class="repository">${item.repository} ${item.provider === 'gitlab' ? '!' : '#'}${item.number}</span>
          ${item.author ? html`<span>by ${item.author}</span>` : nothing}
          ${item.draft ? html`<span>draft</span>` : nothing}
          ${Number.isNaN(time) ? nothing : html`<span>${formatRelativeTime(time / 1000)}</span>`}
          <span class="accounts">via ${item.accounts.join(', ')}</span>
        </span>
        <span class="actions">
          <button
            class="btn ${item.reviewRequested ? 'btn-primary' : 'btn-secondary'} open-btn"
            aria-label="${item.reviewRequested ? 'Open review of' : 'Open'} ${item.title}"
            @click=${() => void openExternalUrl(item.url)}
          >${item.reviewRequested ? 'Open review' : 'Open request'}</button>
          ${item.failingChecks.slice(0, MAX_CHECKS).map(
            (check) => html`<button
              class="btn btn-secondary check-btn"
              title="Open failing check: ${check.name}"
              @click=${() => void openExternalUrl(check.url)}
            >✕ ${check.name}</button>`,
          )}
          ${rest > 0 ? html`<span>and ${rest} more</span>` : nothing}
        </span>
      </li>
    `;
  }

  private renderEmpty(shown: InboxItem[], total: number) {
    if (shown.length > 0) return nothing;
    const busy = this.listing || this.pending.size > 0;
    if (this.listError) {
      return html`<div class="empty" role="alert">
        Your accounts could not be read: ${this.listError}
        <button class="btn btn-secondary" @click=${() => void this.refresh()}>Retry</button>
      </div>`;
    }
    if (busy) return html`<div class="empty">Looking for reviews and failing checks…</div>`;
    if (this.sources.length === 0) {
      return html`<div class="empty">
        Connect a GitHub, GitLab, Bitbucket or Azure DevOps account to see what is waiting for you.
        <button class="btn btn-primary connect-btn" @click=${() => this.connectAccounts()}>Connect Account</button>
      </div>`;
    }
    if (total > 0) return html`<div class="empty">Nothing of this kind right now.</div>`;
    const complete = this.sources.every((s) => {
      const outcome = this.outcomes.get(s.id);
      return outcome?.status === 'ready' && outcome.warnings.length === 0;
    });
    return html`<div class="empty">
      ${complete
        ? 'All clear: no reviews are waiting for you and none of your requests has a failing check.'
        : 'Nothing was found, but not everything could be checked.'}
    </div>`;
  }

  render() {
    if (!this.open) return nothing;
    const items = mergeInbox(
      this.sources.map((source) => {
        const outcome = this.outcomes.get(source.id);
        return { source, items: outcome?.status === 'ready' ? outcome.items : [] };
      }),
    );
    const shown = items.filter(FILTERS[this.filter].keep);
    const loading = this.sources.filter((s) => this.pending.has(s.id));
    return html`
      <div class="launchpad-header">
        <div class="launchpad-title-group">
          <h1>Launchpad</h1>
          <span class="launchpad-subtitle">Reviews waiting for you and open requests with failing checks</span>
        </div>
        <button
          class="close-btn"
          type="button"
          aria-label="Close Launchpad"
          title="Close Launchpad (Esc)"
          @click=${() => this.close()}
        >×</button>
      </div>
      <div class="content">
        <div class="toolbar" role="group" aria-label="Show">
          ${(Object.keys(FILTERS) as Filter[]).map(
            (id) => html`<button
              class="filter"
              data-filter=${id}
              aria-pressed=${this.filter === id ? 'true' : 'false'}
              @click=${() => { this.filter = id; }}
            >${FILTERS[id].label} (${items.filter(FILTERS[id].keep).length})</button>`,
          )}
          <button
            class="btn btn-secondary refresh-btn"
            ?disabled=${this.listing || this.pending.size > 0}
            @click=${() => void this.refresh()}
          >Refresh</button>
        </div>
        ${loading.length > 0
          ? html`<div class="loading" role="status">
              Checking ${loading.map((s) => this.sourceName(s)).join(', ')}…
            </div>`
          : nothing}
        ${this.refreshedAt && !this.pending.size ? html`<div data-refresh-time>
          Last refresh ${this.refreshedAt.toLocaleString()}
        </div>` : nothing}
        <div class="notices">
          ${this.listError && shown.length > 0
            ? html`<div class="notice" role="alert">
                <span>Your accounts could not be read. ${this.listError}. Showing results from the previous refresh.</span>
                <button class="btn btn-secondary retry-btn" @click=${() => void this.refresh()}>Retry</button>
              </div>`
            : nothing}
          ${this.sources.map((source) => this.renderNotice(source))}
        </div>
        ${shown.length > 0
          ? html`<ul class="list">${shown.map((item) => this.renderItem(item))}</ul>`
          : this.renderEmpty(shown, items.length)}
      </div>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-launchpad-dialog': GnLaunchpadDialog;
  }
}
