import { LitElement, html, css } from 'lit';
import { customElement, state } from 'lit/decorators.js';
import { sharedStyles } from '../../styles/shared-styles.ts';
import { repositoryStore } from '../../stores/index.ts';
import './gn-branch-list.ts';
import './gn-worktree-list.ts';
import './gn-stash-list.ts';
import './gn-tag-list.ts';
import './gn-pull-request-list.ts';
import './gn-gitflow-panel.ts';
import type { GnPullRequestList } from './gn-pull-request-list.ts';

/**
 * Left panel container component
 * Contains branch list, stashes, and tags
 */
@customElement('gn-left-panel')
export class GnLeftPanel extends LitElement {
  static styles = [
    sharedStyles,
    css`
      :host {
        display: flex;
        flex-direction: column;
        height: 100%;
        overflow: hidden;
        background: var(--color-bg-secondary);
      }

      .section {
        display: flex;
        flex-direction: column;
        min-height: 0;
      }

      .section-header {
        display: flex;
        align-items: center;
        gap: 6px;
        height: calc(var(--density-row-height, 36px) - 4px);
        padding: 0 12px;
        font-size: var(--font-size-xs);
        font-weight: var(--font-weight-semibold);
        color: var(--color-text-tertiary);
        background: transparent;
        user-select: none;
        cursor: pointer;
        flex-shrink: 0;
        transition: color var(--transition-fast), background var(--transition-fast);
      }

      .section-header:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .section-header .chevron {
        width: 12px;
        height: 12px;
        transition: transform var(--transition-fast);
        flex-shrink: 0;
      }

      .section-header .chevron.expanded {
        transform: rotate(90deg);
      }

      .section-header .title {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }

      .section-header .count {
        font-size: var(--font-size-xs);
        font-variant-numeric: tabular-nums;
        color: var(--color-text-secondary);
        background: var(--color-bg-tertiary);
        padding: 0 6px;
        border-radius: var(--radius-full);
        font-weight: var(--font-weight-medium);
      }

      .section-action {
        width: 20px;
        height: 20px;
        padding: 0;
        border: none;
        background: transparent;
        display: flex;
        align-items: center;
        justify-content: center;
        border-radius: var(--radius-sm);
        color: var(--color-text-muted);
        cursor: pointer;
        flex-shrink: 0;
        opacity: 0.65;
        transition: background-color var(--transition-fast), color var(--transition-fast), opacity var(--transition-fast);
      }

      .section-header:hover .section-action,
      .section-header:focus-within .section-action {
        opacity: 1;
      }

      .section-action:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .section-content {
        flex: 1;
        overflow-y: auto;
        overflow-x: hidden;
        overscroll-behavior: contain;
      }

      .branches-section {
        flex: 1;
        min-height: 120px;
      }

      .refs-section {
        flex: 0 0 auto;
        max-height: 42%;
        border-top: 1px solid var(--color-border);
      }

      .branches-section.collapsed ~ .refs-section:not(.collapsed) {
        flex: 1 1 auto;
        max-height: none;
      }

      .section.collapsed .section-content {
        display: none;
      }

      .section.collapsed {
        flex: 0 0 auto;
        min-height: 0;
        max-height: none;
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
    `,
  ];

  @state() private repositoryPath: string | null = null;
  @state() private worktreeCount: number = 0;
  @state() private stashCount: number = 0;
  @state() private tagCount: number = 0;
  @state() private pullRequestCount: number = 0;
  @state() private expandedSections = new Set<string>(['branches']);

  private unsubscribe?: () => void;

  connectedCallback(): void {
    super.connectedCallback();
    // Get initial state
    const initialState = repositoryStore.getState();
    this.repositoryPath = initialState.getActiveRepository()?.repository.path ?? null;

    // Subscribe to changes
    this.unsubscribe = repositoryStore.subscribe((state) => {
      const activeRepo = state.getActiveRepository();
      const nextPath = activeRepo?.repository.path ?? null;
      if (nextPath !== this.repositoryPath) {
        this.worktreeCount = 0;
        this.stashCount = 0;
        this.tagCount = 0;
        this.pullRequestCount = 0;
      }
      this.repositoryPath = nextPath;
    });
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.unsubscribe?.();
  }

