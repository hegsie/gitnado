/**
 * Operation timeline (roadmap 4.6, issue #797).
 *
 * Undo history, other reflogs, stashes and checkpoints in one newest-first
 * list, with the changes each entry made. Strictly read-only: recovering a
 * state stays with the undo history, stash and checkpoint views.
 */
import { html, css, nothing } from 'lit';
import { customElement, state } from 'lit/decorators.js';
import { sharedStyles, buttonStyles } from '../../styles/shared-styles.ts';
import type { CommitFileEntry, DiffFile, FileStatus } from '../../types/git.types.ts';
import {
  getTimelineFileDiff,
  getTimelinePreview,
  type TimelineEntry,
  type TimelinePreview,
  type TimelineSource,
} from '../../services/git/timeline.ts';
import {
  TIMELINE_SOURCES,
  TimelineFeed,
  type TimelineProblem,
} from '../../services/timeline.service.ts';
import { formatRelativeTime } from '../../utils/format.ts';
import { GnRepoScopedDialogBase } from './gn-repo-scoped-dialog-base.ts';
import './gn-modal.ts';

const SOURCE_LABELS: Record<TimelineSource, { one: string; many: string; about: string }> = {
  undo: { one: 'Undo', many: 'Undo history', about: 'Where HEAD moved in this worktree' },
  reflog: { one: 'Reflog', many: 'Other refs', about: 'Branches and other worktrees' },
  stash: { one: 'Stash', many: 'Stashes', about: 'Stashed changes' },
  checkpoint: { one: 'Checkpoint', many: 'Checkpoints', about: 'Working tree snapshots' },
};

const STATUS_MARK: Partial<Record<FileStatus, string>> = {
  new: 'A',
  modified: 'M',
  deleted: 'D',
  renamed: 'R',
  copied: 'C',
  typechange: 'T',
};

/** A preview, not the diff view: enough to recognise the change by. */
const MAX_DIFF_LINES = 2000;

type Loaded<T> = { state: 'loading' } | { state: 'error'; message: string } | { state: 'ready'; data: T };

@customElement('gn-timeline-dialog')
export class GnTimelineDialog extends GnRepoScopedDialogBase {
  static styles = [
    sharedStyles,
    buttonStyles,
    css`
      .content {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
        width: min(1080px, 88vw);
        height: min(680px, 64vh);
      }
      .filters {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: var(--spacing-md);
        font-size: var(--font-size-sm);
      }
      .filters label {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
        cursor: pointer;
      }
      .filters .reload-btn {
        margin-left: auto;
      }
      .problem {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-xs) var(--spacing-sm);
        border: 1px solid var(--color-warning);
        border-radius: var(--radius-sm);
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
      }
      .problem span {
        flex: 1;
        min-width: 0;
        overflow-wrap: anywhere;
      }
      .panes {
        flex: 1;
        min-height: 0;
        display: grid;
        grid-template-columns: minmax(260px, 2fr) 3fr;
        gap: var(--spacing-sm);
      }
      .pane {
        min-width: 0;
        min-height: 0;
        overflow: auto;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
      }
      ul {
        list-style: none;
        margin: 0;
        padding: 0;
      }
      .entry-btn {
        display: flex;
        flex-direction: column;
        gap: 2px;
        width: 100%;
        padding: var(--spacing-xs) var(--spacing-sm);
        border: none;
        border-bottom: 1px solid var(--color-border);
        background: none;
        color: inherit;
        text-align: left;
        cursor: pointer;
      }
      .entry-btn:hover,
      .file-btn:hover {
        background: var(--color-bg-hover);
      }
      .entry-btn[aria-current='true'],
      .file-btn[aria-expanded='true'] {
        background: var(--color-bg-selected);
      }
      .entry-title {
        font-size: var(--font-size-sm);
        color: var(--color-text-primary);
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
      }
      .meta {
        display: flex;
        flex-wrap: wrap;
        gap: 0 var(--spacing-sm);
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
      }
      .source {
        font-weight: var(--font-weight-medium);
        color: var(--color-text-secondary);
      }
      .mono {
        font-family: var(--font-family-mono);
      }
      .preview-head {
        padding: var(--spacing-sm);
        border-bottom: 1px solid var(--color-border);
      }
      .preview-head h3 {
        margin: 0 0 var(--spacing-xs);
        font-size: var(--font-size-sm);
        overflow-wrap: anywhere;
      }
      .file-btn {
        display: flex;
        gap: var(--spacing-sm);
        width: 100%;
        padding: 2px var(--spacing-sm);
        border: none;
        background: none;
        color: inherit;
        font-family: var(--font-family-mono);
        font-size: var(--font-size-xs);
        text-align: left;
        cursor: pointer;
      }
      .file-path {
        flex: 1;
        min-width: 0;
        overflow-wrap: anywhere;
      }
      .add {
        color: var(--color-success);
      }
      .del {
        color: var(--color-error);
      }
      pre {
        margin: 0;
        padding: var(--spacing-xs) 0;
        overflow-x: auto;
        border-block: 1px solid var(--color-border);
        font-size: var(--font-size-xs);
      }
      .line {
        display: block;
        width: max-content;
        min-width: 100%;
        box-sizing: border-box;
        padding: 0 var(--spacing-sm);
        white-space: pre;
      }
      .line.header {
        color: var(--color-text-muted);
      }
      .line.addition {
        background: var(--color-diff-add-bg, rgba(46, 160, 67, 0.15));
      }
      .line.deletion {
        background: var(--color-diff-del-bg, rgba(248, 81, 73, 0.15));
      }
      .message {
        padding: var(--spacing-md);
        text-align: center;
        font-size: var(--font-size-sm);
        color: var(--color-text-muted);
      }
      .message.error {
        color: var(--color-error);
      }
      .more {
        padding: var(--spacing-sm);
        text-align: center;
      }
    `,
  ];

