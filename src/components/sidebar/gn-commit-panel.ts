import { LitElement, html, css, nothing, type PropertyValues } from 'lit';
import { customElement, property, state, query } from 'lit/decorators.js';
import { sharedStyles } from '../../styles/shared-styles.ts';
import * as gitService from '../../services/git.service.ts';
import * as aiService from '../../services/ai.service.ts';
import { showToast } from '../../services/notification.service.ts';
import { showPrompt } from '../../services/dialog.service.ts';
import { repositoryStore, settingsStore } from '../../stores/index.ts';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { safeUnlisten } from '../../services/tauri-api.ts';
import type { CommitTemplate, ConventionalType, CommitMessageRules } from '../../services/git.service.ts';
import type { Commit } from '../../types/git.types.ts';
import { RefLockController, tryAcquireRefOpOrWarn, releaseRefOp } from '../../utils/ref-lock.ts';
import {
  adoptTrailers,
  applyTrailers,
  coAuthoredByTrailer,
  formatTrailer,
  parseCoAuthorInput,
  sameCoAuthor,
  signedOffByTrailer,
  type CoAuthor,
  type Trailer,
} from '../../utils/commit-trailers.ts';
import './gn-ai-staging-modal.ts';
import type { AiStagingMode } from './gn-ai-staging-modal.ts';

/** Fallback when get_conventional_types has not loaded (or failed). */
const DEFAULT_CONVENTIONAL_TYPES = [
  'feat', 'fix', 'docs', 'style', 'refactor', 'test', 'chore', 'perf', 'ci', 'build', 'revert',
];

/**
 * Commit panel component
 * Allows users to write commit messages and create commits
 */
@customElement('gn-commit-panel')
export class GnCommitPanel extends LitElement {
  static styles = [
    sharedStyles,
    css`
      :host {
        display: flex;
        flex-direction: column;
        padding: var(--spacing-sm) var(--spacing-md);
        gap: var(--spacing-sm);
        background: var(--color-bg-secondary);
      }

      .header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
      }

      .staged-count {
        font-weight: var(--font-weight-medium);
      }

      .staged-count.has-staged {
        color: var(--color-success);
      }

      .template-row {
        display: flex;
        gap: var(--spacing-xs);
        align-items: center;
      }

      .template-select {
        flex: 1;
        padding: var(--spacing-xs);
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-primary);
        font-size: var(--font-size-xs);
        cursor: pointer;
      }

      .template-select:focus-visible {
        outline: 2px solid var(--color-primary);
        outline-offset: -1px;
        border-color: var(--color-primary);
      }

      .icon-btn {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 24px;
        height: 24px;
        padding: 0;
        background: transparent;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-secondary);
        cursor: pointer;
        transition: background-color var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
      }

      .icon-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .icon-btn svg {
        width: 14px;
        height: 14px;
      }

      .conventional-row {
        display: flex;
        gap: var(--spacing-xs);
        align-items: center;
      }

      .type-select {
        width: 100px;
        padding: var(--spacing-xs);
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-primary);
        font-size: var(--font-size-xs);
        cursor: pointer;
      }

      .type-select:focus {
        outline: none;
        border-color: var(--color-primary);
      }

      .scope-input {
        flex: 1;
        padding: var(--spacing-xs);
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-primary);
        font-size: var(--font-size-xs);
      }

      .scope-input:focus {
        outline: none;
        border-color: var(--color-primary);
      }

      .scope-input::placeholder {
        color: var(--color-text-muted);
      }

      .message-container {
        display: flex;
        flex-direction: column;
        gap: 2px;
      }

      .summary-input {
        width: 100%;
        padding: 7px 10px;
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-md);
        color: var(--color-text-primary);
        font-size: var(--font-size-sm);
        font-family: inherit;
        resize: none;
        transition: border-color var(--transition-fast), box-shadow var(--transition-fast);
      }

      .summary-input:focus {
        outline: none;
        border-color: var(--color-primary);
        box-shadow: 0 0 0 2px var(--color-primary-bg);
      }

      .summary-input::placeholder {
        color: var(--color-text-muted);
      }

      .summary-input.over-limit {
        border-color: var(--color-warning);
      }

      .description-input {
        width: 100%;
        min-height: 56px;
        padding: 7px 10px;
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-md);
        color: var(--color-text-primary);
        font-size: var(--font-size-sm);
        font-family: inherit;
        resize: vertical;
        transition: border-color var(--transition-fast), box-shadow var(--transition-fast);
      }

      .description-input:focus {
        outline: none;
        border-color: var(--color-primary);
        box-shadow: 0 0 0 2px var(--color-primary-bg);
      }

      .description-input::placeholder {
        color: var(--color-text-muted);
      }

      .summary-meta {
        display: flex;
        align-items: center;
        justify-content: space-between;
      }

      .char-count {
        font-size: var(--font-size-xs);
        color: var(--color-text-muted);
      }

      .char-count.over-limit {
        color: var(--color-warning);
      }

      .options-row {
        display: flex;
        gap: var(--spacing-sm);
        align-items: center;
        flex-wrap: wrap;
      }

      .actions {
        display: flex;
        gap: var(--spacing-xs);
      }

      .commit-btn {
        flex: 1;
        display: flex;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-xs);
        height: 34px;
        padding: 0 var(--spacing-md);
        background: var(--color-primary);
        color: var(--color-text-inverse);
        border-radius: var(--radius-md);
        font-size: var(--font-size-sm);
        font-weight: var(--font-weight-semibold);
        transition: background var(--transition-fast);
      }

      .commit-btn:hover:not(:disabled) {
        background: var(--color-primary-hover);
      }

      .commit-btn:disabled {
        opacity: 0.5;
        cursor: not-allowed;
      }

      .commit-btn svg {
        width: 16px;
        height: 16px;
      }

      .amend-toggle {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
        cursor: pointer;
        user-select: none;
      }

      .amend-toggle input {
        margin: 0;
      }

      .conventional-toggle {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
        cursor: pointer;
        user-select: none;
      }

      .conventional-toggle input {
        margin: 0;
      }

      .error {
        padding: var(--spacing-xs);
        background: var(--color-error-bg);
        border-radius: var(--radius-sm);
        color: var(--color-error);
        font-size: var(--font-size-xs);
      }

      /* Vibe Check & Split Suggestion styles */
      .ai-checks {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding: 0 var(--spacing-xs);
      }

      .check-buttons {
        display: flex;
        gap: 4px;
      }

      .check-btn {
        display: flex;
        align-items: center;
        gap: 4px;
        padding: 3px 8px;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        background: transparent;
        color: var(--color-text-secondary);
        font-size: 11px;
        cursor: pointer;
      }

      .check-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .check-btn:disabled {
        opacity: 0.5;
        cursor: default;
      }

      .vibe-result {
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        font-size: 11px;
        overflow: hidden;
      }

      .vibe-result.high { border-color: var(--color-error); }
      .vibe-result.medium { border-color: var(--color-warning); }

      .vibe-summary {
        display: flex;
        align-items: center;
        gap: 6px;
        padding: 4px 8px;
        cursor: pointer;
      }

      .vibe-summary:hover { background: var(--color-bg-hover); }

      /* A failed AI pass leaves the regex secret scan alone, and saying so is
         the whole point — a clean-looking result over a check that never ran
         is worse than no check. */
      .vibe-ai-warning {
        padding: 6px 8px;
        border-top: 1px solid var(--color-border);
        color: var(--color-warning);
        font-size: 11px;
        line-height: 1.4;
      }

      .risk-badge {
        padding: 1px 6px;
        border-radius: var(--radius-full);
        font-size: var(--font-size-xs);
        font-weight: var(--font-weight-semibold);
      }

      .risk-badge.low { background: var(--color-success-bg); color: var(--color-success); }
      .risk-badge.medium { background: var(--color-warning-bg); color: var(--color-warning); }
      .risk-badge.high { background: var(--color-error-bg); color: var(--color-error); }

      .findings-list {
        border-top: 1px solid var(--color-border);
        padding: 4px;
      }

      .finding {
        display: flex;
        gap: 6px;
        align-items: baseline;
        padding: 2px 4px;
        font-size: var(--font-size-xs);
      }

      .finding.error { color: var(--color-error); }
      .finding.warning { color: var(--color-warning); }

      .finding-category {
        font-weight: var(--font-weight-semibold);
        font-size: var(--font-size-xs);
        opacity: 0.78;
        flex-shrink: 0;
      }

      .finding-file {
        color: var(--color-text-muted);
        font-size: var(--font-size-xs);
        margin-left: auto;
        flex-shrink: 0;
      }

      .split-result {
        border: 1px solid var(--color-primary);
        border-radius: var(--radius-sm);
        font-size: var(--font-size-xs);
        overflow: hidden;
      }

      .split-header {
        display: flex;
        align-items: center;
        gap: 6px;
        padding: 4px 8px;
        cursor: pointer;
        color: var(--color-primary);
      }

      .split-header:hover { background: var(--color-bg-hover); }

      .dismiss-btn {
        margin-left: auto;
        padding: 1px 6px;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        background: transparent;
        color: var(--color-text-secondary);
        font-size: var(--font-size-xs);
        cursor: pointer;
      }

      .split-groups {
        border-top: 1px solid var(--color-border);
        padding: 6px;
      }

      .split-explanation {
        color: var(--color-text-secondary);
        margin-bottom: 6px;
        font-style: italic;
      }

      .split-group {
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        padding: 6px;
        margin-bottom: 4px;
      }

      .group-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
      }

      .stage-group-btn {
        padding: 2px 8px;
        border: 1px solid var(--color-primary);
        border-radius: var(--radius-sm);
        background: transparent;
        color: var(--color-primary);
        font-size: var(--font-size-xs);
        cursor: pointer;
      }

      .stage-group-btn:hover {
        background: var(--color-primary);
        color: var(--color-text-inverse);
      }

      .group-message {
        color: var(--color-text-secondary);
        font-family: var(--font-family-mono);
        font-size: var(--font-size-xs);
        margin-top: 2px;
      }

      .group-files {
        color: var(--color-text-muted);
        font-size: var(--font-size-xs);
        margin-top: 2px;
      }

      .success {
        padding: var(--spacing-xs);
        background: var(--color-success-bg);
        border-radius: var(--radius-sm);
        color: var(--color-success);
        font-size: var(--font-size-xs);
      }

      .header-actions {
        display: flex;
        gap: var(--spacing-xs);
        align-items: center;
      }

      .generate-btn {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 24px;
        height: 24px;
        padding: 0;
        background: transparent;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-secondary);
        cursor: pointer;
        transition: background-color var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
      }

      .generate-btn:hover:not(:disabled) {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .generate-btn:disabled {
        opacity: 0.5;
        cursor: not-allowed;
      }

      .generate-btn svg {
        width: 14px;
        height: 14px;
      }

      .generate-btn.ai-ready {
        color: var(--color-primary);
        border-color: var(--color-primary);
      }

      .generate-btn.ai-ready:hover:not(:disabled) {
        background: var(--color-primary);
        color: var(--color-text-inverse);
      }

      .generate-btn .spinner {
        animation: spin 1s linear infinite;
      }

      @keyframes spin {
        from { transform: rotate(0deg); }
        to { transform: rotate(360deg); }
      }


      .history-wrapper {
        position: relative;
      }

      .history-btn {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 24px;
        height: 24px;
        padding: 0;
        background: transparent;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-secondary);
        cursor: pointer;
        transition: background-color var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
      }

      .history-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .history-btn:disabled {
        opacity: 0.4;
        cursor: not-allowed;
      }

      .history-btn svg {
        width: 14px;
        height: 14px;
      }

      .history-dropdown {
        position: absolute;
        top: calc(100% + 4px);
        right: 0;
        z-index: 100;
        width: 300px;
        max-height: 240px;
        overflow-y: auto;
        overscroll-behavior: contain;
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-md);
        box-shadow: var(--shadow-md);
      }

      .history-dropdown-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        padding: var(--spacing-xs) var(--spacing-sm);
        border-bottom: 1px solid var(--color-border);
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
      }

      .history-clear-btn {
        padding: 2px var(--spacing-xs);
        background: transparent;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-muted);
        font-size: var(--font-size-xs);
        cursor: pointer;
        transition: border-color var(--transition-fast), color var(--transition-fast);
      }

      .history-clear-btn:hover {
        color: var(--color-error);
        border-color: var(--color-error);
      }

      .history-item {
        display: block;
        width: 100%;
        padding: var(--spacing-xs) var(--spacing-sm);
        background: transparent;
        border: none;
        border-bottom: 1px solid var(--color-border);
        color: var(--color-text-primary);
        font-size: var(--font-size-xs);
        text-align: left;
        cursor: pointer;
        transition: background var(--transition-fast);
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
      }

      .history-item:last-child {
        border-bottom: none;
      }

      .history-item:hover {
        background: var(--color-bg-hover);
      }

      .history-empty {
        padding: var(--spacing-sm);
        color: var(--color-text-muted);
        font-size: var(--font-size-xs);
        text-align: center;
      }

      /* Trailers (Signed-off-by / Co-authored-by) */
      .signoff-toggle {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
        cursor: pointer;
        user-select: none;
      }

      .signoff-toggle input {
        margin: 0;
      }

      .signoff-toggle.disabled {
        opacity: 0.5;
        cursor: not-allowed;
      }

      .coauthor-wrapper {
        position: relative;
      }

      .coauthor-btn {
        padding: 2px var(--spacing-xs);
        background: transparent;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-secondary);
        font-size: var(--font-size-xs);
        cursor: pointer;
        transition: background-color var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
      }

      .coauthor-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .coauthor-dropdown {
        position: absolute;
        top: calc(100% + 4px);
        left: 0;
        z-index: 100;
        width: 280px;
        max-height: 260px;
        overflow-y: auto;
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-md);
        box-shadow: 0 4px 12px rgba(0, 0, 0, 0.3);
      }

      .coauthor-dropdown-header {
        padding: var(--spacing-xs) var(--spacing-sm);
        border-bottom: 1px solid var(--color-border);
        font-size: var(--font-size-xs);
        color: var(--color-text-secondary);
      }

      .coauthor-entry {
        display: flex;
        gap: var(--spacing-xs);
        padding: var(--spacing-xs) var(--spacing-sm);
        border-bottom: 1px solid var(--color-border);
      }

      .coauthor-input {
        flex: 1;
        min-width: 0;
        padding: var(--spacing-xs);
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-primary);
        font-size: var(--font-size-xs);
      }

      .coauthor-input:focus {
        outline: none;
        border-color: var(--color-primary);
      }

      .coauthor-add-btn {
        padding: 2px var(--spacing-xs);
        background: transparent;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-secondary);
        font-size: var(--font-size-xs);
        cursor: pointer;
      }

      .coauthor-add-btn:hover {
        background: var(--color-bg-hover);
        color: var(--color-text-primary);
      }

      .coauthor-suggestion {
        display: block;
        width: 100%;
        padding: var(--spacing-xs) var(--spacing-sm);
        background: transparent;
        border: none;
        border-bottom: 1px solid var(--color-border);
        color: var(--color-text-primary);
        font-size: var(--font-size-xs);
        text-align: left;
        cursor: pointer;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
      }

      .coauthor-suggestion:hover {
        background: var(--color-bg-hover);
      }

      .coauthor-suggestion .suggestion-email {
        color: var(--color-text-muted);
      }

      .coauthor-empty {
        padding: var(--spacing-sm);
        color: var(--color-text-muted);
        font-size: var(--font-size-xs);
        text-align: center;
      }

      .coauthor-error {
        padding: var(--spacing-xs) var(--spacing-sm);
        color: var(--color-error);
        font-size: var(--font-size-xs);
      }

      .trailers-preview {
        display: flex;
        flex-direction: column;
        gap: 2px;
        padding: var(--spacing-xs);
        border: 1px dashed var(--color-border);
        border-radius: var(--radius-sm);
        font-size: var(--font-size-xs);
      }

      .trailers-title {
        color: var(--color-text-muted);
      }

      .trailer-line {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        font-family: var(--font-family-mono);
        color: var(--color-text-secondary);
        word-break: break-all;
      }

      .trailer-remove {
        margin-left: auto;
        padding: 0 4px;
        background: transparent;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        color: var(--color-text-muted);
        font-size: 10px;
        cursor: pointer;
        flex-shrink: 0;
      }

      .trailer-remove:hover {
        color: var(--color-error);
        border-color: var(--color-error);
      }

      .trailer-hint {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        flex-wrap: wrap;
        padding: var(--spacing-xs);
        background: var(--color-warning-bg);
        border-radius: var(--radius-sm);
        color: var(--color-warning);
        font-size: var(--font-size-xs);
      }

      .trailer-hint button {
        padding: 1px 6px;
        background: transparent;
        border: 1px solid currentColor;
        border-radius: var(--radius-sm);
        color: inherit;
        font-size: var(--font-size-xs);
        cursor: pointer;
      }
    `,
  ];