  render() {
    if (!this.repositoryPath) {
      return html`<div class="placeholder">No repository open</div>`;
    }

    const branchesExpanded = this.expandedSections.has('branches');
    const worktreesExpanded = this.expandedSections.has('worktrees');
    const stashesExpanded = this.expandedSections.has('stashes');
    const tagsExpanded = this.expandedSections.has('tags');
    const pullRequestsExpanded = this.expandedSections.has('pull-requests');
    const gitflowExpanded = this.expandedSections.has('gitflow');

    return html`
      <!-- Branches Section -->
      <section class="section branches-section ${branchesExpanded ? '' : 'collapsed'}">
        <header
          class="section-header"
          role="button"
          tabindex="0"
          aria-expanded=${branchesExpanded ? 'true' : 'false'}
          @click=${() => this.toggleSection('branches')}
          @keydown=${(e: KeyboardEvent) => this.handleSectionHeaderKeydown(e, 'branches')}
        >
          ${this.renderChevron(branchesExpanded)}
          <span class="title">Branches</span>
        </header>
        <div class="section-content">
          <gn-branch-list
            .repositoryPath=${this.repositoryPath}
            @branch-checkout=${this.handleBranchCheckout}
            @branches-changed=${this.handleBranchesChanged}
          ></gn-branch-list>
        </div>
      </section>

      <!-- Worktrees Section -->
      <section class="section refs-section ${worktreesExpanded ? '' : 'collapsed'}">
        <header
          class="section-header"
          role="button"
          tabindex="0"
          aria-expanded=${worktreesExpanded ? 'true' : 'false'}
          @click=${() => this.toggleSection('worktrees')}
          @keydown=${(e: KeyboardEvent) => this.handleSectionHeaderKeydown(e, 'worktrees')}
        >
          ${this.renderChevron(worktreesExpanded)}
          <span class="title">Worktrees</span>
          ${this.worktreeCount > 0 ? html`<span class="count">${this.worktreeCount}</span>` : ''}
          <button
            class="section-action"
            title="Manage worktrees"
            aria-label="Manage worktrees"
            @click=${this.handleManageWorktrees}
          >
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
              <line x1="12" y1="5" x2="12" y2="19"></line>
              <line x1="5" y1="12" x2="19" y2="12"></line>
            </svg>
          </button>
        </header>
        <div class="section-content">
          <gn-worktree-list
            .repositoryPath=${this.repositoryPath}
            @worktrees-changed=${this.handleWorktreesChanged}
            @worktree-count-changed=${this.handleWorktreeCountChanged}
          ></gn-worktree-list>
        </div>
      </section>

      <!-- Stashes Section - header always visible, like Tags.
           Hiding the whole SECTION at count 0 hid it in exactly the state
           where a user goes looking for it: a dirty tree with nothing stashed
           yet. That also made gn-stash-list's "Stash Changes" button and its
           "No stashes" empty state unreachable, so stashing was keyboard-only
           for anyone who had never stashed before. Only the body is hidden;
           ONE template position, as above, because swapping literals on the
           count rebuilt <gn-stash-list> and anything stateful inside it. -->
      <section class="section refs-section ${stashesExpanded ? '' : 'collapsed'}">
        <header
          class="section-header"
          role="button"
          tabindex="0"
          aria-expanded=${stashesExpanded ? 'true' : 'false'}
          @click=${() => this.toggleSection('stashes')}
          @keydown=${(e: KeyboardEvent) => this.handleSectionHeaderKeydown(e, 'stashes')}
        >
          ${this.renderChevron(stashesExpanded)}
          <span class="title">Stashes</span>
          ${this.stashCount > 0 ? html`<span class="count">${this.stashCount}</span>` : ''}
        </header>
        <div class="section-content">
          <gn-stash-list
            .repositoryPath=${this.repositoryPath}
            @stash-applied=${this.handleStashApplied}
            @stash-created=${this.handleStashCreated}
            @stash-dropped=${this.handleStashDropped}
            @stash-count-changed=${this.handleStashCountChanged}
          ></gn-stash-list>
        </div>
      </section>

      <!-- Tags Section - always show header for discoverability -->
      <section class="section refs-section ${tagsExpanded ? '' : 'collapsed'}">
        <header
          class="section-header"
          role="button"
          tabindex="0"
          aria-expanded=${tagsExpanded ? 'true' : 'false'}
          @click=${() => this.toggleSection('tags')}
          @keydown=${(e: KeyboardEvent) => this.handleSectionHeaderKeydown(e, 'tags')}
        >
          ${this.renderChevron(tagsExpanded)}
          <span class="title">Tags</span>
          ${this.tagCount > 0 ? html`<span class="count">${this.tagCount}</span>` : ''}
          <button
            class="section-action"
            title="Create tag"
            aria-label="Create tag"
            @click=${this.handleCreateTag}
          >
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
              <line x1="12" y1="5" x2="12" y2="19"></line>
              <line x1="5" y1="12" x2="19" y2="12"></line>
            </svg>
          </button>
        </header>
        <!-- ONE template position, hidden with CSS when empty. Two separate
             html template literals made lit tear down and rebuild gn-tag-list
             every time the count crossed 0 — taking its embedded create-tag
             dialog with it, mid-edit, with no warning. gn-tag-list and
             gn-branch-list each already carry this exact fix internally; the
             same hazard one level up was never addressed. An external
             "git tag -d" picked up by the watcher is enough to trigger it. -->
        <div
          class="section-content"
          style=${this.tagCount > 0 ? '' : 'display: none;'}
        >
          <gn-tag-list
            .repositoryPath=${this.repositoryPath}
            @tags-changed=${this.handleTagsChanged}
            @tag-checkout=${this.handleTagCheckout}
            @tag-count-changed=${this.handleTagCountChanged}
          ></gn-tag-list>
        </div>
      </section>

      <!-- Pull Requests Section - collapsed by default ON PURPOSE. Its content
           is the only sidebar section backed by a REMOTE API (GitHub / GitLab /
           Bitbucket / Azure DevOps), so it loads only once the user expands it:
           the child's .expanded property is its lazy-load trigger, and nothing
           is fetched at app start. It keeps its own per-repository cache, so
           collapsing and re-expanding costs no further API calls. -->
      <section class="section refs-section ${pullRequestsExpanded ? '' : 'collapsed'}">
        <header
          class="section-header"
          role="button"
          tabindex="0"
          aria-expanded=${pullRequestsExpanded ? 'true' : 'false'}
          @click=${() => this.toggleSection('pull-requests')}
          @keydown=${(e: KeyboardEvent) => this.handleSectionHeaderKeydown(e, 'pull-requests')}
        >
          ${this.renderChevron(pullRequestsExpanded)}
          <span class="title">Pull Requests</span>
          ${this.pullRequestCount > 0 ? html`<span class="count">${this.pullRequestCount}</span>` : ''}
          ${pullRequestsExpanded ? html`
            <button
              class="section-action"
              title="Refresh pull requests"
              aria-label="Refresh pull requests"
              @click=${this.handleRefreshPullRequests}
            >
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                <polyline points="23 4 23 10 17 10"></polyline>
                <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"></path>
              </svg>
            </button>
          ` : ''}
        </header>
        <div class="section-content">
          <gn-pull-request-list
            .repositoryPath=${this.repositoryPath}
            .expanded=${pullRequestsExpanded}
            @pull-request-count-changed=${this.handlePullRequestCountChanged}
          ></gn-pull-request-list>
        </div>
      </section>

      <!-- Git Flow Section -->
      <section class="section refs-section ${gitflowExpanded ? '' : 'collapsed'}">
        <header
          class="section-header"
          role="button"
          tabindex="0"
          aria-expanded=${gitflowExpanded ? 'true' : 'false'}
          @click=${() => this.toggleSection('gitflow')}
          @keydown=${(e: KeyboardEvent) => this.handleSectionHeaderKeydown(e, 'gitflow')}
        >
          ${this.renderChevron(gitflowExpanded)}
          <span class="title">Git Flow</span>
        </header>
        <div class="section-content">
          <gn-gitflow-panel
            .repositoryPath=${this.repositoryPath}
          ></gn-gitflow-panel>
        </div>
      </section>
    `;
  }

