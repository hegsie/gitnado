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
let removeKeyFail: boolean | 'empty' = false;
let modelErrorMode = false;
let updateAvailableMode = false;
let installUpdateCalls = 0;
let unloadCalls = 0;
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
          models: ['gpt-4o'],
          selectedModel: 'gpt-4o',
        },
      ]);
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
      return Promise.resolve({ enabled: false, port: 3001, authToken: 'tok', allowedOrigins: [] });
    }
    if (command === 'set_mcp_config') {
      if (mcpSaveFail) return Promise.reject(new Error(mcpSaveFail === 'empty' ? '' : 'disk full'));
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
        { id: 'model-b', displayName: 'Model B', sizeBytes: 1024, path: '/b.gguf', status: 'downloaded' },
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
    removeKeyFail = false;
    modelErrorMode = false;
    updateAvailableMode = false;
    installUpdateCalls = 0;
    unloadCalls = 0;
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

    // No matches shows empty state
    search.value = 'zzz-nonexistent-setting-zzz';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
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

    // Escape when search is already empty lets event propagate
    search.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, composed: true }));
    expect(parentEscaped).to.equal(1);

    // Clear button also resets search
    search.value = 'Theme';
    search.dispatchEvent(new Event('input'));
    await el.updateComplete;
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
});