  @property({ type: String }) repositoryPath: string = '';

  /**
   * The shared working-tree lock.
   *
   * The graph's Amend menu entry is gated on it, but that entry runs no git
   * command — it just reveals this panel in amend mode. The command that
   * actually rewrites HEAD is this panel's Commit button, and this component
   * never observed the lock at all. So during a graph-initiated rebase, merge,
   * hard reset or discard — with every list, menu and dialog correctly greyed
   * out — Commit stayed live and create_commit ran against the tree those
   * commands were rewriting.
   */
  private lock = new RefLockController(this, () => this.repositoryPath);
  @property({ type: Number }) stagedCount: number = 0;

  @state() private summary: string = '';
  @state() private description: string = '';
  @state() private amend: boolean = false;
  @state() private isCommitting: boolean = false;
  @state() private error: string | null = null;
  @state() private success: string | null = null;
  @state() private lastCommit: Commit | null = null;

  // Template state
  @state() private templates: CommitTemplate[] = [];
  @state() private selectedTemplateId: string = '';

  // Conventional commit state
  @state() private conventionalMode: boolean = false;
  @state() private conventionalTypes: ConventionalType[] = [];
  @state() private selectedType: string = 'feat';
  @state() private scope: string = '';
  /**
   * True only while the scope is one the user typed for THIS draft. A scope
   * left by an earlier commit, or derived from a loaded/generated subject, is
   * not a choice for the message being written now.
   */
  private scopeChosen = false;

  // Template variable state
  @state() private currentBranch: string = '';
  private cachedAuthor: string = '';

  // Commit message rules state
  @state() private commitRules: CommitMessageRules | null = null;

