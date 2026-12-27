import { expect, fixture, html } from '@open-wc/testing';
import '../gn-ai-routing-ledger.ts';
import type { GnAiRoutingLedger } from '../gn-ai-routing-ledger.ts';

type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;
let invokedCommands: Array<{ command: string; args?: unknown }> = [];
let mockResponses: Record<string, unknown> = {};

(globalThis as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
  invoke: ((command: string, args?: unknown) => {
    invokedCommands.push({ command, args });
    if (command in mockResponses) {
      return Promise.resolve(mockResponses[command]);
    }
    return Promise.resolve(null);
  }) as MockInvoke,
  transformCallback: () => 0,
};

describe('gn-ai-routing-ledger', () => {
  beforeEach(() => {
    invokedCommands = [];
    mockResponses = {
      get_ai_providers: [
        {
          providerType: 'local_inference',
          name: 'Local AI (Embedded)',
          available: true,
          probed: true,
          requiresApiKey: false,
          hasApiKey: false,
          endpoint: '',
          models: ['qwen-2.5-coder-7b-q4km'],
          selectedModel: 'qwen-2.5-coder-7b-q4km',
        },
        {
          providerType: 'anthropic',
          name: 'Anthropic Claude',
          available: true,
          probed: true,
          requiresApiKey: true,
          hasApiKey: true,
          endpoint: 'https://api.anthropic.com',
          models: ['claude-haiku-4-5'],
          selectedModel: 'claude-haiku-4-5',
        },
      ],
      get_active_ai_provider: 'local_inference',
      get_ai_task_routes: {},
      get_ai_ledger: [
        {
          id: 1,
          timestamp: 1710000000,
          feature: 'commit_message',
          taskTier: 'fast_text',
          providerType: 'local_inference',
          model: 'qwen-2.5-coder-7b-q4km',
          isLocal: true,
          promptBytes: 400,
          responseBytes: 80,
          estimatedTokens: 120,
          durationMs: 245,
          success: true,
          errorMessage: null,
          promptPreview: 'diff --git a/src/main.rs b/src/main.rs',
        },
      ],
      get_ai_privacy_summary: {
        totalCalls: 1,
        localCalls: 1,
        cloudCalls: 0,
        totalEstimatedTokens: 120,
        localPercentage: 100,
      },
    };
  });

  it('renders 100% Local privacy badge and ledger entry when all calls are local', async () => {
    const el = await fixture<GnAiRoutingLedger>(
      html`<gn-ai-routing-ledger></gn-ai-routing-ledger>`,
    );
    await el.refreshAll();
    await el.updateComplete;

    const badge = el.shadowRoot!.querySelector('#privacy-guarantee-badge');
    expect(badge).to.exist;
    expect(badge!.textContent!.trim()).to.equal('100% Local');

    const rows = el.shadowRoot!.querySelectorAll('.ledger-row');
    expect(rows.length).to.equal(1);
    expect(rows[0].textContent).to.include('commit_message');
    expect(rows[0].textContent).to.include('~120');
  });

  it('keeps wrapped provider choices and model overrides below each task description', async () => {
    const el = await fixture<GnAiRoutingLedger>(
      html`<gn-ai-routing-ledger></gn-ai-routing-ledger>`,
    );
    await el.refreshAll();
    const provider = el.providers[1];
    el.providers = [
      ...el.providers,
      { ...provider, providerType: 'ollama', name: 'Ollama' },
      { ...provider, providerType: 'lm_studio', name: 'LM Studio' },
      { ...provider, providerType: 'open_ai', name: 'OpenAI' },
      { ...provider, providerType: 'github_copilot', name: 'GitHub Copilot' },
      { ...provider, providerType: 'google_gemini', name: 'Google Gemini' },
    ];
    el.taskRoutes = { fast_text: { provider: 'anthropic', model: null } };
    await el.updateComplete;

    const rows = el.shadowRoot!.querySelectorAll<HTMLElement>('.tier-row');
    expect(rows.length).to.equal(3);
    expect(el.shadowRoot!.querySelector('.tier-model-input')).to.exist;
    for (const width of [320, 660, 1024]) {
      el.style.width = `${width}px`;
      for (const row of rows) {
        const description = row.querySelector('.tier-desc')!.getBoundingClientRect();
        const controls = row.querySelector('.tier-controls')!.getBoundingClientRect();
        expect(controls.top).to.be.at.least(description.bottom);
        expect(row.scrollWidth).to.be.at.most(row.clientWidth);
      }
    }
  });

  it('updates task route when user selects a provider for a tier', async () => {
    const el = await fixture<GnAiRoutingLedger>(
      html`<gn-ai-routing-ledger></gn-ai-routing-ledger>`,
    );
    await el.refreshAll();
    await el.updateComplete;

    await el.handleTierProviderChange('reasoning_merge', 'anthropic');
    await el.updateComplete;

    const setRouteCall = invokedCommands.find((c) => c.command === 'set_ai_task_route');
    expect(setRouteCall).to.exist;
    expect(setRouteCall!.args).to.deep.equal({
      tier: 'reasoning_merge',
      route: { provider: 'anthropic', model: null },
    });
  });

  it('clears the ledger when Clear Ledger button is clicked', async () => {
    const el = await fixture<GnAiRoutingLedger>(
      html`<gn-ai-routing-ledger></gn-ai-routing-ledger>`,
    );
    await el.refreshAll();
    await el.updateComplete;

    const clearBtn = el.shadowRoot!.querySelector<HTMLButtonElement>('#clear-ledger-btn');
    expect(clearBtn).to.exist;
    clearBtn!.click();
    await new Promise((resolve) => setTimeout(resolve, 0));
    await el.updateComplete;

    const clearCall = invokedCommands.find((c) => c.command === 'clear_ai_ledger');
    expect(clearCall).to.exist;
    expect(el.ledgerEntries.length).to.equal(0);
  });

  it('renders datalist suggestions for providers with models and omits datalist when empty', async () => {
    mockResponses.get_ai_providers = [
      {
        providerType: 'anthropic',
        name: 'Anthropic Claude',
        available: true,
        probed: true,
        requiresApiKey: true,
        hasApiKey: true,
        endpoint: 'https://api.anthropic.com',
        models: ['claude-sonnet-4-6', 'claude-haiku-4-5-20251001'],
        selectedModel: 'claude-sonnet-4-6',
      },
      {
        providerType: 'ollama',
        name: 'Ollama',
        available: true,
        probed: true,
        requiresApiKey: false,
        hasApiKey: false,
        endpoint: 'http://localhost:11434',
        models: [],
        selectedModel: null,
      },
    ];
    mockResponses.get_ai_task_routes = {
      fast_text: { provider: 'anthropic', model: 'claude-haiku-4-5-20251001' },
      code_review: { provider: 'ollama', model: null },
      reasoning_merge: { provider: 'open_ai', model: null },
    };

    const el = await fixture<GnAiRoutingLedger>(
      html`<gn-ai-routing-ledger></gn-ai-routing-ledger>`,
    );
    await el.refreshAll();
    await el.updateComplete;

    const fastInput = el.shadowRoot!.querySelector<HTMLInputElement>(
      'input.tier-model-input[data-tier="fast_text"]',
    )!;
    expect(fastInput.getAttribute('list')).to.equal('tier-models-fast_text');
    const fastDatalist = el.shadowRoot!.querySelector<HTMLDataListElement>('#tier-models-fast_text')!;
    expect(Array.from(fastDatalist.querySelectorAll('option')).map((o) => o.value)).to.deep.equal([
      'claude-sonnet-4-6',
      'claude-haiku-4-5-20251001',
    ]);

    // Triggering change updates model route
    fastInput.value = 'claude-sonnet-4-6';
    fastInput.dispatchEvent(new Event('change'));
    await el.updateComplete;
    expect(invokedCommands.some((c) => c.command === 'set_ai_task_route')).to.be.true;

    // Provider with no models or absent from provider list omits datalist
    const reviewInput = el.shadowRoot!.querySelector<HTMLInputElement>(
      'input.tier-model-input[data-tier="code_review"]',
    )!;
    expect(reviewInput.hasAttribute('list')).to.be.false;
    expect(el.shadowRoot!.querySelector('#tier-models-code_review')).to.equal(null);

    const mergeInput = el.shadowRoot!.querySelector<HTMLInputElement>(
      'input.tier-model-input[data-tier="reasoning_merge"]',
    )!;
    expect(mergeInput.hasAttribute('list')).to.be.false;

    // Re-selecting the same non-local provider preserves its model override (both non-null and null)
    invokedCommands.length = 0;
    await (el as unknown as {
      handleTierProviderChange: (tier: string, provider: string) => Promise<void>;
    }).handleTierProviderChange('fast_text', 'anthropic');
    await el.updateComplete;
    const sameProviderCall = invokedCommands.find((c) => c.command === 'set_ai_task_route');
    expect((sameProviderCall?.args as { route?: { provider?: string; model?: string | null } })?.route).to.deep.equal({
      provider: 'anthropic',
      model: 'claude-haiku-4-5-20251001',
    });

    invokedCommands.length = 0;
    await (el as unknown as {
      handleTierProviderChange: (tier: string, provider: string) => Promise<void>;
    }).handleTierProviderChange('code_review', 'ollama');
    await el.updateComplete;
    const sameNullModelCall = invokedCommands.find((c) => c.command === 'set_ai_task_route');
    expect((sameNullModelCall?.args as { route?: { provider?: string; model?: string | null } })?.route).to.deep.equal({
      provider: 'ollama',
      model: null,
    });

    // Selecting local_inference omits the model override input and sends model: null
    invokedCommands.length = 0;
    await (el as unknown as {
      handleTierProviderChange: (tier: string, provider: string) => Promise<void>;
    }).handleTierProviderChange('fast_text', 'local_inference');
    await el.updateComplete;
    const setRouteCall = invokedCommands.find((c) => c.command === 'set_ai_task_route');
    expect((setRouteCall?.args as { route?: { provider?: string; model?: string | null } })?.route).to.deep.equal({
      provider: 'local_inference',
      model: null,
    });
    expect(
      el.shadowRoot!.querySelector<HTMLInputElement>('input.tier-model-input[data-tier="fast_text"]'),
    ).to.equal(null);
  });

  it('refreshes on ai-settings-changed while connected and unsubscribes on disconnect', async () => {
    const el = await fixture<GnAiRoutingLedger>(
      html`<gn-ai-routing-ledger></gn-ai-routing-ledger>`,
    );
    await el.updateComplete;
    const countBefore = invokedCommands.filter((c) => c.command === 'get_ai_ledger').length;

    window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    await Promise.resolve();
    const countAfter = invokedCommands.filter((c) => c.command === 'get_ai_ledger').length;
    expect(countAfter).to.equal(countBefore + 1);

    el.remove();
    window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    await Promise.resolve();
    expect(invokedCommands.filter((c) => c.command === 'get_ai_ledger').length).to.equal(countAfter);
  });

  it('prevents an in-flight refreshAll from resurrecting pre-clear ledger entries after handleClearLedger', async () => {
    const el = await fixture<GnAiRoutingLedger>(
      html`<gn-ai-routing-ledger></gn-ai-routing-ledger>`,
    );
    await el.updateComplete;

    const prevInvoke = (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: unknown) => Promise<unknown> } })
      .__TAURI_INTERNALS__.invoke;
    let resolveStaleLedger!: (entries: unknown[]) => void;
    (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: unknown) => Promise<unknown> } })
      .__TAURI_INTERNALS__.invoke = (command: string, args?: unknown) => {
      if (command === 'get_ai_ledger') {
        return new Promise((resolve) => {
          resolveStaleLedger = resolve;
        });
      }
      return prevInvoke(command, args);
    };

    try {
      const staleRefresh = el.refreshAll();
      await el.handleClearLedger();
      expect(el.ledgerEntries).to.deep.equal([]);

      // Stale in-flight refresh settles with old entries AFTER clear succeeded
      resolveStaleLedger([
        {
          id: 99,
          timestamp: 1700000000,
          feature: 'commit_message',
          taskTier: 'fast_text',
          provider: 'open_ai',
          model: 'gpt-5.4-mini',
          isLocal: false,
          estimatedTokens: 42,
          promptPreview: 'stale',
        },
      ]);
      await staleRefresh;
      expect(el.ledgerEntries).to.deep.equal([]);

      // Clearing the ledger must NOT discard updated provider/route config from an in-flight refresh
      mockResponses.get_active_ai_provider = 'anthropic';
      el.activeProvider = 'local_inference';
      await el.updateComplete;
      expect(el.shadowRoot!.querySelector('#privacy-guarantee-badge')!.textContent!.trim()).to.equal(
        '100% Local',
      );
      const switchingRefresh = el.refreshAll();
      await el.handleClearLedger();
      resolveStaleLedger([]);
      await switchingRefresh;
      await el.updateComplete;
      expect(el.activeProvider).to.equal('anthropic');
      expect(el.shadowRoot!.querySelector('#privacy-guarantee-badge')!.textContent!.trim()).to.equal(
        'Cloud Routing',
      );

      // Switching a tier's provider clears an incompatible model override from the prior provider
      await el.handleTierProviderChange('fast_text', 'open_ai');
      await el.handleTierModelChange('fast_text', 'gpt-5.4-mini');
      expect(el.taskRoutes.fast_text).to.deep.equal({ provider: 'open_ai', model: 'gpt-5.4-mini' });

      // Re-selecting the same provider preserves its model override
      await el.handleTierProviderChange('fast_text', 'open_ai');
      expect(el.taskRoutes.fast_text).to.deep.equal({ provider: 'open_ai', model: 'gpt-5.4-mini' });

      // Switching to a different provider clears the previous provider's model override
      await el.handleTierProviderChange('fast_text', 'anthropic');
      expect(el.taskRoutes.fast_text).to.deep.equal({ provider: 'anthropic', model: null });
    } finally {
      (globalThis as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: unknown) => Promise<unknown> } })
        .__TAURI_INTERNALS__.invoke = prevInvoke;
    }
  });

  it('switches badge to Cloud Routing when a cloud task route is configured even after local calls and refreshes on ai-settings-changed', async () => {
    const el = await fixture<GnAiRoutingLedger>(
      html`<gn-ai-routing-ledger></gn-ai-routing-ledger>`,
    );
    await el.refreshAll();
    await el.updateComplete;

    await el.handleTierProviderChange('reasoning_merge', 'anthropic');
    await el.updateComplete;

    const badge = el.shadowRoot!.querySelector('#privacy-guarantee-badge');
    expect(badge!.textContent!.trim()).to.equal('Cloud Routing');

    invokedCommands = [];
    window.dispatchEvent(new CustomEvent('ai-settings-changed'));
    await new Promise((r) => setTimeout(r, 20));
    expect(invokedCommands.some((c) => c.command === 'get_ai_providers')).to.be.true;
  });
});
