import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import { repositoryStore } from '../../../stores/repository.store.ts';
import { settingsStore } from '../../../stores/settings.store.ts';
import { uiStore } from '../../../stores/ui.store.ts';
import type { Repository } from '../../../types/git.types.ts';
import type { GnSettingsDialog } from '../gn-settings-dialog.ts';

let releaseOld: ((value: unknown) => void) | undefined;
let delayOld = false;
let customToolMode = false;
let inheritedCustomMode = false;
let mcpSaveFail: boolean | 'empty' = false;
let mcpEnabledMock = false;
let releaseFirstMcpSave: (() => void) | null = null;
let holdFirstMcpSave = false;
let mcpStartedPorts: number[] = [];
let mcpCompletedPorts: number[] = [];
let mcpInFlight = 0;
let mcpMaxInFlight = 0;
let mergeToolWrites: Array<{ path: string; cmd: string }> = [];
let diffToolWrites: Array<{ path: string; cmd: string }> = [];
let removeKeyFail: boolean | 'empty' = false;
let modelErrorMode = false;
let updateAvailableMode = false;
let installUpdateCalls = 0;
let unloadCalls = 0;
let unloadFail: boolean | 'empty' = false;
let setModelFail: boolean | 'empty' = false;
let activeProviderMock: string | null = null;
let openAiModelsMock: string[] = ['gpt-4o', 'gpt-5.4-mini'];
let openAiSelectedModelMock: string | null = 'gpt-4o';
let setModelCalls: Array<{ provider: string; model: string | null }> = [];
let customGgufErrorMode = false;
let deletedModels: string[] = [];
let savedKeys: Array<{ provider: string; apiKey: string | null }> = [];
let callbackId = 0;

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: Record<string, unknown>) => {
    if (command === 'get_merge_tool_config') {
      if (customToolMode || inheritedCustomMode) {
        return Promise.resolve({ toolName: 'custom', toolCmd: 'my-merge $BASE' });
      }
      if (delayOld && args?.path === '/old') {
        return new Promise((resolve) => {
          releaseOld = resolve;
        });
      }
      return Promise.resolve({ toolName: args?.path === '/new' ? 'vimdiff' : 'meld', toolCmd: null });
    }
    if (command === 'get_diff_tool') {
      if (customToolMode || inheritedCustomMode) {
        return Promise.resolve({ tool: 'custom', cmd: 'my-diff $LOCAL' });
      }
      return Promise.resolve({ tool: null, cmd: null });
    }
    if (command === 'unset_git_config') return Promise.resolve(null);
    if (command === 'set_merge_tool_config') {
      mergeToolWrites.push({ path: String(args?.path ?? ''), cmd: String(args?.toolCmd ?? '') });
      return Promise.resolve(null);
    }
    if (command === 'set_diff_tool') {
      diffToolWrites.push({ path: String(args?.path ?? ''), cmd: String(args?.cmd ?? '') });
      return Promise.resolve(null);
    }
    if (command === 'get_available_merge_tools') {
      return Promise.resolve([
        { name: 'meld', displayName: 'Meld', available: true },
        { name: 'vimdiff', displayName: 'Vimdiff', available: true },
      ]);
    }
    if (command === 'list_diff_tools') return Promise.resolve([]);
    if (command === 'get_ai_providers') {
      return Promise.resolve([
        {
          providerType: 'open_ai',
          name: 'OpenAI',
          available: true,
          probed: true,
          requiresApiKey: true,
          hasApiKey: true,
          endpoint: 'https://api.openai.com/v1',
          models: openAiModelsMock,
          selectedModel: openAiSelectedModelMock,
        },
        {
          providerType: 'local_inference',
          name: 'Local AI',
          available: true,
          probed: true,
          requiresApiKey: false,
          hasApiKey: false,
          endpoint: '',
          models: ['model-a'],
          selectedModel: 'model-a',
        },
      ]);
    }
    if (command === 'get_active_ai_provider') {
      return Promise.resolve(activeProviderMock);
    }
    if (command === 'set_ai_model') {
      if (setModelFail) {
        return Promise.reject(new Error(setModelFail === 'empty' ? '' : 'invalid model'));
      }
      const model = (args?.model as string | null) ?? null;
      setModelCalls.push({ provider: String(args?.providerType ?? ''), model });
      openAiSelectedModelMock = model;
      return Promise.resolve(null);
    }
    if (command === 'set_ai_api_key') {
      if (removeKeyFail && args?.apiKey === null) {
        return Promise.reject(new Error(removeKeyFail === 'empty' ? '' : 'keyring locked'));
      }
      savedKeys.push({
        provider: String(args?.providerType ?? ''),
        apiKey: (args?.apiKey as string | null) ?? null,
      });
      return Promise.resolve(null);
    }
    if (command === 'get_mcp_status') {
      return Promise.resolve({ running: false, port: 3001, url: null });
    }
    if (command === 'get_mcp_config') {
      return Promise.resolve({ enabled: mcpEnabledMock, port: 3001, authToken: 'tok', allowedOrigins: [] });
    }
    if (command === 'set_mcp_config') {
      const cfg = (args?.config as { port?: number; enabled?: boolean } | undefined) ?? {};
      const port = Number(cfg.port ?? 0);
      mcpStartedPorts.push(port);
      mcpInFlight++;
      mcpMaxInFlight = Math.max(mcpMaxInFlight, mcpInFlight);
      const finish = () => {
        mcpInFlight--;
        mcpCompletedPorts.push(port);
      };
      if (holdFirstMcpSave) {
        holdFirstMcpSave = false;
        return new Promise((_resolve, reject) => {
          releaseFirstMcpSave = () => {
            finish();
            reject(new Error('stale write failed'));
          };
        });
      }
      if (mcpSaveFail) {
        finish();
        return Promise.reject(new Error(mcpSaveFail === 'empty' ? '' : 'disk full'));
      }
      if (typeof cfg.enabled === 'boolean') mcpEnabledMock = cfg.enabled;
      finish();
      return Promise.resolve(null);
    }
    if (command === 'check_for_update') {
      return Promise.resolve(
        updateAvailableMode
          ? { updateAvailable: true, currentVersion: '1.2.0', latestVersion: '9.9.9', releaseNotes: null }
          : { updateAvailable: false, currentVersion: '1.2.0', latestVersion: '1.2.0', releaseNotes: null },
      );
    }
    if (command === 'download_and_install_update') {
      installUpdateCalls++;
      return Promise.resolve(null);
    }
    if (command === 'unload_model') {
      unloadCalls++;
      if (unloadFail) {
        return Promise.reject(new Error(unloadFail === 'empty' ? '' : 'engine busy'));
      }
      return Promise.resolve(null);
    }
    if (command === 'delete_model') {
      deletedModels.push(String(args?.modelId ?? ''));
      return Promise.resolve(null);
    }
    if (command === 'get_available_models') {
      return Promise.resolve([
        {
          id: 'model-a',
          displayName: 'Model A',
          hfRepo: 'org/a',
          hfFilename: 'a.gguf',
          sha256: 'a'.repeat(64),
          sizeBytes: 1024,
          minRamBytes: 1024,
          tier: 'ultra_light',
          architecture: 'qwen2',
          contextLength: 4096,
        },
      ]);
    }
    if (command === 'get_downloaded_models') {
      return Promise.resolve([
        {
          id: 'model-a',
          displayName: 'Model A',
          sizeBytes: 1024,
          path: '/a.gguf',
          status: modelErrorMode ? 'error' : 'ready',
        },
        {
          id: 'model-b',
          displayName: 'Model B',
          sizeBytes: 1024,
          path: '/b.gguf',
          status: customGgufErrorMode ? 'error' : 'downloaded',
        },
      ]);
    }
    if (command === 'get_model_status') return Promise.resolve(modelErrorMode ? 'error' : 'ready');
    if (command === 'get_loaded_model_name') return Promise.resolve('Model A');
    return Promise.resolve(null);
  },
  transformCallback: () => callbackId++,
};
(globalThis as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
  convertCallback: () => 0,
  unregisterListener: () => {},
};

