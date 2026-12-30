import { LitElement, html, css, nothing, type PropertyValues, type TemplateResult } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import { localized, msg, str } from '@lit/localize';
import {
  settingsStore,
  getGraphColorSchemes,
  clampDiffContextLines,
  getDiffWhitespaceModes,
  MIN_DIFF_CONTEXT_LINES,
  MAX_DIFF_CONTEXT_LINES,
  type Theme,
  type FontSize,
  type Density,
  type GraphColorScheme,
  type PushGuardrailMode,
  type PushGuardrailScope,
} from '../../stores/settings.store.ts';
import type { DiffWhitespaceMode } from '../../types/api.types.ts';
import { supportedLocales, resolveLocale, type Locale } from '../../i18n/index.ts';
import { sharedStyles } from '../../styles/shared-styles.ts';
import {
  getAppVersion,
  checkForUpdate,
  downloadAndInstallUpdate,
} from '../../services/update.service.ts';
import { openCloneDestinationDialog, openDialog, showConfirm } from '../../services/dialog.service.ts';
import * as aiService from '../../services/ai.service.ts';
import * as localAiService from '../../services/local-ai.service.ts';
import * as mcpService from '../../services/mcp.service.ts';
import '../mcp/gn-mcp-write-settings.ts';
import '../mcp/gn-mcp-clients.ts';
import '../mcp/gn-mcp-external-servers.ts';
import './gn-ai-routing-ledger.ts';
import type { GnAiRoutingLedger } from './gn-ai-routing-ledger.ts';
import * as gitService from '../../services/git.service.ts';
import { isOverlayOpen } from '../../utils/overlay-stack.ts';
import type { MergeToolInfo, AvailableDiffTool } from '../../services/git.service.ts';
import { avatarBlockedExplanation, GRAVATAR_HOST } from '../../utils/avatar-policy.ts';
import { showToast } from '../../services/notification.service.ts';
import { repositoryStore } from '../../stores/repository.store.ts';
import { providerNetworkBlockReason } from '../../services/ai.service.ts';
import type { AiNetworkPolicy, AiProviderInfo, AiProviderType } from '../../services/ai.service.ts';
import { emitSecuritySettings } from '../../services/security-sync.service.ts';
import type { SystemCapabilities, ModelEntry, DownloadedModel, DownloadProgress, LocalModelStatus } from '../../services/local-ai.service.ts';
import type { McpStatus } from '../../services/mcp.service.ts';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { safeUnlisten } from '../../services/tauri-api.ts';
import '../common/gn-toggle.ts';

/**
 * How a provider's state reads in the picker.
 *
 * "Not probed" is its own answer, distinct from "Unavailable": with offline
 * mode on (or the provider's host outside the allowlist) the backend
 * deliberately does not reach out to find out, so the list still renders —
 * which is what lets the user get to the switch that turns the cloud provider
 * off — without a request leaving the machine. Calling that "Unavailable"
 * would be telling the user their provider is broken.
 *
 * Which of those two policies refused has to be said, not guessed. The backend
 * sets `probed` from `provider_network_allowed` -> `security::endpoint_allowed`
 * (`src-tauri/src/services/ai/mod.rs`), which is false for EITHER offline mode
 * or a remote allowlist that does not name the provider's host — so a label
 * that always blamed offline mode told a user with offline mode switched off
 * to go turn off a setting they had never enabled, while the allowlist that
 * actually refused went unnamed. Every sibling surface splits these two
 * (`gn-pull-request-list`, `gn-account-repo-picker`, `aiBlockedResult` in
 * `ai.service.ts`) and words the second one "remote allowlist", which is what
 * the Security tab calls it; this one now does too.
 *
 * It names the policy by RE-EVALUATING the live one against the provider's own
 * endpoint (`providerNetworkBlockReason`), not by reading a single flag. This
 * screen is one scrolling page: Security sits directly above AI Features, and
 * `probed` is a backend answer fetched once while `offlineMode` is a switch the
 * user can flip in the row above. Pairing the two produced the same complaint
 * inverted — the instant offline mode went off, a provider still marked
 * unprobed started blaming a remote allowlist that did not exist. Both halves
 * now come from one evaluation of one live policy, which is what
 * `avatarFetchBlockReason` and `aiBlockedResult` already do.
 *
 * That leaves a third answer: unprobed, and nothing currently refusing it. That
 * is the state between flipping the setting and the fresh verdict arriving (see
 * `refreshProvidersForSecurityChange`), and it says only "(Not checked)" —
 * naming a policy that is switched off would be the bug again, and calling it
 * "(Unavailable)" would tell the user their provider is broken.
 */
export function providerStatusLabel(
  provider: AiProviderInfo,
  policy: AiNetworkPolicy = settingsStore.getState(),
): string {
  if (provider.available) return msg('(Available)');
  if (provider.requiresApiKey && !provider.hasApiKey) return msg('(API key required)');
  // Compared against `false` rather than truthiness so a payload without the
  // field (an older backend) keeps reading "(Unavailable)" instead of claiming
  // nothing was checked.
  if (provider.probed === false) {
    switch (providerNetworkBlockReason(provider.endpoint, policy, provider.providerType)) {
      case 'offline':
        return msg('(Not checked - offline)');
      case 'allowlist':
        return msg('(Not checked - not in your remote allowlist)');
      default:
        return msg('(Not checked)');
    }
  }
  return msg('(Unavailable)');
}

@customElement('gn-settings-dialog')
@localized()
export class GnSettingsDialog extends LitElement {
  static styles = [
    sharedStyles,
    css`
      :host {
        display: flex;
        flex-direction: column;
        box-sizing: border-box;
        width: 100%;
        height: 100%;
        overflow: clip;
        container-type: inline-size;
      }

      [hidden] {
        display: none !important;
      }

      .settings-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 16px;
        padding: 16px 24px;
        border-bottom: 1px solid var(--border-color);
        flex-shrink: 0;
        flex-wrap: wrap;
      }

      h1 {
        margin: 0;
        color: var(--text-primary);
        font-size: 20px;
      }

      .settings-search {
        display: flex;
        align-items: center;
        gap: 6px;
      }

      .settings-search input[type="search"] {
        padding: 6px 10px;
        border: 1px solid var(--border-color);
        border-radius: 4px;
        background: var(--input-background);
        color: var(--text-primary);
        font-size: 13px;
        width: 240px;
        max-width: 100%;
      }

      .search-clear-btn {
        padding: 5px 10px;
        font-size: 12px;
      }

      .settings-body {
        display: flex;
        flex: 1;
        min-height: 0;
        overflow: clip;
      }

      .settings-nav {
        width: 52px;
        flex-shrink: 0;
        overflow-y: auto;
        padding: 12px 6px;
        border-right: 1px solid var(--border-color);
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 4px;
      }

      .nav-item {
        position: relative;
        display: flex;
        align-items: center;
        justify-content: center;
        width: 36px;
        height: 36px;
        padding: 0;
        border: none;
        border-radius: 6px;
        background: transparent;
        color: var(--text-secondary);
        cursor: pointer;
        flex-shrink: 0;
      }

      .nav-item svg {
        width: 18px;
        height: 18px;
        flex-shrink: 0;
      }

      .nav-item:hover {
        background: var(--button-hover-background, var(--color-bg-hover));
        color: var(--text-primary);
      }

      .nav-item.active {
        background: var(--color-bg-tertiary, var(--button-background));
        color: var(--accent-color, var(--text-primary));
      }

      .nav-item-badge {
        position: absolute;
        top: 6px;
        right: 6px;
        width: 7px;
        height: 7px;
        border-radius: 50%;
        background: var(--accent-color, var(--color-primary));
      }

      .settings-main {
        flex: 1;
        min-width: 0;
        overflow-y: auto;
        padding: 24px 32px;
      }

      @container (max-width: 720px) {
        .settings-body {
          flex-direction: column;
        }

        .settings-nav {
          width: 100%;
          flex-direction: row;
          justify-content: flex-start;
          overflow-x: auto;
          overflow-y: hidden;
          border-right: none;
          border-bottom: 1px solid var(--border-color);
          padding: 6px 12px;
        }

        .settings-main {
          padding: 16px;
        }
      }

      @container (max-width: 600px) {
        .setting-row {
          flex-wrap: wrap;
        }
      }

      .settings-content {
        display: flex;
        flex-direction: column;
        gap: 28px;
        max-width: 820px;
      }

      .search-empty {
        padding: 32px 0;
        text-align: center;
        color: var(--text-secondary);
        font-size: 13px;
        max-width: 820px;
      }

      .repo-scope-path {
        font-size: 11px;
        color: var(--text-secondary);
        font-family: var(--font-family-mono, monospace);
      }

      .settings-section {
        display: flex;
        flex-direction: column;
        gap: 12px;
      }

      .section-title {
        font-size: 14px;
        font-weight: 600;
        color: var(--text-primary);
        border-bottom: 1px solid var(--border-color);
        padding-bottom: 8px;
      }

      .setting-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 16px;
      }

      .setting-label {
        display: flex;
        flex-direction: column;
        gap: 2px;
      }

      .setting-name {
        font-size: 13px;
        color: var(--text-primary);
      }

      .setting-description {
        font-size: 11px;
        color: var(--text-secondary);
      }

      /* A setting another setting has taken away: dimmed, with the reason
         spelled out under it rather than left for the user to guess. */
      .setting-row.setting-unavailable .setting-label {
        opacity: 0.6;
      }

      .setting-unavailable-reason {
        font-size: 11px;
        color: var(--color-warning);
      }

      select, input[type="text"], input[type="number"] {
        padding: 6px 10px;
        border: 1px solid var(--border-color);
        border-radius: 4px;
        background: var(--input-background);
        color: var(--text-primary);
        font-size: 13px;
        min-width: 150px;
      }

      select:focus, input:focus {
        outline: none;
        border-color: var(--accent-color);
      }

      input[type="checkbox"] {
        width: 16px;
        height: 16px;
        accent-color: var(--accent-color);
      }

      .footer {
        display: flex;
        justify-content: flex-end;
        gap: 8px;
        padding-top: 16px;
        margin-top: 24px;
        border-top: 1px solid var(--border-color);
        max-width: 820px;
      }

      button {
        padding: 8px 16px;
        border-radius: 4px;
        font-size: 13px;
        cursor: pointer;
        border: 1px solid var(--border-color);
        background: var(--button-background);
        color: var(--text-primary);
      }

      button:hover {
        background: var(--button-hover-background);
      }

      button.primary {
        background: var(--accent-color);
        border-color: var(--accent-color);
        color: white;
      }

      button.primary:hover {
        opacity: 0.9;
      }

      button.danger {
        color: var(--error-color);
      }

      .version-info {
        display: flex;
        flex-direction: column;
        gap: 8px;
      }

      .version-text {
        font-size: 13px;
        color: var(--text-secondary);
      }

      .version-number {
        font-weight: 600;
        color: var(--text-primary);
      }

      .update-status {
        font-size: 12px;
        color: var(--text-secondary);
      }

      .update-status.available {
        color: var(--accent-color);
      }

      .check-update-btn {
        padding: 4px 8px;
        font-size: 12px;
        min-width: auto;
      }

      .progress-bar {
        height: 4px;
        background: var(--border-color);
        border-radius: 2px;
        overflow: hidden;
        margin-top: 8px;
      }

      .progress-fill {
        height: 100%;
        background: var(--accent-color);
        transition: width 0.2s ease;
      }

      .progress-text {
        font-size: 11px;
        color: var(--text-secondary);
        margin-top: 4px;
      }

      button:disabled {
        opacity: 0.5;
        cursor: not-allowed;
      }

      .error-text {
        font-size: 11px;
        color: var(--error-color);
        margin-top: 4px;
      }

      /* The About row lays its status out inline next to the version, so the
         shared .error-text top margin would drop it off the baseline. */
      .error-text.update-error {
        margin-top: 0;
        font-size: 12px;
      }

      .mcp-token-controls {
        display: flex;
        align-items: center;
        justify-content: flex-end;
        flex-wrap: wrap;
        gap: 8px;
      }

      .mcp-token-value {
        font-family: monospace;
        font-size: 12px;
        color: var(--text-primary);
        background: var(--input-background);
        border: 1px solid var(--border-color);
        border-radius: 4px;
        padding: 4px 8px;
        max-width: 280px;
        overflow-wrap: anywhere;
      }

      .mcp-client-config {
        margin: 0;
        padding: 8px 10px;
        background: var(--input-background);
        border: 1px solid var(--border-color);
        border-radius: 4px;
        font-family: monospace;
        font-size: 11px;
        color: var(--text-secondary);
        overflow-x: auto;
        white-space: pre;
      }

      .status-indicator {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        font-size: 11px;
        padding: 2px 6px;
        border-radius: 4px;
      }

      .status-indicator.configured {
        color: var(--success-color, #22c55e);
        background: rgba(34, 197, 94, 0.1);
      }

      .status-indicator.not-configured {
        color: var(--text-secondary);
        background: var(--border-color);
      }

      .status-indicator.testing {
        color: var(--accent-color);
      }

      .status-dot {
        width: 6px;
        height: 6px;
        border-radius: 50%;
        background: currentColor;
      }

      .provider-status-row {
        display: flex;
        align-items: center;
        gap: 8px;
        margin-top: 4px;
      }

      .color-scheme-preview {
        display: flex;
        gap: 2px;
        margin-left: 8px;
      }

      .color-swatch {
        width: 12px;
        height: 12px;
        border-radius: 2px;
      }

      .auto-scheme-note {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        padding: 1px 6px;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-sm, 4px);
        font-size: 11px;
        color: var(--color-text-secondary);
        white-space: nowrap;
      }

      /* Forced colors would flatten every swatch to the same system color,
         turning the palette preview into a row of identical squares. These
         squares ARE the information, so opt them out and outline them. */
      @media (forced-colors: active) {
        .color-swatch {
          forced-color-adjust: none;
          border: 1px solid CanvasText;
        }

        .auto-scheme-note {
          border-color: CanvasText;
        }
      }

      .path-input-group {
        display: flex;
        gap: 6px;
        align-items: center;
      }

      .path-input-group input[type="text"] {
        min-width: 220px;
      }

      .browse-button {
        padding: 6px 10px;
        font-size: 12px;
        white-space: nowrap;
      }
    `,
  ];

