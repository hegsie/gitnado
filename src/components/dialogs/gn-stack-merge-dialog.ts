/**
 * Merge the bottom request of a stack (roadmap 4.3, #796).
 *
 * Shows what will be merged and which requests move afterwards, merges that one
 * request, then runs the same sync as "Sync PRs" so the rest of the stack is
 * updated only for the dependents in the confirmation screen.
 *
 * The merge and the sync fail separately. Once the merge has landed the dialog
 * only ever retries the sync, so no retry can merge anything twice, and the
 * next request in the stack is never merged from here on its own.
 */

import { html, css, nothing, LitElement } from 'lit';
import { customElement, property, query, state } from 'lit/decorators.js';
import { sharedStyles, buttonStyles } from '../../styles/shared-styles.ts';
import type { PullRequestMergeInfo } from '../../services/git.service.ts';
import {
  getMergeInfoFor,
  getProviderToken,
  mergePullRequestFor,
  type PullRequestProviderTarget,
} from '../../services/pull-request.service.ts';
import {
  bottomRequests,
  commitsMatch,
  planStackPullRequests,
  summarizeStackSync,
  syncStackPullRequests,
  withoutCreating,
  type StackPrOutcome,
  type StackPrStep,
} from '../../services/stack-pr.service.ts';
import { handleExternalLink } from '../../utils/external-link.ts';
import type { Branch, Stack } from '../../types/git.types.ts';
import type { GnModal } from './gn-modal.ts';
import './gn-modal.ts';

type Phase =
  /** Reading the stack's requests and what merging the bottom one involves. */
  | 'loading'
  /** Nothing to confirm: see `message`. */
  | 'unavailable'
  | 'confirm'
  | 'merging'
  | 'syncing'
  /** Merged. `outcomes` or `syncError` says how the rest of the stack went. */
  | 'done';

export interface StackMergeRequest {
  repositoryPath: string;
  stack: Stack;
  branches: Map<string, Branch>;
  target: PullRequestProviderTarget;
}

@customElement('gn-stack-merge-dialog')
export class GnStackMergeDialog extends LitElement {
  static styles = [
    sharedStyles,
    buttonStyles,
    css`
      .body {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
        width: min(520px, 80vw);
        font-size: var(--font-size-sm);
        color: var(--color-text-primary);
      }

      p,
      ul {
        margin: 0;
      }

      ul {
        padding-left: var(--spacing-lg);
      }

      dl {
        display: grid;
        grid-template-columns: max-content 1fr;
        gap: var(--spacing-xs) var(--spacing-md);
        margin: 0;
      }

      dt {
        color: var(--color-text-secondary);
      }

      dd {
        margin: 0;
        min-width: 0;
        overflow-wrap: anywhere;
      }

      .ref {
        font-family: var(--font-family-mono);
      }

      select {
        padding: var(--spacing-xs) var(--spacing-sm);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        background: var(--color-bg-primary);
        color: var(--color-text-primary);
        font-size: var(--font-size-sm);
      }

      .notice {
        padding: var(--spacing-sm);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm);
        background: var(--color-bg-tertiary);
      }

      .notice.error {
        border-color: var(--color-error);
      }

      .notice.warning {
        border-color: var(--color-warning);
      }

      .notice.success {
        border-color: var(--color-success);
      }

      .notice h3 {
        margin: 0 0 var(--spacing-xs);
        font-size: var(--font-size-sm);
        font-weight: var(--font-weight-semibold);
      }

      .muted {
        color: var(--color-text-secondary);
      }
    `,
  ];

  /** The active tab's repository. Everything here runs on the pinned request. */
  @property({ type: String }) repositoryPath = '';

  @state() private phase: Phase = 'loading';
  @state() private message = '';
  @state() private bottoms: StackPrStep[] = [];
  @state() private selected = '';
  @state() private steps: StackPrStep[] = [];
  @state() private projectedSteps: StackPrStep[] = [];
  @state() private info: PullRequestMergeInfo | null = null;
  @state() private method = '';
  /** Why the last attempt did not merge, above the refreshed details. */
  @state() private refusal: string[] = [];
  @state() private refusalTitle = '';
  @state() private outcomes: StackPrOutcome[] = [];
  @state() private syncError: string | null = null;