  @state() private entries: TimelineEntry[] = [];
  @state() private problems: TimelineProblem[] = [];
  @state() private hasMore = false;
  @state() private loading = false;
  @state() private sources: readonly TimelineSource[] = TIMELINE_SOURCES;
  @state() private selected: TimelineEntry | null = null;
  @state() private preview: Loaded<TimelinePreview> | null = null;
  @state() private openFile: string | null = null;
  @state() private diff: Loaded<DiffFile | null> | null = null;

  private feed: TimelineFeed | null = null;

  /** Follows the active repository: there is nothing here to pin or lose. */
  public get pinnedRepositoryPathIfOpen(): string | null {
    return this.open ? this.repositoryPath : null;
  }

  public get operationInFlight(): boolean {
    return false;
  }

  close(): void {
    this.open = false;
    this.dispatchEvent(new CustomEvent('close', { bubbles: true, composed: true }));
  }

  override willUpdate(changed: Map<string, unknown>): void {
    super.willUpdate(changed);
    if (changed.has('open') && this.open) this.sources = TIMELINE_SOURCES;
    if (!changed.has('open') && !changed.has('repositoryPath')) return;
    // Before rendering, so that one repository's history is never drawn under
    // another one's name
    this.clear();
  }

  override updated(changed: Map<string, unknown>): void {
    super.updated(changed);
    if (this.open && (changed.has('open') || changed.has('repositoryPath'))) this.reload();
  }

  private clear(): void {
    this.nextLoadGeneration();
    this.feed?.dispose();
    this.feed = null;
    this.entries = [];
    this.problems = [];
    this.hasMore = false;
    this.loading = false;
    this.selected = null;
    this.preview = null;
    this.openFile = null;
    this.diff = null;
  }

  private reload(): void {
    this.clear();
    this.feed = new TimelineFeed(this.repositoryPath, this.sources);
    void this.loadMore();
  }

  private async loadMore(): Promise<void> {
    const feed = this.feed;
    if (!feed || this.loading) return;
    this.loading = true;
    const page = await feed.next();
    // Closed, filtered, reloaded or on another repository by now
    if (feed !== this.feed) return;
    this.loading = false;
    this.entries = [...this.entries, ...page];
    this.problems = feed.problems;
    this.hasMore = feed.hasMore;
  }

  private toggleSource(source: TimelineSource, on: boolean): void {
    this.sources = TIMELINE_SOURCES.filter((s) => (s === source ? on : this.sources.includes(s)));
    this.reload();
  }