  @state() private language: Locale = 'en';
  @state() private theme: Theme = 'dark';
  @state() private appVersion = '';
  @state() private updateStatus:
    | 'idle'
    | 'checking'
    | 'available'
    | 'up-to-date'
    | 'failed' = 'idle';
  /** Why the last check did not produce an answer — a security-gate refusal
   * naming the setting that refused it, or the backend's error. */
  @state() private updateError: string | null = null;
  @state() private resetting = false;
  @state() private latestVersion = '';
  @state() private installingUpdate = false;
  @state() private fontSize: FontSize = 'medium';
  @state() private density: Density = 'comfortable';
  @state() private graphColorScheme: GraphColorScheme = 'default';
  @state() private graphColorSchemeAuto = true;
  @state() private systemHighContrast = false;
  @state() private defaultBranchName = 'main';
  @state() private defaultClonePath = '';
  @state() private showAvatars = false;
  @state() private showCommitSize = true;
  @state() private wordWrap = true;
  @state() private diffIgnoreWhitespace: DiffWhitespaceMode = 'none';
  @state() private diffContextLines = 3;
  @state() private confirmBeforeDiscard = true;
  @state() private openLastRepository = true;
  @state() private openLaunchpadOnStartup = false;
  @state() private launchpadDirectReviewsOnly = true;
  @state() private launchpadOpenReposOnly = false;
  @state() private offlineMode = false;
  @state() private confirmNetworkOps = false;
  @state() private remoteAllowlist: string[] = [];
  @state() private autoStashOnCheckout = false;
  @state() private alwaysSignOff = false;
  @state() private staleBranchDays = 90;
  @state() private pushGuardrail: PushGuardrailMode = 'warn';
  @state() private pushGuardrailScope: PushGuardrailScope = 'agent';
  @state() private agentBranchPattern = 'agent/*';
  @state() private networkOperationTimeout = 300;

  // Network & sync settings
  @state() private autoFetchInterval = 0;
  @state() private fetchOnFocus = false;

  // System tray settings
  @state() private minimizeToTray = false;
  @state() private showNativeNotifications = true;

  // AI settings
  @state() private aiProviders: AiProviderInfo[] = [];
  @state() private activeProvider: AiProviderType | null = null;
  @state() private aiError: string | null = null;
  @state() private localAiError: string | null = null;
  @state() private testingProvider: AiProviderType | null = null;
  @state() private providerTestStatus: Record<string, 'untested' | 'success' | 'failed'> = {};
  @state() private apiKeyInputs: Record<string, string> = {};

  // Local AI settings
  @state() private systemCapabilities: SystemCapabilities | null = null;
  @state() private availableModels: ModelEntry[] = [];
  @state() private downloadedModels: DownloadedModel[] = [];
  @state() private downloadProgress: Record<string, DownloadProgress> = {};
  @state() private localModelStatus: LocalModelStatus = 'unloaded';
  @state() private loadedModelName: string | null = null;
  @state() private loadingModelId: string | null = null;
  @state() private recommendedModel: ModelEntry | null = null;

  // MCP settings
  @state() private mcpStatus: McpStatus = {
    running: false,
    port: 3001,
    url: null,
    lastError: null,
  };
  @state() private mcpPort = 3001;
  private persistedMcpPort = 3001;
  @state() private mcpEnabled = false;
  @state() private mcpToggling = false;
  @state() private mcpError: string | null = null;
  /** Bearer token required by every MCP request. Treated as a secret: masked unless revealed. */
  @state() private mcpToken = '';
  @state() private mcpTokenRevealed = false;
  @state() private mcpRegenerating = false;
  /**
   * Origins the backend enforces on the MCP request path. Carried through every
   * save so persisting the port or the enabled flag cannot wipe the list.
   */
  @state() private mcpAllowedOrigins: string[] = [];

  // Event listener cleanup
  private downloadProgressUnlisten: UnlistenFn | null = null;
  private downloadCompleteUnlisten: UnlistenFn | null = null;
  private downloadErrorUnlisten: UnlistenFn | null = null;

  // External tools settings
  @state() private externalToolsRepoPath = '';
  @state() private mergeToolName: string | null = null;
  @state() private mergeToolCmd: string | null = null;
  @state() private availableMergeTools: MergeToolInfo[] = [];
  @state() private diffToolName: string | null = null;
  @state() private diffToolCmd: string | null = null;
  @state() private availableDiffTools: AvailableDiffTool[] = [];
  @state() private loadingTools = false;

  // Monotonic write tokens. Only the newest write for a tool owns its controls,
  // so a slow failure can no longer roll the UI back over a newer save that
  // already landed.
  private mergeToolWriteToken = 0;
  private diffToolWriteToken = 0;
  private mcpSaveToken = 0;
  @state() private mcpLoading = true;
  private mcpSaveQueue: Promise<void> = Promise.resolve();

  /** Same guard for the provider listing, which the security settings can now
   * re-request while an earlier request is still in flight. */
  private aiProvidersLoadToken = 0;
  private providerSelectionEpoch = 0;
  private localLoadingPollTimer: ReturnType<typeof setInterval> | null = null;
  private localLoadingRefreshInFlight = false;
  private localAiLoadToken = 0;
  private providerTestTokens: Partial<Record<AiProviderType, number>> = {};
  @state() private savingProvider = false;

  private settingsUnsubscribe: (() => void) | null = null;
  private repositoryUnsubscribe: (() => void) | null = null;
  private externalToolsLoadToken = 0;

  // Integrated center-pane navigation and search state
  @property({ type: Boolean }) active = false;
  @property({ type: String }) availableUpdateVersion: string | null = null;
  @state() private searchQuery = '';
  @state() private activeSection = 'appearance';
  private wasSearchFiltering = false;

  connectedCallback(): void {
    super.connectedCallback();
    this.loadSettings();
    // Settings stays mounted in its own tab while the user works in repository
    // tabs (e.g., toggling diff word wrap or OS high contrast), so mirror every
    // store update rather than letting fields drift out of date.
    this.settingsUnsubscribe = settingsStore.subscribe(() => {
      this.loadSettings();
    });
    this.loadVersion();
    this.loadAiProviders();
    this.loadExternalToolsConfig();
    let repoPath = repositoryStore.getState().getActiveRepository()?.repository.path;
    this.repositoryUnsubscribe = repositoryStore.subscribe((state) => {
      const nextPath = state.getActiveRepository()?.repository.path;
      if (nextPath === repoPath) return;
      repoPath = nextPath;
      this.mergeToolWriteToken++;
      this.diffToolWriteToken++;
      void this.loadExternalToolsConfig();
      this.requestUpdate();
    });
    this.loadLocalAiData();
    void this.enqueueMcpMutation(() => this.loadMcpStatus());
    this.setupDownloadListeners();
  }

  disconnectedCallback(): void {
    super.disconnectedCallback();
    this.settingsUnsubscribe?.();
    this.settingsUnsubscribe = null;
    this.repositoryUnsubscribe?.();
    this.repositoryUnsubscribe = null;
    this.externalToolsLoadToken++;
    // Raw Tauri unlisten closures reject where there is no event bridge, and
    // a teardown has no one to hand that rejection to.
    safeUnlisten(this.downloadProgressUnlisten);
    safeUnlisten(this.downloadCompleteUnlisten);
    safeUnlisten(this.downloadErrorUnlisten);
    this.downloadProgressUnlisten = null;
    this.downloadCompleteUnlisten = null;
    this.downloadErrorUnlisten = null;
    this.stopLocalLoadingPoll();
  }

  protected willUpdate(changedProperties: PropertyValues): void {
    if (
      changedProperties.has('availableUpdateVersion') &&
      this.availableUpdateVersion &&
      this.updateStatus === 'idle'
    ) {
      this.updateStatus = 'available';
      this.latestVersion = this.availableUpdateVersion;
    }
  }

  protected updated(changedProperties: PropertyValues): void {
    // A <select>'s `.value` binding commits before the <option>s rendered inside
    // it in the same Lit update, so a value whose option only appears in that
    // update is dropped and the select falls back to "None". Re-apply both tool
    // selects once their options exist.
    this.syncSelectValue('#merge-tool-select', this.mergeToolName);
    this.syncSelectValue('#diff-tool-select', this.diffToolName);
    // Same hazard: the graph scheme select and its options render in one
    // update, and the automatic high-contrast scheme is a value that is only
    // ever set before the options exist.
    this.syncSelectValue('#graph-scheme-select', this.graphColorScheme);
    this.syncSelectValue('#diff-whitespace-select', this.diffIgnoreWhitespace);
    // Same hazard again: the language select and its options render in the same
    // update, so a non-default locale would fall back to the first option.
    this.syncSelectValue('#language-select', this.language);
    const activeProviderInfo = this.getActiveProviderInfo();
    this.syncSelectValue('#ai-provider-select', this.activeProvider ?? '');
    this.syncSelectValue('#ai-model-select', activeProviderInfo?.selectedModel ?? '');
    this.applySearchFilter();
    if (changedProperties.get('active') === false && this.active) {
      void this.loadLocalAiData();
      void this.loadAiProviders();
      void this.shadowRoot
        ?.querySelector<GnAiRoutingLedger>('gn-ai-routing-ledger')
        ?.refreshAll();
    }
    this.syncLocalLoadingPoll();
  }

  public focusSearch(): void {
    this.shadowRoot?.querySelector<HTMLInputElement>('#settings-search-input')?.focus();
  }