  @query('gn-modal') private modal!: GnModal;

  private request: StackMergeRequest | null = null;
  /**
   * The request a merge was sent for. Reloading stays on it: if it did land,
   * the plan's bottom is by then the NEXT request, and offering that one under
   * the same button would invite merging it by mistake.
   */
  private attempted: StackPrStep | null = null;
  private isOpen = false;
  private generation = 0;

  public get pinnedRepositoryPathIfOpen(): string | null {
    return this.isOpen ? (this.request?.repositoryPath ?? null) : null;
  }

  public get operationInFlight(): boolean {
    return this.phase === 'merging' || this.phase === 'syncing';
  }

  public async open(request: StackMergeRequest): Promise<void> {
    if (this.isOpen && this.operationInFlight) return;
    this.request = request;
    this.selected = '';
    this.attempted = null;
    this.refusal = [];
    this.outcomes = [];
    this.syncError = null;
    this.isOpen = true;
    this.modal.open = true;
    await this.load();
  }

  public close(): void {
    if (this.operationInFlight) return;
    this.generation++;
    this.isOpen = false;
    this.modal.open = false;
  }

  private handleModalClose(): void {
    if (this.operationInFlight) {
      // The modal has already hidden itself. A merge on its way to the
      // provider cannot be called back, so keep its result in view.
      this.modal.open = true;
      return;
    }
    this.close();
  }

  private get noun(): string {
    return this.request?.target.itemNoun ?? 'pull request';
  }

  private label(number: number): string {
    return `${this.request?.target.provider === 'gitlab' ? '!' : '#'}${number}`;
  }

  private unavailable(message: string): void {
    this.message = message;
    this.phase = 'unavailable';
  }

  /** Read the plan and the bottom request again. Changes nothing. Returns true if this load completed without being superseded. */
  private async load(): Promise<boolean> {
    const request = this.request;
    if (!request) return false;
    const gen = ++this.generation;
    const { target, stack, branches } = request;
    this.phase = 'loading';
    this.info = null;
    try {
      const token = await getProviderToken(target);
      if (gen !== this.generation) return false;
      if (!token) {
        this.unavailable(`Connect a ${target.providerName} account to merge ${target.itemNounPlural}.`);
        return true;
      }
      const plan = await planStackPullRequests(stack, branches, target, token);
      if (gen !== this.generation) return false;
      if (!plan.success || !plan.data) {
        this.unavailable(`Could not read ${target.itemNounPlural} from ${target.providerName}: ${plan.error?.message ?? 'Unknown error'}`);
        return true;
      }
      this.bottoms = bottomRequests(stack, plan.data);
      const step = this.attempted ?? this.bottoms.find((s) => s.branch === this.selected) ?? this.bottoms[0];
      if (!step?.existing) {
        this.unavailable(`No open ${target.itemNoun} at the bottom of the stack on ${stack.base}. Use Sync ${target.provider === 'gitlab' ? 'MRs' : 'PRs'} to open one.`);
        return true;
      }
      this.selected = step.branch;
      const info = await getMergeInfoFor(target, token, step.existing.number);
      if (gen !== this.generation) return false;
      if (!info.success || !info.data) {
        this.unavailable(`Could not read ${target.itemNoun} ${this.label(step.existing.number)}: ${info.error?.message ?? 'Unknown error'}`);
        return true;
      }
      // On recovery keep the original dependency preview. A fresh plan may
      // already have removed the merged parent and promoted its children.
      if (info.data.state !== 'merged' || !this.attempted) {
        const projected = await planStackPullRequests(stack, branches, target, token, step.branch);
        if (gen !== this.generation) return false;
        if (!projected.success || !projected.data) {
          this.unavailable(`Could not project post-merge ${target.itemNounPlural} from ${target.providerName}: ${projected.error?.message ?? 'Unknown error'}`);
          return true;
        }
        this.steps = plan.data;
        this.projectedSteps = projected.data;
      }
      if (info.data.state === 'merged' && (!commitsMatch(info.data.headSha, branches.get(step.branch)?.targetOid)
        || info.data.sourceBranch !== step.branch || info.data.targetBranch !== stack.base)) {
        this.unavailable('The merged request differs from the stack you confirmed. Review the stack before syncing.');
        return true;
      }
      this.info = info.data;
      if (!info.data.methods.some((m) => m.id === this.method)) {
        this.method = info.data.methods[0]?.id ?? '';
      }
      this.phase = 'confirm';
      return true;
    } catch (err) {
      if (gen !== this.generation) return false;
      this.unavailable(err instanceof Error ? err.message : 'Unknown error');
      return true;
    }
  }