  private async select(entry: TimelineEntry): Promise<void> {
    this.selected = entry;
    this.openFile = null;
    this.diff = null;
    this.preview = { state: 'loading' };
    const result = await getTimelinePreview(this.repositoryPath, entry);
    if (this.selected !== entry || this.preview?.state !== 'loading') return;
    this.preview =
      result.success && result.data
        ? { state: 'ready', data: result.data }
        : { state: 'error', message: result.error?.message ?? 'Could not read this entry' };
  }

  private async toggleFile(entry: TimelineEntry, path: string): Promise<void> {
    if (this.openFile === path) {
      this.openFile = null;
      this.diff = null;
      return;
    }
    this.openFile = path;
    const loading: Loaded<DiffFile | null> = { state: 'loading' };
    this.diff = loading;
    const result = await getTimelineFileDiff(this.repositoryPath, entry, path, MAX_DIFF_LINES);
    if (this.diff !== loading) return;
    this.diff = result.success
      ? { state: 'ready', data: result.data ?? null }
      : { state: 'error', message: result.error?.message ?? 'Could not read this diff' };
  }

  private renderMeta(entry: TimelineEntry) {
    const when = entry.timestamp;
    return html`
      <span class="meta">
        <span class="source">${SOURCE_LABELS[entry.source].one}</span>
        ${when === null
          ? html`<span>time unknown</span>`
          : html`<time
              datetime=${new Date(when * 1000).toISOString()}
              title=${new Date(when * 1000).toLocaleString()}
            >${formatRelativeTime(when)}</time>`}
        ${entry.refName ? html`<span class="mono ref">${entry.refName}</span>` : nothing}
        ${entry.worktree ? html`<span class="worktree">in ${entry.worktree}</span>` : nothing}
        ${entry.sessionId
          ? html`<span class="session">agent <span class="mono">${entry.sessionId}</span></span>`
          : nothing}
      </span>
    `;
  }

  private renderList() {
    if (this.entries.length === 0) {
      if (this.loading) return html`<div class="message">Loading history…</div>`;
      if (this.sources.length === 0) {
        return html`<div class="message empty">Choose at least one kind of entry to show.</div>`;
      }
      return html`<div class="message empty">
        ${this.problems.some((p) => p.failed)
          ? 'No history could be shown.'
          : 'Nothing has been recorded in this repository yet.'}
      </div>`;
    }
    return html`
      <ul>
        ${this.entries.map(
          (entry) => html`
            <li>
              <button
                class="entry-btn"
                data-id=${entry.id}
                aria-current=${this.selected === entry ? 'true' : 'false'}
                @click=${() => void this.select(entry)}
              >
                <span class="entry-title" title=${entry.title}>${entry.title}</span>
                ${this.renderMeta(entry)}
              </button>
            </li>
          `,
        )}
      </ul>
      ${this.hasMore
        ? html`<div class="more">
            <button
              class="btn btn-secondary more-btn"
              ?disabled=${this.loading}
              @click=${() => void this.loadMore()}
            >${this.loading ? 'Loading…' : 'Load older entries'}</button>
          </div>`
        : nothing}
    `;
  }

  private renderDiff() {
    const diff = this.diff;
    if (!diff || diff.state === 'loading') return html`<div class="message">Loading diff…</div>`;
    if (diff.state === 'error') return html`<div class="message error" role="alert">${diff.message}</div>`;
    const file = diff.data;
    if (!file) return html`<div class="message">This file has no changes to show.</div>`;
    if (file.isBinary) return html`<div class="message">Binary file: no text diff available.</div>`;
    if (file.hunks.length === 0) {
      return html`<div class="message">Only the file's name or mode changed.</div>`;
    }
    return html`
      <pre tabindex="0" aria-label="Changes to ${file.path}">${file.hunks.map(
        (hunk) => html`<span class="line header">${hunk.header.trimEnd()}</span>${hunk.lines
            .filter((l) => ['context', 'addition', 'deletion'].includes(l.origin))
            .map(
              (l) => html`<span class="line ${l.origin}">${l.origin === 'addition' ? '+' : l.origin === 'deletion' ? '-' : ' '}${l.content.replace(/\r?\n$/, '')}</span>`,
            )}`,
      )}</pre>
      ${file.truncated
        ? html`<div class="message">Only the first ${MAX_DIFF_LINES} lines are shown.</div>`
        : nothing}
    `;
  }