  // Trailer state (Signed-off-by / Co-authored-by)
  @state() private signOff: boolean = false;
  @state() private coAuthors: CoAuthor[] = [];
  @state() private showCoAuthors: boolean = false;
  @state() private coAuthorInput: string = '';
  @state() private coAuthorError: string | null = null;
  @state() private authorSuggestions: CoAuthor[] = [];
  @state() private loadingSuggestions: boolean = false;
  @state() private suggestionsError: string | null = null;
  /**
   * The identity the commit will actually be authored with.
   *
   * `get_user_identity` resolves user.name/user.email *with repository
   * context*, the same way libgit2 does when it signs the commit — so it
   * honours system/global/local precedence and the conditional includes a bare
   * `--global --get` would miss, and it picks up whatever a unified profile
   * wrote into this repository's config. Signing off with anything else would
   * put a name in the footer that the commit is not authored by.
   */
  @state() private identityName: string = '';
  @state() private identityEmail: string = '';
  /** False until the first identity lookup finishes, so the hint isn't flashed. */
  @state() private identityLoaded: boolean = false;

  // Store original input before amend pre-population
  private originalSummary: string = '';
  private originalDescription: string = '';
  private originalSignOff: boolean = false;
  private originalCoAuthors: CoAuthor[] = [];
  private originalConventional = { mode: false, type: 'feat', scope: '', scopeChosen: false };

  // AI state
  @state() private aiAvailable: boolean = false;
  @state() private codeReviewAiAvailable: boolean = false;
  private aiAvailabilityToken = 0;
  private inFlightAvailabilityCheck: Promise<void> | null = null;
  /** Why AI is unavailable — names the selected provider when it is the one at fault. */
  @state() private aiUnavailableReason: string = '';
  @state() private isGenerating: boolean = false;
  @state() private generationError: string | null = null;

  // Vibe check state
  @state() private vibeCheckResult: import('../../services/ai.service.ts').StagedAnalysis | null = null;
  @state() private isAnalyzing: boolean = false;
  @state() private showVibeDetails: boolean = false;

  // Split suggestion state
  @state() private splitSuggestion: import('../../services/ai.service.ts').CommitSplitSuggestion | null = null;
  @state() private isAnalyzingSplit: boolean = false;
  @state() private showSplitDetails: boolean = false;

  // AI Hunk Split & Fixup modal state
  @state() private showAiStagingModal: boolean = false;
  @state() private aiStagingMode: AiStagingMode = 'hunk-split';

  // History state
  @state() private commitHistory: string[] = [];
  @state() private showHistory: boolean = false;

  @query('.summary-input') private summaryInput!: HTMLTextAreaElement;

  private readonly SUMMARY_LIMIT = 72;

  private readonly HISTORY_STORAGE_KEY = 'gitnado-commit-history';
  private readonly HISTORY_MAX_ENTRIES = 20;

  // Per-repo draft cache: preserves commit form state when switching repos
  private draftCache = new Map<string, { summary: string; description: string; conventionalMode: boolean; selectedType: string; scope: string; scopeChosen: boolean; signOff: boolean; coAuthors: CoAuthor[] }>();

  private boundHandleTriggerAmend = this.handleTriggerAmend.bind(this);
  private boundHandleAiSettingsChanged = () => this.checkAiAvailability();
  // Reload the author identity when the repo refreshes (e.g. after applying a
  // profile that rewrote user.name/user.email in the repo's git config), so the
  // {{author}} template placeholder reflects the new identity.
  private boundHandleRepositoryRefresh = (e: Event): void => {
    const detail = (e as CustomEvent<{ repoPath?: string; source?: string }>).detail;
    if (detail?.source === 'sidebar-panel') return;
    if (detail?.repoPath && detail.repoPath !== this.repositoryPath) return;
    void this.loadAuthorName();
  };
  // The Git Configuration dialog — which this panel's "Configure identity" hint
  // opens — announces a saved identity. Reload it straight away so the sign-off
  // control the user came to fix stops saying there is no identity, instead of
  // waiting for the next unrelated refresh, commit or tab switch.
  private boundHandleIdentityChanged = () => this.loadAuthorName();
  private unsubscribeStore?: () => void;
  private aiRetryTimer?: ReturnType<typeof setTimeout>;
  private modelCompleteUnlisten?: UnlistenFn;
  private connectionEpoch = 0;

  async connectedCallback(): Promise<void> {
    super.connectedCallback();
    const epoch = ++this.connectionEpoch;
    this.loadCommitHistory();
    await this.loadTemplates();
    await this.loadConventionalTypes();
    await this.loadGitTemplate();
    await this.loadCommitRules();
    await this.checkAiAvailability();
    await this.loadAuthorName();
    if (epoch !== this.connectionEpoch) return;
    // "Always sign off" seeds a fresh draft; it never overrides a choice the
    // user made on the draft in front of them, and it cannot arm a sign-off
    // this repository has no identity to write (the identity load above has
    // already settled by now).
    this.signOff = settingsStore.getState().alwaysSignOff && this.hasIdentity;
    this._onDocumentClick = this._onDocumentClick.bind(this);
    document.addEventListener('click', this._onDocumentClick);

    // Track current branch from store
    const initialState = repositoryStore.getState();
    this.currentBranch = initialState.getActiveRepository()?.currentBranch?.shorthand ?? '';
    this.unsubscribeStore = repositoryStore.subscribe((state) => {
      this.currentBranch = state.getActiveRepository()?.currentBranch?.shorthand ?? '';
    });

    // Listen for trigger-amend events from context menu
    window.addEventListener('trigger-amend', this.boundHandleTriggerAmend);

    // Re-check AI availability when settings change (browser event from settings dialog)
    window.addEventListener('ai-settings-changed', this.boundHandleAiSettingsChanged);

    // Reload author identity after a repository refresh (e.g. profile applied).
    window.addEventListener('repository-refresh', this.boundHandleRepositoryRefresh);

    // Reload it immediately when the config dialog saves a new identity.
    window.addEventListener('git-identity-changed', this.boundHandleIdentityChanged);

    // Also listen for Tauri backend event when a model download completes and auto-loads
    listen<{ modelId: string; loaded?: boolean }>('model-download-complete', (event) => {
      if (event.payload.loaded) {
        void this.checkAiAvailability();
      }
    })
      .then(unlisten => {
        if (!this.isConnected) {
          safeUnlisten(unlisten);
        } else {
          this.modelCompleteUnlisten = unlisten;
        }
      })
      .catch(() => {
        // No Tauri event bridge (unit tests, plain browser): the periodic
        // availability poll below still notices a model that loads later.
      });

    // If AI isn't available yet for either tier, poll periodically to catch
    // backend auto-loading or an external local provider coming online
    if ((!this.aiAvailable || !this.codeReviewAiAvailable) && this.isConnected) {
      this.startAiAvailabilityPolling();
    }
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.connectionEpoch++;
    document.removeEventListener('click', this._onDocumentClick);
    window.removeEventListener('trigger-amend', this.boundHandleTriggerAmend);
    window.removeEventListener('ai-settings-changed', this.boundHandleAiSettingsChanged);
    window.removeEventListener('repository-refresh', this.boundHandleRepositoryRefresh);
    window.removeEventListener('git-identity-changed', this.boundHandleIdentityChanged);
    safeUnlisten(this.modelCompleteUnlisten);
    this.modelCompleteUnlisten = undefined;
    if (this.aiRetryTimer) {
      clearTimeout(this.aiRetryTimer);
      this.aiRetryTimer = undefined;
    }
    this.unsubscribeStore?.();
  }

  willUpdate(changed: PropertyValues): void {
    if (changed.has('repositoryPath')) {
      const oldPath = changed.get('repositoryPath') as string | undefined;

      // Save draft for the previous repo
      if (oldPath) {
        this.draftCache.set(oldPath, {
          summary: this.summary,
          description: this.description,
          conventionalMode: this.conventionalMode,
          selectedType: this.selectedType,
          scope: this.scope,
          scopeChosen: this.scopeChosen,
          signOff: this.signOff,
          coAuthors: this.coAuthors,
        });
      }

      // Restore draft for the new repo, or reset to empty
      const draft = this.repositoryPath ? this.draftCache.get(this.repositoryPath) : undefined;
      if (draft) {
        this.summary = draft.summary;
        this.description = draft.description;
        this.conventionalMode = draft.conventionalMode;
        this.selectedType = draft.selectedType;
        this.scope = draft.scope;
        this.scopeChosen = draft.scopeChosen;
        this.signOff = draft.signOff;
        this.coAuthors = draft.coAuthors;
      } else {
        this.summary = '';
        this.description = '';
        this.conventionalMode = false;
        this.selectedType = 'feat';
        this.scope = '';
        this.scopeChosen = false;
        this.signOff = settingsStore.getState().alwaysSignOff;
        this.coAuthors = [];
      }

      // Clear transient state
      this.error = null;
      this.success = null;
      this.generationError = null;
      this.amend = false;
      this.lastCommit = null;
      this.showCoAuthors = false;
      this.coAuthorInput = '';
      this.coAuthorError = null;
      this.suggestionsError = null;
      // Suggestions and the sign-off identity both belong to the repository, so
      // neither may survive a tab switch: signing off as the previous repo's
      // identity would write a footer the commit is not authored by.
      this.authorSuggestions = [];
      this.identityName = '';
      this.identityEmail = '';
      this.identityLoaded = false;
      this.commitRules = null;
      void this.loadAuthorName();
      void this.loadCommitRules();
    }

    // Once we KNOW there is no identity, sign-off cannot be armed: the
    // Signed-off-by trailer needs a `Name <email>`, so `pendingTrailers` adds
    // nothing and the checkbox — checked and disabled — would be claiming
    // something the commit will not do. Enforced here rather than at each of
    // the places that arm it ("always sign off", a restored draft, adopting an
    // amended commit's footer), so no path can leave the box lying.
    if (this.identityLoaded && !this.hasIdentity && this.signOff) {
      this.signOff = false;
    }
  }