  private get blockers(): string[] {
    const { info, request } = this;
    if (!info || !request) return [];
    if (info.state === 'closed') return ['It was closed without being merged.'];
    if (info.sourceBranch !== this.selected || !commitsMatch(request.branches.get(this.selected)?.targetOid, info.headSha)) {
      return [`Your local ${this.selected} is not the commit being merged. Synchronize it and reopen the dialog.`];
    }
    if (!info.baseSha) return ['The target commit could not be verified.'];
    if (info.targetBranch !== request.stack.base) {
      return [
        `It targets ${info.targetBranch}, but this stack is based on ${request.stack.base}. Sync the stack first.`,
        ...info.blockers,
      ];
    }
    return info.blockers;
  }

  private get canMerge(): boolean {
    return this.phase === 'confirm' && this.info?.state === 'open' && this.blockers.length === 0 && !!this.method;
  }

  private async handleMerge(): Promise<void> {
    const { info, request } = this;
    if (!info || !request || !this.canMerge) return;
    this.phase = 'merging';
    this.refusal = [];
    this.attempted = this.bottoms.find((s) => s.branch === this.selected) ?? this.attempted;
    let refusal: string[];
    let title = 'It was not merged';
    try {
      const token = await getProviderToken(request.target);
      const result = await mergePullRequestFor(
        request.target,
        token,
        info.number,
        {
          headSha: info.headSha,
          ...(info.baseSha ? { baseSha: info.baseSha } : {}),
          sourceBranch: info.sourceBranch,
          targetBranch: info.targetBranch,
        },
        this.method,
      );
      const status = result.data?.status;
      if (result.success && (status === 'merged' || status === 'alreadyMerged')) {
        await this.syncRest();
        return;
      }
      if (status === 'unconfirmed') title = 'The merge is not confirmed';
      refusal = result.success && result.data
        ? result.data.messages
        : [result.error?.message ?? 'Unknown error'];
    } catch (err) {
      refusal = [err instanceof Error ? err.message : 'Unknown error'];
    }
    // Whatever stopped it, what the user confirmed is out of date: read it
    // again and ask again. If the merge did land after all, that read shows it.
    const reloaded = await this.load();
    if (!reloaded || !this.isOpen || this.request !== request) return;
    if (this.info?.state === 'merged') return;
    this.refusal = refusal;
    this.refusalTitle = title;
  }

  /** Retarget what was above the merged request and rewrite the stack tables. */
  private async syncRest(): Promise<void> {
    const request = this.request;
    if (!request) return;
    const { target, stack, branches, repositoryPath } = request;
    this.phase = 'syncing';
    this.syncError = null;
    try {
      const token = await getProviderToken(target);
      const plan = await planStackPullRequests(stack, branches, target, token, this.selected);
      if (plan.success && plan.data) {
        const confirmed = this.dependents;
        const allowed = new Set<string>();
        for (const { step, into } of confirmed) {
          const fresh = plan.data.find((candidate) => candidate.branch === step.branch);
          const before = step.existing!;
          const current = fresh?.existing;
          // A retry may already have applied this exact base change.
          if (!fresh || !current || current.number !== before.number || fresh.base !== into
            || !commitsMatch(current.headSha, before.headSha)
            || (current.targetBranch !== before.targetBranch && current.targetBranch !== into)) {
            throw new Error(`${step.branch} changed since confirmation. Review the new plan in Sync PRs.`);
          }
          allowed.add(step.branch);
        }
        // Keep siblings available as links in the table without updating them.
        const steps = withoutCreating(plan.data, target.itemNoun).map((step): StackPrStep =>
          allowed.has(step.branch) ? step : { ...step, action: 'skip' });
        this.outcomes = await syncStackPullRequests(repositoryPath, stack, branches, steps, target, token);
      } else {
        this.syncError = plan.error?.message ?? 'Unknown error';
      }
    } catch (err) {
      this.syncError = err instanceof Error ? err.message : 'Unknown error';
    }
    this.phase = 'done';
    this.dispatchEvent(new CustomEvent('stack-merged', {
      detail: { repositoryPath },
      bubbles: true,
      composed: true,
    }));
  }

