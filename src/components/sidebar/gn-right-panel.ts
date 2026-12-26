import { LitElement, html, css, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { sharedStyles } from '../../styles/shared-styles.ts';
import { repositoryStore } from '../../stores/index.ts';
import * as gitService from '../../services/git.service.ts';
import './gn-file-status.ts';
import './gn-commit-panel.ts';
import '../panels/gn-commit-details.ts';
import '../panels/gn-analytics-panel.ts';
import type { Commit, RefInfo } from '../../types/git.types.ts';

type TabType = 'changes' | 'details' | 'analytics';

/**
 * Right panel container component
 * Contains file status, commit panel, and commit details in a unified tabbed interface
 */
@customElement('gn-right-panel')
export class GnRightPanel extends LitElement {
  static styles = [
    sharedStyles,
    css`
      :host {
        display: flex;
        flex-direction: column;
        height: 100%;
        overflow: hidden;
      }

      .tab-bar {
        display: flex;
        gap: 4px;
        border-bottom: 1px solid var(--color-border);
        background: var(--color-bg-secondary);
        flex-shrink: 0;
        padding: 0 8px;
      }

      .tab {
        flex: 1;
        height: var(--pane-header-height, 34px);
        padding: 0 10px;
        font-size: var(--font-size-xs);
        font-weight: var(--font-weight-medium);
        color: var(--color-text-tertiary);
        background: transparent;
        border: none;
        border-bottom: 2px solid transparent;
        margin-bottom: -1px;
        cursor: pointer;
        display: flex;
        align-items: center;
        justify-content: center;
        gap: 6px;
        transition: color var(--transition-fast), border-color var(--transition-fast);
        user-select: none;
      }

      .tab:hover {
        color: var(--color-text-primary);
      }

      .tab.active {
        color: var(--color-text-primary);
        font-weight: var(--font-weight-semibold);
        border-bottom-color: var(--color-primary);
      }

      .tab .badge {
        font-size: var(--font-size-xs);
        font-variant-numeric: tabular-nums;
        padding: 0 6px;
        border-radius: var(--radius-full);
        background: var(--color-bg-tertiary);
        color: var(--color-text-secondary);
      }

      .tab.active .badge {
        background: var(--color-primary-bg);
        color: var(--color-primary);
      }

      .tab .indicator {
        width: 6px;
        height: 6px;
        border-radius: 50%;
        background: var(--color-warning);
      }

      .tab-content {
        flex: 1;
        display: flex;
        flex-direction: column;
        overflow: hidden;
        min-height: 0;
      }

      .tab-panel {
        display: none;
        flex-direction: column;
        flex: 1;
        overflow: hidden;
        min-height: 0;
      }

      .tab-panel.active {
        display: flex;
      }

      /* Changes panel layout */
      .changes-panel {
        display: flex;
        flex-direction: column;
        flex: 1;
        overflow: hidden;
      }

      .file-status-container {
        flex: 1;
        overflow: auto;
        overscroll-behavior: contain;
        min-height: 100px;
      }

      .commit-panel-container {
        flex-shrink: 0;
        border-top: 1px solid var(--color-border);
      }

      .commit-panel-container.collapsed gn-commit-panel {
        display: none;
      }

      .composer-collapsed-bar {
        display: flex;
        align-items: center;
        justify-content: center;
        padding: var(--spacing-sm) var(--spacing-md);
        background: var(--color-bg-secondary);
      }

      .composer-expand-btn {
        width: 100%;
        padding: var(--spacing-xs) var(--spacing-sm);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        background: transparent;
        color: var(--color-text-secondary);
        font-size: var(--font-size-xs);
        cursor: pointer;
        transition: background-color var(--transition-fast), color var(--transition-fast), border-color var(--transition-fast);
      }

      .composer-expand-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
        border-color: var(--color-border-strong);
      }

      /* Details panel layout */
      .details-panel {
        flex: 1;
        overflow: auto;
        overscroll-behavior: contain;
      }

      /* Analytics panel layout */
      .analytics-panel {
        flex: 1;
        overflow: auto;
        overscroll-behavior: contain;
      }

      .placeholder {
        display: flex;
        align-items: center;
        justify-content: center;
        height: 100%;
        padding: var(--spacing-md);
        color: var(--color-text-muted);
        font-size: var(--font-size-sm);
        text-align: center;
      }

      .shortcut-hint {
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
        padding: 4px 8px;
        background: var(--color-bg-tertiary);
        border-radius: var(--radius-sm);
        margin-left: auto;
      }

      kbd {
        font-family: var(--font-family-mono);
        font-size: var(--font-size-xs);
        padding: 1px var(--spacing-xs);
        background: var(--color-bg-secondary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
      }
    `,
  ];

  @property({ type: Object }) commit: Commit | null = null;
  @property({ attribute: false }) comparisonParent?: string;
  @property({ type: Array }) refs: RefInfo[] = [];

  @state() private repositoryPath: string | null = null;
  @state() private stagedCount: number = 0;
  @state() private composerExpanded: boolean = false;
  @state() private changesCount: number = 0;
  @state() private activeTab: TabType = 'changes';
  @state() private githubOwner: string = '';
  @state() private githubRepo: string = '';
  @state() private hasUnseenChanges: boolean = false;

  private unsubscribe?: () => void;
  private previousCommitOid: string | null = null;

  connectedCallback(): void {
    super.connectedCallback();
    const initialState = repositoryStore.getState();
    this.repositoryPath = initialState.getActiveRepository()?.repository.path ?? null;
    if (this.repositoryPath) {
      this.detectGitHubRepo();
    }

    this.unsubscribe = repositoryStore.subscribe((state) => {
      const activeRepo = state.getActiveRepository();
      const newPath = activeRepo?.repository.path ?? null;
      if (newPath !== this.repositoryPath) {
        this.repositoryPath = newPath;
        this.stagedCount = activeRepo?.stagedFiles?.length ?? 0;
        this.changesCount = activeRepo?.status?.length ?? 0;
        this.composerExpanded = false;
        this.hasUnseenChanges = false;
        if (newPath) {
          this.detectGitHubRepo();
        } else {
          this.githubOwner = '';
          this.githubRepo = '';
        }
      }
    });

    // Listen for keyboard shortcuts
    this.addEventListener('keydown', this.handleKeyDown);
  }

  private async detectGitHubRepo(): Promise<void> {
    if (!this.repositoryPath) return;
    const repoPath = this.repositoryPath;

    try {
      const result = await gitService.detectGitHubRepo(repoPath);
      if (this.repositoryPath !== repoPath) return;
      if (result.success && result.data) {
        this.githubOwner = result.data.owner;
        this.githubRepo = result.data.repo;
      } else {
        this.githubOwner = '';
        this.githubRepo = '';
      }
    } catch {
      if (this.repositoryPath !== repoPath) return;
      this.githubOwner = '';
      this.githubRepo = '';
    }
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.unsubscribe?.();
    this.removeEventListener('keydown', this.handleKeyDown);
  }

  updated(changedProperties: Map<string, unknown>): void {
    // Auto-switch to details tab when a new commit is selected
    if (changedProperties.has('commit')) {
      const newOid = this.commit?.oid ?? null;
      if (newOid && newOid !== this.previousCommitOid) {
        this.activeTab = 'details';
      }
      this.previousCommitOid = newOid;
    }
  }

  private handleKeyDown = (e: KeyboardEvent): void => {
    // Tab switching shortcuts. Ctrl+SHIFT+digit: plain Ctrl+digit belongs to
    // the global repository-tab shortcuts (browser convention), so the panel
    // takes the shifted chord. Matched on e.code because Shift changes e.key
    // ('1' -> '!') on most layouts.
    if (!e.shiftKey || !(e.ctrlKey || e.metaKey)) return;
    if (e.code === 'Digit1') {
      e.preventDefault();
      this.switchTab('changes');
    } else if (e.code === 'Digit2') {
      e.preventDefault();
      this.switchTab('details');
    } else if (e.code === 'Digit3') {
      e.preventDefault();
      this.switchTab('analytics');
    }
  };

  private switchTab(tab: TabType): void {
    this.activeTab = tab;
    if (tab === 'changes') {
      this.hasUnseenChanges = false;
    }
    this.dispatchEvent(new CustomEvent('tab-changed', {
      detail: { tab },
      bubbles: true,
      composed: true,
    }));
  }

  /**
   * Public method to switch to changes tab from outside.
   *
   * `gn-commit-panel` lives in that tab and is the sole listener for
   * `trigger-amend`. Right-clicking a commit in the graph selects it first,
   * which auto-switches this panel to Details — so amend mode was being turned
   * on inside a `.tab-panel` with `display: none` and the gesture looked like
   * it did nothing.
   */
  public showChanges(expandComposer = false): void {
    if (expandComposer) {
      this.composerExpanded = true;
    }
    this.switchTab('changes');
  }

  private handleTabKeydown(e: KeyboardEvent): void {
    const order: TabType[] = ['changes', 'details', 'analytics'];
    const idx = order.indexOf(this.activeTab);
    let nextIdx = -1;
    if (e.key === 'ArrowRight') nextIdx = (idx + 1) % order.length;
    else if (e.key === 'ArrowLeft') nextIdx = (idx - 1 + order.length) % order.length;
    else if (e.key === 'Home') nextIdx = 0;
    else if (e.key === 'End') nextIdx = order.length - 1;
    if (nextIdx === -1) return;

    e.preventDefault();
    const nextTab = order[nextIdx];
    this.switchTab(nextTab);
    void this.updateComplete.then(() => {
      const btn = this.shadowRoot?.querySelector(`#tab-${nextTab}`) as HTMLElement | null;
      btn?.focus();
    });
  }

  /** Public method to switch to details tab from outside */
  public showDetails(): void {
    this.switchTab('details');
  }

  /** Public method to switch to analytics tab from outside */
  public showAnalytics(): void {
    this.switchTab('analytics');
  }

  render() {
    if (!this.repositoryPath) {
      return html`<div class="placeholder">No repository open</div>`;
    }

    const isCleanCollapsed =
      this.changesCount === 0 && this.stagedCount === 0 && !this.composerExpanded;

    return html`
      <div class="tab-bar" role="tablist" aria-label="Workspace inspector" @keydown=${this.handleTabKeydown}>
        <button
          id="tab-changes"
          class="tab ${this.activeTab === 'changes' ? 'active' : ''}"
          role="tab"
          tabindex=${this.activeTab === 'changes' ? '0' : '-1'}
          aria-selected=${this.activeTab === 'changes' ? 'true' : 'false'}
          aria-controls="panel-changes"
          @click=${() => this.switchTab('changes')}
          title="Working Changes (Ctrl+Shift+1)"
        >
          <span>Changes</span>
          ${this.changesCount > 0 ? html`<span class="badge">${this.changesCount}</span>` : nothing}
          ${this.hasUnseenChanges && this.activeTab !== 'changes' ? html`<span class="indicator" aria-hidden="true"></span>` : nothing}
        </button>
        <button
          id="tab-details"
          class="tab ${this.activeTab === 'details' ? 'active' : ''}"
          role="tab"
          tabindex=${this.activeTab === 'details' ? '0' : '-1'}
          aria-selected=${this.activeTab === 'details' ? 'true' : 'false'}
          aria-controls="panel-details"
          @click=${() => this.switchTab('details')}
          title="Commit Details (Ctrl+Shift+2)"
        >
          <span>Details</span>
          ${this.commit ? html`<span class="badge">${this.commit.oid.slice(0, 7)}</span>` : nothing}
        </button>
        <button
          id="tab-analytics"
          class="tab ${this.activeTab === 'analytics' ? 'active' : ''}"
          role="tab"
          tabindex=${this.activeTab === 'analytics' ? '0' : '-1'}
          aria-selected=${this.activeTab === 'analytics' ? 'true' : 'false'}
          aria-controls="panel-analytics"
          @click=${() => this.switchTab('analytics')}
          title="Repository Analytics (Ctrl+Shift+3)"
        >
          <span>Analytics</span>
        </button>
      </div>

      <div class="tab-content">
        <!-- Changes Panel -->
        <div
          id="panel-changes"
          role="tabpanel"
          aria-labelledby="tab-changes"
          class="tab-panel ${this.activeTab === 'changes' ? 'active' : ''}"
        >
          <div class="changes-panel">
            <div class="file-status-container">
              <gn-file-status
                .repositoryPath=${this.repositoryPath}
                @status-changed=${this.handleStatusChanged}
              ></gn-file-status>
            </div>
            <div class="commit-panel-container ${isCleanCollapsed ? 'collapsed' : ''}">
              ${isCleanCollapsed
                ? html`
                    <div class="composer-collapsed-bar">
                      <button
                        type="button"
                        class="composer-expand-btn"
                        @click=${() => {
                          this.composerExpanded = true;
                        }}
                      >
                        Amend last commit…
                      </button>
                    </div>
                  `
                : nothing}
              <gn-commit-panel
                .repositoryPath=${this.repositoryPath}
                .stagedCount=${this.stagedCount}
                @commit-created=${this.handleCommitCreated}
              ></gn-commit-panel>
            </div>
          </div>
        </div>

        <!-- Details Panel -->
        <div
          id="panel-details"
          role="tabpanel"
          aria-labelledby="tab-details"
          class="tab-panel ${this.activeTab === 'details' ? 'active' : ''}"
        >
          <div class="details-panel">
            <gn-commit-details
              .repositoryPath=${this.repositoryPath}
              .commit=${this.commit}
              .comparisonParent=${this.comparisonParent}
              .refs=${this.refs}
              .githubOwner=${this.githubOwner}
              .githubRepo=${this.githubRepo}
            ></gn-commit-details>
          </div>
        </div>

        <!-- Analytics Panel -->
        <div class="tab-panel ${this.activeTab === 'analytics' ? 'active' : ''}">
          <div class="analytics-panel">
            <gn-analytics-panel
              .repositoryPath=${this.repositoryPath}
              .active=${this.activeTab === 'analytics'}
            ></gn-analytics-panel>
          </div>
        </div>
      </div>
    `;
  }

  private handleStatusChanged(e: CustomEvent<{ stagedCount: number; totalCount?: number }>): void {
    this.stagedCount = e.detail.stagedCount;
    if (e.detail.totalCount !== undefined) {
      const previousCount = this.changesCount;
      this.changesCount = e.detail.totalCount;
      // Show indicator if changes happened while on details tab
      if (this.activeTab === 'details' && this.changesCount > previousCount) {
        this.hasUnseenChanges = true;
      }
    }
  }

  /** Forward the repo the commit ran in (captured pre-await by the commit
   * panel) so the host pins the refresh to it, not whichever tab is active if
   * the user switched mid-commit. */
  private handleCommitCreated(e?: Event): void {
    this.composerExpanded = false;
    const repoPath = (e as CustomEvent<{ repositoryPath?: string }> | undefined)?.detail
      ?.repositoryPath;
    this.dispatchEvent(
      new CustomEvent('repository-changed', {
        detail: repoPath ? { repositoryPath: repoPath } : undefined,
        bubbles: true,
        composed: true,
      })
    );
    window.dispatchEvent(
      new CustomEvent('repository-refresh', {
        detail: { ...(repoPath ? { repoPath } : {}), source: 'sidebar-panel' },
      })
    );
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-right-panel': GnRightPanel;
  }
}