  /** Poll for AI availability until it becomes available or we give up. */
  private startAiAvailabilityPolling(): void {
    if (this.aiRetryTimer) {
      clearTimeout(this.aiRetryTimer);
      this.aiRetryTimer = undefined;
    }
    const epoch = this.connectionEpoch;
    let attempts = 0;
    const maxAttempts = 12; // ~60 seconds total (5s × 12)
    console.log('[gn-commit-panel] Starting AI availability polling');
    const poll = async () => {
      this.aiRetryTimer = undefined;
      if (epoch !== this.connectionEpoch) return;
      attempts++;
      console.log(`[gn-commit-panel] Poll attempt ${attempts}/${maxAttempts}`);
      await this.checkAiAvailability();
      if (epoch !== this.connectionEpoch) return;
      if (this.aiAvailable && this.codeReviewAiAvailable) {
        console.log('[gn-commit-panel] AI became available!');
        return;
      }
      if (attempts >= maxAttempts) {
        console.log('[gn-commit-panel] Gave up polling after', maxAttempts, 'attempts');
        return;
      }
      this.aiRetryTimer = setTimeout(poll, 5000);
    };
    this.aiRetryTimer = setTimeout(poll, 5000);
  }

  private _onDocumentClick(e: MouseEvent): void {
    if (this.showHistory) {
      const path = e.composedPath();
      const isInside = path.some(
        (el) => el instanceof HTMLElement && (el.classList?.contains('history-wrapper'))
      );
      if (!isInside) {
        this.showHistory = false;
      }
    }
    if (this.showCoAuthors) {
      const path = e.composedPath();
      const isInside = path.some(
        (el) => el instanceof HTMLElement && (el.classList?.contains('coauthor-wrapper'))
      );
      if (!isInside) {
        this.showCoAuthors = false;
      }
    }
  }

  private handleTriggerAmend(e: Event): void {
    const event = e as CustomEvent<{ commit: Commit }>;
    if (event.detail?.commit) {
      // Store original input before pre-populating
      this.snapshotDraftForAmend();

      // Enable amend mode and populate with commit message
      this.amend = true;
      this.lastCommit = event.detail.commit;
      this.applyExistingSubject(event.detail.commit.summary);
      this.description = event.detail.commit.body ?? '';
      this.adoptTrailersFromDescription();

      // Focus the summary input
      this.updateComplete.then(() => {
        this.summaryInput?.focus();
      });
    }
  }

  private checkAiAvailability(): Promise<void> {
    const token = ++this.aiAvailabilityToken;
    const run = (async () => {
      const [fastAvailable, reviewAvailable] = await Promise.all([
        aiService.isAiAvailable('fast_text'),
        aiService.isAiAvailable('code_review'),
      ]);
      if (token !== this.aiAvailabilityToken) {
        await this.inFlightAvailabilityCheck;
        return;
      }
      this.aiAvailable = fastAvailable;
      this.codeReviewAiAvailable = reviewAvailable;
      // A selected provider is never substituted, so "unavailable" usually means
      // that one provider is unreachable rather than nothing being configured.
      // Carry the reason so the tooltip can say which provider needs attention.
      const unavailableReason = fastAvailable
        ? ''
        : ((await aiService.getAiUnavailableReason('fast_text'))?.reason ?? '');
      if (token !== this.aiAvailabilityToken) {
        await this.inFlightAvailabilityCheck;
        return;
      }
      this.aiUnavailableReason = unavailableReason;
      console.log('[gn-commit-panel] checkAiAvailability:', this.aiAvailable);
    })();
    this.inFlightAvailabilityCheck = run;
    return run;
  }

  private loadCommitHistory(): void {
    try {
      const stored = localStorage.getItem(this.HISTORY_STORAGE_KEY);
      if (stored) {
        const parsed = JSON.parse(stored);
        if (Array.isArray(parsed)) {
          this.commitHistory = parsed.filter(
            (item): item is string => typeof item === 'string'
          );
        }
      }
    } catch {
      this.commitHistory = [];
    }
  }

  private saveToHistory(message: string): void {
    const trimmed = message.trim();
    if (!trimmed) return;

    // Remove duplicates, then prepend
    const filtered = this.commitHistory.filter((m) => m !== trimmed);
    const updated = [trimmed, ...filtered].slice(0, this.HISTORY_MAX_ENTRIES);

    this.commitHistory = updated;
    try {
      localStorage.setItem(this.HISTORY_STORAGE_KEY, JSON.stringify(updated));
    } catch {
      // localStorage quota exceeded or unavailable - silently ignore
    }
  }

  private handleHistoryToggle(e: Event): void {
    e.stopPropagation();
    this.showHistory = !this.showHistory;
  }

  private handleHistorySelect(message: string): void {
    // Parse message: first line is summary, rest is description
    const lines = message.split('\n');
    this.applyExistingSubject(lines[0] || '');
    this.description = lines.slice(1).join('\n').replace(/^\n+/, '').trimEnd();
    this.showHistory = false;
  }

  /**
   * Split a `type(scope): text` subject into the conventional fields, or null
   * when it is not one this form can rebuild byte-for-byte: a `!` breaking
   * marker or a type missing from the selector would be dropped or swapped by
   * buildCommitMessage, so those stay whole.
   */
  private parseConventionalSubject(
    subject: string,
    allowNormalization = false,
  ): { type: string; scope: string; text: string } | null {
    const match = subject.match(/^([A-Za-z]+)(?:\(([^()]*)\))?(!)?:\s*(.+)$/);
    if (!match || match[3]) return null;
    const type = match[1].toLowerCase();
    const scope = match[2] ?? '';
    const text = allowNormalization ? match[4].trim() : match[4];
    const known = this.conventionalTypes.length > 0
      ? this.conventionalTypes.some(t => t.typeName === type)
      : DEFAULT_CONVENTIONAL_TYPES.includes(type);
    if (!known) return null;
    if (!allowNormalization && `${type}${scope ? `(${scope})` : ''}: ${text}` !== subject) {
      return null;
    }
    return { type, scope, text };
  }

  /**
   * Load an already-written subject (amend, history) into the form. With
   * conventional mode on, buildCommitMessage prepends `type(scope): ` — so the
   * subject's own prefix must move into those fields, and a subject that has
   * no rebuildable prefix switches the mode off rather than being rewritten
   * as `feat: <subject>`.
   */
  private applyExistingSubject(subject: string): void {
    if (!this.conventionalMode) {
      this.summary = subject;
      return;
    }
    const parsed = this.parseConventionalSubject(subject);
    if (parsed) {
      this.selectedType = parsed.type;
      this.scope = parsed.scope;
      this.scopeChosen = false;
      this.summary = parsed.text;
    } else {
      this.conventionalMode = false;
      this.summary = subject;
    }
  }

  /**
   * Load an AI-suggested subject. A scope the user typed for this draft
   * (`scopeChosen`) survives a suggestion that names none; any other scope —
   * left by the previous commit or derived from an earlier message — is
   * stale and cleared, so it never leaks into this one. A suggestion's own
   * scope and type replace the fields; an unprefixed suggestion keeps the
   * selected type.
   */
  private applyGeneratedSubject(subject: string): void {
    if (!this.conventionalMode) {
      this.summary = subject;
      return;
    }
    const parsed = this.parseConventionalSubject(subject, true);
    if (parsed) {
      this.selectedType = parsed.type;
      if (parsed.scope) {
        this.scope = parsed.scope;
        this.scopeChosen = false;
      } else if (!this.scopeChosen) {
        this.scope = '';
      }
      this.summary = parsed.text;
    } else if (/^[A-Za-z]+(?:\([^()]*\))?!?:\s/.test(subject)) {
      // Prefixed, but not rebuildable (breaking `!`, unknown type): keep it
      // verbatim instead of producing `feat: feat!: ...`.
      this.conventionalMode = false;
      this.summary = subject;
    } else {
      if (!this.scopeChosen) this.scope = '';
      this.summary = subject;
    }
  }

  private handleClearHistory(): void {
    this.commitHistory = [];
    localStorage.removeItem(this.HISTORY_STORAGE_KEY);
    this.showHistory = false;
  }

  private async loadTemplates(): Promise<void> {
    const result = await gitService.listTemplates();
    if (result.success && result.data) {
      this.templates = result.data;
    }
  }

  private async loadConventionalTypes(): Promise<void> {
    const result = await gitService.getConventionalTypes();
    if (result.success && result.data) {
      this.conventionalTypes = result.data;
    }
  }

  private async loadGitTemplate(): Promise<void> {
    if (!this.repositoryPath) return;
    const repoPath = this.repositoryPath;
    const result = await gitService.getCommitTemplate(repoPath);
    if (this.repositoryPath !== repoPath) return;
    if (result.success && result.data) {
      // Parse the template - first line is summary, rest is description
      const expanded = this.expandTemplateVariables(result.data);
      const lines = expanded.split('\n');
      const nonCommentLines = lines.filter(l => !l.startsWith('#'));
      if (nonCommentLines.length > 0) {
        this.summary = nonCommentLines[0].trim();
        if (nonCommentLines.length > 1) {
          this.description = nonCommentLines.slice(1).join('\n').trim();
        }
      }
    }
  }