  private renderFile(entry: TimelineEntry, file: CommitFileEntry) {
    const open = this.openFile === file.path;
    return html`
      <li>
        <button
          class="file-btn"
          aria-expanded=${open ? 'true' : 'false'}
          @click=${() => void this.toggleFile(entry, file.path)}
        >
          <span title=${file.status}>${STATUS_MARK[file.status] ?? '?'}</span>
          <span class="file-path">${file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}</span>
          <span class="add">+${file.additions}</span>
          <span class="del">-${file.deletions}</span>
        </button>
        ${open ? this.renderDiff() : nothing}
      </li>
    `;
  }

  private renderPreviewBody(entry: TimelineEntry) {
    const preview = this.preview;
    if (!preview || preview.state === 'loading') {
      return html`<div class="message">Loading changes…</div>`;
    }
    if (preview.state === 'error') {
      return html`<div class="message error" role="alert">
        ${preview.message}
        <div><button class="btn btn-secondary" @click=${() => void this.select(entry)}>Retry</button></div>
      </div>`;
    }
    const { files, totalFiles, unavailable } = preview.data;
    if (unavailable) return html`<div class="message unavailable">${unavailable}</div>`;
    if (files.length === 0) {
      return html`<div class="message">No files differ from the state before this entry.</div>`;
    }
    return html`
      <ul>${files.map((file) => this.renderFile(entry, file))}</ul>
      ${totalFiles > files.length
        ? html`<div class="message">Showing ${files.length} of ${totalFiles} files.</div>`
        : nothing}
    `;
  }

  private renderPreview() {
    const entry = this.selected;
    if (!entry) {
      return html`<div class="message">Select an entry to see what it changed.</div>`;
    }
    const short = (oid: string) => oid.slice(0, 7);
    return html`
      <div class="preview-head">
        <h3>${entry.title}</h3>
        ${this.renderMeta(entry)}
        <span class="meta">
          <span class="mono">${entry.baseOid ? `${short(entry.baseOid)} → ` : ''}${short(entry.oid)}</span>
          ${entry.author ? html`<span>${entry.author}</span>` : nothing}
        </span>
      </div>
      ${this.renderPreviewBody(entry)}
    `;
  }

  render() {
    return html`
      <gn-modal .open=${this.open} modalTitle="Operation Timeline" @close=${() => this.close()}>
        <div class="content">
          <div class="filters" role="group" aria-label="Kinds of entries">
            ${TIMELINE_SOURCES.map(
              (source) => html`
                <label title=${SOURCE_LABELS[source].about}>
                  <input
                    type="checkbox"
                    data-source=${source}
                    .checked=${this.sources.includes(source)}
                    @change=${(e: Event) =>
                      this.toggleSource(source, (e.target as HTMLInputElement).checked)}
                  />
                  ${SOURCE_LABELS[source].many}
                </label>
              `,
            )}
            <button class="btn btn-secondary reload-btn" @click=${() => this.reload()}>Reload</button>
          </div>
          ${this.problems.map(
            (p) => html`
              <div class="problem" role="status" data-source=${p.source}>
                <span>
                  ${p.failed
                    ? `${SOURCE_LABELS[p.source].many} could not be loaded: ${p.message}`
                    : `${SOURCE_LABELS[p.source].many} may be incomplete. ${p.message}`}
                </span>
                <button class="btn btn-secondary retry-btn" @click=${() => this.reload()}>Retry</button>
              </div>
            `,
          )}
          <div class="panes">
            <div class="pane list" aria-busy=${this.loading ? 'true' : 'false'}>${this.renderList()}</div>
            <section class="pane preview" aria-label="Changes made by the selected entry" aria-live="polite">
              ${this.renderPreview()}
            </section>
          </div>
        </div>
      </gn-modal>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-timeline-dialog': GnTimelineDialog;
  }
}
