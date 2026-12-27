import { css, html } from 'lit';
import { customElement, state } from 'lit/decorators.js';
import * as gitService from '../../services/git.service.ts';
import type { SubtreeOperation } from '../../services/git/subtree.ts';
import { sharedStyles } from '../../styles/shared-styles.ts';
import { RefLockController, releaseRefOp, tryAcquireRefOpOrWarn } from '../../utils/ref-lock.ts';
import './gn-modal.ts';
import { GnRepoScopedDialogBase } from './gn-repo-scoped-dialog-base.ts';

@customElement('gn-subtree-dialog')
export class GnSubtreeDialog extends GnRepoScopedDialogBase {
  static styles = [
    sharedStyles,
    css`
      form { display: grid; gap: var(--spacing-md); }
      label { display: grid; gap: var(--spacing-xs); }
      input, select {
        padding: var(--spacing-sm);
        color: var(--color-text-primary);
        background: var(--color-bg-tertiary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
      }
      .squash { display: flex; align-items: center; }
      .error { color: var(--color-error); }
      .result { overflow-wrap: anywhere; }
      .actions { display: flex; justify-content: flex-end; gap: var(--spacing-sm); }
    `,
  ];

  @state() private operation: SubtreeOperation = 'add';
  @state() private subtreePrefix = '';
  @state() private remote = 'origin';
  @state() private branch = 'main';
  @state() private squash = true;
  @state() private busy = false;
  @state() private error = '';
  @state() private result = '';

  private pinnedRepoPath = '';
  private readonly refLock = new RefLockController(this, () => this.pinnedRepoPath);
  private readonly executeSubtree = gitService.runSubtree;

  get pinnedRepositoryPathIfOpen(): string | null {
    return this.open ? this.pinnedRepoPath : null;
  }

  get operationInFlight(): boolean {
    return this.busy;
  }

  override updated(changed: Map<string, unknown>): void {
    super.updated(changed);
    if (changed.has('open') && this.open && !this.busy) {
      this.pinnedRepoPath = this.repositoryPath;
      this.operation = 'add';
      this.subtreePrefix = '';
      this.remote = 'origin';
      this.branch = 'main';
      this.squash = true;
      this.error = '';
      this.result = '';
    }
  }

  private close(event: Event): void {
    event.stopPropagation();
    if (this.busy) {
      this.shadowRoot!.querySelector('gn-modal')!.open = true;
      return;
    }
    this.dispatchEvent(new CustomEvent('close'));
  }

  private async submit(event: Event): Promise<void> {
    event.preventDefault();
    if (this.busy) return;
    const path = this.pinnedRepoPath;
    const prefix = this.subtreePrefix.trim();
    const remote = this.remote.trim();
    const branch = this.branch.trim();
    const operation = this.operation;
    if (!prefix || (operation !== 'split' && (!remote || !branch))) {
      this.error = 'Enter a prefix, remote and branch for this operation.';
      return;
    }
    if (!tryAcquireRefOpOrWarn(path)) return;
    this.busy = true;
    this.error = '';
    this.result = '';
    try {
      const response = await this.executeSubtree(operation, {
        path, prefix, remote, branch, squash: this.squash,
      });
      if (response.success) {
        this.result = operation === 'split'
          ? `Split commit: ${response.data}`
          : `Subtree ${operation} completed.`;
        if (operation === 'push') this.dispatchRepoEvent('subtrees-changed', path);
      } else if (!gitService.isNetworkGateRefusal(response.error)) {
        this.error = response.error?.message ?? 'Subtree operation failed.';
      }
    } catch (error) {
      this.error = error instanceof Error ? error.message : 'Subtree operation failed.';
    } finally {
      this.busy = false;
      releaseRefOp(path);
      // A failed merge may have left conflicts in the index.
      if (operation === 'add' || operation === 'pull') this.dispatchRepoEvent('subtrees-changed', path);
    }
  }

  override render() {
    return html`
      <gn-modal .open=${this.open} modalTitle="Manage Subtrees" @close=${this.close}>
        <form @submit=${this.submit}>
          <label>
            Operation
            <select name="operation" .value=${this.operation} @change=${(event: Event) => {
              this.operation = (event.target as HTMLSelectElement).value as SubtreeOperation;
            }}>
              <option value="add">Add</option>
              <option value="pull">Pull</option>
              <option value="push">Push</option>
              <option value="split">Split</option>
            </select>
          </label>
          <label>
            Prefix
            <input name="prefix" .value=${this.subtreePrefix} placeholder="vendor/library" @input=${(event: Event) => {
              this.subtreePrefix = (event.target as HTMLInputElement).value;
            }}>
          </label>
          ${this.operation !== 'split' ? html`
            <label>
              Remote
              <input name="remote" .value=${this.remote} @input=${(event: Event) => {
                this.remote = (event.target as HTMLInputElement).value;
              }}>
            </label>
            <label>
              Branch
              <input name="branch" .value=${this.branch} @input=${(event: Event) => {
                this.branch = (event.target as HTMLInputElement).value;
              }}>
            </label>
            ${this.operation !== 'push' ? html`
              <label class="squash">
                <input type="checkbox" .checked=${this.squash} @change=${(event: Event) => {
                  this.squash = (event.target as HTMLInputElement).checked;
                }}>
                Squash imported history
              </label>
            ` : ''}
          ` : ''}
          ${this.error ? html`<div class="error" role="alert">${this.error}</div>` : ''}
          ${this.result ? html`<div class="result" role="status">${this.result}</div>` : ''}
          <div class="actions">
            <button type="button" @click=${this.close}>Close</button>
            <button type="submit" ?disabled=${this.busy || this.refLock.busy}>
              ${this.busy ? 'Running...' : 'Run'}
            </button>
          </div>
        </form>
      </gn-modal>
    `;
  }
}