  private async loadCommitRules(): Promise<void> {
    if (!this.repositoryPath) return;
    const requestedFor = this.repositoryPath;
    const result = await gitService.getCommitMessageRules(this.repositoryPath);
    if (this.repositoryPath !== requestedFor) return;
    this.commitRules = result.success ? (result.data ?? null) : null;
  }

  private async loadAuthorName(): Promise<void> {
    if (!this.repositoryPath) return;
    const requestedFor = this.repositoryPath;
    const result = await gitService.getUserIdentity(this.repositoryPath);
    // A slow lookup for a repo the user has since tabbed away from must not
    // overwrite the identity of the repo now on screen.
    if (this.repositoryPath !== requestedFor) return;
    if (result.success && result.data?.name) {
      this.cachedAuthor = result.data.name;
    }
    if (result.success) {
      this.identityName = result.data?.name ?? '';
      this.identityEmail = result.data?.email ?? '';
    } else {
      this.identityName = '';
      this.identityEmail = '';
    }
    this.identityLoaded = true;
  }

  /** True once we know the commit will carry a real `Name <email>`. */
  private get hasIdentity(): boolean {
    return this.identityName.trim().length > 0 && this.identityEmail.trim().length > 0;
  }

  /** The trailers the current controls will append to the message. */
  private get pendingTrailers(): Trailer[] {
    const trailers: Trailer[] = [];
    if (this.signOff && this.hasIdentity) {
      trailers.push(signedOffByTrailer(this.identityName, this.identityEmail));
    }
    for (const coAuthor of this.coAuthors) {
      trailers.push(coAuthoredByTrailer(coAuthor));
    }
    return trailers;
  }

  expandTemplateVariables(content: string): string {
    const now = new Date();
    const date = now.toISOString().slice(0, 10);
    const hours = String(now.getHours()).padStart(2, '0');
    const minutes = String(now.getMinutes()).padStart(2, '0');
    const datetime = `${date} ${hours}:${minutes}`;

    return content
      .replace(/\$\{branch\}/g, this.currentBranch)
      .replace(/\$\{date\}/g, date)
      .replace(/\$\{datetime\}/g, datetime)
      .replace(/\$\{author\}/g, this.cachedAuthor);
  }

  private handleTemplateChange(e: Event): void {
    const select = e.target as HTMLSelectElement;
    this.selectedTemplateId = select.value;

    if (this.selectedTemplateId) {
      const template = this.templates.find(t => t.id === this.selectedTemplateId);
      if (template) {
        // Parse template content with variable expansion - first line is summary, rest is description
        const expanded = this.expandTemplateVariables(template.content);
        const lines = expanded.split('\n');
        this.summary = lines[0] || '';
        this.description = lines.slice(1).join('\n').trim();
        this.conventionalMode = template.isConventional;
      }
    }
  }

  private async handleSaveTemplate(): Promise<void> {
    const name = await showPrompt('Save Template', 'Enter template name:');
    if (!name) return;

    const content = this.description
      ? `${this.summary}\n${this.description}`
      : this.summary;

    const template: CommitTemplate = {
      id: `template-${Date.now()}`,
      name,
      content,
      isConventional: this.conventionalMode,
      createdAt: Date.now(),
    };

    const result = await gitService.saveTemplate(template);
    if (result.success) {
      await this.loadTemplates();
      this.selectedTemplateId = template.id;
    } else {
      showToast(`Failed to save template: ${result.error?.message ?? 'Unknown error'}`, 'error');
    }
  }

  private handleConventionalToggle(e: Event): void {
    const target = e.target as HTMLInputElement;
    this.conventionalMode = target.checked;
  }

  private handleTypeChange(e: Event): void {
    const select = e.target as HTMLSelectElement;
    this.selectedType = select.value;
  }

  private handleScopeInput(e: Event): void {
    const target = e.target as HTMLInputElement;
    this.scope = target.value;
    this.scopeChosen = target.value.trim().length > 0;
  }

  private buildCommitMessage(): string {
    let summary = this.summary;

    // If conventional mode, prepend type and scope
    if (this.conventionalMode && this.selectedType) {
      const scopePart = this.scope ? `(${this.scope})` : '';
      summary = `${this.selectedType}${scopePart}: ${summary}`;
    }

    const message = this.description ? `${summary}\n\n${this.description}` : summary;

    // Trailers belong in the footer: a blank line after the body, one per line,
    // never repeated. With no trailers armed the message is returned untouched,
    // so a hand-formatted message is never reflowed by a feature that is off.
    return applyTrailers(message, this.pendingTrailers);
  }

  private handleSignOffToggle(e: Event): void {
    const target = e.target as HTMLInputElement;
    // Without an identity the trailer would read `Signed-off-by:  <>`. Refuse,
    // and say why — the checkbox is disabled, but a keyboard or programmatic
    // toggle must not slip past it either.
    if (target.checked && !this.hasIdentity) {
      target.checked = false;
      this.signOff = false;
      showToast(
        'No git identity configured — set user.name and user.email to sign off',
        'error'
      );
      return;
    }
    this.signOff = target.checked;
  }

  private handleCoAuthorsToggle(e: Event): void {
    e.stopPropagation();
    this.showCoAuthors = !this.showCoAuthors;
    this.coAuthorError = null;
    if (this.showCoAuthors) {
      void this.loadCoAuthorSuggestions();
    }
  }

  /**
   * Recent distinct commit authors in this repository, newest first — the
   * people you are most likely to be pairing with. Read from the commit history
   * that is already available rather than a bespoke backend command.
   */
  private async loadCoAuthorSuggestions(): Promise<void> {
    if (!this.repositoryPath || this.loadingSuggestions) return;

    const repoPath = this.repositoryPath;
    this.loadingSuggestions = true;
    this.suggestionsError = null;
    try {
      const result = await gitService.getCommitHistory({
        path: repoPath,
        limit: 100,
        allBranches: true,
      });
      if (this.repositoryPath !== repoPath) return;

      if (!result.success) {
        this.suggestionsError = result.error?.message ?? 'Could not read recent commit authors';
        this.authorSuggestions = [];
        return;
      }

      const seen = new Set<string>();
      const suggestions: CoAuthor[] = [];
      for (const commit of result.data ?? []) {
        const name = commit.author?.name?.trim();
        const email = commit.author?.email?.trim();
        if (!name || !email) continue;
        const key = email.toLowerCase();
        if (seen.has(key)) continue;
        seen.add(key);
        suggestions.push({ name, email });
        if (suggestions.length >= 20) break;
      }
      this.authorSuggestions = suggestions;
    } catch (err) {
      if (this.repositoryPath !== repoPath) return;
      this.suggestionsError = err instanceof Error ? err.message : 'Could not read recent commit authors';
      this.authorSuggestions = [];
    } finally {
      this.loadingSuggestions = false;
    }
  }

  /** Suggestions minus yourself and anyone already added. */
  private get visibleSuggestions(): CoAuthor[] {
    const own = this.identityEmail.trim().toLowerCase();
    return this.authorSuggestions.filter(
      (s) =>
        s.email.trim().toLowerCase() !== own &&
        !this.coAuthors.some((c) => sameCoAuthor(c, s))
    );
  }

  private addCoAuthor(coAuthor: CoAuthor): boolean {
    if (this.coAuthors.some((c) => sameCoAuthor(c, coAuthor))) {
      // Adding the same co-author twice is a no-op — say so rather than
      // leaving the click looking broken.
      this.coAuthorError = `${coAuthor.email} is already a co-author`;
      return false;
    }
    this.coAuthors = [...this.coAuthors, coAuthor];
    this.coAuthorError = null;
    return true;
  }

  private handleCoAuthorInput(e: Event): void {
    this.coAuthorInput = (e.target as HTMLInputElement).value;
    this.coAuthorError = null;
  }

  private handleAddCoAuthor(): void {
    const { coAuthor, error } = parseCoAuthorInput(this.coAuthorInput);
    if (!coAuthor) {
      this.coAuthorError = error ?? 'Invalid co-author';
      return;
    }
    if (this.addCoAuthor(coAuthor)) {
      this.coAuthorInput = '';
    }
  }

  private handleCoAuthorKeyDown(e: KeyboardEvent): void {
    if (e.key === 'Enter') {
      e.preventDefault();
      e.stopPropagation();
      this.handleAddCoAuthor();
    }
  }

  private handleRemoveCoAuthor(coAuthor: CoAuthor): void {
    this.coAuthors = this.coAuthors.filter((c) => !sameCoAuthor(c, coAuthor));
    this.coAuthorError = null;
  }

  /**
   * Take over the trailers of a message being amended, so the controls show
   * what is already in the footer instead of the panel appending a second copy
   * of it. Only what the UI can represent is lifted out of the text.
   */
  private adoptTrailersFromDescription(): void {
    const identity = this.hasIdentity
      ? { name: this.identityName, email: this.identityEmail }
      : null;
    // The description has already had the subject split off, so its only
    // paragraph may legitimately be the trailer block.
    const adopted = adoptTrailers(this.description, identity, { allowSingleParagraph: true });
    this.description = adopted.message;
    if (adopted.signedOff) this.signOff = true;
    for (const coAuthor of adopted.coAuthors) {
      if (!this.coAuthors.some((c) => sameCoAuthor(c, coAuthor))) {
        this.coAuthors = [...this.coAuthors, coAuthor];
      }
    }
  }