  private handleSelect(e: Event): void {
    this.selected = (e.target as HTMLSelectElement).value;
    this.attempted = null;
    this.refusal = [];
    void this.load();
  }

  /** The requests above the selected one, and where each will point. */
  private get dependents(): Array<{ step: StackPrStep; into: string }> {
    const projectedByBranch = new Map(this.projectedSteps.map((s) => [s.branch, s]));
    const above = new Set([this.selected]);
    return this.steps.flatMap((step) => {
      if (step.branch === this.selected || !above.has(step.base)) return [];
      above.add(step.branch);
      if (!step.existing) return [];
      const into = projectedByBranch.get(step.branch)?.base
        ?? (step.base === this.selected ? this.request!.stack.base : step.base);
      return [{ step, into }];
    });
  }

  private renderNotice(kind: 'error' | 'warning', title: string, lines: string[]) {
    if (lines.length === 0) return nothing;
    return html`
      <div class="notice ${kind}" role=${kind === 'error' ? 'alert' : 'status'}>
        <h3>${title}</h3>
        <ul>${lines.map((line) => html`<li>${line}</li>`)}</ul>
      </div>
    `;
  }

  private renderConfirm() {
    const { info, request } = this;
    if (!info || !request) return nothing;
    const { target } = request;
    const busy = this.phase === 'merging';
    const warnings = [...info.warnings];
    const dependents = this.dependents;
    const isMerged = info.state === 'merged';
    return html`
      ${this.renderNotice('error', this.refusalTitle, this.refusal)}
      <dl>
        <dt>${target.provider === 'gitlab' ? 'Merge request' : 'Pull request'}</dt>
        <dd>
          ${this.bottoms.length > 1
            ? html`
                <select class="bottom-select" aria-label="Bottom ${target.itemNoun}" ?disabled=${busy} @change=${this.handleSelect}>
                  ${this.bottoms.map((s) => html`
                    <option value=${s.branch} ?selected=${s.branch === this.selected}>
                      ${this.label(s.existing!.number)} ${s.existing!.title}
                    </option>
                  `)}
                </select>
              `
            : nothing}
          <a href=${info.url} class="request-link" @click=${handleExternalLink}>${this.label(info.number)} ${info.title}</a>
        </dd>
        <dt>Provider</dt>
        <dd>${target.providerName}, ${target.repoLabel}</dd>
        <dt>Merge</dt>
        <dd class="merge-refs">
          <span class="ref">${info.sourceBranch}</span> (<span class="ref">${info.headSha.slice(0, 7)}</span>)
          into <span class="ref">${info.targetBranch}</span> ${info.baseSha ? html`(<span class="ref">${info.baseSha.slice(0, 7)}</span>)` : nothing}
        </dd>
        ${isMerged || info.methods.length === 0
          ? nothing
          : html`
              <dt><label for="merge-method">Method</label></dt>
              <dd>
                <select
                  id="merge-method"
                  ?disabled=${busy}
                  @change=${(e: Event) => { this.method = (e.target as HTMLSelectElement).value; }}
                >
                  ${info.methods.map((m) => html`<option value=${m.id} ?selected=${m.id === this.method}>${m.label}</option>`)}
                </select>
              </dd>
            `}
      </dl>
      ${isMerged
        ? html`<div class="notice success" role="status">It is already merged. The rest of the stack still has to be updated.</div>`
        : html`
            ${this.renderNotice('error', `${target.providerName} will not merge this yet`, this.blockers)}
            ${this.renderNotice('warning', 'Before you merge', warnings)}
          `}
      ${dependents.length > 0
        ? html`
            <div class="dependents">
              <p>${isMerged ? 'Updating the stack will:' : 'Then, without merging them:'}</p>
              <ul>
                ${dependents.map(({ step, into }) => html`
                  <li>
                    ${this.label(step.existing!.number)} <span class="ref">${step.branch}</span>:
                    ${step.existing!.targetBranch === into
                      ? 'update the stack table'
                      : html`retarget from <span class="ref">${step.existing!.targetBranch}</span> to <span class="ref">${into}</span>`}
                  </li>
                `)}
              </ul>
            </div>
          `
        : html`<p class="muted">No other ${target.itemNoun} depends on it.</p>`}
    `;
  }

