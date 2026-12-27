import { LitElement, css, html } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { deepenRepository, isNetworkGateRefusal, isOperationCancelled, unshallowRepository } from '../../services/git.service.ts';
import { showToast } from '../../services/notification.service.ts';
import { progressService } from '../../services/progress.service.ts';
import { claimHistoryFetch, isRemoteOperationRunning } from '../../services/remote-operations.service.ts';
import { sharedStyles } from '../../styles/shared-styles.ts';
import { subscribeRefOps } from '../../utils/ref-lock.ts';

@customElement('gn-shallow-history')
export class GnShallowHistory extends LitElement {
  static styles = [
    sharedStyles,
    css`
      :host {
        display: flex;
        align-items: center;
        flex-wrap: wrap;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md);
        background: var(--color-bg-tertiary);
        border-bottom: 1px solid var(--color-border);
        color: var(--color-text-primary);
        font-size: var(--font-size-sm);
      }

      input { width: 5rem; }
      button { cursor: pointer; }
      button:disabled { cursor: default; }
    `,
  ];

  @property({ type: String }) repositoryPath = '';
  @state() private depth = 50;
  private unsubscribeLocks?: () => void;

  connectedCallback(): void {
    super.connectedCallback();
    this.unsubscribeLocks = subscribeRefOps(() => this.requestUpdate());
  }

  disconnectedCallback(): void {
    this.unsubscribeLocks?.();
    this.unsubscribeLocks = undefined;
    super.disconnectedCallback();
  }

  private get validDepth(): boolean {
    return Number.isInteger(this.depth) && this.depth > 0 && this.depth <= 0xffffffff;
  }

  private async fetchHistory(deepen: boolean): Promise<void> {
    const path = this.repositoryPath;
    if (!path || (deepen && !this.validDepth)) return;
    const claim = claimHistoryFetch(path);
    if (!claim) return;
    const depth = this.depth;
    await progressService.ready();
    const operationId = progressService.startOperation('fetch', 'Fetching additional history', { cancellable: true });
    // A cancelled row stays absent even if a confirm dialog outlives the cancellation flag.
    const isCancelled = () => !progressService.getOperations().some(({ id }) => id === operationId);
    try {
      const result = deepen
        ? await deepenRepository(path, depth, operationId, isCancelled)
        : await unshallowRepository(path, operationId, isCancelled);
      if (result.success) {
        showToast(deepen ? 'Fetched additional history' : 'Fetched available history', 'success');
        window.dispatchEvent(new CustomEvent('repository-refresh', { detail: { repoPath: path } }));
      } else if (isOperationCancelled(result.error)) {
        showToast('Fetch cancelled', 'info');
      } else if (!isNetworkGateRefusal(result.error)) {
        showToast(result.error?.message || 'Could not fetch history', 'error');
      }
    } finally {
      progressService.completeOperation(operationId);
      claim.release();
    }
  }

  render() {
    const busy = isRemoteOperationRunning(this.repositoryPath);
    return html`
      <span>Shallow clone: history is incomplete.</span>
      <label>
        Additional commits
        <input
          type="number" min="1" max="4294967295" step="1"
          .value=${String(this.depth)}
          ?disabled=${busy}
          @input=${(event: Event) => { this.depth = Number((event.target as HTMLInputElement).value); }}
        >
      </label>
      <button ?disabled=${busy || !this.validDepth} @click=${() => this.fetchHistory(true)}>Deepen</button>
      <button ?disabled=${busy} @click=${() => this.fetchHistory(false)}>Fetch full history</button>
    `;
  }
}