  private get canCommit(): boolean {
    return (
      this.summary.trim().length > 0 &&
      (this.stagedCount > 0 || this.amend) &&
      !this.isCommitting &&
      !this.lock.busy
    );
  }

  private handleSummaryInput(e: Event): void {
    const target = e.target as HTMLTextAreaElement;
    this.summary = target.value;
    this.error = null;
    this.success = null;
  }

  private handleDescriptionInput(e: Event): void {
    const target = e.target as HTMLTextAreaElement;
    this.description = target.value;
  }

  private async handleAmendToggle(e: Event): Promise<void> {
    const target = e.target as HTMLInputElement;
    this.amend = target.checked;

    if (this.amend) {
      // Store current input before pre-populating
      this.snapshotDraftForAmend();

      // Fetch last commit and pre-populate message
      await this.fetchLastCommitMessage();
    } else {
      // Restore original input when toggling off
      this.restoreDraftAfterAmend();
      this.lastCommit = null;
    }
  }

  /**
   * Remember the draft the amend pre-population is about to overwrite —
   * trailers included, since amend adopts the amended commit's own footer.
   */
  private snapshotDraftForAmend(): void {
    this.originalSummary = this.summary;
    this.originalDescription = this.description;
    this.originalSignOff = this.signOff;
    this.originalCoAuthors = this.coAuthors;
    this.originalConventional = {
      mode: this.conventionalMode,
      type: this.selectedType,
      scope: this.scope,
      scopeChosen: this.scopeChosen,
    };
  }

  private restoreDraftAfterAmend(): void {
    this.summary = this.originalSummary;
    this.description = this.originalDescription;
    this.signOff = this.originalSignOff;
    this.coAuthors = this.originalCoAuthors;
    // Amend may have moved the last commit's prefix into these fields.
    this.conventionalMode = this.originalConventional.mode;
    this.selectedType = this.originalConventional.type;
    this.scope = this.originalConventional.scope;
    this.scopeChosen = this.originalConventional.scopeChosen;
  }

  private async fetchLastCommitMessage(): Promise<void> {
    if (!this.repositoryPath) return;
    const repoPath = this.repositoryPath;

    try {
      const result = await gitService.getCommitHistory({
        path: repoPath,
        limit: 1,
      });
      if (this.repositoryPath !== repoPath) return;

      if (result.success && result.data && result.data.length > 0) {
        this.lastCommit = result.data[0];
        this.applyExistingSubject(this.lastCommit.summary);
        this.description = this.lastCommit.body ?? '';
        this.adoptTrailersFromDescription();
        return;
      }

      // Without this the checkbox stayed ticked with lastCommit still null —
      // a state the label and the Commit button cannot tell from a healthy
      // one, since canCommit is satisfied by `amend` alone. The user then
      // learned it had failed only after pressing Commit. (invokeCommand never
      // throws, so this branch — not the catch below — is the real failure
      // path: an unborn HEAD, or a ref deleted out from under the app.)
      this.amend = false;
      showToast(
        result.error?.message ?? 'Could not read the last commit to amend',
        'error'
      );
    } catch (err) {
      if (this.repositoryPath !== repoPath) return;
      console.error('Failed to fetch last commit:', err);
      showToast(`Failed to fetch last commit: ${err instanceof Error ? err.message : String(err)}`, 'error');
    }
  }

  private handleKeyDown(e: KeyboardEvent): void {
    // Cmd/Ctrl + Enter to commit
    if ((e.metaKey || e.ctrlKey) && e.key === 'Enter' && this.canCommit) {
      e.preventDefault();
      this.handleCommit();
    }
  }

  private handleOpenSettings(): void {
    // Dispatch event to open settings dialog
    this.dispatchEvent(new CustomEvent('open-settings', {
      bubbles: true,
      composed: true,
    }));
  }

  private async handleGenerateMessage(): Promise<void> {
    if (!this.repositoryPath || this.isGenerating) return;

    const repoPath = this.repositoryPath;
    this.isGenerating = true;
    this.generationError = null;

    try {
      const result = await aiService.generateCommitMessage(repoPath);
      if (this.repositoryPath !== repoPath) return;

      if (result.success && result.data) {
        this.applyGeneratedSubject(result.data.summary);

        this.description = result.data.body ?? '';
      } else {
        this.generationError = result.error?.message ?? 'Failed to generate message';
      }
    } catch (err) {
      if (this.repositoryPath !== repoPath) return;
      this.generationError = err instanceof Error ? err.message : 'Unknown error';
    } finally {
      this.isGenerating = false;
    }
  }

  private async handleVibeCheck(): Promise<void> {
    if (!this.repositoryPath || this.stagedCount === 0) return;

    const repoPath = this.repositoryPath;
    this.isAnalyzing = true;
    this.vibeCheckResult = null;
    this.generationError = null;

    try {
      const result = await aiService.analyzeStagedChanges(repoPath);
      if (this.repositoryPath !== repoPath) return;

      if (result.success && result.data) {
        this.vibeCheckResult = result.data;
        this.showVibeDetails = result.data.findings.length > 0;
      } else {
        this.generationError = result.error?.message ?? 'Vibe check failed';
      }
    } catch (err) {
      if (this.repositoryPath !== repoPath) return;
      this.generationError = err instanceof Error ? err.message : 'Vibe check failed';
    } finally {
      this.isAnalyzing = false;
    }
  }

  private async handleSuggestSplits(): Promise<void> {
    if (!this.repositoryPath || this.stagedCount === 0) return;

    const repoPath = this.repositoryPath;
    this.isAnalyzingSplit = true;
    this.splitSuggestion = null;
    this.generationError = null;

    try {
      const result = await aiService.suggestCommitSplits(repoPath);
      if (this.repositoryPath !== repoPath) return;

      if (result.success && result.data) {
        this.splitSuggestion = result.data;
        this.showSplitDetails = result.data.shouldSplit;
        if (!result.data.shouldSplit) {
          // Success path with nothing to render otherwise — give explicit feedback.
          showToast('Staged changes look cohesive — no split needed', 'info');
        }
      } else {
        this.generationError = result.error?.message ?? 'Split check failed';
      }
    } catch (err) {
      if (this.repositoryPath !== repoPath) return;
      this.generationError = err instanceof Error ? err.message : 'Split check failed';
    } finally {
      this.isAnalyzingSplit = false;
    }
  }

  private async handleStageGroup(files: string[]): Promise<void> {
    if (!this.repositoryPath) return;

    // Isolate this group so the next commit contains ONLY its files. Unstage
    // every currently-staged file that isn't in this group — deriving the set
    // from the real index (not just the other AI-suggested groups, which may
    // not cover every staged file when the diff was truncated for the model).
    const groupSet = new Set(files);
    const status = await gitService.getStatus(this.repositoryPath);
    if (!status.success) {
      showToast(status.error?.message ?? 'Failed to isolate group', 'error');
      return;
    }
    const otherStaged = (status.data ?? [])
      .filter(e => e.isStaged && !groupSet.has(e.path))
      .map(e => e.path);

    if (otherStaged.length > 0) {
      const unstage = await gitService.unstageFiles(this.repositoryPath, { paths: otherStaged });
      if (!unstage.success) {
        showToast(unstage.error?.message ?? 'Failed to isolate group', 'error');
        return;
      }
    }

    const result = await gitService.stageFiles(this.repositoryPath, { paths: files });
    if (result.success) {
      showToast(`Staged ${files.length} files`, 'success');
      window.dispatchEvent(new CustomEvent('status-refresh'));
    } else {
      showToast(result.error?.message ?? 'Failed to stage files', 'error');
    }
  }

  /** Basename of a repo path, for naming an off-screen repo to the user. */
  private repoLabel(path: string): string {
    return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
  }

  /**
   * Report a failed commit where the user will actually see it: the panel's
   * own banner while it still shows the repo that failed, a repo-named toast
   * once the user has tabbed away (the banner would otherwise blame the repo
   * now on screen for a failure in a different one).
   */
  private reportCommitFailure(repoPath: string, message: string): void {
    if (this.repositoryPath === repoPath) {
      this.error = message;
    } else {
      showToast(`${this.repoLabel(repoPath)}: ${message}`, 'error');
    }
  }