  private renderDone() {
    const { info, request } = this;
    if (!info || !request) return nothing;
    const failed = this.outcomes.filter((o) => !o.ok);
    const landed = this.outcomes.filter((o) => o.action !== 'skip');
    return html`
      <div class="notice success" role="status">
        ${this.label(info.number)} is merged into <span class="ref">${info.targetBranch}</span>.
      </div>
      ${this.syncError || failed.length > 0
        ? this.renderNotice('error', 'The rest of the stack is not fully updated', this.syncError
            ? [this.syncError]
            : failed.map((o) => `${o.branch}: ${o.error}`))
        : nothing}
      ${landed.length > 0 && !this.syncError
        ? html`<p class="sync-summary">${summarizeStackSync(landed, this.noun).message}</p>`
        : nothing}
      <p class="muted">
        Your local branches have not moved. Pull ${info.targetBranch}, then use Restack to bring them up to date.
      </p>
    `;
  }

  private renderBody() {
    switch (this.phase) {
      case 'loading':
        return html`<p role="status">Checking the stack’s ${this.noun}s…</p>`;
      case 'unavailable':
        return html`
          ${this.renderNotice('error', this.refusalTitle, this.refusal)}
          <div class="notice error" role="alert">${this.message}</div>
        `;
      case 'syncing':
        return html`<p role="status">Merged. Updating the rest of the stack…</p>`;
      case 'done':
        return this.renderDone();
      default:
        return this.renderConfirm();
    }
  }

  private renderFooter() {
    if (this.phase === 'done') {
      const incomplete = this.syncError !== null || this.outcomes.some((o) => !o.ok);
      return html`
        ${incomplete
          ? html`<button class="btn btn-primary retry-sync-btn" @click=${() => void this.syncRest()}>Retry Update</button>`
          : nothing}
        <button class="btn ${incomplete ? 'btn-secondary' : 'btn-primary'} done-btn" @click=${this.close}>Close</button>
      `;
    }
    const cancel = html`
      <button class="btn btn-secondary cancel-btn" ?disabled=${this.operationInFlight} @click=${this.close}>Cancel</button>
    `;
    if (this.phase === 'unavailable') {
      return html`${cancel}<button class="btn btn-primary reload-btn" @click=${() => void this.load()}>Retry</button>`;
    }
    if (this.phase === 'confirm' && this.info?.state === 'merged') {
      return html`${cancel}<button class="btn btn-primary retry-sync-btn" @click=${() => void this.syncRest()}>Update the Stack</button>`;
    }
    return html`
      ${cancel}
      ${this.phase === 'confirm' && this.blockers.length > 0
        ? html`<button class="btn btn-secondary reload-btn" @click=${() => void this.load()}>Check Again</button>`
        : nothing}
      <button class="btn btn-primary merge-btn" ?disabled=${!this.canMerge} @click=${() => void this.handleMerge()}>
        ${this.phase === 'merging' ? 'Merging…' : this.info ? `Merge ${this.label(this.info.number)}` : 'Merge'}
      </button>
    `;
  }

  render() {
    return html`
      <gn-modal modalTitle="Merge the Bottom of the Stack" @close=${this.handleModalClose}>
        <div class="body" aria-busy=${this.phase === 'loading' || this.operationInFlight ? 'true' : 'false'}>
          ${this.renderBody()}
        </div>
        <div slot="footer">${this.renderFooter()}</div>
      </gn-modal>
    `;
  }
}

declare global {
  interface HTMLElementTagNameMap {
    'gn-stack-merge-dialog': GnStackMergeDialog;
  }
}