  /** Forward the originating repo path (captured pre-await by the sidebar
   * handler) so the host pins the refresh to the repo the operation ran on,
   * not whichever tab is active if the user switched mid-operation. */
  private forwardRefresh(e?: Event): void {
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

  private handleStashApplied(e?: Event): void {
    this.forwardRefresh(e);
  }

  private handleStashCreated(e?: Event): void {
    this.forwardRefresh(e);
  }

  private handleStashDropped(e?: Event): void {
    this.forwardRefresh(e);
  }

  private handleTagCheckout(e?: Event): void {
    this.forwardRefresh(e);
  }

  private handleBranchCheckout(e?: Event): void {
    this.forwardRefresh(e);
  }

  private handleBranchesChanged(e?: Event): void {
    this.forwardRefresh(e);
  }

  private handleWorktreesChanged(e?: Event): void {
    this.forwardRefresh(e);
  }

  private handleWorktreeCountChanged(e: CustomEvent<{ count: number }>): void {
    this.worktreeCount = e.detail.count;
  }

  private handleManageWorktrees(e: Event): void {
    e.stopPropagation();
    this.dispatchEvent(new CustomEvent('manage-worktrees', {
      bubbles: true,
      composed: true,
    }));
  }

  private handleTagsChanged(e?: Event): void {
    this.forwardRefresh(e);
  }

  private static readonly SECONDARY_SECTIONS = [
    'worktrees',
    'stashes',
    'tags',
    'pull-requests',
    'gitflow',
  ] as const;

  private handleSectionHeaderKeydown(e: KeyboardEvent, section: string): void {
    if (e.target !== e.currentTarget) return;
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      this.toggleSection(section);
    }
  }