  private async handleCommit(): Promise<void> {
    if (!this.canCommit) return;

    const wasAmending = this.amend;
    const conventionalBeforeAmend = this.originalConventional;

    // Claimed, not just observed: canCommit is also the Cmd+Enter gate, and a
    // lock taken between that check and this call would otherwise slip through.
    const repoPath = this.repositoryPath;
    if (!tryAcquireRefOpOrWarn(repoPath)) return;

    this.isCommitting = true;
    this.error = null;
    this.success = null;

    try {
      const message = this.buildCommitMessage();

      if (this.commitRules) {
        const validation = await gitService.validateCommitMessage(message, this.commitRules);
        if (validation.success && validation.data && !validation.data.isValid) {
          const errors = validation.data.errors.map(e => e.message).join('; ');
          this.reportCommitFailure(repoPath, `Commit message validation failed: ${errors}`);
          return;
        }
      }

      const result = await gitService.createCommit(repoPath, {
        message,
        amend: this.amend,
      });

      if (result.success) {
        this.saveToHistory(message);

        if (this.repositoryPath === repoPath) {
          if (wasAmending) {
            this.conventionalMode = conventionalBeforeAmend.mode;
            this.selectedType = conventionalBeforeAmend.type;
            this.scope = conventionalBeforeAmend.scope;
            this.scopeChosen = conventionalBeforeAmend.scopeChosen;
          }
          this.success = `Created commit ${result.data?.shortId}`;
          this.summary = '';
          this.description = '';
          this.amend = false;
          this.lastCommit = null;
          this.originalSummary = '';
          this.originalDescription = '';
          // The scope stays in the field for a run of related commits, but
          // it was chosen for the commit just made, not for the next one.
          this.scopeChosen = false;
          // Co-authors belong to the commit that was just made, not to the next
          // one; sign-off falls back to the user's standing preference.
          this.coAuthors = [];
          this.signOff = settingsStore.getState().alwaysSignOff && this.hasIdentity;
          this.originalSignOff = this.signOff;
          this.originalCoAuthors = [];
          this.showCoAuthors = false;
          this.coAuthorInput = '';
          this.coAuthorError = null;

          // Clear success message after a delay
          setTimeout(() => {
            this.success = null;
          }, 3000);
        } else {
          // The user switched tabs while create_commit was out, so this
          // long-lived panel is bound to ANOTHER repo and willUpdate has
          // already swapped that repo's draft into the fields. Clearing them
          // here would wipe a draft that was never committed and hang our
          // success banner off the wrong repo. Retire the committed repo's
          // CACHED draft instead — willUpdate stashed the message we just
          // committed there — and name the repo in a toast, since the panel
          // is no longer showing it.
          this.draftCache.delete(repoPath);
          showToast(
            `Created commit ${result.data?.shortId} in ${this.repoLabel(repoPath)}`,
            'success'
          );
        }

        // Notify parent to refresh. The originating repo rides along so
        // forwarders can keep their own refresh pinned to it.
        this.dispatchEvent(new CustomEvent('commit-created', {
          detail: { commit: result.data, repositoryPath: repoPath },
          bubbles: true,
          composed: true,
        }));

        // Trigger file status refresh immediately
        window.dispatchEvent(new CustomEvent('status-refresh'));

        // Trigger graph refresh and badge update. Names the repo the commit
        // ran IN — captured before the await. Without it the host falls back to
        // refreshing whichever tab is active, so a commit the user tabbed away
        // from would leave its own repo stale until the file watcher noticed.
        window.dispatchEvent(
          new CustomEvent('repository-refresh', {
            detail: { repoPath, source: 'sidebar-panel' },
          })
        );
      } else if (!gitService.isNetworkGateRefusal(result.error)) {
        // A declined confirm — the pushed-amend warning, or the network gate —
        // is the user's own decision, already accounted for. Showing it in the
        // red error banner reports their click back to them as a failure.
        this.reportCommitFailure(repoPath, result.error?.message ?? 'Failed to create commit');
      }
    } catch (err) {
      this.reportCommitFailure(repoPath, err instanceof Error ? err.message : 'Unknown error');
    } finally {
      this.isCommitting = false;
      releaseRefOp(repoPath);
    }
  }

  /**
   * The footer the commit will carry, with a control to take each line back
   * out. Without it the only way to know what `create_commit` is about to
   * receive would be to make the commit and read it back.
   */
  private renderTrailersPreview() {
    const trailers = this.pendingTrailers;
    if (trailers.length === 0) return nothing;

    return html`
      <div class="trailers-preview" role="status" aria-label="Trailers added to this commit">
        <span class="trailers-title">Trailers</span>
        ${trailers.map((trailer) => {
          const coAuthor = this.coAuthors.find(
            (c) => formatTrailer(coAuthoredByTrailer(c)) === formatTrailer(trailer)
          );
          return html`
            <div class="trailer-line">
              <span>${formatTrailer(trailer)}</span>
              <button
                class="trailer-remove"
                title=${coAuthor ? `Remove ${coAuthor.email}` : 'Turn off sign-off'}
                aria-label=${coAuthor
                  ? `Remove co-author ${coAuthor.name} <${coAuthor.email}>`
                  : 'Turn off sign-off'}
                @click=${() => (coAuthor ? this.handleRemoveCoAuthor(coAuthor) : (this.signOff = false))}
              >
                ✕
              </button>
            </div>
          `;
        })}
      </div>
    `;
  }

  private renderCoAuthorDropdown() {
    return html`
      <div class="coauthor-dropdown" id="coauthor-dropdown">
        <div class="coauthor-dropdown-header">Add co-author</div>
        <div class="coauthor-entry">
          <input
            type="text"
            class="coauthor-input"
            aria-label="Co-author name and email"
            placeholder="Name &lt;email@example.com&gt;"
            .value=${this.coAuthorInput}
            @input=${this.handleCoAuthorInput}
            @keydown=${this.handleCoAuthorKeyDown}
          />
          <button class="coauthor-add-btn" @click=${this.handleAddCoAuthor}>Add</button>
        </div>
        ${this.coAuthorError
          ? html`<div class="coauthor-error" role="alert">${this.coAuthorError}</div>`
          : nothing}
        ${this.loadingSuggestions
          ? html`<div class="coauthor-empty">Loading recent authors…</div>`
          : this.suggestionsError
            ? html`<div class="coauthor-error" role="alert">${this.suggestionsError}</div>`
            : this.visibleSuggestions.length > 0
              ? this.visibleSuggestions.map(
                  (suggestion) => html`
                    <button
                      class="coauthor-suggestion"
                      title="${suggestion.name} <${suggestion.email}>"
                      @click=${() => this.addCoAuthor(suggestion)}
                    >
                      ${suggestion.name}
                      <span class="suggestion-email">&lt;${suggestion.email}&gt;</span>
                    </button>
                  `
                )
              : html`<div class="coauthor-empty">No other recent authors in this repository</div>`}
      </div>
    `;
  }

  /** Open the Git Configuration dialog, where user.name/user.email live. */
  private handleOpenGitConfig(): void {
    window.dispatchEvent(new CustomEvent('open-git-config'));
  }

  private handleOpenAiStagingModal(mode: AiStagingMode): void {
    this.aiStagingMode = mode;
    this.showAiStagingModal = true;
  }

  private handleAiStagingChanged(
    e: CustomEvent<{ commitMessage?: string; description?: string }>,
  ): void {
    if (e.detail?.commitMessage) {
      this.applyGeneratedSubject(e.detail.commitMessage);
      if (e.detail.description) {
        this.description = e.detail.description;
      }
    }
  }

