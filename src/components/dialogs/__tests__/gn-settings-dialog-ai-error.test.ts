/**
 * Settings Dialog AI error-reset tests.
 *
 * handleCancelDownload, handleDeleteModel and handleUnloadModel must clear a
 * stale aiError banner at the start, matching every sibling AI handler.
 */

import { expect, fixture, html, waitUntil } from '@open-wc/testing';

type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;

let failingCommands: Set<string> = new Set();
let providersResponse: unknown[] = [];

const mockInvoke: MockInvoke = async (command: string) => {
  if (command === 'plugin:notification|is_permission_granted') return false;
  if (failingCommands.has(command)) {
    throw { code: 'AI_ERROR', message: 'AI operation failed' };
  }

  switch (command) {
    case 'get_ai_providers':
      return providersResponse;
    case 'get_app_version':
      return '0.1.0';
    case 'get_settings':
      return {};
    case 'get_system_capabilities':
      return { hasGpu: false, gpuName: null, totalRam: 8 };
    case 'get_downloaded_models':
      return [];
    case 'get_model_status':
    case 'get_local_model_status':
      return { loaded: false, modelId: null };
    case 'get_available_models':
      return [];
    case 'get_mcp_status':
      return { servers: [], totalTools: 0 };
    case 'get_available_diff_tools':
      return [];
    case 'get_merge_tool_info':
      return null;
    case 'get_graph_color_schemes':
      return [];
    case 'cancel_model_download':
    case 'delete_model':
    case 'unload_model':
      return null;
    default:
      return null;
  }
};

(globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__ = {
  invoke: mockInvoke,
};

import '../gn-settings-dialog.ts';
import type { GnSettingsDialog } from '../gn-settings-dialog.ts';

async function createComponent(): Promise<GnSettingsDialog> {
  const el = await fixture<GnSettingsDialog>(html`<gn-settings-dialog></gn-settings-dialog>`);
  await el.updateComplete;
  return el;
}

describe('gn-settings-dialog AI error reset', () => {
  beforeEach(() => {
    failingCommands = new Set();
    providersResponse = [];
  });

  it('shows the keyring failure reported by the backend when providers load', async () => {
    providersResponse = [
      {
        providerType: 'open_ai',
        name: 'OpenAI',
        available: false,
        probed: false,
        requiresApiKey: true,
        hasApiKey: false,
        keyError: 'Failed to read the api-key:open_ai API key from the OS keyring: locked',
        endpoint: '',
        models: [],
        selectedModel: null,
      },
    ];
    const el = await createComponent();
    await (el as unknown as { loadAiProviders: () => Promise<void> }).loadAiProviders();
    await el.updateComplete;

    expect((el as unknown as { aiError: string | null }).aiError).to.contain('OS keyring');
  });

  it('handleCancelDownload clears a stale localAiError', async () => {
    const el = await createComponent();
    (el as unknown as { localAiError: string | null }).localAiError = 'stale error';

    await (el as unknown as { handleCancelDownload: (id: string) => Promise<void> }).handleCancelDownload('m1');

    expect((el as unknown as { localAiError: string | null }).localAiError).to.be.null;
  });

  it('handleCancelDownload removes the progress entry on success', async () => {
    const el = await createComponent();
    (el as unknown as { downloadProgress: Record<string, unknown> }).downloadProgress = {
      m1: { progress: 50 },
      m2: { progress: 10 },
    };

    await (el as unknown as { handleCancelDownload: (id: string) => Promise<void> }).handleCancelDownload('m1');

    const progress = (el as unknown as { downloadProgress: Record<string, unknown> }).downloadProgress;
    expect('m1' in progress, 'cancelled entry removed').to.be.false;
    expect('m2' in progress, 'other download untouched').to.be.true;
    expect((el as unknown as { localAiError: string | null }).localAiError).to.be.null;
  });

  it('handleCancelDownload keeps the progress entry and shows an error when cancel fails', async () => {
    failingCommands = new Set(['cancel_model_download']);
    const el = await createComponent();
    (el as unknown as { downloadProgress: Record<string, unknown> }).downloadProgress = {
      m1: { progress: 50 },
    };

    await (el as unknown as { handleCancelDownload: (id: string) => Promise<void> }).handleCancelDownload('m1');

    const progress = (el as unknown as { downloadProgress: Record<string, unknown> }).downloadProgress;
    expect('m1' in progress, 'progress entry retained on failed cancel').to.be.true;
    expect((el as unknown as { localAiError: string | null }).localAiError).to.equal('AI operation failed');
  });

  it('handleDeleteModel clears a stale localAiError on success', async () => {
    const el = await createComponent();
    (el as unknown as { localAiError: string | null }).localAiError = 'stale error';

    await (el as unknown as { handleDeleteModel: (id: string) => Promise<void> }).handleDeleteModel('m1');

    expect((el as unknown as { localAiError: string | null }).localAiError).to.be.null;
  });

  it('handleUnloadModel clears a stale localAiError on success', async () => {
    const el = await createComponent();
    (el as unknown as { localAiError: string | null }).localAiError = 'stale error';

    await (el as unknown as { handleUnloadModel: () => Promise<void> }).handleUnloadModel();

    expect((el as unknown as { localAiError: string | null }).localAiError).to.be.null;
  });

  it('surfaces localAiError for download, delete, load, unload, and custom import failures', async () => {
    failingCommands = new Set([
      'download_model',
      'delete_model',
      'load_model',
      'unload_model',
      'import_custom_model',
    ]);
    const el = await createComponent();
    const internal = el as unknown as {
      localAiError: string | null;
      handleDownloadModel: (id: string) => Promise<void>;
      handleDeleteModel: (id: string) => Promise<void>;
      handleLoadModel: (id: string) => Promise<void>;
      handleUnloadModel: () => Promise<void>;
      handleImportCustomModel: (path?: string) => Promise<void>;
    };

    await internal.handleDownloadModel('m1');
    expect(internal.localAiError).to.equal('AI operation failed');

    await internal.handleDeleteModel('m1');
    expect(internal.localAiError).to.equal('AI operation failed');

    await internal.handleLoadModel('m1');
    expect(internal.localAiError).to.equal('AI operation failed');

    await internal.handleUnloadModel();
    expect(internal.localAiError).to.equal('AI operation failed');

    await internal.handleImportCustomModel('/tmp/model.gguf');
    expect(internal.localAiError).to.equal('AI operation failed');
  });

  it('falls back to default messages when local AI commands fail with empty message', async () => {
    const prevInvoke = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
      .__TAURI_INTERNALS__.invoke;
    const emptyErrCmds = new Set([
      'download_model',
      'cancel_model_download',
      'delete_model',
      'load_model',
      'unload_model',
      'import_custom_model',
    ]);
    (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
      async (command: string, args?: unknown) => {
        if (emptyErrCmds.has(command)) {
          throw { code: 'AI_ERROR', message: '' };
        }
        return prevInvoke(command, args);
      };
    try {
      const el = await createComponent();
      const internal = el as unknown as {
        localAiError: string | null;
        handleDownloadModel: (id: string) => Promise<void>;
        handleCancelDownload: (id: string) => Promise<void>;
        handleDeleteModel: (id: string) => Promise<void>;
        handleLoadModel: (id: string) => Promise<void>;
        handleUnloadModel: () => Promise<void>;
        handleImportCustomModel: (path?: string) => Promise<void>;
      };

      await internal.handleDownloadModel('m1');
      expect(internal.localAiError).to.equal('Failed to start download');
      await internal.handleCancelDownload('m1');
      expect(internal.localAiError).to.equal('Failed to cancel download');
      await internal.handleDeleteModel('m1');
      expect(internal.localAiError).to.equal('Failed to delete model');
      await internal.handleLoadModel('m1');
      expect(internal.localAiError).to.equal('Failed to load model');
      await internal.handleUnloadModel();
      expect(internal.localAiError).to.equal('Failed to unload model');
      await internal.handleImportCustomModel('/tmp/model.gguf');
      expect(internal.localAiError).to.equal('Failed to import model');
    } finally {
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke = prevInvoke;
    }
  });

  it('refreshes local AI status when unload succeeds before a failed deleteModel', async () => {
    const prevInvoke = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
      .__TAURI_INTERNALS__.invoke;
    let modelStatus: string = 'ready';
    let getStatusCalls = 0;
    (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
      async (command: string, args?: unknown) => {
        if (command === 'get_model_status') {
          getStatusCalls++;
          return modelStatus;
        }
        if (command === 'get_loaded_model_name') {
          return modelStatus === 'ready' ? 'Model One' : null;
        }
        if (command === 'get_downloaded_models') {
          return [{ id: 'm1', displayName: 'Model One', sizeBytes: 10, path: '/m1', status: 'ready' }];
        }
        if (command === 'unload_model') {
          modelStatus = 'unloaded';
          return null;
        }
        if (command === 'delete_model') {
          throw { code: 'IO_ERROR', message: 'file locked' };
        }
        return prevInvoke(command, args);
      };
    try {
      const el = await createComponent();
      const internal = el as unknown as {
        localAiError: string | null;
        localModelStatus: string;
        handleDeleteModel: (id: string) => Promise<void>;
      };
      await waitUntil(() => internal.localModelStatus === 'ready');
      const callsBefore = getStatusCalls;
      await internal.handleDeleteModel('m1');
      expect(internal.localAiError).to.equal('file locked');
      expect(getStatusCalls).to.be.greaterThan(callsBefore);
      expect(internal.localModelStatus).to.equal('unloaded');
    } finally {
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke = prevInvoke;
    }
  });

  it('discards stale in-flight handleTestProvider results after key save/remove and isolates concurrent tests', async () => {
    const prevInvoke = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
      .__TAURI_INTERNALS__.invoke;
    const pendingTests: Array<{ provider: string; resolve: (val: boolean) => void }> = [];
    let failSaveKey: boolean | 'empty' = false;
    let failSetModel: boolean | 'empty' = false;
    (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
      async (command: string, args?: unknown) => {
        if (command === 'test_ai_provider') {
          const { providerType } = args as { providerType: string };
          return new Promise<boolean>((resolve) => {
            pendingTests.push({ provider: providerType, resolve });
          });
        }
        if (command === 'set_ai_api_key') {
          if (failSaveKey) {
            throw { code: 'KEY_ERR', message: failSaveKey === 'empty' ? '' : 'key save failed' };
          }
          return null;
        }
        if (command === 'set_ai_model') {
          if (failSetModel) {
            throw { code: 'MODEL_ERR', message: failSetModel === 'empty' ? '' : 'model save failed' };
          }
          return null;
        }
        return prevInvoke(command, args);
      };
    try {
      const el = await createComponent();
      const internal = el as unknown as {
        aiError: string | null;
        testingProvider: string | null;
        apiKeyInputs: Record<string, string>;
        providerTestStatus: Record<string, string>;
        handleTestProvider: (p: string) => Promise<void>;
        handleSaveApiKey: (p: string) => Promise<void>;
        handleRemoveApiKey: (p: string) => Promise<void>;
        handleModelChange: (p: string, m: string) => Promise<void>;
      };

      // Start OpenAI test, then save a new OpenAI key while test is in flight
      const openAiTestPromise = internal.handleTestProvider('open_ai');
      await waitUntil(() => pendingTests.length === 1);
      internal.apiKeyInputs = { ...internal.apiKeyInputs, open_ai: 'sk-new' };
      await internal.handleSaveApiKey('open_ai');
      expect(internal.providerTestStatus.open_ai).to.equal('untested');

      // Resolving the stale test as failed must NOT overwrite 'untested' or set aiError
      pendingTests.shift()!.resolve(false);
      await openAiTestPromise;
      expect(internal.providerTestStatus.open_ai).to.equal('untested');
      expect(internal.aiError).to.be.null;

      // Concurrent tests: OpenAI starts, then Anthropic starts; OpenAI finishes first
      // without clearing testingProvider === 'anthropic'
      const p1 = internal.handleTestProvider('open_ai');
      await waitUntil(() => pendingTests.length === 1);
      const p2 = internal.handleTestProvider('anthropic');
      await waitUntil(() => pendingTests.length === 2);
      expect(internal.testingProvider).to.equal('anthropic');
      pendingTests.shift()!.resolve(true);
      await p1;
      expect(internal.testingProvider).to.equal('anthropic');
      expect(internal.providerTestStatus.open_ai).to.equal('success');

      // Remove Anthropic key while its test is in flight
      await internal.handleRemoveApiKey('anthropic');
      pendingTests.shift()!.resolve(false);
      await p2;
      expect(internal.providerTestStatus.anthropic).to.equal('untested');
      expect(internal.testingProvider).to.be.null;

      // Verify empty error fallbacks for handleSaveApiKey & handleModelChange
      failSaveKey = 'empty';
      internal.apiKeyInputs = { ...internal.apiKeyInputs, open_ai: 'sk-fail' };
      await internal.handleSaveApiKey('open_ai');
      expect(internal.aiError).to.equal('Failed to save API key');

      failSetModel = 'empty';
      await internal.handleModelChange('open_ai', 'gpt-5.4-mini');
      expect(internal.aiError).to.equal('Failed to set model');

      // Verify empty BLOCKED refusal message fallback in handleTestProvider
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
        async (command: string, args?: unknown) => {
          if (command === 'test_ai_provider') {
            throw { code: 'BLOCKED', message: '' };
          }
          return prevInvoke(command, args);
        };
      await internal.handleTestProvider('open_ai');
      expect(internal.aiError).to.equal('Blocked by security settings');

      // Failing test completing while set_ai_api_key is in flight must not leave a stale aiError
      let resolveSave!: () => void;
      let resolveFailingTest!: (v: boolean) => void;
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
        async (command: string, args?: unknown) => {
          if (command === 'test_ai_provider') {
            return new Promise<boolean>((resolve) => {
              resolveFailingTest = resolve;
            });
          }
          if (command === 'set_ai_api_key') {
            return new Promise<null>((resolve) => {
              resolveSave = () => resolve(null);
            });
          }
          return prevInvoke(command, args);
        };
      const testP = internal.handleTestProvider('open_ai');
      await waitUntil(() => Boolean(resolveFailingTest));
      internal.apiKeyInputs = { ...internal.apiKeyInputs, open_ai: 'sk-race' };
      const saveP = internal.handleSaveApiKey('open_ai');
      await waitUntil(() => Boolean(resolveSave));
      resolveFailingTest(false);
      await testP;
      resolveSave();
      await saveP;
      expect(internal.aiError).to.be.null;
      expect(internal.providerTestStatus.open_ai).to.equal('untested');
    } finally {
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke = prevInvoke;
    }
  });

  it('detects migrated legacy Gemma display names, refreshes on active reactivation, and queries live loaded status before delete', async () => {
    const prevInvoke = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
      .__TAURI_INTERNALS__.invoke;
    let modelStatus = 'unloaded';
    let loadedName: string | null = null;
    let unloadCalls = 0;
    let statusCalls = 0;
    let providerCalls = 0;
    let failLiveStatus = false;
    let failDelete = false;
    const sequence: string[] = [];
    (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
      async (command: string, args?: unknown) => {
        if (command === 'get_ai_providers') {
          providerCalls++;
          return prevInvoke(command, args);
        }
        if (command === 'get_available_models') {
          return [
            {
              id: 'gemma-3-4b-q4km',
              displayName: 'Gemma 3 4B (Q4_K_M)',
              sizeBytes: 2500000000,
              tier: 'standard',
              architecture: 'gemma3',
            },
          ];
        }
        if (command === 'get_downloaded_models') {
          return [
            {
              id: 'gemma-3-4b-q4km',
              displayName: 'Gemma 3 4B Instruct Q4_K_M',
              sizeBytes: 2500000000,
              path: '/models/gemma-3-4b',
              status: 'ready',
            },
          ];
        }
        if (command === 'get_model_status') {
          statusCalls++;
          if (failLiveStatus) throw new Error('status err');
          return modelStatus;
        }
        if (command === 'get_loaded_model_name') {
          if (failLiveStatus) throw new Error('name err');
          return loadedName;
        }
        if (command === 'unload_model') {
          sequence.push('unload_model');
          unloadCalls++;
          modelStatus = 'unloaded';
          loadedName = null;
          return null;
        }
        if (command === 'delete_model') {
          sequence.push('delete_model');
          if (failDelete) throw { code: 'ERR', message: 'disk busy' };
          return null;
        }
        return prevInvoke(command, args);
      };

    const onAiSettingsChanged = () => {
      sequence.push('ai-settings-changed');
    };
    window.addEventListener('ai-settings-changed', onAiSettingsChanged);

    try {
      const el = await createComponent();
      const internal = el as unknown as {
        active: boolean;
        localModelStatus: string;
        loadedModelName: string | null;
        handleDeleteModel: (id: string) => Promise<void>;
      };

      // Model gets lazily loaded with legacy display name while Settings is inactive
      modelStatus = 'ready';
      loadedName = 'Gemma 3 4B Instruct Q4_K_M';
      const callsBefore = statusCalls;
      const providersBefore = providerCalls;
      internal.active = true;
      await el.updateComplete;
      await waitUntil(
        () => statusCalls > callsBefore && providerCalls > providersBefore && internal.localModelStatus === 'ready',
      );
      await el.updateComplete;

      // Migrated Gemma still renders Loaded + Unload button despite differing registry displayName
      const unloadBtn = Array.from(el.shadowRoot!.querySelectorAll('button')).find(
        (b) => b.textContent?.trim() === 'Unload',
      );
      expect(unloadBtn, 'migrated legacy Gemma should render Unload button').to.exist;

      // Delete unloads silently before deleting so no intermediate ai-settings-changed triggers a lazy reload
      sequence.length = 0;
      await internal.handleDeleteModel('gemma-3-4b-q4km');
      expect(unloadCalls).to.equal(1);
      expect(sequence).to.deep.equal(['unload_model', 'delete_model', 'ai-settings-changed']);

      // Failed delete after unload still announces ai-settings-changed after delete finishes
      sequence.length = 0;
      modelStatus = 'ready';
      loadedName = 'Gemma 3 4B (Q4_K_M)';
      failDelete = true;
      await internal.handleDeleteModel('gemma-3-4b-q4km');
      expect(sequence).to.deep.equal(['unload_model', 'delete_model', 'ai-settings-changed']);
      failDelete = false;

      // Live fallback branch when get_model_status/get_loaded_model_name fail during delete
      internal.localModelStatus = 'ready';
      internal.loadedModelName = 'Gemma 3 4B (Q4_K_M)';
      failLiveStatus = true;
      await internal.handleDeleteModel('gemma-3-4b-q4km');
      expect(unloadCalls).to.equal(3);

      // Ready status with null loadedModelName treats known model as not loaded (skips unload)
      failLiveStatus = false;
      modelStatus = 'ready';
      loadedName = null;
      internal.loadedModelName = null;
      await internal.handleDeleteModel('gemma-3-4b-q4km');
      expect(unloadCalls).to.equal(3);
    } finally {
      window.removeEventListener('ai-settings-changed', onAiSettingsChanged);
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke = prevInvoke;
    }
  });

  it('disables provider/model selects during provider switch, restores selection on error, and discards superseded loadLocalAiData snapshots', async () => {
    const prevInvoke = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
      .__TAURI_INTERNALS__.invoke;
    let resolveSetProvider!: (fail: boolean) => void;
    let setModelCalls = 0;
    let resolveSlowCaps!: (caps: unknown) => void;
    let delayNextCaps = false;
    let currentStatus = 'ready';

    (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
      async (command: string, args?: unknown) => {
        if (command === 'get_ai_providers') {
          return [
            {
              providerType: 'open_ai',
              name: 'OpenAI',
              available: true,
              probed: true,
              requiresApiKey: true,
              hasApiKey: true,
              endpoint: 'https://api.openai.com/v1',
              models: ['gpt-5.4-mini', 'gpt-5.4'],
              selectedModel: 'gpt-5.4-mini',
            },
            {
              providerType: 'anthropic',
              name: 'Anthropic Claude',
              available: true,
              probed: true,
              requiresApiKey: true,
              hasApiKey: true,
              endpoint: 'https://api.anthropic.com/v1',
              models: ['claude-sonnet-4-6'],
              selectedModel: null,
            },
          ];
        }
        if (command === 'get_active_ai_provider') return 'open_ai';
        if (command === 'set_ai_provider') {
          return new Promise<null>((resolve, reject) => {
            resolveSetProvider = (fail: boolean) => {
              if (fail) reject({ code: 'ERR', message: 'provider switch failed' });
              else resolve(null);
            };
          });
        }
        if (command === 'set_ai_model') {
          setModelCalls++;
          return null;
        }
        if (command === 'get_system_capabilities') {
          if (delayNextCaps) {
            delayNextCaps = false;
            return new Promise((resolve) => {
              resolveSlowCaps = resolve;
            });
          }
          return { totalRamBytes: 16e9, availableRamBytes: 8e9, hasGpu: false, gpuName: null };
        }
        if (command === 'get_model_status') return currentStatus;
        if (command === 'get_loaded_model_name') return currentStatus === 'ready' ? 'M1' : null;
        if (command === 'unload_model') {
          currentStatus = 'unloaded';
          return null;
        }
        return prevInvoke(command, args);
      };

    try {
      const el = await createComponent();
      const internal = el as unknown as {
        activeProvider: string | null;
        localModelStatus: string;
        loadLocalAiData: () => Promise<void>;
        handleProviderSelect: (p: string) => Promise<void>;
        handleAiModelChange: (e: Event) => Promise<void>;
        handleUnloadModel: () => Promise<void>;
      };
      await waitUntil(() => internal.activeProvider === 'open_ai');
      await el.updateComplete;

      const providerSelect = el.shadowRoot!.querySelector<HTMLSelectElement>('#ai-provider-select')!;
      const modelSelect = el.shadowRoot!.querySelector<HTMLSelectElement>('#ai-model-select')!;
      expect(providerSelect.value).to.equal('open_ai');

      // Start switching provider to Anthropic — selects become disabled and model change is ignored
      providerSelect.value = 'anthropic';
      const switchPromise = internal.handleProviderSelect('anthropic');
      await el.updateComplete;
      expect(providerSelect.disabled).to.be.true;
      expect(modelSelect.disabled).to.be.true;

      await internal.handleAiModelChange({ target: { value: '' } } as unknown as Event);
      expect(setModelCalls).to.equal(0);

      // Fail the switch: providerSelect must snap back to 'open_ai'
      resolveSetProvider(true);
      await switchPromise;
      await el.updateComplete;
      expect(providerSelect.disabled).to.be.false;
      expect(providerSelect.value).to.equal('open_ai');
      expect(internal.activeProvider).to.equal('open_ai');

      // Fail switch with null activeProvider and missing error message
      internal.activeProvider = null;
      const prev2 = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
        .__TAURI_INTERNALS__.invoke;
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
        async (command: string, args?: unknown) => {
          if (command === 'set_ai_provider') throw { code: 'ERR', message: '' };
          return prev2(command, args);
        };
      await internal.handleProviderSelect('anthropic');
      expect((el as unknown as { aiError: string | null }).aiError).to.equal('Failed to set provider');
      expect(providerSelect.value).to.equal('');
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke = prev2;
      internal.activeProvider = 'open_ai';

      // Superseded loadLocalAiData snapshot must not overwrite a completed unload
      delayNextCaps = true;
      const staleLoad = internal.loadLocalAiData();
      await waitUntil(() => Boolean(resolveSlowCaps));

      await internal.handleUnloadModel();
      expect(internal.localModelStatus).to.equal('unloaded');

      resolveSlowCaps({ totalRamBytes: 16e9, availableRamBytes: 8e9, hasGpu: false, gpuName: null });
      await staleLoad;
      expect(internal.localModelStatus).to.equal('unloaded');

      // Delete is rejected when live local model status is 'loading'
      const prevForDelete = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
        .__TAURI_INTERNALS__.invoke;
      let deleteCalls = 0;
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
        async (command: string, args?: unknown) => {
          if (command === 'get_model_status') return 'loading';
          if (command === 'delete_model') {
            deleteCalls++;
            return null;
          }
          return prevForDelete(command, args);
        };
      try {
        await (el as unknown as { handleDeleteModel: (id: string) => Promise<void> }).handleDeleteModel('m1');
        expect(deleteCalls).to.equal(0);
        expect((el as unknown as { localAiError: string | null }).localAiError).to.include('loading');
      } finally {
        (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
          prevForDelete;
      }

      // handleProviderSelect does not discard fresh aiProviders from an in-flight loadAiProviders
      const prevForRefresh = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
        .__TAURI_INTERNALS__.invoke;
      let delayNextProviders = true;
      let resolveDelayedProviders!: (val: unknown) => void;
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
        async (command: string, args?: unknown) => {
          if (command === 'get_ai_providers' && delayNextProviders) {
            delayNextProviders = false;
            return new Promise((resolve) => {
              resolveDelayedProviders = resolve;
            });
          }
          if (command === 'get_active_ai_provider') return 'open_ai';
          if (command === 'set_ai_provider') return null;
          return prevForRefresh(command, args);
        };
      try {
        const refreshPromise = (el as unknown as { loadAiProviders: () => Promise<void> }).loadAiProviders();
        await waitUntil(() => Boolean(resolveDelayedProviders));
        await internal.handleProviderSelect('anthropic');
        expect(internal.activeProvider).to.equal('anthropic');

        resolveDelayedProviders([
          {
            providerType: 'anthropic',
            name: 'Anthropic Claude',
            available: true,
            probed: true,
            requiresApiKey: true,
            hasApiKey: true,
            endpoint: 'https://api.anthropic.com/v1',
            models: ['claude-sonnet-4-6', 'claude-opus-4-6'],
            selectedModel: 'claude-opus-4-6',
          },
        ]);
        await refreshPromise;
        // Fresh provider metadata applied, while newer activeProvider selection preserved
        const providers = (el as unknown as { aiProviders: Array<{ selectedModel: string | null }> }).aiProviders;
        expect(providers[0]?.selectedModel).to.equal('claude-opus-4-6');
        expect(internal.activeProvider).to.equal('anthropic');
      } finally {
        (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
          prevForRefresh;
      }

      // handleLoadModel invalidates an in-flight loadLocalAiData snapshot so 'loading' is preserved
      const prevForLoad = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
        .__TAURI_INTERNALS__.invoke;
      let resolveSlowLocal!: (v: unknown) => void;
      let resolveLoadModel!: (v: unknown) => void;
      let slowCapsOnce = true;
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
        async (command: string, args?: unknown) => {
          if (command === 'get_system_capabilities' && slowCapsOnce) {
            slowCapsOnce = false;
            return new Promise((resolve) => {
              resolveSlowLocal = resolve;
            });
          }
          if (command === 'get_model_status') return 'unloaded';
          if (command === 'load_model') {
            return new Promise((resolve) => {
              resolveLoadModel = resolve;
            });
          }
          return prevForLoad(command, args);
        };
      try {
        const pendingLocalRefresh = internal.loadLocalAiData();
        await waitUntil(() => Boolean(resolveSlowLocal));
        const loadPromise = (el as unknown as { handleLoadModel: (id: string) => Promise<void> }).handleLoadModel('m1');
        expect(internal.localModelStatus).to.equal('loading');

        resolveSlowLocal({ totalRamBytes: 16e9, availableRamBytes: 8e9, hasGpu: false, gpuName: null });
        await pendingLocalRefresh;
        // Stale snapshot must NOT overwrite 'loading'
        expect(internal.localModelStatus).to.equal('loading');

        resolveLoadModel(null);
        await loadPromise;
      } finally {
        (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
          prevForLoad;
      }

      // Background lazy-load polling starts when active & status === 'loading' with loadingModelId === null,
      // stays armed while still 'loading', and stops & refreshes once status leaves 'loading'
      const pollInternal = el as unknown as {
        active: boolean;
        localModelStatus: string;
        loadingModelId: string | null;
        localLoadingPollTimer: ReturnType<typeof setInterval> | null;
        pollLocalModelLoadingStatus: () => Promise<void>;
        syncLocalLoadingPoll: () => void;
      };
      const prevForPoll = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
        .__TAURI_INTERNALS__.invoke;
      let polledStatus: string | Error = 'loading';
      let deferLocalModelsOnce = false;
      let resolveDeferredModels: (() => void) | null = null;
      let deferStatusOnce = false;
      let resolveDeferredStatus: (() => void) | null = null;
      const origSetInterval = globalThis.setInterval;
      const origClearInterval = globalThis.clearInterval;
      let intervalCb: () => void = () => {};
      (globalThis as unknown as { setInterval: typeof setInterval }).setInterval = ((fn: () => void) => {
        intervalCb = fn;
        return 123 as unknown as ReturnType<typeof setInterval>;
      }) as typeof setInterval;
      (globalThis as unknown as { clearInterval: typeof clearInterval }).clearInterval = (() => {
        intervalCb = () => {};
      }) as typeof clearInterval;
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
        async (command: string, args?: unknown) => {
          if (command === 'get_model_status') {
            if (deferStatusOnce) {
              deferStatusOnce = false;
              await new Promise<void>((resolve) => {
                resolveDeferredStatus = resolve;
              });
            }
            if (polledStatus instanceof Error) throw polledStatus;
            return polledStatus;
          }
          if (command === 'get_downloaded_models' && deferLocalModelsOnce) {
            deferLocalModelsOnce = false;
            await new Promise<void>((resolve) => {
              resolveDeferredModels = resolve;
            });
          }
          return prevForPoll(command, args);
        };
      try {
        pollInternal.active = true;
        pollInternal.loadingModelId = null;
        pollInternal.localModelStatus = 'loading';
        await el.updateComplete;
        expect(pollInternal.localLoadingPollTimer).to.not.equal(null);

        // Re-running syncLocalLoadingPoll while already armed is a no-op
        const firstTimer = pollInternal.localLoadingPollTimer;
        pollInternal.syncLocalLoadingPoll();
        expect(pollInternal.localLoadingPollTimer).to.equal(firstTimer);

        // Failed status probe leaves timer running
        polledStatus = new Error('transient');
        await pollInternal.pollLocalModelLoadingStatus();
        expect(pollInternal.localLoadingPollTimer).to.equal(firstTimer);

        // Still loading keeps timer running (also invoke scheduled interval callback)
        polledStatus = 'loading';
        intervalCb();
        await new Promise((r) => setTimeout(r, 0));
        expect(pollInternal.localLoadingPollTimer).to.equal(firstTimer);

        // Transitioning to 'ready' stops the timer and must NOT restart polling
        // while loadLocalAiData() is still slower than loadAiProviders()
        polledStatus = 'ready';
        deferStatusOnce = true;
        let modelsEntered!: () => void;
        const modelsEnteredPromise = new Promise<void>((resolve) => {
          modelsEntered = resolve;
        });
        const prevInvoke = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } })
          .__TAURI_INTERNALS__.invoke;
        (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
          async (command: string, args?: unknown) => {
            if (command === 'get_downloaded_models' && deferLocalModelsOnce) {
              deferLocalModelsOnce = false;
              return new Promise((resolve) => {
                resolveDeferredModels = () => {
                  void prevForPoll(command, args).then(resolve);
                };
                modelsEntered();
              });
            }
            return prevInvoke(command, args);
          };
        const overlappingProbe = pollInternal.pollLocalModelLoadingStatus();
        deferLocalModelsOnce = true;
        const finishPoll = pollInternal.pollLocalModelLoadingStatus();
        await modelsEnteredPromise;
        await el.updateComplete;
        // Polling must stay suppressed while terminal refresh is in flight
        pollInternal.syncLocalLoadingPoll();
        expect(pollInternal.localLoadingPollTimer).to.equal(null);
        // Overlapping poll calls during refresh (both new and pre-existing in-flight) are no-ops
        await pollInternal.pollLocalModelLoadingStatus();
        (resolveDeferredStatus as (() => void) | null)?.();
        await overlappingProbe;
        expect(pollInternal.localLoadingPollTimer).to.equal(null);

        (resolveDeferredModels as (() => void) | null)?.();
        await finishPoll;
        expect(pollInternal.localLoadingPollTimer).to.equal(null);
        expect(pollInternal.localModelStatus).to.equal('ready');
      } finally {
        (globalThis as unknown as { setInterval: typeof setInterval }).setInterval = origSetInterval;
        (globalThis as unknown as { clearInterval: typeof clearInterval }).clearInterval = origClearInterval;
        (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke =
          prevForPoll;
      }

      // Escape inside Settings search input is ignored when an overlay is open
      const { pushOverlay, removeOverlay } = await import('../../../utils/overlay-stack.ts');
      const searchInput = el.shadowRoot!.querySelector<HTMLInputElement>('#settings-search-input')!;
      let closeCount = 0;
      el.addEventListener('close', () => {
        closeCount++;
      });
      const overlayOwner = {};
      pushOverlay(overlayOwner);
      try {
        searchInput.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
        expect(closeCount).to.equal(0);
      } finally {
        removeOverlay(overlayOwner);
      }
    } finally {
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: MockInvoke } }).__TAURI_INTERNALS__.invoke = prevInvoke;
    }
  });
});
