/**
 * File History Panel Component
 * Shows all commits that modified a specific file
 */

import { LitElement, html, css, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { sharedStyles } from '../../styles/shared-styles.ts';
import * as gitService from '../../services/git.service.ts';
import { showToast } from '../../services/notification.service.ts';
import type { FileHistoryEntry } from '../../types/git.types.ts';
import { restoreFileFromCommit } from '../../utils/restore-file.ts';

interface HistoryContextMenuState {
  visible: boolean;
  x: number;
  y: number;
  entry: FileHistoryEntry | null;
}

@customElement('gn-file-history')
export class GnFileHistory extends LitElement {
  static styles = [
    sharedStyles,
    css`
      :host {
        display: flex;
        flex-direction: column;
        height: 100%;
        background: var(--color-bg-primary);
      }

      .header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        padding: var(--spacing-sm) var(--spacing-md);
        background: var(--color-bg-tertiary);
        border-bottom: 1px solid var(--color-border);
        flex-shrink: 0;
      }

      .header-left {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        min-width: 0;
        flex: 1;
      }

      .header-icon {
        width: 18px;
        height: 18px;
        color: var(--color-text-secondary);
        flex-shrink: 0;
      }

      .header-title {
        font-size: var(--font-size-sm);
        font-weight: var(--font-weight-semibold);
        color: var(--color-text-primary);
      }

      .file-path {
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
        font-family: var(--font-mono);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }

      .close-btn {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 24px;
        height: 24px;
        border: none;
        border-radius: var(--radius-sm);
        background: transparent;
        color: var(--color-text-secondary);
        cursor: pointer;
        transition: all var(--transition-fast);
        flex-shrink: 0;
      }

      .close-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .close-btn svg {
        width: 14px;
        height: 14px;
      }

      .content {
        flex: 1;
        overflow-y: auto;
      }

      .loading, .empty {
        display: flex;
        align-items: center;
        justify-content: center;
        padding: var(--spacing-xl);
        color: var(--color-text-muted);
        font-size: var(--font-size-sm);
      }

      .error {
        display: flex;
        align-items: center;
        justify-content: center;
        padding: var(--spacing-xl);
        color: var(--color-error);
        font-size: var(--font-size-sm);
      }

      .commit-list {
        display: flex;
        flex-direction: column;
      }

      .commit-item {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        padding: var(--spacing-sm) var(--spacing-md);
        border-bottom: 1px solid var(--color-border);
        cursor: pointer;
        transition: background var(--transition-fast);
      }

      .commit-item:hover {
        background: var(--color-bg-hover);
      }

      .commit-item.selected {
        background: var(--color-bg-selected);
      }

      .commit-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
      }

      .commit-oid {
        font-family: var(--font-mono);
        font-size: var(--font-size-xs);
        color: var(--color-primary);
        flex-shrink: 0;
      }

      .commit-summary {
        font-size: var(--font-size-sm);
        color: var(--color-text-primary);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        flex: 1;
      }

      .commit-meta {
        display: flex;
        align-items: center;
        gap: var(--spacing-md);
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
      }

      .commit-author {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
      }

      .commit-author svg {
        width: 12px;
        height: 12px;
      }

      .commit-date {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
      }

      .commit-date svg {
        width: 12px;
        height: 12px;
      }

      .commit-path {
        font-family: var(--font-mono);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }

      .view-diff-btn {
        padding: var(--spacing-xs) var(--spacing-sm);
        font-size: var(--font-size-xs);
        background: var(--color-bg-tertiary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-secondary);
        cursor: pointer;
        transition: all var(--transition-fast);
      }

      .view-diff-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .commit-count {
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
        padding: 2px 6px;
        background: var(--color-bg-tertiary);
        border-radius: var(--radius-sm);
      }

      .filter-bar {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        padding: var(--spacing-xs) var(--spacing-md);
        background: var(--color-bg-secondary);
        border-bottom: 1px solid var(--color-border);
        flex-shrink: 0;
      }

      .filter-input {
        flex: 1;
        min-width: 0;
        padding: 4px 8px;
        font-size: var(--font-size-xs);
        background: var(--color-bg-primary);
        color: var(--color-text-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        outline: none;
      }

      .filter-input:focus {
        border-color: var(--color-primary);
      }

      .filter-clear-btn {
        border: none;
        background: transparent;
        color: var(--color-text-muted);
        cursor: pointer;
        font-size: var(--font-size-xs);
        padding: 2px 6px;
        border-radius: var(--radius-xs);
      }

      .filter-clear-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .load-more-row {
        display: flex;
        justify-content: center;
        padding: var(--spacing-sm) var(--spacing-md);
      }

      .load-more-btn {
        padding: var(--spacing-xs) var(--spacing-md);
        font-size: var(--font-size-xs);
        background: var(--color-bg-tertiary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-secondary);
        cursor: pointer;
        transition: all var(--transition-fast);
      }

      .load-more-btn:hover:not(:disabled) {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .load-more-btn:disabled {
        opacity: 0.5;
        cursor: not-allowed;
      }

      /* Context menu */
      .context-menu {
        position: fixed;
        z-index: var(--z-dropdown, 100);
        min-width: 180px;
        background: var(--color-bg-secondary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-md);
        box-shadow: var(--shadow-lg);
        padding: var(--spacing-xs) 0;
      }

      .context-menu-item {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        width: 100%;
        padding: var(--spacing-xs) var(--spacing-md);
        border: none;
        background: none;
        color: var(--color-text-primary);
        font-size: var(--font-size-sm);
        text-align: left;
        cursor: pointer;
      }

      .context-menu-item:hover {
        background: var(--color-bg-hover);
      }

      .context-menu-item svg {
        width: 14px;
        height: 14px;
        color: var(--color-text-muted);
      }

      .context-menu-divider {
        height: 1px;
        background: var(--color-border);
        margin: var(--spacing-xs) 0;
      }
    `,
  ];

  @property({ type: String }) repositoryPath = '';
  @property({ type: String }) filePath = '';

  @state() private entries: FileHistoryEntry[] = [];
  @state() private loading = false;
  @state() private loadingMore = false;
  @state() private loadMoreError: string | null = null;
  @state() private limit = 100;
  @state() private filterQuery = '';
  @state() private error: string | null = null;
  @state() private selectedCommit: string | null = null;
  @state() private contextMenu: HistoryContextMenuState = { visible: false, x: 0, y: 0, entry: null };

  private loadSeq = 0;

  private get filteredEntries(): FileHistoryEntry[] {
    const q = this.filterQuery.trim().toLowerCase();
    if (!q) return this.entries;
    return this.entries.filter((entry) => {
      const c = entry.commit;
      return (
        c.summary.toLowerCase().includes(q) ||
        c.message.toLowerCase().includes(q) ||
        c.author.name.toLowerCase().includes(q) ||
        c.author.email.toLowerCase().includes(q) ||
        c.oid.toLowerCase().includes(q) ||
        c.shortId.toLowerCase().includes(q) ||
        (entry.pathAtCommit?.toLowerCase().includes(q) ?? false)
      );
    });
  }

  private handleDocumentClick = (): void => {
    if (this.contextMenu.visible) {
      this.contextMenu = { ...this.contextMenu, visible: false };
    }
  };

  private handleKeydown = (e: KeyboardEvent): void => {
    if (e.key === 'Escape') {
      if (this.contextMenu.visible) {
        e.preventDefault();
        e.stopPropagation();
        this.contextMenu = { ...this.contextMenu, visible: false };
        return;
      }
      if (this.filterQuery) {
        e.preventDefault();
        e.stopPropagation();
        this.filterQuery = '';
        return;
      }
    }

    const inInput = e.composedPath().some(
      (node) => node instanceof HTMLElement && (node.tagName === 'INPUT' || node.tagName === 'TEXTAREA')
    );

    const list = this.filteredEntries;
    if (list.length === 0) return;

    if (e.key === 'ArrowDown' || (!inInput && e.key === 'j')) {
      e.preventDefault();
      const idx = list.findIndex((item) => item.commit.oid === this.selectedCommit);
      const nextIdx = idx < list.length - 1 ? idx + 1 : 0;
      this.handleCommitClick(list[nextIdx]);
      return;
    }

    if (e.key === 'ArrowUp' || (!inInput && e.key === 'k')) {
      e.preventDefault();
      const idx = list.findIndex((item) => item.commit.oid === this.selectedCommit);
      const prevIdx = idx > 0 ? idx - 1 : list.length - 1;
      this.handleCommitClick(list[prevIdx]);
      return;
    }

    if (inInput) return;

    const onInteractive = e.composedPath().some(
      (node) =>
        node instanceof HTMLElement &&
        (node.tagName === 'BUTTON' || node.tagName === 'A' || node.getAttribute('role') === 'button')
    );

    const active = list.find((item) => item.commit.oid === this.selectedCommit) ?? list[0];
    if (e.key === 'Enter' && !onInteractive && active) {
      e.preventDefault();
      this.handleViewDiff(e, active);
      return;
    }

    if (e.key === 'b' && active) {
      e.preventDefault();
      this.dispatchEvent(
        new CustomEvent('show-blame', {
          detail: { filePath: active.pathAtCommit, commitOid: active.commit.oid },
          bubbles: true,
          composed: true,
        })
      );
    }
  };

  connectedCallback(): void {
    super.connectedCallback();
    document.addEventListener('click', this.handleDocumentClick);
    this.addEventListener('keydown', this.handleKeydown);
    if (!this.hasAttribute('tabindex')) {
      this.setAttribute('tabindex', '0');
    }
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    document.removeEventListener('click', this.handleDocumentClick);
    this.removeEventListener('keydown', this.handleKeydown);
  }

  async updated(changedProps: Map<string, unknown>): Promise<void> {
    if (changedProps.has('filePath') || changedProps.has('repositoryPath')) {
      if (this.filePath && this.repositoryPath) {
        this.limit = 100;
        this.filterQuery = '';
        await this.loadHistory();
      } else {
        this.loadSeq++;
        this.entries = [];
        this.selectedCommit = null;
        this.filterQuery = '';
        this.limit = 100;
        this.loadingMore = false;
        this.contextMenu = { ...this.contextMenu, visible: false };
        this.error = null;
        this.loading = false;
      }
    }
  }

  private async loadHistory(append = false, requestedLimit = this.limit): Promise<void> {
    const seq = ++this.loadSeq;
    const repoPath = this.repositoryPath;
    const filePath = this.filePath;
    if (append) {
      this.loadingMore = true;
      this.loadMoreError = null;
    } else {
      this.loading = true;
      this.error = null;
      this.loadMoreError = null;
      this.entries = [];
      this.selectedCommit = null;
      this.contextMenu = { ...this.contextMenu, visible: false };
    }

    try {
      const result = await gitService.getFileHistory(
        repoPath,
        filePath,
        requestedLimit,
        true
      );
      if (seq !== this.loadSeq) return;

      if (result.success && result.data) {
        this.limit = requestedLimit;
        this.entries = result.data;
      } else if (!result.success) {
        const message = result.error?.message ?? 'Failed to load file history';
        if (append) {
          this.loadMoreError = message;
        } else {
          this.error = message;
        }
      }
    } catch (err) {
      if (seq !== this.loadSeq) return;
      const message = err instanceof Error ? err.message : 'Failed to load file history';
      if (append) {
        this.loadMoreError = message;
      } else {
        this.error = message;
      }
      console.error('Failed to load file history:', err);
    } finally {
      if (seq === this.loadSeq) {
        this.loading = false;
        this.loadingMore = false;
      }
    }
  }

  private async handleLoadMore(): Promise<void> {
    if (this.loading || this.loadingMore) return;
    await this.loadHistory(true, this.limit + 100);
  }

  private handleClose(): void {
    this.dispatchEvent(new CustomEvent('close', { bubbles: true, composed: true }));
  }

  private handleCommitClick(entry: FileHistoryEntry): void {
    this.selectedCommit = entry.commit.oid;
    this.dispatchEvent(new CustomEvent('commit-selected', {
      detail: { commit: entry.commit },
      bubbles: true,
      composed: true,
    }));
  }

  private handleViewDiff(e: Event, entry: FileHistoryEntry): void {
    e.stopPropagation();
    this.dispatchEvent(new CustomEvent('view-diff', {
      // The path the file had AT THAT COMMIT, not this.filePath: before a
      // rename the current name does not exist in that commit's tree and the
      // diff would fail with "File not found in commit".
      detail: { commitOid: entry.commit.oid, filePath: entry.pathAtCommit },
      bubbles: true,
      composed: true,
    }));
  }

  private formatDate(timestamp: number): string {
    const date = new Date(timestamp * 1000);
    const now = new Date();
    const diffMs = now.getTime() - date.getTime();
    const diffDays = Math.floor(diffMs / (1000 * 60 * 60 * 24));

    if (diffDays === 0) {
      return 'Today';
    } else if (diffDays === 1) {
      return 'Yesterday';
    } else if (diffDays < 7) {
      return `${diffDays} days ago`;
    } else if (diffDays < 30) {
      const weeks = Math.floor(diffDays / 7);
      return `${weeks} week${weeks > 1 ? 's' : ''} ago`;
    } else if (diffDays < 365) {
      const months = Math.floor(diffDays / 30);
      return `${months} month${months > 1 ? 's' : ''} ago`;
    } else {
      return date.toLocaleDateString();
    }
  }

  // Context menu handlers
  private handleContextMenuOpen(e: MouseEvent, entry: FileHistoryEntry): void {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.max(8, Math.min(e.clientX, window.innerWidth - 220));
    const y = Math.max(8, Math.min(e.clientY, window.innerHeight - 200));
    this.contextMenu = { visible: true, x, y, entry };
  }

  private handleContextViewDiff(): void {
    const entry = this.contextMenu.entry;
    if (!entry) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    this.handleViewDiff(new Event('click'), entry);
  }

  private handleContextShowCommit(): void {
    const entry = this.contextMenu.entry;
    if (!entry) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    this.handleCommitClick(entry);
  }

  private handleContextViewBlame(): void {
    const entry = this.contextMenu.entry;
    if (!entry) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    this.dispatchEvent(new CustomEvent('show-blame', {
      // Same reason as view-diff: blaming a pre-rename commit under the file's
      // current name fails, the file did not exist under it yet.
      detail: { filePath: entry.pathAtCommit, commitOid: entry.commit.oid },
      bubbles: true,
      composed: true,
    }));
  }

  /**
   * Restore this panel's file to its version in the right-clicked commit.
   *
   * No "can restore" guard, unlike the commit-details menu: with follow=true
   * the history can include the commit that DELETED the file, and nothing in
   * the row says which one that is. The backend's "File '<path>' not found in
   * commit <oid>" comes back through the helper as an error toast, which is
   * the honest outcome.
   *
   * `entry.pathAtCommit` — not `this.filePath` — is the path to restore: we
   * load with follow=true, so every commit from before a rename holds the
   * file under its OLD name and its tree does not contain the current one.
   * Falls back to this.filePath for a backend that did not report a path.
   */
  private async handleContextRestoreFile(): Promise<void> {
    const entry = this.contextMenu.entry;
    if (!entry || !this.repositoryPath || !this.filePath) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    await restoreFileFromCommit(
      this.repositoryPath,
      entry.pathAtCommit ?? this.filePath,
      entry.commit.oid,
      entry.commit.shortId
    );
  }

  private async handleContextCopyHash(): Promise<void> {
    const entry = this.contextMenu.entry;
    if (!entry) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    try {
      await navigator.clipboard.writeText(entry.commit.oid);
      showToast(
        `Copied SHA ${entry.commit.shortId || entry.commit.oid.substring(0, 7)} to clipboard`,
        'success'
      );
    } catch (err) {
      console.error('Failed to copy hash:', err);
      showToast('Failed to copy hash to clipboard', 'error');
    }
  }

  render() {
    const filtered = this.filteredEntries;
    const hasMore = this.entries.length >= this.limit;

    return html`
      <div class="header">
        <div class="header-left">
          <svg class="header-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <circle cx="12" cy="12" r="3"></circle>
            <line x1="12" y1="3" x2="12" y2="9"></line>
            <line x1="12" y1="15" x2="12" y2="21"></line>
          </svg>
          <div>
            <div class="header-title">File History</div>
            <div class="file-path" title="${this.filePath}">${this.filePath}</div>
          </div>
        </div>
        ${!this.loading ? html`
          <span class="commit-count">
            ${this.filterQuery.trim()
              ? `${filtered.length} / ${this.entries.length} commits`
              : `${this.entries.length} commits`}
          </span>
        ` : nothing}
        <button class="close-btn" @click=${this.handleClose} title="Close">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <line x1="18" y1="6" x2="6" y2="18"></line>
            <line x1="6" y1="6" x2="18" y2="18"></line>
          </svg>
        </button>
      </div>

      ${!this.loading && !this.error && this.entries.length > 0
        ? html`
            <div class="filter-bar">
              <input
                class="filter-input"
                type="text"
                placeholder="Filter by message, author, SHA, or path..."
                .value=${this.filterQuery}
                @input=${(e: Event) => {
                  this.filterQuery = (e.target as HTMLInputElement).value;
                }}
              />
              ${this.filterQuery
                ? html`
                    <button
                      class="filter-clear-btn"
                      @click=${() => {
                        this.filterQuery = '';
                      }}
                      title="Clear filter"
                    >
                      Clear
                    </button>
                  `
                : nothing}
            </div>
          `
        : nothing}

      <div class="content">
        ${this.loading
          ? html`<div class="loading">Loading history...</div>`
          : this.error
            ? html`<div class="error">${this.error}</div>`
          : this.entries.length === 0
            ? html`<div class="empty">No history found for this file</div>`
            : html`
                <div class="commit-list">
                  ${filtered.length === 0
                    ? html`<div class="empty">No commits match "${this.filterQuery}"</div>`
                    : filtered.map(entry => html`
                    <div
                      class="commit-item ${this.selectedCommit === entry.commit.oid ? 'selected' : ''}"
                      @click=${() => this.handleCommitClick(entry)}
                      @contextmenu=${(e: MouseEvent) => this.handleContextMenuOpen(e, entry)}
                    >
                      <div class="commit-row">
                        <span class="commit-oid">${entry.commit.shortId}</span>
                        <span class="commit-summary">${entry.commit.summary}</span>
                        <button
                          class="view-diff-btn"
                          @click=${(e: Event) => this.handleViewDiff(e, entry)}
                          title="View diff of ${entry.pathAtCommit} at this commit"
                        >
                          View
                        </button>
                      </div>
                      <div class="commit-meta">
                        <span class="commit-author">
                          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                            <path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"></path>
                            <circle cx="12" cy="7" r="4"></circle>
                          </svg>
                          ${entry.commit.author.name}
                        </span>
                        <span class="commit-date">
                          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                            <circle cx="12" cy="12" r="10"></circle>
                            <polyline points="12 6 12 12 16 14"></polyline>
                          </svg>
                          ${this.formatDate(entry.commit.timestamp)}
                        </span>
                        ${entry.pathAtCommit !== this.filePath
                          ? html`<span class="commit-path" title="${entry.pathAtCommit}">${entry.pathAtCommit}</span>`
                          : nothing}
                      </div>
                    </div>
                  `)}
                  ${hasMore || this.loadMoreError
                    ? html`
                        <div class="load-more-row">
                          ${this.loadMoreError
                            ? html`<div class="error">${this.loadMoreError}</div>`
                            : nothing}
                          <button
                            class="load-more-btn"
                            ?disabled=${this.loadingMore}
                            @click=${this.handleLoadMore}
                          >
                            ${this.loadingMore
                              ? 'Loading...'
                              : this.loadMoreError
                                ? 'Retry loading more'
                                : 'Load more commits'}
                          </button>
                        </div>
                      `
                    : nothing}
                </div>
              `}
      </div>
      ${this.renderContextMenu()}
    `;
  }

  private renderContextMenu() {
    if (!this.contextMenu.visible || !this.contextMenu.entry) return nothing;

    const { x, y } = this.contextMenu;

    return html`
      <div class="context-menu" style="left: ${x}px; top: ${y}px">
        <button class="context-menu-item" @click=${this.handleContextViewDiff}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M12 3v18M3 12h18"></path>
          </svg>
          View diff
        </button>
        <button class="context-menu-item" @click=${this.handleContextShowCommit}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <circle cx="12" cy="12" r="3"></circle>
            <line x1="12" y1="3" x2="12" y2="9"></line>
            <line x1="12" y1="15" x2="12" y2="21"></line>
          </svg>
          Show commit details
        </button>
        <button class="context-menu-item" @click=${this.handleContextViewBlame}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path>
            <polyline points="14 2 14 8 20 8"></polyline>
            <line x1="16" y1="13" x2="8" y2="13"></line>
            <line x1="16" y1="17" x2="8" y2="17"></line>
          </svg>
          View blame at this commit
        </button>
        <button class="context-menu-item" @click=${this.handleContextRestoreFile}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M3 12a9 9 0 1 0 3-6.7L3 8"></path>
            <polyline points="3 3 3 8 8 8"></polyline>
          </svg>
          Restore this version
        </button>
        <div class="context-menu-divider"></div>
        <button class="context-menu-item" @click=${this.handleContextCopyHash}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect>
            <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path>
          </svg>
          Copy commit hash
        </button>
      </div>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-file-history': GnFileHistory;
  }
}