  render() {
    const summaryOverLimit = this.summary.length > this.SUMMARY_LIMIT;
    const identityMissing = this.identityLoaded && !this.hasIdentity;

    return html`
      <div class="header">
        <span>Commit</span>
        <span class="staged-count ${this.stagedCount > 0 ? 'has-staged' : ''}">
          ${this.stagedCount} staged ${this.stagedCount === 1 ? 'file' : 'files'}
        </span>
        <div class="header-actions">
          <button
            class="generate-btn ${this.aiAvailable ? 'ai-ready' : ''}"
            @click=${this.aiAvailable ? this.handleGenerateMessage : this.handleOpenSettings}
            ?disabled=${this.isGenerating || (this.aiAvailable && this.stagedCount === 0)}
            title=${this.aiAvailable
              ? (this.stagedCount === 0 ? 'Stage changes to generate a commit message' : 'Generate commit message using AI')
              : (this.aiUnavailableReason || (this.stagedCount > 0 ? 'Configure an AI provider in Settings' : 'Stage changes and configure AI to generate commit messages'))}
          >
            ${this.isGenerating ? html`
              <svg class="spinner" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <circle cx="12" cy="12" r="10" stroke-dasharray="60" stroke-dashoffset="20"></circle>
              </svg>
            ` : html`
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                <path d="M9.5 2l1 3.5L14 6.5l-3.5 1L9.5 11l-1-3.5L5 6.5l3.5-1z"/>
                <path d="M17 12l.75 2.25L20 15l-2.25.75L17 18l-.75-2.25L14 15l2.25-.75z"/>
                <path d="M6 16l.5 1.5L8 18l-1.5.5L6 20l-.5-1.5L4 18l1.5-.5z"/>
              </svg>
            `}
          </button>
          <button
            class="icon-btn"
            @click=${this.handleSaveTemplate}
            title="Save as template"
            ?disabled=${!this.summary.trim()}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
              <path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z"></path>
              <polyline points="17 21 17 13 7 13 7 21"></polyline>
              <polyline points="7 3 7 8 15 8"></polyline>
            </svg>
          </button>
        </div>
      </div>

      ${this.templates.length > 0 ? html`
        <div class="template-row">
          <select
            class="template-select"
            .value=${this.selectedTemplateId}
            @change=${this.handleTemplateChange}
          >
            <option value="">Select template...</option>
            ${this.templates.map(t => html`
              <option value=${t.id}>${t.name}</option>
            `)}
          </select>
        </div>
      ` : nothing}

      <div class="ai-checks">
        <div class="check-buttons">
          ${this.codeReviewAiAvailable && this.stagedCount > 0 ? html`
            <button
              class="check-btn"
              @click=${this.handleVibeCheck}
              ?disabled=${this.isAnalyzing}
              title="Check staged changes for secrets, complexity, and quality issues"
            >
              ${this.isAnalyzing ? 'Checking...' : html`<svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor"><path d="M8 0a8 8 0 1 0 0 16A8 8 0 0 0 8 0zm3.28 5.78l-4 4a.75.75 0 0 1-1.06 0l-2-2a.75.75 0 1 1 1.06-1.06L6.75 8.19l3.47-3.47a.75.75 0 1 1 1.06 1.06z"/></svg> Vibe Check`}
            </button>
            <button
              class="check-btn"
              @click=${this.handleSuggestSplits}
              ?disabled=${this.isAnalyzingSplit}
              title="Check if staged changes should be split into separate commits"
            >
              ${this.isAnalyzingSplit ? 'Analyzing...' : html`<svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor"><path d="M5 3.25a.25.25 0 0 1 .25-.25h5.5a.25.25 0 0 1 .25.25v5.5a.25.25 0 0 1-.25.25h-5.5a.25.25 0 0 1-.25-.25v-5.5zM5 11.75a.25.25 0 0 1 .25-.25h5.5a.25.25 0 0 1 .25.25v1.5a.25.25 0 0 1-.25.25h-5.5a.25.25 0 0 1-.25-.25v-1.5z"/></svg> Split Check`}
            </button>
          ` : nothing}
          <button
            class="check-btn hunk-split-btn"
            @click=${() => this.handleOpenAiStagingModal('hunk-split')}
            ?disabled=${!this.repositoryPath}
            title="Split diff hunks into atomic commit groups"
          >
            Hunk Split
          </button>
          <button
            class="check-btn fixup-target-btn"
            @click=${() => this.handleOpenAiStagingModal('fixup')}
            ?disabled=${!this.repositoryPath}
            title="Suggest a recent commit to target with fixup!"
          >
            Suggest Fixup Target
          </button>
        </div>

        ${this.codeReviewAiAvailable && this.stagedCount > 0 && this.vibeCheckResult ? html`
            <div class="vibe-result ${this.vibeCheckResult.riskLevel}">
              <div class="vibe-summary" @click=${() => { this.showVibeDetails = !this.showVibeDetails; }}>
                <span class="risk-badge ${this.vibeCheckResult.riskLevel}">${this.vibeCheckResult.riskLevel}</span>
                <span>${this.vibeCheckResult.summary}</span>
              </div>
              ${this.vibeCheckResult.aiAnalysisRan === false ? html`
                <div class="vibe-ai-warning" role="status">
                  AI analysis did not run, so only the secret scan was
                  performed${this.vibeCheckResult.aiError ? html`: ${this.vibeCheckResult.aiError}` : nothing}
                </div>
              ` : nothing}
              ${this.showVibeDetails && this.vibeCheckResult.findings.length > 0 ? html`
                <div class="findings-list">
                  ${this.vibeCheckResult.findings.map(f => html`
                    <div class="finding ${f.severity}">
                      <span class="finding-category">${f.category}</span>
                      <span class="finding-message">${f.message}</span>
                      ${f.filePath ? html`<span class="finding-file">${f.filePath}</span>` : nothing}
                    </div>
                  `)}
                </div>
              ` : nothing}
            </div>
          ` : nothing}

        ${this.codeReviewAiAvailable && this.stagedCount > 0 && this.splitSuggestion?.shouldSplit ? html`
            <div class="split-result">
              <div class="split-header" @click=${() => { this.showSplitDetails = !this.showSplitDetails; }}>
                <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor"><path d="M5 3.25a.25.25 0 0 1 .25-.25h5.5a.25.25 0 0 1 .25.25v5.5a.25.25 0 0 1-.25.25h-5.5a.25.25 0 0 1-.25-.25v-5.5z"/></svg>
                <span>Split into ${this.splitSuggestion.groups.length} commits recommended</span>
                <button class="dismiss-btn" @click=${(e: Event) => { e.stopPropagation(); this.splitSuggestion = null; }}>Dismiss</button>
              </div>
              ${this.showSplitDetails ? html`
                <div class="split-groups">
                  <div class="split-explanation">${this.splitSuggestion.explanation}</div>
                  ${this.splitSuggestion.groups.map(g => html`
                    <div class="split-group">
                      <div class="group-header">
                        <strong>${g.label}</strong>
                        <button class="stage-group-btn" @click=${() => this.handleStageGroup(g.files)}>Stage</button>
                      </div>
                      <div class="group-message">${g.suggestedMessage}</div>
                      <div class="group-files">${g.files.join(', ')}</div>
                    </div>
                  `)}
                </div>
              ` : nothing}
            </div>
          ` : nothing}
      </div>

      ${this.generationError ? html`
        <div class="error">${this.generationError}</div>
      ` : nothing}

      ${this.conventionalMode ? html`
        <div class="conventional-row">
          <select
            class="type-select"
            .value=${this.selectedType}
            @change=${this.handleTypeChange}
          >
            ${this.conventionalTypes.map(t => html`
              <option value=${t.typeName} title=${t.description}>
                ${t.emoji ? `${t.emoji} ` : ''}${t.typeName}
              </option>
            `)}
          </select>
          <input
            type="text"
            class="scope-input"
            placeholder="scope (optional)"
            .value=${this.scope}
            @input=${this.handleScopeInput}
          />
        </div>
      ` : nothing}

      <div class="message-container">
        <textarea
          class="summary-input ${summaryOverLimit ? 'over-limit' : ''}"
          placeholder="${this.conventionalMode ? 'Description (required)' : 'Summary (required)'}"
          rows="1"
          .value=${this.summary}
          @input=${this.handleSummaryInput}
          @keydown=${this.handleKeyDown}
        ></textarea>

        <div class="summary-meta">
          <span class="char-count ${summaryOverLimit ? 'over-limit' : ''}">
            ${this.summary.length}/${this.SUMMARY_LIMIT}
          </span>
          <div class="history-wrapper">
            <button
              class="history-btn"
              @click=${this.handleHistoryToggle}
              title="Recent commit messages"
              ?disabled=${this.commitHistory.length === 0}
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
                <circle cx="12" cy="12" r="10"></circle>
                <polyline points="12 6 12 12 16 14"></polyline>
              </svg>
            </button>
            ${this.showHistory ? html`
              <div class="history-dropdown">
                <div class="history-dropdown-header">
                  <span>Recent messages</span>
                  <button class="history-clear-btn" @click=${this.handleClearHistory}>Clear</button>
                </div>
                ${this.commitHistory.length > 0
                  ? this.commitHistory.map(
                      (msg) => html`
                        <button
                          class="history-item"
                          @click=${() => this.handleHistorySelect(msg)}
                          title=${msg}
                        >
                          ${msg.split('\n')[0]}
                        </button>
                      `
                    )
                  : html`<div class="history-empty">No recent messages</div>`}
              </div>
            ` : nothing}
          </div>
        </div>

        <textarea
          class="description-input"
          placeholder="Body (optional)"
          .value=${this.description}
          @input=${this.handleDescriptionInput}
          @keydown=${this.handleKeyDown}
        ></textarea>
      </div>

      <div class="options-row">
        <label class="amend-toggle">
          <input
            type="checkbox"
            .checked=${this.amend}
            @change=${this.handleAmendToggle}
          />
          Amend${this.amend && this.lastCommit ? ` (${this.lastCommit.shortId})` : ''}
        </label>

        <label class="conventional-toggle">
          <input
            type="checkbox"
            .checked=${this.conventionalMode}
            @change=${this.handleConventionalToggle}
          />
          Conventional
        </label>

        <label
          class="signoff-toggle ${identityMissing ? 'disabled' : ''}"
          title=${identityMissing
            ? 'No git identity configured — set user.name and user.email to sign off'
            : this.hasIdentity
              ? `Add Signed-off-by: ${this.identityName} <${this.identityEmail}>`
              : 'Add a Signed-off-by trailer using your git identity'}
        >
          <input
            type="checkbox"
            .checked=${this.signOff}
            ?disabled=${identityMissing}
            @change=${this.handleSignOffToggle}
          />
          Sign off
        </label>

        <div class="coauthor-wrapper">
          <button
            class="coauthor-btn"
            @click=${this.handleCoAuthorsToggle}
            title="Add Co-authored-by trailers"
            aria-expanded=${this.showCoAuthors ? 'true' : 'false'}
            aria-controls="coauthor-dropdown"
          >
            Co-authors${this.coAuthors.length > 0 ? ` (${this.coAuthors.length})` : ''}
          </button>
          ${this.showCoAuthors ? this.renderCoAuthorDropdown() : nothing}
        </div>
      </div>

      ${identityMissing ? html`
        <div class="trailer-hint" role="status">
          <span>No git identity configured, so commits cannot be signed off.</span>
          <button @click=${this.handleOpenGitConfig}>Configure identity</button>
        </div>
      ` : nothing}

      ${this.renderTrailersPreview()}

      ${this.error ? html`<div class="error">${this.error}</div>` : nothing}
      ${this.success ? html`<div class="success">${this.success}</div>` : nothing}

      <div class="actions">
        <button
          class="commit-btn"
          ?disabled=${!this.canCommit}
          @click=${this.handleCommit}
          title="Commit staged changes (${navigator.platform.includes('Mac') ? '⌘' : 'Ctrl'}+Enter)"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
            <polyline points="20 6 9 17 4 12"></polyline>
          </svg>
          ${this.isCommitting ? 'Committing...' : 'Commit'}
        </button>
      </div>

      ${this.showAiStagingModal
        ? html`
            <gn-ai-staging-modal
              .open=${this.showAiStagingModal}
              .repositoryPath=${this.repositoryPath}
              .stagedCount=${this.stagedCount}
              .mode=${this.aiStagingMode}
              @close=${() => {
                this.showAiStagingModal = false;
              }}
              @staging-changed=${this.handleAiStagingChanged}
            ></gn-ai-staging-modal>
          `
        : nothing}
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-commit-panel': GnCommitPanel;
  }
}