import '../gn-settings-dialog.ts';

function repo(path: string): Repository {
  return {
    path, name: path.slice(1), isValid: true, isBare: false, headRef: 'main',
    detachedHeadOid: null, state: 'clean', isShallow: false, isPartialClone: false,
    cloneFilter: null,
  };
}

describe('settings center-pane behavior and audit fixes', () => {
  beforeEach(() => {
    repositoryStore.getState().reset();
    settingsStore.getState().resetToDefaults();
    uiStore.setState({ toasts: [] });
    releaseOld = undefined;
    delayOld = false;
    customToolMode = false;
    inheritedCustomMode = false;
    mcpSaveFail = false;
    releaseFirstMcpSave = null;
    holdFirstMcpSave = false;
    removeKeyFail = false;
    modelErrorMode = false;
    updateAvailableMode = false;
    installUpdateCalls = 0;
    unloadCalls = 0;
    unloadFail = false;
    setModelFail = false;
    activeProviderMock = null;
    openAiModelsMock = ['gpt-4o', 'gpt-5.4-mini'];
    openAiSelectedModelMock = 'gpt-4o';
    setModelCalls = [];
    customGgufErrorMode = false;
    deletedModels = [];
    savedKeys = [];
  });

  afterEach(() => {
    repositoryStore.getState().reset();
    settingsStore.getState().resetToDefaults();
  });

  it('reloads tools for the selected repository and drops stale responses and errors', async () => {
    delayOld = true;
    repositoryStore.getState().addRepository(repo('/old'));
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => !!releaseOld);

    // Same-repo update should be a no-op
    repositoryStore.getState().updateRepoData('/old', { branches: [] });
    await el.updateComplete;

    repositoryStore.getState().addRepository(repo('/new'));
    await waitUntil(() => el.shadowRoot?.querySelector<HTMLSelectElement>('#merge-tool-select')?.value === 'vimdiff');
    expect(el.shadowRoot?.querySelector('.repo-scope-path')?.textContent?.trim()).to.equal('/new');

    // Stale resolution from /old is ignored
    releaseOld!({ toolName: 'meld', toolCmd: null });
    await new Promise((resolve) => setTimeout(resolve, 0));
    await el.updateComplete;
    expect(el.shadowRoot?.querySelector<HTMLSelectElement>('#merge-tool-select')?.value).to.equal('vimdiff');

    // Repo close resets tool state and displays empty-repo guidance
    repositoryStore.getState().reset();
    await el.updateComplete;
    expect(el.shadowRoot?.textContent).to.contain('Open a repository to configure external tools');
  });

  it('stays live-synced with settingsStore changes made outside the Settings tab', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await el.updateComplete;

    settingsStore.getState().setWordWrap(false);
    settingsStore.getState().setDiffContextLines(7);
    await el.updateComplete;

    const contextInput = el.shadowRoot!.querySelector<HTMLInputElement>('#diff-context-lines-input')!;
    expect(contextInput.value).to.equal('7');
  });

  it('trims default branch name and falls back to main when blank', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await el.updateComplete;

    const input = el.shadowRoot!.querySelector<HTMLInputElement>('input[aria-label="Default Branch Name"]')!;
    input.value = '  develop  ';
    input.dispatchEvent(new Event('change'));
    expect(settingsStore.getState().defaultBranchName).to.equal('develop');
    expect(input.value).to.equal('develop');

    input.value = '   ';
    input.dispatchEvent(new Event('change'));
    expect(settingsStore.getState().defaultBranchName).to.equal('main');
    expect(input.value).to.equal('main');
  });

  it('places Network Operation Timeout under Network & Sync and shows Offline Mode notes', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await el.updateComplete;

    const networkSection = el.shadowRoot!.querySelector('#network-sync')!;
    expect(networkSection.querySelector('input[aria-label="Network Operation Timeout"]')).to.exist;
    expect(el.shadowRoot!.querySelector('#behavior input[aria-label="Network Operation Timeout"]')).to.not.exist;
    expect(networkSection.querySelectorAll('.setting-unavailable-reason')).to.have.lengthOf(0);

    settingsStore.getState().setOfflineMode(true);
    await el.updateComplete;

    expect(networkSection.querySelectorAll('.setting-unavailable-reason')).to.have.lengthOf(2);
    const securitySection = el.shadowRoot!.querySelector('#security')!;
    expect(securitySection.textContent).to.contain('All remote operations are blocked while Offline Mode is enabled.');
  });

  it('clears API key input after saving successfully', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => !!el.shadowRoot?.querySelector('input[aria-label="OpenAI API Key"]'));

    const input = el.shadowRoot!.querySelector<HTMLInputElement>('input[aria-label="OpenAI API Key"]')!;
    input.value = 'sk-secret-key';
    input.dispatchEvent(new Event('input'));
    await el.updateComplete;

    const row = input.closest('.setting-row')!;
    const saveBtn = Array.from(row.querySelectorAll('button')).find((b) => b.textContent?.trim() === 'Save')!;
    saveBtn.click();
    await waitUntil(() => savedKeys.length === 1 && input.value === '');

    expect(input.value).to.equal('');
  });

  it('unloads local model on delete only when deleting the loaded or unknown model', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => (el as unknown as { downloadedModels: unknown[] }).downloadedModels.length === 2);

    // Deleting model-b (NOT the loaded Model A) must not unload Model A
    await (el as unknown as { handleDeleteModel: (id: string) => Promise<void> }).handleDeleteModel('model-b');
    expect(unloadCalls).to.equal(0);
    expect(deletedModels).to.deep.equal(['model-b']);

    // Deleting model-a (currently loaded Model A) MUST unload first
    await (el as unknown as { handleDeleteModel: (id: string) => Promise<void> }).handleDeleteModel('model-a');
    expect(unloadCalls).to.equal(1);
    expect(deletedModels).to.deep.equal(['model-b', 'model-a']);

    // Deleting an unknown model id while ready falls back to unloading
    await (el as unknown as { handleDeleteModel: (id: string) => Promise<void> }).handleDeleteModel('unknown-id');
    expect(unloadCalls).to.equal(2);
  });

  it('filters sections and rows by search, supports clear & Escape, and navigates via sidebar and scroll', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await el.updateComplete;

    const search = el.shadowRoot!.querySelector<HTMLInputElement>('#settings-search-input')!;
    const visibleNavButtons = () =>
      Array.from(el.shadowRoot!.querySelectorAll<HTMLButtonElement>('.nav-item')).filter((b) => !b.hidden);
    expect(visibleNavButtons()).to.have.lengthOf(14);

    // Match by section title keeps all rows inside that section visible and genuinely hides others
    search.value = 'Security';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector<HTMLElement>('#security')!.hidden).to.be.false;
    expect(el.shadowRoot!.querySelector<HTMLElement>('#appearance')!.hidden).to.be.true;
    expect(getComputedStyle(el.shadowRoot!.querySelector<HTMLElement>('#appearance')!).display).to.equal('none');
    expect(visibleNavButtons().some((b) => b.textContent?.trim() === 'Security')).to.be.true;

    // Match text inside nested shadow DOM components (e.g. gn-ai-routing-ledger)
    const routingHost = el.shadowRoot!.querySelector('gn-ai-routing-ledger')!;
    const nestedText = (routingHost.shadowRoot?.textContent || '').trim().split(/\s+/)[0] || 'Routing';
    search.value = nestedText;
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector<HTMLElement>('#ai-features')!.hidden).to.be.false;

    // Match by specific row text hides non-matching sections
    search.value = 'Stale Branch';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector<HTMLElement>('#behavior')!.hidden).to.be.false;
    expect(el.shadowRoot!.querySelector<HTMLElement>('#security')!.hidden).to.be.true;

    // No matches shows empty state and scroll-spy safely ignores empty section list
    search.value = 'zzz-nonexistent-setting-zzz';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    el.shadowRoot!.querySelector<HTMLElement>('.settings-main')!.dispatchEvent(new Event('scroll'));
    const emptyEl = el.shadowRoot!.querySelector<HTMLElement>('.search-empty')!;
    expect(emptyEl.hidden).to.be.false;
    expect(emptyEl.textContent?.trim()).to.equal('No settings match your search.');
    expect(visibleNavButtons()).to.have.lengthOf(0);

    // Escape clears non-empty search and stops propagation
    let parentEscaped = 0;
    el.addEventListener('keydown', (e: KeyboardEvent) => {
      if (e.key === 'Escape') parentEscaped++;
    });
    search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, composed: true }));
    await el.updateComplete;
    expect(search.value).to.equal('');
    expect(parentEscaped).to.equal(0);
    expect(emptyEl.hidden).to.be.true;
    expect(visibleNavButtons()).to.have.lengthOf(14);

    // Escape when search is already empty closes the Settings tab
    let closeCount = 0;
    el.addEventListener('close', () => { closeCount++; });
    search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, composed: true }));
    expect(closeCount).to.equal(1);
    expect(parentEscaped).to.equal(0);

    // Escape while IME composition is active must be ignored
    search.value = 'Theme';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    const composingEsc = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, composed: true });
    Object.defineProperty(composingEsc, 'isComposing', { value: true });
    search.dispatchEvent(composingEsc);
    await el.updateComplete;
    expect(search.value).to.equal('Theme');

    // Clear button also resets search and recomputes scroll-spy activeSection
    el.shadowRoot!.querySelector<HTMLButtonElement>('.search-clear-btn')!.click();
    await el.updateComplete;
    expect(search.value).to.equal('');

    // Clicking a category nav button activates it and scrolls target into view
    const aboutBtn = visibleNavButtons().find((b) => b.textContent?.trim() === 'About')!;
    aboutBtn.click();
    await el.updateComplete;
    expect(aboutBtn.classList.contains('active')).to.be.true;
    expect(aboutBtn.getAttribute('aria-current')).to.equal('location');

    // Scroll-spy updates activeSection based on section positions
    const main = el.shadowRoot!.querySelector<HTMLElement>('.settings-main')!;
    main.dispatchEvent(new Event('scroll'));
    await el.updateComplete;
    expect(visibleNavButtons()[0].classList.contains('active')).to.be.true;

    // Repeated scroll with unchanged section is a no-op
    main.dispatchEvent(new Event('scroll'));
    await el.updateComplete;
    expect(visibleNavButtons()[0].classList.contains('active')).to.be.true;
  });

  it('renders icon-only section nav with explanatory tooltips and scrolls only .settings-main', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await el.updateComplete;

    const nav = el.shadowRoot!.querySelector<HTMLElement>('.settings-nav')!;
    const navButtons = Array.from(nav.querySelectorAll<HTMLButtonElement>('.nav-item'));
    expect(navButtons).to.have.lengthOf(14);
    for (const btn of navButtons) {
      expect(btn.querySelector('svg')).to.exist;
      expect(btn.getAttribute('aria-label')).to.be.a('string').and.not.be.empty;
      expect(btn.getAttribute('title')).to.include(`${btn.getAttribute('aria-label')} — `);
    }

    const main = el.shadowRoot!.querySelector<HTMLElement>('.settings-main')!;
    const scrollCalls: Array<ScrollToOptions | undefined> = [];
    const origScrollTo = main.scrollTo.bind(main);
    main.scrollTo = ((options?: ScrollToOptions) => {
      scrollCalls.push(options);
    }) as typeof main.scrollTo;

    const aboutBtn = navButtons.find((b) => b.dataset.sectionId === 'about')!;
    aboutBtn.click();
    await el.updateComplete;
    expect(scrollCalls).to.have.lengthOf(1);
    expect(scrollCalls[0]?.behavior).to.equal('smooth');
    expect(scrollCalls[0]?.top).to.be.at.least(0);

    // Navigating to a nonexistent section safely returns without scrolling
    (el as unknown as { handleNavigateSection: (id: string) => void }).handleNavigateSection('does-not-exist');
    expect(scrollCalls).to.have.lengthOf(1);
    main.scrollTo = origScrollTo;
  });

  it('syncs availableUpdateVersion from host into About section and nav badge without overriding manual state', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await el.updateComplete;

    expect(el.shadowRoot!.querySelector('.nav-item[data-section-id="about"] .nav-item-badge')).to.equal(null);

    el.availableUpdateVersion = '1.4.0';
    await el.updateComplete;

    expect(el.shadowRoot!.querySelector('.nav-item[data-section-id="about"] .nav-item-badge')).to.exist;
    const btn = el.shadowRoot!.querySelector<HTMLButtonElement>('.check-update-btn')!;
    expect(btn.textContent?.trim()).to.equal('Install & Restart');
    expect(el.shadowRoot!.querySelector('#about')!.textContent).to.include('v1.4.0');

    // Subsequent prop update does not overwrite non-idle state
    (el as unknown as { updateStatus: string }).updateStatus = 'up-to-date';
    el.availableUpdateVersion = '1.5.0';
    await el.updateComplete;
    expect((el as unknown as { updateStatus: string }).updateStatus).to.equal('up-to-date');
  });

  it('normalizes stored custom merge/diff tools to __custom__ on load and inherited unset fallback', async () => {
    customToolMode = true;
    repositoryStore.getState().addRepository(repo('/custom-repo'));
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => el.shadowRoot?.querySelector<HTMLSelectElement>('#merge-tool-select')?.value === '__custom__');

    expect(el.shadowRoot!.querySelector<HTMLSelectElement>('#merge-tool-select')!.value).to.equal('__custom__');
    expect(el.shadowRoot!.querySelector<HTMLSelectElement>('#diff-tool-select')!.value).to.equal('__custom__');
    const customCmdInputs = Array.from(el.shadowRoot!.querySelectorAll<HTMLInputElement>('#external-tools input[type="text"]'));
    expect(customCmdInputs.map((i) => i.value)).to.deep.equal(['my-merge $BASE', 'my-diff $LOCAL']);

    // Clearing local override when global custom tool remains keeps __custom__ selected
    inheritedCustomMode = true;
    const mergeSelect = el.shadowRoot!.querySelector<HTMLSelectElement>('#merge-tool-select')!;
    mergeSelect.value = '';
    mergeSelect.dispatchEvent(new Event('change'));
    await waitUntil(() => mergeSelect.value === '__custom__');

    const diffSelect = el.shadowRoot!.querySelector<HTMLSelectElement>('#diff-tool-select')!;
    diffSelect.value = '';
    diffSelect.dispatchEvent(new Event('change'));
    await waitUntil(() => diffSelect.value === '__custom__');
  });

  it('checks for updates without automatically installing and restarting', async () => {
    updateAvailableMode = true;
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await el.updateComplete;

    const btn = el.shadowRoot!.querySelector<HTMLButtonElement>('.check-update-btn')!;
    btn.click();
    await waitUntil(() => btn.textContent?.trim() === 'Install & Restart');
    expect(installUpdateCalls).to.equal(0);
  });

  it('validates agent branch patterns, bounded numeric inputs, and rolls back MCP port on save failure', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await el.updateComplete;

    const patternInput = el.shadowRoot!.querySelector<HTMLInputElement>('#agent-branch-pattern-input')!;
    patternInput.value = ' , , ';
    patternInput.dispatchEvent(new Event('change'));
    await el.updateComplete;
    expect(settingsStore.getState().agentBranchPattern).to.equal('agent/*');
    expect(patternInput.value).to.equal('agent/*');

    patternInput.value = ' bot/* , agent/* ';
    patternInput.dispatchEvent(new Event('change'));
    await el.updateComplete;
    expect(settingsStore.getState().agentBranchPattern).to.equal('bot/*, agent/*');

    const autoFetchInput = el.shadowRoot!.querySelector<HTMLInputElement>('input[aria-label="Auto-Fetch Interval"]')!;
    autoFetchInput.value = '1e3';
    autoFetchInput.dispatchEvent(new Event('change'));
    expect(settingsStore.getState().autoFetchInterval).to.equal(0);
    autoFetchInput.value = '5000';
    autoFetchInput.dispatchEvent(new Event('change'));
    expect(settingsStore.getState().autoFetchInterval).to.equal(1440);

    const timeoutInput = el.shadowRoot!.querySelector<HTMLInputElement>('input[aria-label="Network Operation Timeout"]')!;
    timeoutInput.value = '9999';
    timeoutInput.dispatchEvent(new Event('change'));
    expect(settingsStore.getState().networkOperationTimeout).to.equal(3600);

    const staleInput = el.shadowRoot!.querySelector<HTMLInputElement>('input[aria-label="Stale Branch Threshold"]')!;
    staleInput.value = '99999';
    staleInput.dispatchEvent(new Event('change'));
    expect(settingsStore.getState().staleBranchDays).to.equal(36500);

    // MCP port success & rollback on failure
    await waitUntil(() => el.shadowRoot?.querySelector('#mcp-server input[type="number"]') !== null);
    const portInput = el.shadowRoot!.querySelector<HTMLInputElement>('#mcp-server input[type="number"]')!;
    portInput.value = '4040';
    portInput.dispatchEvent(new Event('change'));
    await waitUntil(() => (el as unknown as { mcpPort: number }).mcpPort === 4040);

    mcpSaveFail = true;
    portInput.value = '5050';
    portInput.dispatchEvent(new Event('change'));
    await waitUntil(() => (el as unknown as { mcpError: string | null }).mcpError === 'disk full');
    expect((el as unknown as { mcpPort: number }).mcpPort).to.equal(4040);
    expect(portInput.value).to.equal('4040');

    mcpSaveFail = 'empty';
    portInput.value = '5051';
    portInput.dispatchEvent(new Event('change'));
    await waitUntil(() => (el as unknown as { mcpError: string | null }).mcpError === 'Failed to save MCP port');

    // Overlapping MCP port saves: strictly serialized (second does not start until first settles)
    // and earlier failure must not roll back a newer queued save
    mcpSaveFail = false;
    mcpStartedPorts = [];
    mcpCompletedPorts = [];
    mcpInFlight = 0;
    mcpMaxInFlight = 0;
    holdFirstMcpSave = true;
    portInput.value = '6060';
    portInput.dispatchEvent(new Event('change'));
    await waitUntil(() => releaseFirstMcpSave !== null);
    expect(mcpStartedPorts).to.deep.equal([6060]);

    portInput.value = '6061';
    portInput.dispatchEvent(new Event('change'));
    // Second write must still be queued while first write is in flight
    await Promise.resolve();
    expect(mcpStartedPorts).to.deep.equal([6060]);
    expect(mcpMaxInFlight).to.equal(1);

    releaseFirstMcpSave!();
    await waitUntil(() => (el as unknown as { mcpPort: number }).mcpPort === 6061 && (el as unknown as { mcpError: string | null }).mcpError === null);
    expect(portInput.value).to.equal('6061');
    expect(mcpStartedPorts).to.deep.equal([6060, 6061]);
    expect(mcpCompletedPorts).to.deep.equal([6060, 6061]);
    expect(mcpMaxInFlight).to.equal(1);

    // Consecutive failing overlapping saves roll back to last persisted port (6061), not unsaved 5333
    holdFirstMcpSave = true;
    releaseFirstMcpSave = null;
    mcpSaveFail = true;
    portInput.value = '5333';
    portInput.dispatchEvent(new Event('change'));
    await waitUntil(() => releaseFirstMcpSave !== null);
    portInput.value = '5444';
    portInput.dispatchEvent(new Event('change'));
    releaseFirstMcpSave!();
    await waitUntil(() => (el as unknown as { mcpError: string | null }).mcpError === 'disk full');
    expect((el as unknown as { mcpPort: number }).mcpPort).to.equal(6061);
    expect(portInput.value).to.equal('6061');

    // Enabling MCP server via toggle persists mcpPort into persistedMcpPort
    mcpSaveFail = false;
    await (el as unknown as { handleMcpToggle: () => Promise<void> }).handleMcpToggle();
    expect((el as unknown as { mcpEnabled: boolean }).mcpEnabled).to.be.true;
  });

  it('ignores stale external tool command change events after switching repositories', async () => {
    customToolMode = true;
    mergeToolWrites = [];
    diffToolWrites = [];
    repositoryStore.getState().addRepository(repo('/repo-a'));
    repositoryStore.getState().addRepository(repo('/repo-b'));
    repositoryStore.getState().setActiveIndex(0);

    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => el.shadowRoot?.querySelector<HTMLInputElement>('input[aria-label="Merge Tool Command"]')?.dataset.repoPath === '/repo-a');

    const mergeInput = el.shadowRoot!.querySelector<HTMLInputElement>('input[aria-label="Merge Tool Command"]')!;
    const diffInput = el.shadowRoot!.querySelector<HTMLInputElement>('input[aria-label="Diff Tool Command"]')!;

    // Empty custom commands are ignored without writing
    mergeInput.value = '';
    mergeInput.dispatchEvent(new Event('change'));
    diffInput.value = '';
    diffInput.dispatchEvent(new Event('change'));
    await el.updateComplete;
    expect(mergeToolWrites).to.deep.equal([]);
    expect(diffToolWrites).to.deep.equal([]);

    // While /repo-a is active, saving custom commands writes to /repo-a
    mergeInput.value = 'repo-a-merge-valid $LOCAL';
    mergeInput.dispatchEvent(new Event('change'));
    diffInput.value = 'repo-a-diff-valid $LOCAL';
    diffInput.dispatchEvent(new Event('change'));
    await waitUntil(() => mergeToolWrites.length === 1 && diffToolWrites.length === 1);
    expect(mergeToolWrites).to.deep.equal([{ path: '/repo-a', cmd: 'repo-a-merge-valid $LOCAL' }]);
    expect(diffToolWrites).to.deep.equal([{ path: '/repo-a', cmd: 'repo-a-diff-valid $LOCAL' }]);

    // Switch active repo to /repo-b BEFORE blur/change fires on /repo-a's inputs
    repositoryStore.getState().setActiveIndex(1);
    mergeInput.value = 'repo-a-merge $LOCAL';
    mergeInput.dispatchEvent(new Event('change'));
    diffInput.value = 'repo-a-diff $LOCAL';
    diffInput.dispatchEvent(new Event('change'));
    await el.updateComplete;

    expect(mergeToolWrites).to.have.lengthOf(1);
    expect(diffToolWrites).to.have.lengthOf(1);
  });

  it('guards whitespace API keys, supports removing a saved key, and displays errored local models', async () => {
    modelErrorMode = true;
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => el.shadowRoot?.querySelector('input[type="password"]') !== null);

    // Undefined and whitespace-only inputs are ignored by handleSaveApiKey
    await (el as unknown as { handleSaveApiKey: (p: string) => Promise<void> }).handleSaveApiKey('anthropic');
    const input = el.shadowRoot!.querySelector<HTMLInputElement>('input[type="password"]')!;
    input.value = '   ';
    input.dispatchEvent(new Event('input'));
    await el.updateComplete;
    await (el as unknown as { handleSaveApiKey: (p: string) => Promise<void> }).handleSaveApiKey('open_ai');
    expect(savedKeys).to.have.lengthOf(0);

    // Remove button deletes key
    const row = input.closest('.setting-row')!;
    const removeBtn = Array.from(row.querySelectorAll('button')).find((b) => b.textContent?.trim() === 'Remove')!;
    removeBtn.click();
    await waitUntil(() => savedKeys.length === 1);
    expect(savedKeys[0]).to.deep.equal({ provider: 'open_ai', apiKey: null });

    // Failed remove surfaces aiError (both explicit error message and fallback)
    removeKeyFail = true;
    removeBtn.click();
    await waitUntil(() => (el as unknown as { aiError: string | null }).aiError === 'keyring locked');
    removeKeyFail = 'empty';
    removeBtn.click();
    await waitUntil(() => (el as unknown as { aiError: string | null }).aiError === 'Failed to remove API key');

    // Local AI engine error and missing model file render error state with Redownload button
    expect(el.shadowRoot!.textContent).to.include('Engine error');
    expect(el.shadowRoot!.textContent).to.include('Missing file');
    expect(el.shadowRoot!.textContent).to.include('Redownload');
    expect((el as unknown as { isModelDownloaded: (id: string) => boolean }).isModelDownloaded('model-a')).to.be.false;
    expect((el as unknown as { isModelDownloaded: (id: string) => boolean }).isModelDownloaded('model-b')).to.be.true;
    expect((el as unknown as { isModelDownloaded: (id: string) => boolean }).isModelDownloaded('missing')).to.be.false;
  });

  it('supports default cloud model selection, preserves custom models, and handles model/unload errors', async () => {
    activeProviderMock = 'open_ai';
    openAiSelectedModelMock = 'custom-legacy-model';
    customGgufErrorMode = true;

    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => el.shadowRoot?.querySelector('#ai-model-select') !== null);

    const modelSelect = el.shadowRoot!.querySelector<HTMLSelectElement>('#ai-model-select')!;
    const optionValues = Array.from(modelSelect.options).map((o) => o.value);
    expect(optionValues).to.include('custom-legacy-model');
    expect(optionValues).to.include('gpt-5.4-mini');

    // Selecting a catalog model updates backend and dispatches ai-settings-changed
    let settingsChangedCount = 0;
    const onChanged = () => { settingsChangedCount++; };
    window.addEventListener('ai-settings-changed', onChanged);
    try {
      modelSelect.value = 'gpt-5.4-mini';
      modelSelect.dispatchEvent(new Event('change'));
      await waitUntil(() => setModelCalls.length === 1 && settingsChangedCount === 1);
      expect(setModelCalls[0]).to.deep.equal({ provider: 'open_ai', model: 'gpt-5.4-mini' });
      expect(settingsChangedCount).to.equal(1);

      // Selecting blank option clears model override (sends null)
      modelSelect.value = '';
      modelSelect.dispatchEvent(new Event('change'));
      await waitUntil(() => setModelCalls.length === 2);
      expect(setModelCalls[1]).to.deep.equal({ provider: 'open_ai', model: null });

      // Failed set_ai_model surfaces explicit and fallback error messages
      setModelFail = true;
      modelSelect.value = 'gpt-4o';
      modelSelect.dispatchEvent(new Event('change'));
      await waitUntil(() => (el as unknown as { aiError: string | null }).aiError === 'invalid model');

      setModelFail = 'empty';
      modelSelect.dispatchEvent(new Event('change'));
      await waitUntil(() => (el as unknown as { aiError: string | null }).aiError === 'Failed to set model');
    } finally {
      window.removeEventListener('ai-settings-changed', onChanged);
    }

    // Unknown activeProvider falls back to null in getActiveProviderInfo
    (el as unknown as { activeProvider: string | null }).activeProvider = 'unknown_provider';
    expect((el as unknown as { getActiveProviderInfo: () => unknown }).getActiveProviderInfo()).to.be.null;
    (el as unknown as { activeProvider: string | null }).activeProvider = 'open_ai';

    // Custom GGUF with status === 'error' shows Missing file badge without Load button
    const localSection = el.shadowRoot!.querySelector('#local-ai')!;
    expect(localSection.textContent).to.include('Model B');
    expect(localSection.textContent).to.include('Missing file');

    // Aborts deleteModel when unloadModel fails (both explicit and fallback error)
    unloadFail = true;
    await (el as unknown as { handleDeleteModel: (id: string) => Promise<void> }).handleDeleteModel('model-a');
    expect(deletedModels).to.have.lengthOf(0);
    expect((el as unknown as { localAiError: string | null }).localAiError).to.equal('engine busy');

    unloadFail = 'empty';
    await (el as unknown as { handleDeleteModel: (id: string) => Promise<void> }).handleDeleteModel('model-a');
    expect(deletedModels).to.have.lengthOf(0);
    expect((el as unknown as { localAiError: string | null }).localAiError).to.equal('Failed to unload model');

    // Local AI error renders inside #local-ai and stays visible when filtering for Local AI Engine
    const search = el.shadowRoot!.querySelector<HTMLInputElement>('#settings-search-input')!;
    search.value = 'Local AI Engine';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector<HTMLElement>('#ai-features')!.hidden).to.be.true;
    const localStatusRow = el.shadowRoot!.querySelector<HTMLElement>('#local-ai [data-search-status="true"]')!;
    expect(localStatusRow.hidden).to.be.false;
    expect(localStatusRow.textContent).to.include('Failed to unload model');

    // Search keeps data-search-status error row visible while section matches and hides when unrelated
    search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, composed: true }));
    search.value = 'Default Model';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    const statusRow = el.shadowRoot!.querySelector<HTMLElement>('#ai-features [data-search-status="true"]')!;
    expect(statusRow.hidden).to.be.false;
    expect((el as unknown as { activeSection: string }).activeSection).to.equal('ai-features');

    // data-search-keywords matches About update row
    search.value = 'check for updates';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector<HTMLElement>('#about')!.hidden).to.be.false;
    expect(statusRow.hidden).to.be.true;

    // Clear search and verify scroll-spy selects top/mid section when scrolled partway and bottom section at max scroll
    search.value = '';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
    const main = el.shadowRoot!.querySelector<HTMLElement>('.settings-main')!;
    Object.defineProperty(main, 'scrollHeight', { value: 2000, configurable: true });
    Object.defineProperty(main, 'clientHeight', { value: 400, configurable: true });
    Object.defineProperty(main, 'scrollTop', { value: 100, configurable: true });
    main.dispatchEvent(new Event('scroll'));
    await el.updateComplete;
    expect((el as unknown as { activeSection: string }).activeSection).to.not.equal('about');

    Object.defineProperty(main, 'scrollTop', { value: 1600, configurable: true });
    main.dispatchEvent(new Event('scroll'));
    await el.updateComplete;
    expect((el as unknown as { activeSection: string }).activeSection).to.equal('about');

    // Empty models list or local_inference hides default model select; null activeProvider makes handleAiModelChange no-op
    openAiModelsMock = [];
    openAiSelectedModelMock = null;
    await (el as unknown as { loadAiProviders: () => Promise<void> }).loadAiProviders();
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('#ai-model-select')).to.equal(null);

    (el as unknown as { activeProvider: string | null }).activeProvider = 'local_inference';
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('#ai-model-select')).to.equal(null);

    (el as unknown as { activeProvider: string | null }).activeProvider = null;
    await el.updateComplete;
    await (el as unknown as { handleAiModelChange: (e: Event) => Promise<void> }).handleAiModelChange(
      new Event('change'),
    );
    expect(setModelCalls).to.have.lengthOf(2);
  });

  it('keeps custom external tool command inputs and repo scope banner visible while filtering, and refreshes routing ledger on activation', async () => {
    repositoryStore.getState().addRepository(repo('/repo-search'));
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => el.shadowRoot?.querySelector('#merge-tool-select') !== null);

    const search = el.shadowRoot!.querySelector<HTMLInputElement>('#settings-search-input')!;
    search.value = 'Meld';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;

    // Repo scope banner stays visible when External Tools has matching rows
    const repoBanner = el.shadowRoot!.querySelector<HTMLElement>('#external-tools .repo-scope-path')!;
    expect(repoBanner.hidden).to.be.false;

    // Switching Merge Tool to Custom... under an active search keeps the newly rendered command row visible
    const mergeSelect = el.shadowRoot!.querySelector<HTMLSelectElement>('#merge-tool-select')!;
    mergeSelect.value = '__custom__';
    mergeSelect.dispatchEvent(new Event('change'));
    await el.updateComplete;
    const cmdRow = el.shadowRoot!
      .querySelector<HTMLInputElement>('input[aria-label="Merge Tool Command"]')!
      .closest<HTMLElement>('.setting-row')!;
    expect(cmdRow.hidden).to.be.false;

    // Switching active to true triggers routing ledger refresh
    const ledger = el.shadowRoot!.querySelector('gn-ai-routing-ledger') as HTMLElement & {
      refreshAll: () => Promise<void>;
    };
    let refreshCount = 0;
    ledger.refreshAll = async () => {
      refreshCount++;
    };
    el.active = true;
    await el.updateComplete;
    expect(refreshCount).to.equal(1);
  });

  it('serializes MCP toggle/disable with port edits, disables port while toggling, and rolls back failed port before Start', async () => {
    const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
    await waitUntil(() => el.shadowRoot?.querySelector('#mcp-server input[type="number"]') !== null);
    const portInput = el.shadowRoot!.querySelector<HTMLInputElement>('#mcp-server input[type="number"]')!;

    // Queue a failing port save (7777), then immediately click Start while it is in flight.
    // The serialized queue must let 7777 fail and roll back to persistedMcpPort (3001) BEFORE Start runs.
    holdFirstMcpSave = true;
    releaseFirstMcpSave = null;
    mcpSaveFail = true;
    mcpStartedPorts = [];
    portInput.value = '7777';
    portInput.dispatchEvent(new Event('change'));
    await waitUntil(() => releaseFirstMcpSave !== null);

    const togglePromise = (el as unknown as { handleMcpToggle: () => Promise<void> }).handleMcpToggle();
    await el.updateComplete;
    expect(portInput.disabled).to.be.true;

    mcpSaveFail = false;
    releaseFirstMcpSave!();
    await togglePromise;
    await el.updateComplete;
    // Start saved with the rolled-back persisted port 3001, NOT 7777
    expect(mcpStartedPorts).to.deep.equal([7777, 3001]);
    expect((el as unknown as { mcpPort: number }).mcpPort).to.equal(3001);
    expect(portInput.disabled).to.be.false;

    // Failed handleMcpToggle setMcpConfig rolls back port and uses fallback error on empty message
    (el as unknown as { mcpPort: number }).mcpPort = 8888;
    mcpSaveFail = 'empty';
    await (el as unknown as { handleMcpToggle: () => Promise<void> }).handleMcpToggle();
    expect((el as unknown as { mcpPort: number }).mcpPort).to.equal(3001);
    expect((el as unknown as { mcpError: string | null }).mcpError).to.equal('Failed to save MCP settings');

    // Failed handleMcpDisable surfaces fallback error on empty message
    await (el as unknown as { handleMcpDisable: () => Promise<void> }).handleMcpDisable();
    expect((el as unknown as { mcpError: string | null }).mcpError).to.equal('Failed to disable the MCP server');

    // Failed start_mcp_server and stop_mcp_server surface fallback messages when error message is empty
    mcpSaveFail = false;
    const prevInvoke = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: unknown) => Promise<unknown> } })
      .__TAURI_INTERNALS__.invoke;
    (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: unknown) => Promise<unknown> } })
      .__TAURI_INTERNALS__.invoke = async (command: string, args?: unknown) => {
      if (command === 'start_mcp_server' || command === 'stop_mcp_server') {
        throw { code: 'MCP_ERR', message: '' };
      }
      return prevInvoke(command, args);
    };
    try {
      (el as unknown as { mcpStatus: { running: boolean; port: number; url: string | null; lastError: string | null } }).mcpStatus = {
        running: false,
        port: 3001,
        url: null,
        lastError: null,
      };
      await (el as unknown as { handleMcpToggle: () => Promise<void> }).handleMcpToggle();
      expect((el as unknown as { mcpError: string | null }).mcpError).to.equal('Failed to start MCP server');

      (el as unknown as { mcpStatus: { running: boolean; port: number; url: string | null; lastError: string | null } }).mcpStatus = {
        running: true,
        port: 3001,
        url: 'http://127.0.0.1:3001',
        lastError: null,
      };
      await (el as unknown as { handleMcpToggle: () => Promise<void> }).handleMcpToggle();
      expect((el as unknown as { mcpError: string | null }).mcpError).to.equal('Failed to stop MCP server');
    } finally {
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: unknown) => Promise<unknown> } })
        .__TAURI_INTERNALS__.invoke = prevInvoke;
    }
  });
});

