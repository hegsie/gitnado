import { LitElement, html, css, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { sharedStyles } from '../../styles/shared-styles.ts';
import { codeStyles } from '../../styles/code-styles.ts';
import { addBlameIgnoredRevision, getFileBlame, getFileBlameIgnoringRevisions } from '../../services/git.service.ts';
import type { LineHistoryTarget } from '../../services/git.service.ts';
import { showToast } from '../../services/notification.service.ts';
import { formatRelativeTime } from '../../utils/format.ts';
import { CodeRenderMixin } from '../../mixins/code-render-mixin.ts';
import type { BlameLine } from '../../types/git.types.ts';
import '../dialogs/gn-line-history-dialog.ts';

// Group of consecutive lines from the same commit
interface BlameGroup {
  commitOid: string;
  commitShortId: string;
  authorName: string;
  authorEmail: string;
  summary: string;
  timestamp: number;
  isBoundary: boolean;
  isUncommitted: boolean;
  origPath: string | null;
  lines: BlameLine[];
}

interface BlameHistoryEntry {
  commitOid: string | null;
  filePath: string;
}

interface BlameContextMenuState {
  visible: boolean;
  x: number;
  y: number;
  group: BlameGroup | null;
  line: BlameLine | null;
}

// Generate consistent color for author
function getAuthorColor(name: string): string {
  let hash = 0;
  for (let i = 0; i < name.length; i++) {
    hash = name.charCodeAt(i) + ((hash << 5) - hash);
  }
  const hue = Math.abs(hash % 360);
  return `hsl(${hue}, 50%, 55%)`;
}

@customElement('gn-blame-view')
export class GnBlameView extends CodeRenderMixin(LitElement) {
  static styles = [
    sharedStyles,
    codeStyles,
    css`
      :host {
        display: flex;
        flex-direction: column;
        height: 100%;
        overflow: hidden;
        font-family: var(--font-family-mono);
        font-size: var(--font-size-xs);
      }

      .header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        padding: var(--spacing-sm) var(--spacing-md);
        background: var(--color-bg-tertiary);
        border-bottom: 1px solid var(--color-border);
        flex-shrink: 0;
        gap: var(--spacing-md);
      }

      .file-info {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        flex: 1;
        min-width: 0;
      }

      .file-icon {
        width: 16px;
        height: 16px;
        color: var(--color-text-muted);
        flex-shrink: 0;
      }

      .file-path {
        font-weight: var(--font-weight-medium);
        color: var(--color-text-primary);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }

      .ignore-revisions-toggle {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        white-space: nowrap;
      }

      .commit-badge {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        padding: 2px 8px;
        background: var(--color-bg-secondary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        font-size: 11px;
        color: var(--color-text-secondary);
        flex-shrink: 0;
      }

      .commit-badge code {
        color: var(--color-primary);
        font-weight: var(--font-weight-medium);
      }

      .blame-nav-btn {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        padding: 2px 6px;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        background: var(--color-bg-secondary);
        color: var(--color-text-secondary);
        font-size: 11px;
        cursor: pointer;
        transition: all var(--transition-fast);
        flex-shrink: 0;
      }

      .blame-nav-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .group-info.uncommitted {
        cursor: default;
      }

      .blame-prior-btn {
        margin-left: auto;
        padding: 0 4px;
        height: 16px;
        line-height: 14px;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-xs, 3px);
        background: var(--color-bg-tertiary);
        color: var(--color-text-secondary);
        font-family: var(--font-family-mono);
        font-size: 10px;
        cursor: pointer;
        flex-shrink: 0;
      }

      .blame-prior-btn:hover {
        background: var(--color-primary);
        border-color: var(--color-primary);
        color: var(--color-text-inverse);
      }

      .close-btn {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 28px;
        height: 28px;
        border: none;
        background: transparent;
        color: var(--color-text-secondary);
        cursor: pointer;
        border-radius: var(--radius-sm);
        transition: all var(--transition-fast);
        flex-shrink: 0;
      }

      .close-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .close-btn svg {
        width: 16px;
        height: 16px;
      }

      .blame-content {
        flex: 1;
        overflow: auto;
      }

      .blame-table {
        width: 100%;
        min-width: max-content;
      }

      /* Group container - holds commit info and lines together */
      .blame-group {
        display: flex;
        border-bottom: 1px solid var(--color-border);
      }

      .blame-group:last-child {
        border-bottom: none;
      }

      /* Left side: commit info panel */
      .group-info {
        display: flex;
        width: 240px;
        min-width: 240px;
        flex-shrink: 0;
        cursor: pointer;
        background: var(--color-bg-secondary);
        border-right: 1px solid var(--color-border);
        transition: background-color 0.1s ease;
      }

      .group-info:hover {
        background: var(--color-bg-hover);
      }

      .author-indicator {
        width: 3px;
        flex-shrink: 0;
      }

      .commit-details {
        display: flex;
        flex-direction: column;
        padding: var(--spacing-xs) var(--spacing-sm);
        gap: 2px;
        min-width: 0;
      }

      .commit-top-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
      }

      .commit-hash {
        font-size: 11px;
        color: var(--color-primary);
        font-weight: var(--font-weight-medium);
        flex-shrink: 0;
      }

      .commit-message {
        font-size: 11px;
        color: var(--color-text-primary);
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
      }

      .commit-bottom-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        font-size: 10px;
        color: var(--color-text-muted);
      }

      .author-name {
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
        max-width: 100px;
      }

      .commit-date {
        white-space: nowrap;
        flex-shrink: 0;
      }

      /* Right side: lines container */
      .group-lines {
        display: flex;
        flex-direction: column;
        flex: 1;
        min-width: 0;
      }

      .blame-line {
        display: flex;
        height: 20px;
        line-height: 20px;
      }

      .blame-line:hover {
        background: var(--color-bg-hover);
      }

      .line-number {
        width: 50px;
        min-width: 50px;
        padding: 0 var(--spacing-xs);
        flex-shrink: 0;
      }

      .line-content {
        flex: 1;
        padding: 0 var(--spacing-sm);
        white-space: pre;
        overflow-x: visible;
        color: var(--color-text-primary);
      }

      .loading {
        display: flex;
        align-items: center;
        justify-content: center;
        height: 100%;
        color: var(--color-text-muted);
        gap: var(--spacing-sm);
      }

      .loading-spinner {
        width: 20px;
        height: 20px;
        border: 2px solid var(--color-border);
        border-top-color: var(--color-primary);
        border-radius: 50%;
        animation: spin 1s linear infinite;
      }

      @keyframes spin {
        to { transform: rotate(360deg); }
      }

      .error {
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        height: 100%;
        color: var(--color-error);
        padding: var(--spacing-lg);
        text-align: center;
        gap: var(--spacing-sm);
      }

      .error-icon {
        width: 48px;
        height: 48px;
        opacity: 0.5;
      }

      .empty {
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        height: 100%;
        color: var(--color-text-muted);
        padding: var(--spacing-lg);
        text-align: center;
      }

      .stats-bar {
        display: flex;
        align-items: center;
        gap: var(--spacing-md);
        padding: var(--spacing-xs) var(--spacing-md);
        background: var(--color-bg-secondary);
        border-bottom: 1px solid var(--color-border);
        font-size: 11px;
        color: var(--color-text-muted);
      }

      .stat {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
      }

      .stat-value {
        color: var(--color-text-primary);
        font-weight: var(--font-weight-medium);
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
        font-family: var(--font-family-base);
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
  @property({ type: String }) commitOid: string | null = null;

  @state() private activeFilePath = '';
  @state() private activeCommitOid: string | null = null;
  @state() private lines: BlameLine[] = [];
  @state() private groups: BlameGroup[] = [];
  @state() private isLoading = false;
  @state() private error: string | null = null;
  @state() private contextMenu: BlameContextMenuState = { visible: false, x: 0, y: 0, group: null, line: null };
  @state() private blameHistory: BlameHistoryEntry[] = [];
  @state() private lineHistoryTarget: LineHistoryTarget | null = null;
  @state() private ignoreRevisions = false;

  private handleDocumentClick = (): void => {
    if (this.contextMenu.visible) {
      this.contextMenu = { ...this.contextMenu, visible: false };
    }
  };

  connectedCallback(): void {
    super.connectedCallback();
    document.addEventListener('click', this.handleDocumentClick);
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    document.removeEventListener('click', this.handleDocumentClick);
  }
  private authorColors: Map<string, string> = new Map();
  private uniqueAuthors: Set<string> = new Set();
  private uniqueCommits: Set<string> = new Set();
  private loadSeq = 0;

  willUpdate(changedProps: Map<string, unknown>): void {
    if (
      changedProps.has('filePath') ||
      changedProps.has('repositoryPath') ||
      changedProps.has('commitOid')
    ) {
      this.lineHistoryTarget = null;
      if (changedProps.has('filePath') || changedProps.has('repositoryPath')) {
        this.blameHistory = [];
      }
      this.activeFilePath = this.filePath;
      this.activeCommitOid = this.commitOid;
    }
  }

  updated(changedProps: Map<string, unknown>): void {
    if (
      changedProps.has('filePath') ||
      changedProps.has('repositoryPath') ||
      changedProps.has('commitOid')
    ) {
      this.loadBlame();
    }
  }

  private async loadBlame(): Promise<void> {
    const seq = ++this.loadSeq;
    this.contextMenu = { ...this.contextMenu, visible: false };

    if (!this.repositoryPath || !this.activeFilePath) {
      this.lines = [];
      this.processLinesIntoGroups();
      this.error = null;
      this.isLoading = false;
      return;
    }

    const repoPath = this.repositoryPath;
    const filePath = this.activeFilePath;
    const commitOid = this.activeCommitOid ?? undefined;
    const ignoreRevisions = this.ignoreRevisions;

    this.isLoading = true;
    this.error = null;

    try {
      // Initialize Shiki highlighter and detect language
      await this.initCodeLanguage(filePath);
      if (seq !== this.loadSeq) return;

      const result = ignoreRevisions
        ? await getFileBlameIgnoringRevisions(repoPath, filePath, commitOid)
        : await getFileBlame(repoPath, filePath, commitOid);
      if (seq !== this.loadSeq) return;

      if (result.success && result.data) {
        if (result.data.path && result.data.path !== this.activeFilePath) {
          this.activeFilePath = result.data.path;
        }
        this.lines = result.data.lines;
        this.processLinesIntoGroups();
      } else {
        this.lines = [];
        this.processLinesIntoGroups();
        this.error = result.error?.message ?? 'Failed to load blame';
      }
    } catch (e) {
      if (seq !== this.loadSeq) return;
      this.lines = [];
      this.processLinesIntoGroups();
      this.error = e instanceof Error ? e.message : 'Failed to load blame';
    } finally {
      if (seq === this.loadSeq) {
        this.isLoading = false;
      }
    }
  }

  private processLinesIntoGroups(): void {
    this.authorColors.clear();
    this.uniqueAuthors.clear();
    this.uniqueCommits.clear();
    this.groups = [];

    if (this.lines.length === 0) return;

    let currentGroup: BlameGroup | null = null;

    for (const line of this.lines) {
      this.uniqueAuthors.add(line.authorName);
      this.uniqueCommits.add(line.commitOid);
      if (!this.authorColors.has(line.authorName)) {
        this.authorColors.set(line.authorName, getAuthorColor(line.authorName));
      }

      // Start a new group if commit changed
      if (!currentGroup || currentGroup.commitOid !== line.commitOid) {
        const isUncommitted = /^0+$/.test(line.commitOid);
        currentGroup = {
          commitOid: line.commitOid,
          commitShortId: line.commitShortId,
          authorName: line.authorName,
          authorEmail: line.authorEmail,
          summary: line.summary,
          timestamp: line.timestamp,
          isBoundary: Boolean(line.isBoundary),
          isUncommitted,
          origPath: line.origPath ?? null,
          lines: [],
        };
        this.groups.push(currentGroup);
      }

      currentGroup.lines.push(line);
    }
  }

  private handleClose(): void {
    this.dispatchEvent(new CustomEvent('close'));
  }

  private handleCommitClick(group: BlameGroup): void {
    if (group.isUncommitted) return;
    this.dispatchEvent(
      new CustomEvent('commit-click', {
        detail: { oid: group.commitOid },
        bubbles: true,
        composed: true,
      })
    );
  }

  private handleBlamePriorCommit(group: BlameGroup, e?: Event): void {
    e?.stopPropagation();
    if (group.isUncommitted || group.isBoundary) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    this.blameHistory = [
      ...this.blameHistory,
      { commitOid: this.activeCommitOid, filePath: this.activeFilePath },
    ];
    if (group.origPath && group.origPath !== this.activeFilePath) {
      this.activeFilePath = group.origPath;
    }
    this.activeCommitOid = `${group.commitOid}~1`;
    void this.loadBlame();
  }

  private handleBlameBack(): void {
    if (this.blameHistory.length === 0) return;
    const nextHistory = [...this.blameHistory];
    const prev = nextHistory.pop()!;
    this.blameHistory = nextHistory;
    this.activeFilePath = prev.filePath;
    this.activeCommitOid = prev.commitOid;
    void this.loadBlame();
  }

  private handleBlameResetToLatest(): void {
    const rootFilePath = this.blameHistory[0]?.filePath ?? this.filePath;
    this.blameHistory = [];
    this.activeFilePath = rootFilePath;
    this.activeCommitOid = null;
    void this.loadBlame();
  }

  private formatCommitBadge(commitSpec: string): string {
    const tildeIdx = commitSpec.indexOf('~');
    if (tildeIdx > 0) {
      return `${commitSpec.substring(0, Math.min(7, tildeIdx))}${commitSpec.substring(tildeIdx)}`;
    }
    return commitSpec.substring(0, 7);
  }

  // Context menu handlers
  private handleContextMenu(e: MouseEvent, group: BlameGroup, line: BlameLine): void {
    e.preventDefault();
    e.stopPropagation();
    const x = Math.min(e.clientX, Math.max(0, window.innerWidth - 200));
    const y = Math.min(e.clientY, Math.max(0, window.innerHeight - 160));
    this.contextMenu = { visible: true, x, y, group, line };
  }

  private handleLineHistory(): void {
    const line = this.contextMenu.line;
    if (!line || !this.repositoryPath || !this.activeFilePath) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    this.lineHistoryTarget = {
      path: this.repositoryPath,
      filePath: this.activeFilePath,
      revision: this.activeCommitOid,
      source: this.activeCommitOid ? 'commit' : 'worktree',
      startLine: line.lineNumber,
      endLine: line.lineNumber,
    };
  }

  private handleContextShowCommit(): void {
    const group = this.contextMenu.group;
    if (!group || group.isUncommitted) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    this.handleCommitClick(group);
  }

  private handleContextBlamePrior(): void {
    const group = this.contextMenu.group;
    if (!group || group.isUncommitted || group.isBoundary) return;
    this.handleBlamePriorCommit(group);
  }

  private handleIgnoreRevisionsChange(e: Event): void {
    this.ignoreRevisions = (e.target as HTMLInputElement).checked;
    void this.loadBlame();
  }

  private async handleContextIgnoreCommit(): Promise<void> {
    const group = this.contextMenu.group;
    if (!group || group.isUncommitted) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    const repoPath = this.repositoryPath;
    const result = await addBlameIgnoredRevision(repoPath, group.commitOid);
    if (repoPath !== this.repositoryPath) return;
    if (!result.success) {
      showToast(result.error!.message, 'error');
      return;
    }
    showToast(result.data ? 'Added commit to ignored revisions' : 'Commit is already ignored', 'success');
    this.ignoreRevisions = true;
    void this.loadBlame();
  }

  private renderIgnoreRevisionsToggle() {
    return html`
      <label class="ignore-revisions-toggle" title="Ignore revisions listed in Git configuration and .git-blame-ignore-revs">
        <input type="checkbox" .checked=${this.ignoreRevisions} @change=${this.handleIgnoreRevisionsChange}>
        Ignore revisions
      </label>
    `;
  }

  private async handleContextCopyHash(): Promise<void> {
    const group = this.contextMenu.group;
    if (!group || group.isUncommitted) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    try {
      await navigator.clipboard.writeText(group.commitOid);
      showToast(
        `Copied SHA ${group.commitShortId || group.commitOid.substring(0, 7)} to clipboard`,
        'success'
      );
    } catch (err) {
      console.error('Failed to copy hash:', err);
      showToast('Failed to copy hash to clipboard', 'error');
    }
  }

  private async handleContextCopyLine(): Promise<void> {
    const line = this.contextMenu.line;
    if (!line) return;
    this.contextMenu = { ...this.contextMenu, visible: false };
    try {
      await navigator.clipboard.writeText(line.content);
      showToast('Copied line to clipboard', 'success');
    } catch (err) {
      console.error('Failed to copy line:', err);
      showToast('Failed to copy line to clipboard', 'error');
    }
  }

  private getFileName(): string {
    return this.activeFilePath.split('/').pop() || this.activeFilePath;
  }

  render() {
    if (this.isLoading) {
      return html`
        <div class="header">
          <div class="file-info">
            <svg class="file-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path>
              <polyline points="14 2 14 8 20 8"></polyline>
            </svg>
            <span class="file-path" title="${this.activeFilePath}">${this.getFileName()}</span>
          </div>
          <button class="close-btn" @click=${this.handleClose} title="Close">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <line x1="18" y1="6" x2="6" y2="18"></line>
              <line x1="6" y1="6" x2="18" y2="18"></line>
            </svg>
          </button>
        </div>
        <div class="loading">
          <div class="loading-spinner"></div>
          <span>Loading blame...</span>
        </div>
      `;
    }

    if (this.error) {
      return html`
        <div class="header">
          <div class="file-info">
            <svg class="file-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path>
              <polyline points="14 2 14 8 20 8"></polyline>
            </svg>
            <span class="file-path" title="${this.activeFilePath}">${this.getFileName()}</span>
          </div>
          ${this.blameHistory.length > 0 ? html`
            <button
              class="blame-nav-btn blame-back-btn"
              @click=${this.handleBlameBack}
              title="Back to previous blame revision"
            >
              ← Back
            </button>
          ` : nothing}
          ${this.renderIgnoreRevisionsToggle()}
          <button class="close-btn" @click=${this.handleClose} title="Close">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <line x1="18" y1="6" x2="6" y2="18"></line>
              <line x1="6" y1="6" x2="18" y2="18"></line>
            </svg>
          </button>
        </div>
        <div class="error">
          <svg class="error-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <circle cx="12" cy="12" r="10"></circle>
            <line x1="12" y1="8" x2="12" y2="12"></line>
            <line x1="12" y1="16" x2="12.01" y2="16"></line>
          </svg>
          <span>${this.error}</span>
        </div>
      `;
    }

    if (!this.activeFilePath) {
      return html`<div class="empty">Select a file to view blame</div>`;
    }

    return html`
      <div class="header">
        <div class="file-info">
          <svg class="file-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path>
            <polyline points="14 2 14 8 20 8"></polyline>
          </svg>
          <span class="file-path" title="${this.activeFilePath}">${this.getFileName()}</span>
        </div>
        ${this.blameHistory.length > 0 ? html`
          <button
            class="blame-nav-btn blame-back-btn"
            @click=${this.handleBlameBack}
            title="Back to previous blame revision"
          >
            ← Back
          </button>
        ` : nothing}
        ${this.activeCommitOid ? html`
          <div class="commit-badge">
            <span>at</span>
            <code>${this.formatCommitBadge(this.activeCommitOid)}</code>
          </div>
          <button
            class="blame-nav-btn blame-reset-btn"
            @click=${this.handleBlameResetToLatest}
            title="Return to latest working copy blame"
          >
            Latest
          </button>
        ` : nothing}
        ${this.renderIgnoreRevisionsToggle()}
        <button class="close-btn" @click=${this.handleClose} title="Close blame view (Esc)">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <line x1="18" y1="6" x2="6" y2="18"></line>
            <line x1="6" y1="6" x2="18" y2="18"></line>
          </svg>
        </button>
      </div>

      <div class="stats-bar">
        <div class="stat">
          <span>Lines:</span>
          <span class="stat-value">${this.lines.length}</span>
        </div>
        <div class="stat">
          <span>Authors:</span>
          <span class="stat-value">${this.uniqueAuthors.size}</span>
        </div>
        <div class="stat">
          <span>Commits:</span>
          <span class="stat-value">${this.uniqueCommits.size}</span>
        </div>
      </div>

      <div class="blame-content">
        <div class="blame-table">
          ${this.groups.map((group) => {
            const authorColor = this.authorColors.get(group.authorName) || '#888';
            const groupTooltip = group.isUncommitted
              ? 'Uncommitted working tree changes'
              : `${group.summary}\n\n${group.authorName}\n${new Date(group.timestamp * 1000).toLocaleString()}`;

            return html`
              <div class="blame-group">
                <div
                  class="group-info ${group.isUncommitted ? 'uncommitted' : ''}"
                  @click=${() => this.handleCommitClick(group)}
                  title="${groupTooltip}"
                >
                  <div
                    class="author-indicator"
                    style="background: ${authorColor}"
                  ></div>
                  <div class="commit-details">
                    <div class="commit-top-row">
                      <span class="commit-hash">${group.isUncommitted ? 'Working Tree' : group.commitShortId}</span>
                      <span class="commit-message">${group.summary}</span>
                      ${!group.isUncommitted && !group.isBoundary ? html`
                        <button
                          class="blame-prior-btn"
                          title="Blame prior commit (${group.commitShortId}~1)"
                          @click=${(e: Event) => this.handleBlamePriorCommit(group, e)}
                        >
                          ^
                        </button>
                      ` : nothing}
                    </div>
                    <div class="commit-bottom-row">
                      <span class="author-name" style="color: ${authorColor}">${group.authorName}</span>
                      <span>•</span>
                      <!-- Seconds, not milliseconds: formatRelativeTime does the
                           *1000 itself. Converting here too made every diff
                           hugely negative, so "seconds < 60" always won and
                           every blame group read "just now" — contradicting the
                           tooltip above, which formats the same value correctly. -->
                      <span class="commit-date">${group.isUncommitted || group.timestamp === 0 ? 'Uncommitted' : formatRelativeTime(group.timestamp)}</span>
                    </div>
                  </div>
                </div>
                <div class="group-lines">
                  ${group.lines.map(
                    (line) => html`
                      <div
                        class="blame-line"
                        @contextmenu=${(e: MouseEvent) => this.handleContextMenu(e, group, line)}
                      >
                        <div class="line-number code-line-no">${line.lineNumber}</div>
                        <div class="line-content">${this.renderHighlightedContent(line.content)}</div>
                      </div>
                    `
                  )}
                </div>
              </div>
            `;
          })}
        </div>
      </div>
      ${this.renderContextMenu()}
      <gn-line-history-dialog .target=${this.lineHistoryTarget}
        @close=${() => { this.lineHistoryTarget = null; }}></gn-line-history-dialog>
    `;
  }

  private renderContextMenu() {
    if (!this.contextMenu.visible) return nothing;

    const { x, y, group } = this.contextMenu;
    const isUncommitted = group?.isUncommitted ?? false;
    const canBlamePrior = Boolean(group && !group.isUncommitted && !group.isBoundary);

    return html`
      <div class="context-menu" style="left: ${x}px; top: ${y}px">
        <button class="context-menu-item" @click=${this.handleLineHistory}>Show line history</button>
        ${!isUncommitted ? html`
          <button class="context-menu-item" @click=${this.handleContextShowCommit}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <circle cx="12" cy="12" r="3"></circle>
              <line x1="12" y1="3" x2="12" y2="9"></line>
              <line x1="12" y1="15" x2="12" y2="21"></line>
            </svg>
            Show commit details
          </button>
          ${canBlamePrior ? html`
            <button class="context-menu-item blame-prior-menu-item" @click=${this.handleContextBlamePrior}>
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <polyline points="15 18 9 12 15 6"></polyline>
              </svg>
              Blame prior commit
            </button>
          ` : nothing}
          <button class="context-menu-item blame-ignore-menu-item" @click=${this.handleContextIgnoreCommit}>
            Add commit to ignored revisions
          </button>
          <button class="context-menu-item" @click=${this.handleContextCopyHash}>
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect>
              <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path>
            </svg>
            Copy commit hash
          </button>
          <div class="context-menu-divider"></div>
        ` : nothing}
        <button class="context-menu-item" @click=${this.handleContextCopyLine}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect>
            <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path>
          </svg>
          Copy line
        </button>
      </div>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-blame-view': GnBlameView;
  }
}