  private getSectionNavItems(): Array<{
    id: string;
    label: string;
    description: string;
    icon: TemplateResult;
  }> {
    return [
      {
        id: 'appearance',
        label: msg('Appearance'),
        description: msg('Language, theme, font size, and layout density'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="13.5" cy="6.5" r=".5" fill="currentColor"></circle><circle cx="17.5" cy="10.5" r=".5" fill="currentColor"></circle><circle cx="8.5" cy="7.5" r=".5" fill="currentColor"></circle><circle cx="6.5" cy="12.5" r=".5" fill="currentColor"></circle><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"></path></svg>`,
      },
      {
        id: 'graph',
        label: msg('Graph'),
        description: msg('Commit graph colors, avatars, and commit size indicators'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="18" cy="18" r="3"></circle><circle cx="6" cy="6" r="3"></circle><circle cx="6" cy="18" r="3"></circle><path d="M6 9v6"></path><path d="M18 15V9a3 3 0 0 0-3-3H9"></path></svg>`,
      },
      {
        id: 'profiles',
        label: msg('Profiles & Accounts'),
        description: msg('Git identities and connected hosting accounts'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"></path><circle cx="9" cy="7" r="4"></circle><path d="M22 21v-2a4 4 0 0 0-3-3.87"></path><path d="M16 3.13a4 4 0 0 1 0 7.75"></path></svg>`,
      },
      {
        id: 'git-defaults',
        label: msg('Git Defaults'),
        description: msg('Default branch name and clone folder'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="6" y1="3" x2="6" y2="15"></line><circle cx="18" cy="6" r="3"></circle><circle cx="6" cy="18" r="3"></circle><path d="M18 9a9 9 0 0 1-9 9"></path></svg>`,
      },
      {
        id: 'diff',
        label: msg('Diff'),
        description: msg('Context lines, word wrap, and whitespace handling'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3v14"></path><path d="M5 10h14"></path><path d="M5 21h14"></path></svg>`,
      },
      {
        id: 'external-tools',
        label: msg('External Tools'),
        description: msg('External diff and merge tools'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"></path></svg>`,
      },
      {
        id: 'network-sync',
        label: msg('Network & Sync'),
        description: msg('Auto-fetch interval and remote sync behavior'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"></path><path d="M3 3v5h5"></path><path d="M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16"></path><path d="M16 16h5v5"></path></svg>`,
      },
      {
        id: 'agent-guardrails',
        label: msg('Agent Guardrails'),
        description: msg('Push protections and safety limits for AI agents'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"></path><line x1="12" y1="8" x2="12" y2="12"></line><line x1="12" y1="16" x2="12.01" y2="16"></line></svg>`,
      },
      {
        id: 'security',
        label: msg('Security'),
        description: msg('Offline mode and remote host allowlist'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"></rect><path d="M7 11V7a5 5 0 0 1 10 0v4"></path></svg>`,
      },
      {
        id: 'behavior',
        label: msg('Behavior'),
        description: msg('Confirmations, stale branches, and startup options'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="4" y1="21" x2="4" y2="14"></line><line x1="4" y1="10" x2="4" y2="3"></line><line x1="12" y1="21" x2="12" y2="12"></line><line x1="12" y1="8" x2="12" y2="3"></line><line x1="20" y1="21" x2="20" y2="16"></line><line x1="20" y1="12" x2="20" y2="3"></line><line x1="1" y1="14" x2="7" y2="14"></line><line x1="9" y1="8" x2="15" y2="8"></line><line x1="17" y1="16" x2="23" y2="16"></line></svg>`,
      },
      {
        id: 'ai-features',
        label: msg('AI Features'),
        description: msg('Cloud AI providers, models, and commit generation'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m12 3-1.912 5.813a2 2 0 0 1-1.275 1.275L3 12l5.813 1.912a2 2 0 0 1 1.275 1.275L12 21l1.912-5.813a2 2 0 0 1 1.275-1.275L21 12l-5.813-1.912a2 2 0 0 1-1.275-1.275L12 3Z"></path></svg>`,
      },
      {
        id: 'local-ai',
        label: msg('Local AI Engine'),
        description: msg('Offline on-device models and hardware acceleration'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="4" width="16" height="16" rx="2"></rect><rect x="9" y="9" width="6" height="6"></rect><path d="M15 2v2"></path><path d="M15 20v2"></path><path d="M2 15h2"></path><path d="M2 9h2"></path><path d="M20 15h2"></path><path d="M20 9h2"></path><path d="M9 2v2"></path><path d="M9 20v2"></path></svg>`,
      },
      {
        id: 'mcp-server',
        label: msg('MCP Server'),
        description: msg('Model Context Protocol server and client integrations'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 22v-5"></path><path d="M9 8V2"></path><path d="M15 8V2"></path><path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z"></path></svg>`,
      },
      {
        id: 'about',
        label: msg('About'),
        description: msg('App version and software updates'),
        icon: html`<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="10"></circle><line x1="12" y1="16" x2="12" y2="12"></line><line x1="12" y1="8" x2="12.01" y2="8"></line></svg>`,
      },
    ];
  }

  private handleSearchInput(e: Event): void {
    this.searchQuery = (e.target as HTMLInputElement).value;
  }

  private handleSearchKeydown(e: KeyboardEvent): void {
    if (e.isComposing || e.key !== 'Escape' || isOverlayOpen()) return;
    e.stopPropagation();
    if (this.searchQuery) {
      this.searchQuery = '';
    } else {
      this.handleClose();
    }
  }

  private handleClearSearch(): void {
    this.searchQuery = '';
  }

  private handleNavigateSection(sectionId: string): void {
    this.activeSection = sectionId;
    const main = this.shadowRoot?.querySelector<HTMLElement>('.settings-main');
    const target = this.shadowRoot?.querySelector<HTMLElement>(`#${sectionId}`);
    if (!main || !target) return;
    const mainRect = main.getBoundingClientRect();
    const targetRect = target.getBoundingClientRect();
    const paddingTop = parseFloat(getComputedStyle(main).paddingTop) || 0;
    const nextTop = Math.max(0, main.scrollTop + (targetRect.top - mainRect.top) - paddingTop);
    main.scrollTo({ top: nextTop, behavior: 'smooth' });
  }

  private syncActiveSectionFromScroll(container: HTMLElement): void {
    const sections = Array.from(container.querySelectorAll<HTMLElement>('.settings-section'))
      .filter((section) => !section.hidden && Boolean(section.id));
    if (sections.length === 0) return;

    const atBottom =
      container.scrollHeight > container.clientHeight &&
      container.scrollTop + container.clientHeight >= container.scrollHeight - 2;
    let current = atBottom ? sections[sections.length - 1].id : sections[0].id;
    if (!atBottom) {
      const containerTop = container.getBoundingClientRect().top + 32;
      for (const section of sections) {
        if (section.getBoundingClientRect().top <= containerTop) {
          current = section.id;
        }
      }
    }
    if (current !== this.activeSection) {
      this.activeSection = current;
    }
  }

  private handleMainScroll(e: Event): void {
    this.syncActiveSectionFromScroll(e.currentTarget as HTMLElement);
  }

  private collectSearchText(element: Element): string {
    let text = element.textContent!;
    const keywords = element.getAttribute('data-search-keywords');
    if (keywords) {
      text += ` ${keywords}`;
    }
    if (element.shadowRoot) {
      text += ` ${element.shadowRoot.textContent!}`;
    }
    return text.toLowerCase();
  }

  private applySearchFilter(): void {
    const root = this.shadowRoot!;
    const query = this.searchQuery.trim().toLowerCase();
    const sections = Array.from(root.querySelectorAll<HTMLElement>('.settings-section'));
    const navItems = Array.from(root.querySelectorAll<HTMLElement>('.nav-item[data-section-id]'));
    const emptyState = root.querySelector<HTMLElement>('.search-empty')!;
    if (!query) {
      for (const section of sections) {
        section.hidden = false;
        for (const item of Array.from(section.children) as HTMLElement[]) {
          if (!item.classList.contains('section-title')) item.hidden = false;
        }
      }
      for (const nav of navItems) {
        nav.hidden = false;
      }
      emptyState.hidden = true;
      if (this.wasSearchFiltering) {
        this.wasSearchFiltering = false;
        this.syncActiveSectionFromScroll(root.querySelector<HTMLElement>('.settings-main')!);
      }
      return;
    }
    this.wasSearchFiltering = true;

    const matchedIds = new Set<string>();
    let firstVisibleId: string | null = null;
    for (const section of sections) {
      const title = section.querySelector('.section-title')!.textContent!.toLowerCase();
      const titleMatches = title.includes(query);
      const items = (Array.from(section.children) as HTMLElement[]).filter(
        (child) => !child.classList.contains('section-title'),
      );
      let anyItemMatches = false;
      const statusItems: HTMLElement[] = [];
      const matchedGroups = new Set<string>();
      const groupedItems: Array<{ item: HTMLElement; group: string }> = [];
      for (const item of items) {
        if (item.hasAttribute('data-search-status')) {
          statusItems.push(item);
          continue;
        }
        const matches = titleMatches || this.collectSearchText(item).includes(query);
        item.hidden = !matches;
        const group = item.getAttribute('data-search-group');
        if (group) {
          groupedItems.push({ item, group });
          if (matches) matchedGroups.add(group);
        }
        if (matches) anyItemMatches = true;
      }
      for (const { item, group } of groupedItems) {
        if (matchedGroups.has(group)) {
          item.hidden = false;
        }
      }
      const sectionVisible = titleMatches || anyItemMatches;
      for (const statusItem of statusItems) {
        statusItem.hidden = !sectionVisible;
      }
      section.hidden = !sectionVisible;
      if (sectionVisible && section.id) {
        matchedIds.add(section.id);
        firstVisibleId ??= section.id;
      }
    }
    for (const nav of navItems) {
      nav.hidden = !matchedIds.has(nav.dataset.sectionId!);
    }
    emptyState.hidden = matchedIds.size > 0;
    if (firstVisibleId && !matchedIds.has(this.activeSection)) {
      this.activeSection = firstVisibleId;
    }
  }

  private syncSelectValue(selector: string, value: string | null): void {
    const select = this.shadowRoot?.querySelector<HTMLSelectElement>(selector);
    if (select && select.value !== (value ?? '')) {
      select.value = value ?? '';
    }
  }

  private async loadVersion(): Promise<void> {
    this.appVersion = await getAppVersion();
  }

  private async loadAiProviders(): Promise<void> {
    const token = ++this.aiProvidersLoadToken;
    const selectionEpoch = this.providerSelectionEpoch;
    const [providersResult, activeResult] = await Promise.all([
      aiService.getAiProviders(),
      aiService.getActiveAiProvider(),
    ]);

    // A later load was started while this one was in flight — a second security
    // change, or the Refresh button — so that one's answer is the current one
    // and this reply is stale. Dropping it also covers a dialog that closed
    // mid-flight: a detached element must not keep rewriting its own state.
    if (token !== this.aiProvidersLoadToken || !this.isConnected) return;

    if (providersResult.success && providersResult.data) {
      this.aiProviders = providersResult.data;
      const keyError = providersResult.data.find(p => p.keyError)?.keyError;
      if (keyError) this.aiError = keyError;
    }

    if (
      selectionEpoch === this.providerSelectionEpoch &&
      activeResult.success &&
      activeResult.data !== undefined
    ) {
      this.activeProvider = activeResult.data;
    }
  }

  /**
   * Re-ask the backend for the provider verdicts after a security setting
   * changed.
   *
   * `AiProviderInfo.probed` is the BACKEND's answer, and it is fetched once on
   * open. Without this, turning offline mode off left every cloud provider
   * reading "(Not checked)" until the dialog was reopened or the Local
   * Providers Refresh button was found — the flow dead-ended one row below the
   * switch the user had just used.
   *
   * The security push is awaited FIRST. The backend learns about offline mode
   * and the allowlist from the `update-security-settings` event app-shell emits
   * from its store subscription, which is a separate IPC message with no
   * ordering guarantee against this one; without the push, the refresh could be
   * answered under the policy the user just changed away from and come back
   * with the same stale `probed`. The push is idempotent — the Rust side
   * returns early when the settings it holds already match — and it never
   * throws.
   */
  private async refreshProvidersForSecurityChange(): Promise<void> {
    await emitSecuritySettings({
      offlineMode: this.offlineMode,
      remoteAllowlist: this.remoteAllowlist,
    });
    await this.loadAiProviders();
  }

  private async handleProviderSelect(providerType: AiProviderType): Promise<void> {
    this.aiError = null;
    this.savingProvider = true;
    this.providerSelectionEpoch++;
    try {
      const result = await aiService.setAiProvider(providerType);
      if (result.success) {
        this.activeProvider = providerType;
        window.dispatchEvent(new CustomEvent('ai-settings-changed'));
      } else {
        this.aiError = result.error?.message || msg('Failed to set provider');
        this.syncSelectValue('#ai-provider-select', this.activeProvider ?? '');
      }
    } finally {
      this.savingProvider = false;
    }
  }

  private getActiveProviderInfo(): AiProviderInfo | null {
    if (!this.activeProvider) return null;
    return this.aiProviders.find((p) => p.providerType === this.activeProvider) ?? null;
  }

  private async handleAiModelChange(e: Event): Promise<void> {
    if (!this.activeProvider || this.savingProvider) return;
    const select = e.target as HTMLSelectElement;
    const model = select.value.trim() || null;
    this.aiError = null;
    const result = await aiService.setAiModel(this.activeProvider, model);
    if (result.success) {
      await this.loadAiProviders();
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    } else {
      this.aiError = result.error?.message || msg('Failed to set model');
    }
  }

  private async handleApiKeyChange(providerType: AiProviderType, apiKey: string): Promise<void> {
    this.apiKeyInputs = { ...this.apiKeyInputs, [providerType]: apiKey };
  }

  private nextProviderTestToken(providerType: AiProviderType): number {
    const next = (this.providerTestTokens[providerType] ?? 0) + 1;
    this.providerTestTokens[providerType] = next;
    return next;
  }

  private async handleSaveApiKey(providerType: AiProviderType): Promise<void> {
    this.aiError = null;
    const apiKey = (this.apiKeyInputs[providerType] || '').trim();
    if (!apiKey) return;
    this.nextProviderTestToken(providerType);
    const result = await aiService.setAiApiKey(providerType, apiKey);
    if (result.success) {
      this.aiError = null;
      this.apiKeyInputs = { ...this.apiKeyInputs, [providerType]: '' };
      this.providerTestStatus = { ...this.providerTestStatus, [providerType]: 'untested' };
      await this.loadAiProviders();
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    } else {
      this.aiError = result.error?.message || msg('Failed to save API key');
    }
  }

  private async handleRemoveApiKey(providerType: AiProviderType): Promise<void> {
    this.aiError = null;
    this.nextProviderTestToken(providerType);
    const result = await aiService.setAiApiKey(providerType, null);
    if (result.success) {
      this.aiError = null;
      this.apiKeyInputs = { ...this.apiKeyInputs, [providerType]: '' };
      this.providerTestStatus = { ...this.providerTestStatus, [providerType]: 'untested' };
      await this.loadAiProviders();
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    } else {
      this.aiError = result.error?.message || msg('Failed to remove API key');
    }
  }

  private async handleModelChange(providerType: AiProviderType, model: string): Promise<void> {
    this.aiError = null;
    const result = await aiService.setAiModel(providerType, model || null);
    if (result.success) {
      await this.loadAiProviders();
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    } else {
      this.aiError = result.error?.message || msg('Failed to set model');
    }
  }

  private async handleTestProvider(providerType: AiProviderType): Promise<void> {
    const token = this.nextProviderTestToken(providerType);
    this.testingProvider = providerType;
    this.aiError = null;

    const result = await aiService.testAiProvider(providerType);
    if (this.testingProvider === providerType) {
      this.testingProvider = null;
    }
    if (this.providerTestTokens[providerType] !== token) return;

    if (result.success && result.data) {
      this.providerTestStatus = { ...this.providerTestStatus, [providerType]: 'success' };
    } else {
      this.providerTestStatus = { ...this.providerTestStatus, [providerType]: 'failed' };
      // A security-gate refusal names the setting that refused and how to undo
      // it. Overwriting that with "check your API key" sent the user to fix a
      // key that was never the problem.
      this.aiError = gitService.isNetworkGateRefusal(result.error)
        ? (result.error?.message || msg('Blocked by security settings'))
        : msg(
            str`${aiService.getProviderDisplayName(providerType)} is not available. Check your API key and try again.`,
          );
    }
  }

  private async handleCheckForUpdate(): Promise<void> {
    this.updateStatus = 'checking';
    this.updateError = null;
    const result = await checkForUpdate();
    if (result.success && result.data) {
      if (result.data.updateAvailable) {
        this.updateStatus = 'available';
        this.latestVersion = result.data.latestVersion ?? '';
      } else {
        this.updateStatus = 'up-to-date';
      }
      return;
    }
    // A refusal from the security gate names the setting that refused it and
    // how to undo it; anything else is a failed check. Both used to collapse
    // into `idle`, which showed the user nothing at all.
    this.updateStatus = 'failed';
    this.updateError =
      result.error?.message ?? msg('Could not check for updates. Try again later.');
  }

  private async handleInstallUpdate(): Promise<void> {
    if (this.installingUpdate) return;
    this.installingUpdate = true;
    this.updateError = null;
    try {
      const installResult = await downloadAndInstallUpdate();
      if (!installResult.success) {
        this.updateStatus = 'failed';
        this.updateError =
          installResult.error?.message ?? msg('Failed to install update. Try again later.');
      }
    } finally {
      this.installingUpdate = false;
    }
  }

  private loadSettings(): void {
    const settings = settingsStore.getState();
    this.language = settings.language;
    this.theme = settings.theme;
    this.fontSize = settings.fontSize;
    this.density = settings.density;
    this.graphColorScheme = settings.graphColorScheme;
    this.graphColorSchemeAuto = settings.graphColorSchemeAuto;
    this.systemHighContrast = settings.systemHighContrast;
    this.defaultBranchName = settings.defaultBranchName;
    this.defaultClonePath = settings.defaultClonePath;
    this.showAvatars = settings.showAvatars;
    this.showCommitSize = settings.showCommitSize;
    this.wordWrap = settings.wordWrap;
    this.diffIgnoreWhitespace = settings.diffIgnoreWhitespace;
    this.diffContextLines = settings.diffContextLines;
    this.confirmBeforeDiscard = settings.confirmBeforeDiscard;
    this.openLastRepository = settings.openLastRepository;
    this.openLaunchpadOnStartup = settings.openLaunchpadOnStartup;
    this.launchpadDirectReviewsOnly = settings.launchpadDirectReviewsOnly;
    this.launchpadOpenReposOnly = settings.launchpadOpenReposOnly;
    this.offlineMode = settings.offlineMode;
    this.confirmNetworkOps = settings.confirmNetworkOps;
    this.remoteAllowlist = settings.remoteAllowlist;
    this.autoStashOnCheckout = settings.autoStashOnCheckout;
    this.alwaysSignOff = settings.alwaysSignOff;
    this.staleBranchDays = settings.staleBranchDays;
    this.pushGuardrail = settings.pushGuardrail;
    this.pushGuardrailScope = settings.pushGuardrailScope;
    this.agentBranchPattern = settings.agentBranchPattern;
    this.networkOperationTimeout = settings.networkOperationTimeout;
    this.autoFetchInterval = settings.autoFetchInterval;
    this.fetchOnFocus = settings.fetchOnFocus;
    this.minimizeToTray = settings.minimizeToTray;
    this.showNativeNotifications = settings.showNativeNotifications;
  }

  /**
   * Switching the language reloads the active locale's templates. Every
   * migrated component re-renders itself off lit-localize's status event, so
   * nothing needs a restart — but the load can fail, and a picker that silently
   * keeps showing a language the app never switched to would be a lie.
   */
  private async handleLanguageChange(e: Event): Promise<void> {
    const select = e.target as HTMLSelectElement;
    const requested = resolveLocale(select.value);
    const applied = await settingsStore.getState().setLanguage(requested);
    this.language = applied;
    if (applied !== requested) {
      select.value = applied;
      showToast(msg('Could not load that language. Keeping the current one.'), 'error');
      return;
    }
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleThemeChange(e: Event): void {
    const select = e.target as HTMLSelectElement;
    this.theme = select.value as Theme;
    settingsStore.getState().setTheme(this.theme);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleFontSizeChange(e: Event): void {
    const select = e.target as HTMLSelectElement;
    this.fontSize = select.value as FontSize;
    settingsStore.getState().setFontSize(this.fontSize);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleDensityChange(e: Event): void {
    const select = e.target as HTMLSelectElement;
    this.density = select.value as Density;
    settingsStore.getState().setDensity(this.density);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleGraphColorSchemeChange(e: Event): void {
    const select = e.target as HTMLSelectElement;
    this.graphColorScheme = select.value as GraphColorScheme;
    // Picking a scheme by hand pins it — the OS high-contrast watcher stops
    // overriding it from here on.
    settingsStore.getState().setGraphColorScheme(this.graphColorScheme);
    this.graphColorSchemeAuto = settingsStore.getState().graphColorSchemeAuto;
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleBranchNameChange(e: Event): void {
    const input = e.target as HTMLInputElement;
    this.defaultBranchName = input.value.trim() || 'main';
    input.value = this.defaultBranchName;
    settingsStore.getState().setDefaultBranchName(this.defaultBranchName);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleDefaultClonePathChange(e: Event): void {
    const input = e.target as HTMLInputElement;
    this.defaultClonePath = input.value;
    settingsStore.getState().setDefaultClonePath(this.defaultClonePath);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private async handleBrowseDefaultClonePath(): Promise<void> {
    const path = await openCloneDestinationDialog(this.defaultClonePath || undefined);
    if (path) {
      this.defaultClonePath = path;
      settingsStore.getState().setDefaultClonePath(path);
      window.dispatchEvent(new CustomEvent('settings-changed'));
    }
  }

  private normalizeToolName(name: string | null): string | null {
    return name === 'custom' ? '__custom__' : name;
  }

  private parseBoundedInteger(raw: string, min: number, max: number, fallback: number): number {
    const trimmed = raw.trim();
    if (!/^\d+$/.test(trimmed)) return fallback;
    return Math.max(min, Math.min(max, Number(trimmed)));
  }

  private async loadExternalToolsConfig(): Promise<void> {
    const token = ++this.externalToolsLoadToken;
    const repo = repositoryStore.getState().getActiveRepository();
    this.externalToolsRepoPath = repo?.repository.path ?? '';
    this.mergeToolName = null;
    this.mergeToolCmd = null;
    this.diffToolName = null;
    this.diffToolCmd = null;
    if (!repo) {
      this.loadingTools = false;
      return;
    }

    this.loadingTools = true;
    try {
      const path = repo.repository.path;
      const [mergeConfig, diffConfig, mergeTools, diffTools] = await Promise.all([
        gitService.getMergeToolConfig(path),
        gitService.getDiffToolConfig(path),
        gitService.getAvailableMergeTools(),
        gitService.listDiffTools(path),
      ]);

      if (token !== this.externalToolsLoadToken) return;
      if (mergeConfig.success && mergeConfig.data) {
        this.mergeToolName = this.normalizeToolName(mergeConfig.data.toolName);
        this.mergeToolCmd = mergeConfig.data.toolCmd;
      }
      if (diffConfig.success && diffConfig.data) {
        this.diffToolName = this.normalizeToolName(diffConfig.data.tool);
        this.diffToolCmd = diffConfig.data.cmd;
      }
      if (mergeTools.success && mergeTools.data) {
        this.availableMergeTools = mergeTools.data;
      }
      if (diffTools.success && diffTools.data) {
        this.availableDiffTools = diffTools.data;
      }
    } catch (err) {
      console.error('Failed to load external tools config:', err);
      showToast(
        `Failed to load external tools config: ${err instanceof Error ? err.message : 'Unknown error'}`,
        'error',
      );
    } finally {
      if (token === this.externalToolsLoadToken) this.loadingTools = false;
    }
  }

  private async handleMergeToolChange(e: Event): Promise<void> {
    const select = e.target as HTMLSelectElement;
    const value = select.value;
    const token = ++this.mergeToolWriteToken;
    const repo = repositoryStore.getState().getActiveRepository();
    if (!repo) return;

    if (value === '') {
      // "None" must actually clear merge.tool in the repo config. Clearing only
      // local state leaves git (and launch_merge_tool) on the old tool, and the
      // next loadExternalToolsConfig() reads it back, undoing the user's choice.
      const result = await gitService.unsetGitConfig(repo.repository.path, 'merge.tool');
      if (!result.success) {
        // A newer change already owns the control and reports its own outcome,
        // so this stale failure must not roll it back.
        if (token !== this.mergeToolWriteToken) return;
        // Keep the select showing the tool that is still configured.
        select.value = this.mergeToolName ?? '';
        showToast(result.error?.message ?? msg('Failed to clear merge tool'), 'error');
        return;
      }
      // A newer change already owns the control and reports its own outcome,
      // so this stale response must not overwrite it.
      if (token !== this.mergeToolWriteToken) return;
      // The unset only touches this repository's config, but the dialog shows —
      // and launch_merge_tool uses — the effective value. A merge.tool inherited
      // from the global/system config survives, so re-read before claiming it is
      // gone; otherwise the UI says "None" while git still launches the tool.
      const remaining = await gitService.getMergeToolConfig(repo.repository.path);
      if (token !== this.mergeToolWriteToken) return;
      if (remaining.success && remaining.data?.toolName) {
        const normalized = this.normalizeToolName(remaining.data.toolName)!;
        this.mergeToolName = normalized;
        this.mergeToolCmd = remaining.data.toolCmd;
        select.value = normalized;
        showToast(
          `merge.tool is still set to "${remaining.data.toolName}" outside this repository ` +
            `(global or system git config); clear it there to use no merge tool.`,
          'error',
        );
        return;
      }
      this.mergeToolName = null;
      this.mergeToolCmd = null;
      window.dispatchEvent(new CustomEvent('settings-changed'));
      return;
    }

    if (value === '__custom__') {
      this.mergeToolName = '__custom__';
      this.mergeToolCmd = '';
      return;
    }

    const previousName = this.mergeToolName;
    const previousCmd = this.mergeToolCmd;
    this.mergeToolName = value;
    this.mergeToolCmd = null;
    const result = await gitService.setMergeToolConfig(repo.repository.path, value);
    if (!result.success) {
      // A newer change already owns the control and reports its own outcome,
      // so this stale failure must not roll it back.
      if (token !== this.mergeToolWriteToken) return;
      // The write never landed, so put the control back on what git still holds
      // instead of letting the choice silently snap back on the next open.
      this.mergeToolName = previousName;
      this.mergeToolCmd = previousCmd;
      select.value = previousName ?? '';
      showToast(
        `Failed to save merge tool: ${result.error?.message ?? 'Unknown error'}`,
        'error',
      );
      return;
    }
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private async handleMergeToolCmdChange(e: Event): Promise<void> {
    const input = e.target as HTMLInputElement;
    const repo = repositoryStore.getState().getActiveRepository();
    if (!repo || input.dataset.repoPath !== repo.repository.path) return;
    const token = ++this.mergeToolWriteToken;
    const previousCmd = this.mergeToolCmd;
    this.mergeToolCmd = input.value;
    if (!this.mergeToolCmd) return;

    const result = await gitService.setMergeToolConfig(
      repo.repository.path,
      'custom',
      this.mergeToolCmd,
    );
    if (!result.success) {
      // A newer change already owns the control and reports its own outcome,
      // so this stale failure must not roll it back.
      if (token !== this.mergeToolWriteToken) return;
      // Keep mergeToolName on '__custom__' so the command row stays on screen
      // and the user can retry rather than hitting a dead end.
      this.mergeToolCmd = previousCmd;
      input.value = previousCmd ?? '';
      showToast(
        `Failed to save merge tool command: ${result.error?.message ?? 'Unknown error'}`,
        'error',
      );
      return;
    }
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private async handleDiffToolChange(e: Event): Promise<void> {
    const select = e.target as HTMLSelectElement;
    const value = select.value;
    const token = ++this.diffToolWriteToken;
    const repo = repositoryStore.getState().getActiveRepository();
    if (!repo) return;

    if (value === '') {
      // "None" must actually clear diff.tool in the repo config, otherwise git
      // (and launch_diff_tool) keeps using the old tool and reopening Settings
      // reloads it, silently reverting the user's choice.
      const result = await gitService.unsetGitConfig(repo.repository.path, 'diff.tool');
      if (!result.success) {
        // A newer change already owns the control and reports its own outcome,
        // so this stale failure must not roll it back.
        if (token !== this.diffToolWriteToken) return;
        // Keep the select showing the tool that is still configured.
        select.value = this.diffToolName ?? '';
        showToast(result.error?.message ?? msg('Failed to clear diff tool'), 'error');
        return;
      }
      // A newer change already owns the control and reports its own outcome,
      // so this stale response must not overwrite it.
      if (token !== this.diffToolWriteToken) return;
      // As above: the unset is repository-local while the dialog and
      // launch_diff_tool read the effective value, so a diff.tool inherited from
      // a wider scope survives and must be reported rather than shown as "None".
      const remaining = await gitService.getDiffToolConfig(repo.repository.path);
      if (token !== this.diffToolWriteToken) return;
      if (remaining.success && remaining.data?.tool) {
        const normalized = this.normalizeToolName(remaining.data.tool)!;
        this.diffToolName = normalized;
        this.diffToolCmd = remaining.data.cmd;
        select.value = normalized;
        showToast(
          `diff.tool is still set to "${remaining.data.tool}" outside this repository ` +
            `(global or system git config); clear it there to use no diff tool.`,
          'error',
        );
        return;
      }
      this.diffToolName = null;
      this.diffToolCmd = null;
      window.dispatchEvent(new CustomEvent('settings-changed'));
      return;
    }

    if (value === '__custom__') {
      this.diffToolName = '__custom__';
      this.diffToolCmd = '';
      return;
    }

    const previousName = this.diffToolName;
    const previousCmd = this.diffToolCmd;
    this.diffToolName = value;
    this.diffToolCmd = null;
    const result = await gitService.setDiffTool(repo.repository.path, value);
    if (!result.success) {
      // A newer change already owns the control and reports its own outcome,
      // so this stale failure must not roll it back.
      if (token !== this.diffToolWriteToken) return;
      // The write never landed, so put the control back on what git still holds
      // instead of letting the choice silently snap back on the next open.
      this.diffToolName = previousName;
      this.diffToolCmd = previousCmd;
      select.value = previousName ?? '';
      showToast(
        `Failed to save diff tool: ${result.error?.message ?? 'Unknown error'}`,
        'error',
      );
      return;
    }
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private async handleDiffToolCmdChange(e: Event): Promise<void> {
    const input = e.target as HTMLInputElement;
    const repo = repositoryStore.getState().getActiveRepository();
    if (!repo || input.dataset.repoPath !== repo.repository.path) return;
    const token = ++this.diffToolWriteToken;
    const previousCmd = this.diffToolCmd;
    this.diffToolCmd = input.value;
    if (!this.diffToolCmd) return;

    const result = await gitService.setDiffTool(
      repo.repository.path,
      'custom',
      this.diffToolCmd,
    );
    if (!result.success) {
      // A newer change already owns the control and reports its own outcome,
      // so this stale failure must not roll it back.
      if (token !== this.diffToolWriteToken) return;
      // Keep diffToolName on '__custom__' so the command row stays on screen
      // and the user can retry rather than hitting a dead end.
      this.diffToolCmd = previousCmd;
      input.value = previousCmd ?? '';
      showToast(
        `Failed to save diff tool command: ${result.error?.message ?? 'Unknown error'}`,
        'error',
      );
      return;
    }
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handlePushGuardrailChange(e: Event): void {
    this.pushGuardrail = (e.target as HTMLSelectElement).value as PushGuardrailMode;
    settingsStore.getState().setPushGuardrail(this.pushGuardrail);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handlePushGuardrailScopeChange(e: Event): void {
    this.pushGuardrailScope = (e.target as HTMLSelectElement).value as PushGuardrailScope;
    settingsStore.getState().setPushGuardrailScope(this.pushGuardrailScope);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleAgentBranchPatternChange(e: Event): void {
    // An emptied or comma-only field falls back to the default rather than matching
    // nothing, which would silently turn the agent-only guardrail off.
    const input = e.target as HTMLInputElement;
    const patterns = input.value
      .split(',')
      .map((p) => p.trim())
      .filter(Boolean);
    const value = patterns.length > 0 ? patterns.join(', ') : 'agent/*';
    input.value = value;
    this.agentBranchPattern = value;
    settingsStore.getState().setAgentBranchPattern(value);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleStaleBranchDaysChange(e: Event): void {
    const input = e.target as HTMLInputElement;
    const value = this.parseBoundedInteger(input.value, 0, 36500, 0);
    input.value = String(value);
    this.staleBranchDays = value;
    settingsStore.getState().setStaleBranchDays(value);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleNetworkOperationTimeoutChange(e: Event): void {
    const input = e.target as HTMLInputElement;
    const value = this.parseBoundedInteger(input.value, 0, 3600, 0);
    input.value = String(value);
    this.networkOperationTimeout = value;
    settingsStore.getState().setNetworkOperationTimeout(value);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  /**
   * Diff render options. The diff view's toolbar writes the same two settings
   * and re-reads them from the store, so a change here shows up in an open diff
   * immediately — there is no second copy of either preference.
   */
  private handleDiffIgnoreWhitespaceChange(e: Event): void {
    const select = e.target as HTMLSelectElement;
    const mode = select.value as DiffWhitespaceMode;
    this.diffIgnoreWhitespace = mode;
    settingsStore.getState().setDiffIgnoreWhitespace(mode);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleDiffContextLinesChange(e: Event): void {
    const input = e.target as HTMLInputElement;
    const value = clampDiffContextLines(parseInt(input.value, 10));
    // Write the clamped number back so an out-of-range entry does not sit in
    // the field claiming to be in effect.
    input.value = String(value);
    this.diffContextLines = value;
    settingsStore.getState().setDiffContextLines(value);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  private handleAutoFetchIntervalChange(e: Event): void {
    const input = e.target as HTMLInputElement;
    const value = this.parseBoundedInteger(input.value, 0, 1440, 0);
    input.value = String(value);
    this.autoFetchInterval = value;
    settingsStore.getState().setAutoFetchInterval(value);
    window.dispatchEvent(new CustomEvent('settings-changed'));
  }

  /** Comma-separated in the UI, string[] in the store. Empty means "no
   * allowlist" — the gate only filters when the list is non-empty. */
  private handleRemoteAllowlistChange(e: Event): void {
    const input = e.target as HTMLInputElement;
    const domains = input.value
      .split(',')
      .map((d) => d.trim())
      .filter((d) => d.length > 0);
    this.remoteAllowlist = domains;
    settingsStore.getState().setRemoteAllowlist(domains);
    window.dispatchEvent(new CustomEvent('settings-changed'));
    // The allowlist decides whether a cloud AI provider may be reached, so the
    // surfaces that cache "is AI available" have to re-ask. They listen for
    // `ai-settings-changed`; nothing listens to `settings-changed` for this.
    window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    // This screen caches the same answer, in `aiProviders[].probed`. Bound to
    // `@change`, not `@input`, so this runs once the field is committed — not
    // once per keystroke.
    void this.refreshProvidersForSecurityChange();
  }

  private handleToggle(setting: string, value: boolean): void {
    const store = settingsStore.getState();

    switch (setting) {
      case 'showAvatars':
        this.showAvatars = value;
        store.setShowAvatars(value);
        break;
      case 'showCommitSize':
        this.showCommitSize = value;
        store.setShowCommitSize(value);
        break;
      case 'wordWrap':
        this.wordWrap = value;
        store.setWordWrap(value);
        break;
      case 'confirmBeforeDiscard':
        this.confirmBeforeDiscard = value;
        store.setConfirmBeforeDiscard(value);
        break;
      case 'openLastRepository':
        this.openLastRepository = value;
        store.setOpenLastRepository(value);
        break;
      case 'openLaunchpadOnStartup':
        this.openLaunchpadOnStartup = value;
        store.setOpenLaunchpadOnStartup(value);
        break;
      case 'launchpadDirectReviewsOnly':
        this.launchpadDirectReviewsOnly = value;
        store.setLaunchpadDirectReviewsOnly(value);
        break;
      case 'launchpadOpenReposOnly':
        this.launchpadOpenReposOnly = value;
        store.setLaunchpadOpenReposOnly(value);
        break;
      case 'offlineMode':
        this.offlineMode = value;
        store.setOfflineMode(value);
        break;
      case 'confirmNetworkOps':
        this.confirmNetworkOps = value;
        store.setConfirmNetworkOps(value);
        break;
      case 'autoStashOnCheckout':
        this.autoStashOnCheckout = value;
        store.setAutoStashOnCheckout(value);
        break;
      case 'alwaysSignOff':
        this.alwaysSignOff = value;
        store.setAlwaysSignOff(value);
        break;
      case 'fetchOnFocus':
        this.fetchOnFocus = value;
        store.setFetchOnFocus(value);
        break;
      case 'minimizeToTray':
        this.minimizeToTray = value;
        store.setMinimizeToTray(value);
        break;
      case 'showNativeNotifications':
        this.showNativeNotifications = value;
        store.setShowNativeNotifications(value);
        break;
    }
    window.dispatchEvent(new CustomEvent('settings-changed'));
    // Offline mode decides whether a cloud AI provider may be reached, so the
    // Generate / Vibe Check / AI-resolve surfaces have to re-ask rather than
    // keep offering a button the gate is now guaranteed to refuse.
    if (setting === 'offlineMode') {
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
      // And this screen's own cached copy of that answer.
      void this.refreshProvidersForSecurityChange();
    }
  }

  // =====================================================
  // Local AI Methods
  // =====================================================

  private async loadLocalAiData(): Promise<void> {
    const token = ++this.localAiLoadToken;
    const [capsResult, modelsResult, downloadedResult, recommendedResult, statusResult, nameResult] = await Promise.all([
      localAiService.getSystemCapabilities(),
      localAiService.getAvailableModels(),
      localAiService.getDownloadedModels(),
      localAiService.getRecommendedModel(),
      localAiService.getModelStatus(),
      localAiService.getLoadedModelName(),
    ]);
    if (token !== this.localAiLoadToken) return;

    if (capsResult.success && capsResult.data) {
      this.systemCapabilities = capsResult.data;
    }
    if (modelsResult.success && modelsResult.data) {
      this.availableModels = modelsResult.data;
    }
    if (downloadedResult.success && downloadedResult.data) {
      this.downloadedModels = downloadedResult.data;
    }
    if (recommendedResult.success && recommendedResult.data !== undefined) {
      this.recommendedModel = recommendedResult.data;
    }
    if (statusResult.success && statusResult.data !== undefined) {
      this.localModelStatus = statusResult.data;
    }
    if (nameResult.success) {
      this.loadedModelName = nameResult.data ?? null;
    }
  }

  /**
   * `listen()`, resolving to null where there is no Tauri event bridge (unit
   * tests that mock `invoke` alone, a plain browser). connectedCallback fires
   * this without awaiting it, so a rejection here would be unhandled.
   */
  private async listenOrNull<T>(
    event: string,
    handler: (event: { payload: T }) => void,
  ): Promise<UnlistenFn | null> {
    try {
      return await listen<T>(event, handler);
    } catch {
      return null;
    }
  }

  private async setupDownloadListeners(): Promise<void> {
    this.downloadProgressUnlisten = await this.listenOrNull<DownloadProgress>('model-download-progress', (event) => {
      this.downloadProgress = {
        ...this.downloadProgress,
        [event.payload.modelId]: event.payload,
      };
    });

    this.downloadCompleteUnlisten = await this.listenOrNull<{ modelId: string; loaded?: boolean; loadError?: string }>('model-download-complete', (event) => {
      // Remove from progress tracking and refresh the model list
      const nextProgress = { ...this.downloadProgress };
      delete nextProgress[event.payload.modelId];
      this.downloadProgress = nextProgress;
      this.loadLocalAiData();

      // If the model was auto-loaded, refresh provider list and notify other components
      if (event.payload.loaded) {
        this.loadAiProviders();
        window.dispatchEvent(new CustomEvent('ai-settings-changed'));
      } else if (event.payload.loaded === false) {
        // The download succeeded but the engine refused the model - the user
        // still has no AI, so say so instead of silently refreshing the list.
        const reason = event.payload.loadError ?? msg('unknown error');
        this.localAiError = msg(str`Loading failed for ${event.payload.modelId}: ${reason}`);
      }
    });

    this.downloadErrorUnlisten = await this.listenOrNull<{ modelId: string; error: string }>('model-download-error', (event) => {
      this.localAiError = msg(str`Download failed for ${event.payload.modelId}: ${event.payload.error}`);
      // Remove from progress tracking and refresh downloaded models list
      const nextProgress = { ...this.downloadProgress };
      delete nextProgress[event.payload.modelId];
      this.downloadProgress = nextProgress;
      this.loadLocalAiData();
    });
  }

  private async handleDownloadModel(modelId: string): Promise<void> {
    this.localAiError = null;
    const result = await localAiService.downloadModel(modelId);
    if (!result.success) {
      this.localAiError = result.error?.message || msg('Failed to start download');
    }
  }

  private async handleCancelDownload(modelId: string): Promise<void> {
    this.localAiError = null;
    const result = await localAiService.cancelModelDownload(modelId);
    // If the cancel failed, keep the progress entry (the download is still
    // running) and surface the error instead of silently dropping the UI row.
    if (!result.success) {
      this.localAiError = result.error?.message || msg('Failed to cancel download');
      return;
    }
    const nextProgress = { ...this.downloadProgress };
    delete nextProgress[modelId];
    this.downloadProgress = nextProgress;
    await this.loadLocalAiData();
  }

  private isModelLoaded(modelId: string, loadedName: string | null = this.loadedModelName): boolean {
    if (!loadedName) return false;
    const downloaded = this.downloadedModels.find((m) => m.id === modelId);
    const available = this.availableModels.find((m) => m.id === modelId);
    return loadedName === downloaded?.displayName || loadedName === available?.displayName;
  }

  private async handleDeleteModel(modelId: string): Promise<void> {
    this.localAiError = null;
    let unloaded = false;
    // Query live engine state so a model lazily loaded while Settings was hidden
    // (or migrated from a legacy display name) is still unloaded before deletion.
    const [statusRes, loadedRes] = await Promise.all([
      localAiService.getModelStatus(),
      localAiService.getLoadedModelName(),
    ]);
    const liveStatus = statusRes.success ? statusRes.data : this.localModelStatus;
    if (liveStatus === 'loading') {
      this.localAiError = msg('Cannot delete a model while a model is loading');
      return;
    }
    const isReady = liveStatus === 'ready';
    const liveLoadedName = loadedRes.success
      ? (loadedRes.data ?? null)
      : this.loadedModelName;
    const knownModel =
      this.availableModels.some((m) => m.id === modelId) ||
      this.downloadedModels.some((m) => m.id === modelId);
    if (isReady && (!knownModel || this.isModelLoaded(modelId, liveLoadedName))) {
      // Suppress intermediate `ai-settings-changed` so listeners like commit-panel
      // do not probe `is_ai_available` and lazily reload the file before delete finishes.
      const unloadResult = await localAiService.unloadModel({ notify: false });
      if (!unloadResult.success) {
        this.localAiError = unloadResult.error?.message || msg('Failed to unload model');
        return;
      }
      unloaded = true;
    }
    const result = await localAiService.deleteModel(modelId);
    if (result.success) {
      await Promise.all([this.loadLocalAiData(), this.loadAiProviders()]);
      // Deleting a model changes what the local provider can answer with, and
      // `deleteModel` — unlike load/unload — makes no announcement of its own.
      // The AI surfaces cache availability and listen only to this event.
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    } else {
      this.localAiError = result.error?.message || msg('Failed to delete model');
      if (unloaded) {
        await Promise.all([this.loadLocalAiData(), this.loadAiProviders()]);
        window.dispatchEvent(new CustomEvent('ai-settings-changed'));
      }
    }
  }

  private stopLocalLoadingPoll(): void {
    if (this.localLoadingPollTimer !== null) {
      clearInterval(this.localLoadingPollTimer);
      this.localLoadingPollTimer = null;
    }
  }

  private syncLocalLoadingPoll(): void {
    const shouldPoll =
      this.isConnected &&
      this.active &&
      this.localModelStatus === 'loading' &&
      this.loadingModelId === null &&
      !this.localLoadingRefreshInFlight;
    if (!shouldPoll) {
      this.stopLocalLoadingPoll();
      return;
    }
    if (this.localLoadingPollTimer !== null) return;
    this.localLoadingPollTimer = setInterval(() => {
      void this.pollLocalModelLoadingStatus();
    }, 1000);
  }

  private async pollLocalModelLoadingStatus(): Promise<void> {
    if (this.localLoadingRefreshInFlight) return;
    const statusResult = await localAiService.getModelStatus();
    if (!this.isConnected || !statusResult.success || this.localLoadingRefreshInFlight) return;
    if (statusResult.data !== 'loading') {
      this.localLoadingRefreshInFlight = true;
      this.stopLocalLoadingPoll();
      try {
        await Promise.all([this.loadLocalAiData(), this.loadAiProviders()]);
      } finally {
        this.localLoadingRefreshInFlight = false;
        this.syncLocalLoadingPoll();
      }
    }
  }

  private async handleLoadModel(modelId: string): Promise<void> {
    this.localAiError = null;
    this.localAiLoadToken++;
    this.localModelStatus = 'loading';
    this.loadingModelId = modelId;
    const result = await localAiService.loadModel(modelId);
    this.loadingModelId = null;
    if (result.success) {
      // localAiService.loadModel already announces `ai-settings-changed`.
      await Promise.all([this.loadLocalAiData(), this.loadAiProviders()]);
    } else {
      this.localAiError = result.error?.message || msg('Failed to load model');
      await this.loadLocalAiData();
    }
  }

  private async handleUnloadModel(): Promise<void> {
    this.localAiError = null;
    const result = await localAiService.unloadModel();
    if (result.success) {
      // localAiService.unloadModel already announces `ai-settings-changed`.
      await Promise.all([this.loadLocalAiData(), this.loadAiProviders()]);
    } else {
      this.localAiError = result.error?.message || msg('Failed to unload model');
    }
  }

  private async handleImportCustomModel(customPath?: string): Promise<void> {
    this.localAiError = null;
    let selectedPath = customPath;
    if (!selectedPath) {
      const picked = await openDialog({
        title: msg('Import Custom GGUF Model'),
        multiple: false,
        filters: [{ name: 'GGUF Model', extensions: ['gguf'] }],
      });
      if (!picked) return;
      selectedPath = Array.isArray(picked) ? picked[0] : picked;
      if (!selectedPath) return;
    }

    const result = await localAiService.importCustomModel(selectedPath);
    if (result.success && result.data) {
      await Promise.all([this.loadLocalAiData(), this.loadAiProviders()]);
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
      showToast(msg(str`Imported model ${result.data.displayName}`), 'success');
    } else {
      const errMsg = result.error?.message || msg('Failed to import model');
      this.localAiError = errMsg;
      showToast(errMsg, 'error');
    }
  }

  private getDownloadedModel(modelId: string): DownloadedModel | undefined {
    return this.downloadedModels.find(m => m.id === modelId);
  }

  private isModelDownloaded(modelId: string): boolean {
    const model = this.getDownloadedModel(modelId);
    return Boolean(model && model.status !== 'error');
  }

  private isModelDownloading(modelId: string): boolean {
    return modelId in this.downloadProgress;
  }

  // =====================================================
  // MCP Methods
  // =====================================================

  private async loadMcpStatus(): Promise<void> {
    try {
      const [statusResult, configResult] = await Promise.all([
        mcpService.getMcpStatus(),
        mcpService.getMcpConfig(),
      ]);

      if (statusResult.success && statusResult.data) {
        this.mcpStatus = statusResult.data;
      }
      if (configResult.success && configResult.data) {
        this.mcpPort = configResult.data.port;
        this.persistedMcpPort = configResult.data.port;
        this.mcpEnabled = configResult.data.enabled;
        this.mcpToken = configResult.data.authToken ?? '';
        this.mcpAllowedOrigins = configResult.data.allowedOrigins ?? [];
      }
    } finally {
      this.mcpLoading = false;
    }
  }

  private enqueueMcpMutation(work: () => Promise<void>): Promise<void> {
    const task = this.mcpSaveQueue.then(work);
    this.mcpSaveQueue = task.catch(() => {});
    return task;
  }

  private handleMcpToggle(): Promise<void> {
    this.mcpToggling = true;
    this.mcpError = null;
    return this.enqueueMcpMutation(async () => {
      try {
        if (this.mcpStatus.running) {
          const result = await mcpService.stopMcpServer();
          if (!result.success) {
            this.mcpError = result.error?.message || msg('Failed to stop MCP server');
          }
        } else {
          // Persist the config first so the server comes back on the next launch
          const saved = await mcpService.setMcpConfig({
            enabled: true,
            port: this.mcpPort,
            allowedOrigins: this.mcpAllowedOrigins,
          });
          if (!saved.success) {
            this.mcpPort = this.persistedMcpPort;
            this.mcpError = saved.error?.message || msg('Failed to save MCP settings');
            return;
          }
          this.persistedMcpPort = this.mcpPort;
          this.mcpEnabled = true;
          const result = await mcpService.startMcpServer();
          if (!result.success) {
            this.mcpError = result.error?.message || msg('Failed to start MCP server');
          }
        }

        await this.loadMcpStatus();
      } finally {
        this.mcpToggling = false;
      }
    });
  }

  /**
   * Turn off the launch-time restart for a server that is enabled but not running.
   * `stopMcpServer` rejects when nothing is running, so persisting `enabled: false`
   * is the only way out of a start that keeps failing on every launch.
   */
  private handleMcpDisable(): Promise<void> {
    this.mcpToggling = true;
    this.mcpError = null;
    return this.enqueueMcpMutation(async () => {
      try {
        const result = await mcpService.setMcpConfig({
          enabled: false,
          port: this.mcpPort,
          allowedOrigins: this.mcpAllowedOrigins,
        });
        if (!result.success) {
          this.mcpError = result.error?.message || msg('Failed to disable the MCP server');
        }

        await this.loadMcpStatus();
      } finally {
        this.mcpToggling = false;
      }
    });
  }

  private handleMcpPortChange(e: Event): Promise<void> {
    const input = e.target as HTMLInputElement;
    const nextPort = this.parseBoundedInteger(input.value, 1024, 65535, this.mcpPort);
    input.value = String(nextPort);
    this.mcpPort = nextPort;
    const token = ++this.mcpSaveToken;

    // Serialize port writes so overlapping edits cannot persist out of order or
    // let a stale failure roll back a newer successful save, and roll back to
    // the last persisted port rather than an unsaved optimistic value.
    return this.enqueueMcpMutation(async () => {
      const result = await mcpService.setMcpConfig({
        enabled: this.mcpEnabled,
        port: nextPort,
        allowedOrigins: this.mcpAllowedOrigins,
      });
      if (result.success) {
        this.persistedMcpPort = nextPort;
        if (token === this.mcpSaveToken) {
          this.mcpError = null;
        }
        return;
      }
      if (token !== this.mcpSaveToken) return;
      this.mcpPort = this.persistedMcpPort;
      input.value = String(this.persistedMcpPort);
      this.mcpError = result.error?.message || msg('Failed to save MCP port');
    });
  }

  /**
   * The MCP client configuration block a user pastes into Cursor, VS Code or any
   * other MCP client. The token is masked in the rendered snippet; Copy always
   * puts the real one on the clipboard.
   */
  private mcpClientConfigSnippet(reveal: boolean): string {
    const token = reveal ? this.mcpToken : this.maskedMcpToken();
    return JSON.stringify(
      {
        mcpServers: {
          gitnado: {
            url: `http://127.0.0.1:${this.mcpPort}`,
            headers: { Authorization: `Bearer ${token}` },
          },
        },
      },
      null,
      2
    );
  }

  /** The token as shown while it is hidden — never a partial of the real value */
  private maskedMcpToken(): string {
    return this.mcpToken ? '•'.repeat(this.mcpToken.length) : '';
  }

  private handleMcpTokenReveal(): void {
    this.mcpTokenRevealed = !this.mcpTokenRevealed;
  }

  /**
   * Copy a secret to the clipboard, always telling the user what happened.
   * `label` arrives already translated, so it is never case-folded here — a
   * translated noun cannot be lowercased safely in every language.
   */
  private async copyMcpValue(value: string, label: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(value);
      showToast(msg(str`${label} copied to clipboard`), 'success');
    } catch {
      showToast(msg(str`Failed to copy ${label} to clipboard`), 'error');
    }
  }

  private async handleMcpTokenCopy(): Promise<void> {
    await this.copyMcpValue(this.mcpToken, msg('MCP access token'));
  }

  private async handleMcpSnippetCopy(): Promise<void> {
    await this.copyMcpValue(this.mcpClientConfigSnippet(true), msg('MCP client configuration'));
  }

  /**
   * Replace the access token. Every client still using the old one starts
   * failing immediately, so the confirmation says so before anything changes.
   */
  private async handleMcpRegenerateToken(): Promise<void> {
    if (this.mcpRegenerating) return;
    this.mcpRegenerating = true;

    try {
      const confirmed = await showConfirm(
        'Regenerate MCP Token',
        'Generate a new MCP access token? Every MCP client configured with the current token will stop working until you paste the new token into its configuration.',
        'warning'
      );
      if (!confirmed) return;

      const result = await mcpService.regenerateMcpToken();
      if (result.success && result.data) {
        this.mcpToken = result.data;
        this.mcpError = null;
        showToast(msg('MCP access token regenerated — update your MCP clients'), 'success');
      } else {
        this.mcpError =
          result.error?.message ?? msg('Failed to regenerate the MCP access token');
        showToast(this.mcpError, 'error');
      }
    } finally {
      this.mcpRegenerating = false;
    }
  }

  private async handleReset(): Promise<void> {
    // Claimed BEFORE the confirm, not after. showConfirm is an IPC round trip
    // that runs before the native dialog takes focus, and this button stays on
    // screen for that whole window, so a flag claimed after the await lets a
    // double-click stack a second prompt for the same reset.
    if (this.resetting) return;
    this.resetting = true;
    try {
      // One click here wipes the remote allowlist, offline mode, the default
      // clone path and every other preference on this screen, with no undo —
      // the same bar as every other destructive action in the app.
      const confirmed = await showConfirm(
        'Reset Settings',
        'Reset application preferences to their defaults? This resets Appearance, Graph, Git Defaults, Diff, Network & Sync, Agent Guardrails, Security (including Offline Mode and Remote Allowlist), and Behavior. Saved AI API keys, MCP server configuration, downloaded models, and repository external tools are kept.',
        'warning'
      );
      if (!confirmed) return;

      settingsStore.getState().resetToDefaults();
      this.loadSettings();
      // The same notification every other handler in this file performs.
      // app-shell re-renders avatars, commit size, graph colours and
      // stale-branch marking off this event, so without it the rest of the app
      // keeps painting the pre-reset settings until some other setting is
      // touched.
      window.dispatchEvent(new CustomEvent('settings-changed'));
      // The reset clears offline mode and the remote allowlist, which is
      // exactly the state `handleToggle('offlineMode')` and
      // `handleRemoteAllowlistChange` announce with `ai-settings-changed`.
      // The commit panel's Generate / Vibe Check buttons listen ONLY to that
      // event, so without it they keep showing the pre-reset reason ("offline
      // mode is on") for a setting the reset has just turned off.
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
      // Same reason the two handlers that write those settings do it: the
      // provider labels on this very screen are the backend's answer under the
      // OLD policy until it is asked again.
      void this.refreshProvidersForSecurityChange();
      showToast('Settings reset to defaults', 'success');
    } finally {
      this.resetting = false;
    }
  }

  private handleClose(): void {
    this.dispatchEvent(new CustomEvent('close'));
  }

  private handleOpenProfileManager(): void {
    this.dispatchEvent(new CustomEvent('open-profile-manager', {
      bubbles: true,
      composed: true,
    }));
    this.handleClose();
  }

  /**
   * "Show Avatars" is the only setting on this screen that sends data to a
   * third party, so the row says so — a user cannot opt out of something the
   * copy never told them about. Offline Mode and the remote allowlist take the
   * control away, and the row explains which one did it rather than leaving a
   * toggle that silently does nothing.
   *
   * It has its own renderer rather than going through `renderToggleRow` because
   * that row has no disabled state and no place to put the reason.
   */
  private renderShowAvatarsRow(): unknown {
    const reason = avatarBlockedExplanation({
      showAvatars: this.showAvatars,
      offlineMode: this.offlineMode,
      remoteAllowlist: this.remoteAllowlist,
    });
    const description = msg(
      str`Display author avatars in commit nodes. Avatars are fetched from Gravatar (${GRAVATAR_HOST}), a third-party service: each request sends an MD5 hash of the commit author's email address and your IP address. Off by default; Offline Mode disables it.`
    );
    return html`
      <div class="setting-row ${reason ? 'setting-unavailable' : ''}">
        <div class="setting-label">
          <span class="setting-name">${msg('Show Avatars')}</span>
          <span class="setting-description">${description}</span>
          ${reason
            ? html`<span class="setting-unavailable-reason" role="note">${reason}</span>`
            : nothing}
        </div>
        <gn-toggle
          .label=${msg('Show Avatars')}
          .description=${reason ? `${description} ${reason}` : description}
          .checked=${this.showAvatars}
          ?disabled=${reason !== null}
          title=${reason ?? nothing}
          @change=${(e: CustomEvent<{ checked: boolean }>) =>
            this.handleToggle('showAvatars', e.detail.checked)}
        ></gn-toggle>
      </div>
    `;
  }

  /**
   * A labelled boolean setting row. The visible name/description and the
   * switch's accessible name come from the same strings, so the switch can
   * never go unnamed the way the previous bare checkbox did.
   */
  private renderToggleRow(
    name: string,
    description: string,
    checked: boolean,
    setting: string,
    note?: string
  ): unknown {
    return html`
      <div class="setting-row">
        <div class="setting-label">
          <span class="setting-name">${name}</span>
          <span class="setting-description">${description}</span>
          ${note
            ? html`<span class="setting-unavailable-reason" role="note">${note}</span>`
            : nothing}
        </div>
        <gn-toggle
          .label=${name}
          .description=${note ? `${description} ${note}` : description}
          .checked=${checked}
          @change=${(e: CustomEvent<{ checked: boolean }>) =>
            this.handleToggle(setting, e.detail.checked)}
        ></gn-toggle>
      </div>
    `;
  }

  render() {
    const navItems = this.getSectionNavItems();

    return html`
      <div class="settings-header">
        <h1>${msg('Settings')}</h1>
        <div class="settings-search">
          <input
            id="settings-search-input"
            type="search"
            aria-label=${msg('Search settings')}
            placeholder=${msg('Search settings...')}
            .value=${this.searchQuery}
            @input=${this.handleSearchInput}
            @keydown=${this.handleSearchKeydown}
          />
          ${this.searchQuery ? html`
            <button
              class="search-clear-btn"
              type="button"
              @click=${this.handleClearSearch}
            >
              ${msg('Clear search')}
            </button>
          ` : nothing}
        </div>
      </div>

      <div class="settings-body">
        <nav class="settings-nav" aria-label=${msg('Settings sections')}>
          ${navItems.map(
            (item) => html`
              <button
                type="button"
                data-section-id=${item.id}
                class="nav-item ${this.activeSection === item.id ? 'active' : ''}"
                aria-label=${item.label}
                aria-current=${this.activeSection === item.id ? 'location' : nothing}
                title="${item.label} — ${item.description}"
                @click=${() => this.handleNavigateSection(item.id)}
              >
                ${item.icon}
                <span class="visually-hidden">${item.label}</span>
                ${item.id === 'about' && this.updateStatus === 'available'
                  ? html`<span class="nav-item-badge" aria-hidden="true"></span>`
                  : nothing}
              </button>
            `
          )}
        </nav>

        <div class="settings-main" @scroll=${this.handleMainScroll}>
          <div class="search-empty" role="status" hidden>${msg('No settings match your search.')}</div>
          <div class="settings-content">
        <div class="settings-section" id="appearance">
          <div class="section-title">${msg('Appearance')}</div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Language')}</span>
              <span class="setting-description">${msg('Language used across the app. Applies immediately — no restart needed.')}</span>
            </div>
            <select
              id="language-select"
              aria-label=${msg('Language')}
              .value=${this.language}
              @change=${this.handleLanguageChange}
            >
              ${supportedLocales.map(
                (locale) => html`<option value=${locale.code}>${locale.name}</option>`
              )}
            </select>
          </div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Theme')}</span>
              <span class="setting-description">${msg('Choose your preferred color scheme')}</span>
            </div>
            <select id="theme-select" aria-label=${msg('Theme')} .value=${this.theme} @change=${this.handleThemeChange}>
              <option value="dark">${msg('Dark')}</option>
              <option value="light">${msg('Light')}</option>
              <option value="system">${msg('System')}</option>
            </select>
          </div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Font Size')}</span>
              <span class="setting-description">${msg('Adjust the base font size')}</span>
            </div>
            <select id="font-size-select" aria-label=${msg('Font Size')} .value=${this.fontSize} @change=${this.handleFontSizeChange}>
              <option value="small">${msg('Small')}</option>
              <option value="medium">${msg('Medium')}</option>
              <option value="large">${msg('Large')}</option>
            </select>
          </div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('UI Density')}</span>
              <span class="setting-description">${msg('Adjust spacing and row heights')}</span>
            </div>
            <select id="density-select" aria-label=${msg('UI Density')} .value=${this.density} @change=${this.handleDensityChange}>
              <option value="compact">${msg('Compact')}</option>
              <option value="comfortable">${msg('Comfortable')}</option>
              <option value="spacious">${msg('Spacious')}</option>
            </select>
          </div>
        </div>

        <div class="settings-section" id="graph">
          <div class="section-title">${msg('Graph')}</div>

          ${this.renderShowAvatarsRow()}

          ${this.renderToggleRow(
            msg('Show Commit Size'),
            msg('Scale node size based on changes'),
            this.showCommitSize,
            'showCommitSize'
          )}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Graph Color Scheme')}</span>
              <span class="setting-description">
                ${this.graphColorSchemeAuto && this.systemHighContrast
                  ? msg('Following your system high contrast setting — the graph is drawn on a canvas, so it cannot be recolored by the OS. Choose a scheme to override.')
                  : msg('Color palette for branch lanes')}
              </span>
            </div>
            <div style="display: flex; align-items: center; gap: 8px;">
              ${this.graphColorSchemeAuto && this.systemHighContrast
                ? html`<span class="auto-scheme-note" data-testid="graph-scheme-auto-note">${msg('Auto (high contrast)')}</span>`
                : ''}
              <select
                id="graph-scheme-select"
                aria-label=${msg('Graph color scheme')}
                .value=${this.graphColorScheme}
                @change=${this.handleGraphColorSchemeChange}
              >
                ${getGraphColorSchemes().map(scheme => html`
                  <option value=${scheme.id}>${scheme.name}</option>
                `)}
              </select>
              <div class="color-scheme-preview">
                ${getGraphColorSchemes().find(s => s.id === this.graphColorScheme)?.colors.slice(0, 6).map(color => html`
                  <div class="color-swatch" style="background: ${color}"></div>
                `)}
              </div>
            </div>
          </div>
        </div>

        <div class="settings-section" id="profiles">
          <div class="section-title">${msg('Profiles & Accounts')}</div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Manage profiles and accounts')}</span>
              <span class="setting-description">
                ${msg('Profiles set your git identity per repository. Accounts are shared logins (GitHub, GitLab, Bitbucket, Azure DevOps, OIDC) you assign to profiles.')}
              </span>
            </div>
            <button
              class="primary"
              @click=${this.handleOpenProfileManager}
            >
              ${msg('Open Profiles & Accounts')}
            </button>
          </div>
        </div>

        <div class="settings-section" id="git-defaults">
          <div class="section-title">${msg('Git Defaults')}</div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Default Branch Name')}</span>
              <span class="setting-description">${msg('Used when initializing new repositories')}</span>
            </div>
            <input
              type="text"
              aria-label=${msg('Default Branch Name')}
              .value=${this.defaultBranchName}
              @change=${this.handleBranchNameChange}
            />
          </div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Default Clone Folder')}</span>
              <span class="setting-description">${msg('Prefilled as the destination when cloning a repository')}</span>
            </div>
            <div class="path-input-group">
              <input
                type="text"
                aria-label=${msg('Default Clone Folder')}
                placeholder=${msg('No default set')}
                .value=${this.defaultClonePath}
                @change=${this.handleDefaultClonePathChange}
              />
              <button
                class="browse-button"
                @click=${this.handleBrowseDefaultClonePath}
              >
                ${msg('Browse...')}
              </button>
            </div>
          </div>
        </div>

        <div class="settings-section" id="diff">
          <div class="section-title">${msg('Diff')}</div>

          ${this.renderToggleRow(
            msg('Word Wrap'),
            msg('Wrap long lines in diff view'),
            this.wordWrap,
            'wordWrap'
          )}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name" id="diff-whitespace-label">${msg('Whitespace')}</span>
              <span class="setting-description">
                ${msg('How whitespace-only changes are treated when rendering a diff')}
              </span>
            </div>
            <select
              id="diff-whitespace-select"
              aria-labelledby="diff-whitespace-label"
              .value=${this.diffIgnoreWhitespace}
              @change=${this.handleDiffIgnoreWhitespaceChange}
            >
              ${getDiffWhitespaceModes().map(mode => html`
                <option value=${mode.value} ?selected=${mode.value === this.diffIgnoreWhitespace}>
                  ${mode.label}
                </option>
              `)}
            </select>
          </div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name" id="diff-context-label">${msg('Context Lines')}</span>
              <span class="setting-description">
                ${msg(
                  str`Unchanged lines shown around each change (${MIN_DIFF_CONTEXT_LINES}-${MAX_DIFF_CONTEXT_LINES}, git's default is 3)`
                )}
              </span>
            </div>
            <input
              id="diff-context-lines-input"
              type="number"
              min=${MIN_DIFF_CONTEXT_LINES}
              max=${MAX_DIFF_CONTEXT_LINES}
              step="1"
              aria-labelledby="diff-context-label"
              .value=${String(this.diffContextLines)}
              @change=${this.handleDiffContextLinesChange}
              style="width: 80px;"
            />
          </div>
        </div>

        <div class="settings-section" id="external-tools">
          <div class="section-title">${msg('External Tools')}</div>

          ${repositoryStore.getState().getActiveRepository()
            ? html`
              <div class="repo-scope-path" data-search-status="true">${repositoryStore.getState().getActiveRepository()?.repository.path}</div>
              <div class="setting-row" data-search-group="merge-tool">
                <div class="setting-label">
                  <span class="setting-name">${msg('Merge Tool')}</span>
                  <span class="setting-description">${msg('External tool for resolving merge conflicts')}</span>
                </div>
                <select
                  id="merge-tool-select"
                  aria-label=${msg('Merge Tool')}
                  .value=${this.mergeToolName ?? ''}
                  @change=${this.handleMergeToolChange}
                  ?disabled=${this.loadingTools}
                >
                  <option value="">${msg('None')}</option>
                  ${this.availableMergeTools.map(tool => html`
                    <option value=${tool.name}>${tool.displayName}${tool.available ? msg(' (available)') : ''}</option>
                  `)}
                  <option value="__custom__">${msg('Custom...')}</option>
                </select>
              </div>

              ${this.mergeToolName === '__custom__' ? html`
                <div class="setting-row" data-search-group="merge-tool">
                  <div class="setting-label">
                    <span class="setting-name">${msg('Merge Tool Command')}</span>
                    <span class="setting-description">${msg('Custom command to launch merge tool')}</span>
                  </div>
                  <input
                    type="text"
                    aria-label=${msg('Merge Tool Command')}
                    data-repo-path=${this.externalToolsRepoPath}
                    .value=${this.mergeToolCmd ?? ''}
                    @change=${this.handleMergeToolCmdChange}
                    placeholder=${msg('e.g., /usr/bin/meld $LOCAL $REMOTE $MERGED')}
                  />
                </div>
              ` : nothing}

              <div class="setting-row" data-search-group="diff-tool">
                <div class="setting-label">
                  <span class="setting-name">${msg('Diff Tool')}</span>
                  <span class="setting-description">${msg('External tool for viewing diffs')}</span>
                </div>
                <select
                  id="diff-tool-select"
                  aria-label=${msg('Diff Tool')}
                  .value=${this.diffToolName ?? ''}
                  @change=${this.handleDiffToolChange}
                  ?disabled=${this.loadingTools}
                >
                  <option value="">${msg('None')}</option>
                  ${this.availableDiffTools.map(tool => html`
                    <option value=${tool.name}>
                      ${tool.name}${tool.available ? msg(' (available)') : ''}
                    </option>
                  `)}
                  <option value="__custom__">${msg('Custom...')}</option>
                </select>
              </div>

              ${this.diffToolName === '__custom__' ? html`
                <div class="setting-row" data-search-group="diff-tool">
                  <div class="setting-label">
                    <span class="setting-name">${msg('Diff Tool Command')}</span>
                    <span class="setting-description">${msg('Custom command to launch diff tool')}</span>
                  </div>
                  <input
                    type="text"
                    aria-label=${msg('Diff Tool Command')}
                    data-repo-path=${this.externalToolsRepoPath}
                    .value=${this.diffToolCmd ?? ''}
                    @change=${this.handleDiffToolCmdChange}
                    placeholder=${msg('e.g., /usr/bin/meld $LOCAL $REMOTE')}
                  />
                </div>
              ` : nothing}
            `
            : html`
              <div class="setting-row">
                <div class="setting-label">
                  <span class="setting-description">${msg('Open a repository to configure external tools')}</span>
                </div>
              </div>
            `
          }
        </div>

        <div class="settings-section" id="network-sync">
          <div class="section-title">${msg('Network & Sync')}</div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Auto-Fetch Interval')}</span>
              <span class="setting-description">${msg('Minutes between automatic fetches (0 to disable)')}</span>
              ${this.offlineMode
                ? html`<span class="setting-unavailable-reason" role="note">${msg('Paused while Offline Mode is enabled.')}</span>`
                : nothing}
            </div>
            <input
              type="number"
              aria-label=${msg('Auto-Fetch Interval')}
              min="0"
              .value=${String(this.autoFetchInterval)}
              @change=${this.handleAutoFetchIntervalChange}
              style="width: 80px;"
            />
          </div>

          ${this.renderToggleRow(
            msg('Fetch on Window Focus'),
            msg('Automatically fetch when the app window regains focus'),
            this.fetchOnFocus,
            'fetchOnFocus',
            this.offlineMode ? msg('Paused while Offline Mode is enabled.') : undefined
          )}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Network Operation Timeout')}</span>
              <span class="setting-description">${msg('Seconds to wait before clone, fetch, pull, or push operations time out (0 to disable)')}</span>
            </div>
            <input
              type="number"
              aria-label=${msg('Network Operation Timeout')}
              min="0"
              .value=${String(this.networkOperationTimeout)}
              @change=${this.handleNetworkOperationTimeoutChange}
              style="width: 80px;"
            />
          </div>
        </div>

        <div class="settings-section" id="agent-guardrails">
          <div class="section-title">${msg('Agent Guardrails')}</div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Scan Before Push')}</span>
              <span class="setting-description">${msg('Scan the commits a push would publish for secrets (local scan, no AI). Warn asks before pushing; Block refuses the push.')}</span>
            </div>
            <select id="push-guardrail-select" aria-label=${msg('Scan Before Push')} .value=${this.pushGuardrail} @change=${this.handlePushGuardrailChange}>
              <option value="off">${msg('Off')}</option>
              <option value="warn">${msg('Warn')}</option>
              <option value="block">${msg('Block')}</option>
            </select>
          </div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Branches to Scan')}</span>
              <span class="setting-description">${msg('Only agent branches (matching the pattern below), or every push')}</span>
            </div>
            <select
              id="push-guardrail-scope-select"
              aria-label=${msg('Branches to Scan')}
              .value=${this.pushGuardrailScope}
              ?disabled=${this.pushGuardrail === 'off'}
              @change=${this.handlePushGuardrailScopeChange}
            >
              <option value="agent">${msg('Agent branches')}</option>
              <option value="all">${msg('All branches')}</option>
            </select>
          </div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Agent Branch Pattern')}</span>
              <span class="setting-description">${msg('Comma-separated patterns naming branches agents work on; * matches anything')}</span>
            </div>
            <input
              id="agent-branch-pattern-input"
              aria-label=${msg('Agent Branch Pattern')}
              type="text"
              .value=${this.agentBranchPattern}
              ?disabled=${this.pushGuardrail === 'off' || this.pushGuardrailScope === 'all'}
              @change=${this.handleAgentBranchPatternChange}
              style="width: 160px;"
            />
          </div>
        </div>

        <div class="settings-section" id="security">
          <div class="section-title">${msg('Security')}</div>

          ${this.renderToggleRow(
            msg('Offline Mode'),
            msg(
              'Block every operation that leaves this machine — fetch, pull, push, clone, tag push, remote prune, LFS, submodules, auto-fetch, provider APIs (pull requests, issues, releases, CI), and cloud AI providers (OpenAI, Anthropic, Google Gemini, GitHub Copilot). Local AI — Ollama, LM Studio and the embedded model — keeps working.'
            ),
            this.offlineMode,
            'offlineMode'
          )}

          ${this.renderToggleRow(
            msg('Confirm Network Operations'),
            msg('Ask before each manual git operation that contacts a remote. Automatic fetches, focus fetches, and provider lookups are checked silently without prompting.'),
            this.confirmNetworkOps,
            'confirmNetworkOps',
            this.offlineMode ? msg('All remote operations are blocked while Offline Mode is enabled.') : undefined
          )}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Remote Allowlist')}</span>
              <span class="setting-description">${msg('Comma-separated domains. When set, remotes, provider APIs and cloud AI providers outside the list are blocked. Leave empty to allow all.')}</span>
            </div>
            <input
              type="text"
              aria-label=${msg('Remote Allowlist')}
              .value=${this.remoteAllowlist.join(', ')}
              @change=${this.handleRemoteAllowlistChange}
              placeholder="github.com, gitlab.com"
              style="width: 220px;"
            />
          </div>
        </div>

        <div class="settings-section" id="behavior">
          <div class="section-title">${msg('Behavior')}</div>

          ${this.renderToggleRow(
            msg('Reopen Last Repositories'),
            msg(
              'Reopen the repository tabs from your last session when Gitnado starts. Turn this off to start on the welcome screen — the tabs are remembered, so turning it back on restores them.'
            ),
            this.openLastRepository,
            'openLastRepository'
          )}

          ${this.renderToggleRow(
            msg('Open Launchpad on Startup'),
            msg('Automatically open the Launchpad tab when Gitnado starts'),
            this.openLaunchpadOnStartup,
            'openLaunchpadOnStartup'
          )}

          ${this.renderToggleRow(
            msg('Launchpad: Direct Review Requests Only'),
            msg('Exclude Azure DevOps pull requests assigned only to a team or group you belong to'),
            this.launchpadDirectReviewsOnly,
            'launchpadDirectReviewsOnly'
          )}

          ${this.renderToggleRow(
            msg('Launchpad: Open Repositories Only'),
            msg('Only show Launchpad items belonging to currently open repository tabs'),
            this.launchpadOpenReposOnly,
            'launchpadOpenReposOnly'
          )}

          ${this.renderToggleRow(
            msg('Confirm Before Discard'),
            msg('Ask for confirmation when discarding changes. Deleting untracked files always asks.'),
            this.confirmBeforeDiscard,
            'confirmBeforeDiscard'
          )}

          ${this.renderToggleRow(
            msg('Auto-Stash on Checkout'),
            msg('Automatically stash and re-apply changes when switching branches'),
            this.autoStashOnCheckout,
            'autoStashOnCheckout'
          )}

          ${this.renderToggleRow(
            msg('Always Sign Off Commits'),
            msg('Start each new commit message with Sign off enabled, adding a Signed-off-by trailer'),
            this.alwaysSignOff,
            'alwaysSignOff'
          )}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Stale Branch Threshold')}</span>
              <span class="setting-description">${msg('Days without commits before a branch is marked stale (0 to disable)')}</span>
            </div>
            <input
              type="number"
              aria-label=${msg('Stale Branch Threshold')}
              min="0"
              .value=${String(this.staleBranchDays)}
              @change=${this.handleStaleBranchDaysChange}
              style="width: 80px;"
            />
          </div>

          ${this.renderToggleRow(
            msg('Minimize to Tray'),
            msg('Minimize to system tray instead of closing'),
            this.minimizeToTray,
            'minimizeToTray'
          )}

          ${this.renderToggleRow(
            msg('Native Notifications'),
            msg('Show system notifications for merge, rebase, cherry-pick, and revert conflicts'),
            this.showNativeNotifications,
            'showNativeNotifications'
          )}
        </div>

        <div class="settings-section" id="ai-features">
          <div class="section-title">${msg('AI Features')}</div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('AI Provider')}</span>
              <span class="setting-description">
                ${msg('Select the default AI provider for commit messages, PR descriptions, reviews, and conflict assistance')}
              </span>
            </div>
            <select
              id="ai-provider-select"
              aria-label=${msg('AI Provider')}
              .value=${this.activeProvider || ''}
              ?disabled=${this.savingProvider}
              @change=${(e: Event) => {
                const value = (e.target as HTMLSelectElement).value;
                if (value) this.handleProviderSelect(value as AiProviderType);
              }}
            >
              <option value="">${msg('Select provider...')}</option>
              ${this.aiProviders.map(
                (p) => html`
                  <option value=${p.providerType} ?selected=${this.activeProvider === p.providerType}>
                    ${p.name}
                    ${
                      // This component's own mirrors of the two security
                      // settings, so a change in the Security section above
                      // re-renders the list and both halves of the label come
                      // from the same live policy — the same shape as
                      // `renderShowAvatarsRow` handing
                      // `avatarBlockedExplanation` one settings slice.
                      providerStatusLabel(p, {
                        offlineMode: this.offlineMode,
                        remoteAllowlist: this.remoteAllowlist,
                      })
                    }
                  </option>
                `
              )}
            </select>
          </div>

          ${(() => {
            const activeInfo = this.getActiveProviderInfo();
            if (!activeInfo || activeInfo.providerType === 'local_inference') return nothing;
            const modelChoices = activeInfo.selectedModel && !activeInfo.models.includes(activeInfo.selectedModel)
              ? [activeInfo.selectedModel, ...activeInfo.models]
              : activeInfo.models;
            if (modelChoices.length === 0) return nothing;
            return html`
              <div class="setting-row">
                <div class="setting-label">
                  <span class="setting-name">${msg('Default Model')}</span>
                  <span class="setting-description">
                    ${msg(str`Model used by ${activeInfo.name} unless overridden per task`)}
                  </span>
                </div>
                <select
                  id="ai-model-select"
                  aria-label=${msg('Default Model')}
                  .value=${activeInfo.selectedModel ?? ''}
                  ?disabled=${this.savingProvider}
                  @change=${this.handleAiModelChange}
                >
                  <option value="">${msg('Provider default')}</option>
                  ${modelChoices.map((modelId) => html`<option value=${modelId}>${modelId}</option>`)}
                </select>
              </div>
            `;
          })()}

          ${this.aiError ? html`
            <div class="setting-row" data-search-status="true">
              <span class="error-text">${this.aiError}</span>
            </div>
          ` : nothing}

          ${this.aiProviders.filter(p => p.requiresApiKey).map(provider => {
            const testStatus = this.providerTestStatus[provider.providerType];
            const isTesting = this.testingProvider === provider.providerType;
            return html`
              <div class="setting-row">
                <div class="setting-label">
                  <span class="setting-name">${msg(str`${provider.name} API Key`)}</span>
                  <div class="provider-status-row">
                    ${provider.hasApiKey ? html`
                      <span class="status-indicator configured">
                        <span class="status-dot"></span>
                        ${msg('Configured')}
                      </span>
                    ` : html`
                      <span class="status-indicator not-configured">
                        <span class="status-dot"></span>
                        ${msg('Not configured')}
                      </span>
                    `}
                    ${testStatus === 'success' ? html`
                      <span class="status-indicator configured">
                        ${msg('✓ Working')}
                      </span>
                    ` : testStatus === 'failed' ? html`
                      <span class="status-indicator" style="color: var(--error-color); background: rgba(239, 68, 68, 0.1);">
                        ${msg('✗ Failed')}
                      </span>
                    ` : nothing}
                  </div>
                </div>
                <div style="display: flex; gap: 8px; align-items: center;">
                  <input
                    type="password"
                    aria-label=${msg(str`${provider.name} API Key`)}
                    placeholder=${provider.hasApiKey ? '••••••••' : msg('Enter API key...')}
                    .value=${this.apiKeyInputs[provider.providerType] || ''}
                    @input=${(e: Event) =>
                      this.handleApiKeyChange(
                        provider.providerType,
                        (e.target as HTMLInputElement).value
                      )}
                    style="width: 180px;"
                  />
                  <button
                    @click=${() => this.handleSaveApiKey(provider.providerType)}
                    ?disabled=${!(this.apiKeyInputs[provider.providerType] || '').trim()}
                  >
                    ${msg('Save')}
                  </button>
                  ${provider.hasApiKey ? html`
                    <button
                      @click=${() => this.handleRemoveApiKey(provider.providerType)}
                    >
                      ${msg('Remove')}
                    </button>
                  ` : nothing}
                  <button
                    @click=${() => this.handleTestProvider(provider.providerType)}
                    ?disabled=${isTesting || !provider.hasApiKey}
                  >
                    ${isTesting ? msg('Testing...') : msg('Test')}
                  </button>
                </div>
              </div>
            `;
          })}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Local Providers')}</span>
              <span class="setting-description">
                ${msg('Ollama and LM Studio are auto-detected when running locally')}
              </span>
            </div>
            <button
              @click=${() => this.loadAiProviders()}
            >
              ${msg('Refresh')}
            </button>
          </div>

          <gn-ai-routing-ledger></gn-ai-routing-ledger>
        </div>

        <div class="settings-section" id="local-ai">
          <div class="section-title">${msg('Local AI Engine')}</div>

          ${this.localAiError ? html`
            <div class="setting-row" data-search-status="true">
              <span class="error-text">${this.localAiError}</span>
            </div>
          ` : nothing}

          ${this.systemCapabilities ? html`
            <div class="setting-row">
              <div class="setting-label">
                <span class="setting-name">${msg('System')}</span>
                <span class="setting-description">
                  ${msg(str`RAM: ${localAiService.formatBytes(this.systemCapabilities.totalRamBytes)}`)}${this.systemCapabilities.unifiedMemory ? ` (${msg('Unified')})` : nothing}
                  ${this.systemCapabilities.gpuInfo
                    ? msg(str` | GPU: ${this.systemCapabilities.gpuInfo.name}`)
                    : msg(' | No dedicated GPU detected')}
                  ${this.systemCapabilities.npuInfo?.available
                    ? msg(str` | NPU: ${this.systemCapabilities.npuInfo.name}`)
                    : nothing}
                  | ${localAiService.getBackendDisplayName(this.systemCapabilities)}
                </span>
              </div>
              <span class="status-indicator ${this.systemCapabilities.recommendedTier !== 'none' ? 'configured' : 'not-configured'}">
                <span class="status-dot"></span>
                ${localAiService.getTierDisplayName(this.systemCapabilities.recommendedTier)}
              </span>
            </div>
          ` : html`
            <div class="setting-row">
              <span class="setting-description">${msg('Detecting system capabilities...')}</span>
            </div>
          `}

          ${this.localModelStatus === 'ready' ? html`
            <div class="setting-row">
              <div class="setting-label">
                <span class="setting-name">${msg('Engine Status')}</span>
                ${this.loadedModelName ? html`
                  <span class="setting-description">${this.loadedModelName}</span>
                ` : nothing}
              </div>
              <span class="status-indicator configured">
                <span class="status-dot"></span>
                ${msg('Model Loaded')}
              </span>
            </div>
          ` : this.localModelStatus === 'loading' ? html`
            <div class="setting-row">
              <div class="setting-label">
                <span class="setting-name">${msg('Engine Status')}</span>
              </div>
              <span class="status-indicator testing">${msg('Loading model...')}</span>
            </div>
          ` : this.localModelStatus === 'error' ? html`
            <div class="setting-row">
              <div class="setting-label">
                <span class="setting-name">${msg('Engine Status')}</span>
              </div>
              <span class="status-indicator" style="color: var(--error-color); background: rgba(239, 68, 68, 0.1);">
                ${msg('Engine error')}
              </span>
            </div>
          ` : nothing}

          ${this.recommendedModel && !this.isModelDownloaded(this.recommendedModel.id) ? html`
            <div class="setting-row">
              <div class="setting-label">
                <span class="setting-name">${msg(str`Recommended: ${this.recommendedModel.displayName}`)}</span>
                <span class="setting-description">
                  ${msg(str`${localAiService.formatBytes(this.recommendedModel.sizeBytes)} download`)}
                </span>
              </div>
              <button
                class="primary"
                @click=${() => this.handleDownloadModel(this.recommendedModel!.id)}
                ?disabled=${this.isModelDownloading(this.recommendedModel.id)}
              >
                ${this.isModelDownloading(this.recommendedModel.id) ? msg('Downloading...') : msg('Download')}
              </button>
            </div>
          ` : nothing}

          ${this.availableModels.map(model => {
            const downloadedEntry = this.getDownloadedModel(model.id);
            const hasDownloadError = downloadedEntry?.status === 'error';
            const downloaded = Boolean(downloadedEntry && !hasDownloadError);
            const downloading = this.isModelDownloading(model.id);
            const progress = this.downloadProgress[model.id];
            return html`
              <div class="setting-row" style="flex-direction: column; align-items: stretch; gap: 4px;">
                <div style="display: flex; justify-content: space-between; align-items: center;">
                  <div class="setting-label">
                    <span class="setting-name">${model.displayName}</span>
                    <span class="setting-description">
                      ${localAiService.formatBytes(model.sizeBytes)} |
                      ${localAiService.getTierDisplayName(model.tier)} |
                      ${model.architecture}
                    </span>
                  </div>
                  <div style="display: flex; gap: 4px;">
                    ${downloaded ? html`
                      ${this.localModelStatus === 'ready' && this.isModelLoaded(model.id) ? html`
                        <span class="status-indicator configured">${msg('Loaded')}</span>
                        <button @click=${() => this.handleUnloadModel()}>${msg('Unload')}</button>
                      ` : this.loadingModelId === model.id ? html`
                        <span class="status-indicator">${msg('Loading...')}</span>
                      ` : html`
                        <span class="status-indicator">${msg('Downloaded')}</span>
                        <button
                          @click=${() => this.handleLoadModel(model.id)}
                          ?disabled=${this.localModelStatus === 'loading' || this.loadingModelId !== null}
                        >${msg('Load')}</button>
                      `}
                      <button
                        class="danger"
                        ?disabled=${this.localModelStatus === 'loading' || this.loadingModelId !== null}
                        @click=${() => this.handleDeleteModel(model.id)}
                      >${msg('Delete')}</button>
                    ` : downloading ? html`
                      <button @click=${() => this.handleCancelDownload(model.id)}>${msg('Cancel')}</button>
                    ` : hasDownloadError ? html`
                      <span class="status-indicator" style="color: var(--error-color); background: rgba(239, 68, 68, 0.1);">${msg('Missing file')}</span>
                      <button @click=${() => this.handleDownloadModel(model.id)}>${msg('Redownload')}</button>
                      <button class="danger" @click=${() => this.handleDeleteModel(model.id)}>${msg('Delete')}</button>
                    ` : html`
                      <button @click=${() => this.handleDownloadModel(model.id)}>${msg('Download')}</button>
                    `}
                  </div>
                </div>
                ${downloading && progress ? html`
                  <div class="progress-bar">
                    <div class="progress-fill" style="width: ${progress.progressPercent}%"></div>
                  </div>
                  <span class="progress-text">
                    ${localAiService.formatBytes(progress.downloadedBytes)} / ${localAiService.formatBytes(progress.totalBytes)}
                    (${progress.progressPercent.toFixed(1)}%)
                  </span>
                ` : nothing}
              </div>
            `;
          })}

          ${this.downloadedModels
            .filter(dm => !this.availableModels.some(am => am.id === dm.id))
            .map(model => html`
              <div class="setting-row" style="flex-direction: column; align-items: stretch; gap: 4px;">
                <div style="display: flex; justify-content: space-between; align-items: center;">
                  <div class="setting-label">
                    <span class="setting-name">${model.displayName}</span>
                    <span class="setting-description">
                      ${localAiService.formatBytes(model.sizeBytes)} | ${msg('Custom GGUF')}
                    </span>
                  </div>
                  <div style="display: flex; gap: 4px;">
                    ${model.status === 'error' ? html`
                      <span class="status-indicator" style="color: var(--error-color); background: rgba(239, 68, 68, 0.1);">
                        ${msg('Missing file')}
                      </span>
                    ` : this.localModelStatus === 'ready' && this.loadedModelName === model.displayName ? html`
                      <span class="status-indicator configured">${msg('Loaded')}</span>
                      <button @click=${() => this.handleUnloadModel()}>${msg('Unload')}</button>
                    ` : this.loadingModelId === model.id ? html`
                      <span class="status-indicator">${msg('Loading...')}</span>
                    ` : html`
                      <span class="status-indicator">${msg('Downloaded')}</span>
                      <button
                        @click=${() => this.handleLoadModel(model.id)}
                        ?disabled=${this.localModelStatus === 'loading' || this.loadingModelId !== null}
                      >${msg('Load')}</button>
                    `}
                    <button
                      class="danger"
                      ?disabled=${this.localModelStatus === 'loading' || this.loadingModelId !== null}
                      @click=${() => this.handleDeleteModel(model.id)}
                    >${msg('Delete')}</button>
                  </div>
                </div>
              </div>
            `)}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Custom Model')}</span>
              <span class="setting-description">
                ${msg('Import a local .gguf model file from disk')}
              </span>
            </div>
            <button @click=${() => this.handleImportCustomModel()}>
              ${msg('Import .gguf…')}
            </button>
          </div>
        </div>

        <div class="settings-section" id="mcp-server">
          <div class="section-title">${msg('MCP Server')}</div>
          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Context Proxy')}</span>
              <span class="setting-description">
                ${msg('Allow external tools (Cursor, VS Code) to query Git context via MCP. Restarts automatically on launch while enabled.')}
              </span>
            </div>
            <div style="display: flex; gap: 8px; align-items: center;">
              <span class="status-indicator ${this.mcpStatus.running ? 'configured' : 'not-configured'}">
                <span class="status-dot"></span>
                ${this.mcpStatus.running ? msg('Running') : this.mcpEnabled ? msg('Stopped') : msg('Disabled')}
              </span>
              ${!this.mcpStatus.running && this.mcpEnabled ? html`
                <button
                  class="mcp-disable"
                  @click=${this.handleMcpDisable}
                  ?disabled=${this.mcpLoading || this.mcpToggling}
                >
                  ${msg('Disable')}
                </button>
              ` : nothing}
              <button
                class="mcp-toggle"
                @click=${this.handleMcpToggle}
                ?disabled=${this.mcpLoading || this.mcpToggling}
              >
                ${this.mcpToggling
                  ? '...'
                  : this.mcpStatus.running
                    ? msg('Stop')
                    : this.mcpEnabled
                      ? msg('Retry')
                      : msg('Start')}
              </button>
            </div>
          </div>

          ${this.mcpError ??
          (!this.mcpStatus.running && this.mcpEnabled ? this.mcpStatus.lastError : null)
            ? html`
                <div class="setting-row" data-search-status="true">
                  <span class="error-text">
                    ${this.mcpError ?? this.mcpStatus.lastError}
                  </span>
                </div>
              `
            : nothing}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Port')}</span>
              <span class="setting-description">
                ${msg('Localhost port for the MCP server')}
              </span>
            </div>
            <input
              type="number"
              aria-label=${msg('Port')}
              min="1024"
              max="65535"
              .value=${String(this.mcpPort)}
              @change=${this.handleMcpPortChange}
              ?disabled=${this.mcpLoading || this.mcpStatus.running || this.mcpToggling}
              style="width: 80px;"
            />
          </div>

          ${this.mcpStatus.running && this.mcpStatus.url ? html`
            <div class="setting-row">
              <div class="setting-label">
                <span class="setting-name">${msg('Connection URL')}</span>
                <span class="setting-description" style="font-family: monospace;">
                  ${this.mcpStatus.url}
                </span>
              </div>
            </div>
          ` : nothing}

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('Shared Access Token')}</span>
              <span class="setting-description">
                ${msg('Shared token accepted by MCP requests alongside individually issued named client tokens. Keep it secret: anyone who has it can read the history and contents of your open repositories.')}
              </span>
            </div>
            <div class="mcp-token-controls">
              <code class="mcp-token-value">
                ${this.mcpToken
                  ? this.mcpTokenRevealed
                    ? this.mcpToken
                    : this.maskedMcpToken()
                  : msg('Not generated yet')}
              </code>
              <button
                class="mcp-token-reveal"
                @click=${this.handleMcpTokenReveal}
                ?disabled=${!this.mcpToken}
              >
                ${this.mcpTokenRevealed ? msg('Hide') : msg('Reveal')}
              </button>
              <button
                class="mcp-token-copy"
                @click=${this.handleMcpTokenCopy}
                ?disabled=${!this.mcpToken}
              >
                ${msg('Copy')}
              </button>
              <button
                class="mcp-token-regenerate"
                @click=${this.handleMcpRegenerateToken}
                ?disabled=${this.mcpRegenerating}
              >
                ${this.mcpRegenerating ? '...' : msg('Regenerate')}
              </button>
            </div>
          </div>

          <div class="setting-row">
            <div class="setting-label">
              <span class="setting-name">${msg('MCP Client Configuration')}</span>
              <span class="setting-description">
                ${msg('Paste this into your MCP client. A client set up before Gitnado required a token must add the Authorization header, or its requests are refused with 401.')}
              </span>
            </div>
            <button
              class="mcp-snippet-copy"
              @click=${this.handleMcpSnippetCopy}
              ?disabled=${!this.mcpToken}
            >
              ${msg('Copy')}
            </button>
          </div>
          <pre class="mcp-client-config"><code>${this.mcpClientConfigSnippet(
            this.mcpTokenRevealed
          )}</code></pre>

          <gn-mcp-clients .port=${this.mcpPort}></gn-mcp-clients>

          <gn-mcp-write-settings></gn-mcp-write-settings>

          <gn-mcp-external-servers></gn-mcp-external-servers>
        </div>

        <div class="settings-section" id="about">
          <div class="section-title">${msg('About')}</div>

          <div class="setting-row" data-search-keywords="check for updates update version">
            <div class="version-info">
              <span class="version-text">
                ${msg('Version:')} <span class="version-number">${this.appVersion || msg('Loading...')}</span>
              </span>
              ${this.updateStatus === 'checking' ? html`
                <span class="update-status">${msg('Checking for updates...')}</span>
              ` : this.updateStatus === 'available' ? html`
                <span class="update-status available">${msg(str`Update available: v${this.latestVersion}`)}</span>
              ` : this.updateStatus === 'up-to-date' ? html`
                <span class="update-status">${msg("You're up to date!")}</span>
              ` : this.updateStatus === 'failed' ? html`
                <span class="error-text update-error">${this.updateError}</span>
              ` : ''}
            </div>
            <button
              class="check-update-btn"
              @click=${this.updateStatus === 'available'
                ? this.handleInstallUpdate
                : this.handleCheckForUpdate}
              ?disabled=${this.updateStatus === 'checking' || this.installingUpdate}
            >
              ${this.updateStatus === 'checking'
                ? msg('Checking...')
                : this.installingUpdate
                  ? msg('Installing...')
                  : this.updateStatus === 'available'
                    ? msg('Install & Restart')
                    : msg('Check for Updates')}
            </button>
          </div>
        </div>
          </div>

          <div class="footer">
            <button class="danger" @click=${this.handleReset} ?disabled=${this.resetting}>${msg('Reset to Defaults')}</button>
            <button class="primary" @click=${this.handleClose}>${msg('Done')}</button>
          </div>
        </div>
      </div>
    `;
  }
}