  private toggleSection(section: string): void {
    const newExpanded = new Set(this.expandedSections);
    if (newExpanded.has(section)) {
      newExpanded.delete(section);
    } else {
      if (section !== 'branches') {
        for (const secondary of GnLeftPanel.SECONDARY_SECTIONS) {
          newExpanded.delete(secondary);
        }
      }
      newExpanded.add(section);
    }
    this.expandedSections = newExpanded;
  }

  private handleStashCountChanged(e: CustomEvent<{ count: number }>): void {
    this.stashCount = e.detail.count;
  }

  private handleTagCountChanged(e: CustomEvent<{ count: number }>): void {
    this.tagCount = e.detail.count;
  }

  private handlePullRequestCountChanged(e: CustomEvent<{ count: number }>): void {
    this.pullRequestCount = e.detail.count;
  }

  /**
   * Explicit refresh of the pull request list. Called directly on the child
   * rather than dispatched as an event, because this element would be the only
   * possible listener - an event would just be a longer way to reach the same
   * instance.
   */
  private handleRefreshPullRequests(e: Event): void {
    // The button sits inside the header that toggles the section.
    e.stopPropagation();
    const list = this.renderRoot.querySelector('gn-pull-request-list') as GnPullRequestList | null;
    void list?.refresh();
  }

  private handleCreateTag(e: Event): void {
    e.stopPropagation();
    // Dispatch event for app-shell to handle (since the dialog in gn-tag-list may be hidden)
    this.dispatchEvent(new CustomEvent('create-tag', {
      bubbles: true,
      composed: true,
    }));
  }

  private renderChevron(expanded: boolean) {
    return html`
      <svg class="chevron ${expanded ? 'expanded' : ''}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
        <polyline points="9 18 15 12 9 6"></polyline>
      </svg>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-left-panel': GnLeftPanel;
  }
}
