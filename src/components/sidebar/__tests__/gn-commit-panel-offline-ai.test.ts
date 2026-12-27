/**
 * Offline mode has to reach the AI buttons in the commit panel.
 *
 * "Generate commit message" posts the staged diff to whichever provider is
 * configured. With a cloud provider selected that diff left the machine even
 * with offline mode on, and nothing in the panel said so. The gate in
 * ai.service now refuses those calls; this checks the panel turns the refusal
 * into something the user can see, and never leaves the button spinning.
 */

// ── Tauri mock (must be set before any imports) ────────────────────────────
type MockInvoke = (command: string, args?: unknown) => Promise<unknown>;

let cbId = 0;
let mockInvoke: MockInvoke = () => Promise.resolve(null);
const invoked: string[] = [];

(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string, args?: unknown) => {
    invoked.push(command);
    return mockInvoke(command, args);
  },
  transformCallback: () => cbId++,
};

// Mock the Tauri event plugin internals (used by @tauri-apps/api/event)
(globalThis as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
  convertCallback: (callback: unknown, once: boolean) => { void once; void callback; return 0; },
  unregisterListener: (_event: string, _eventId: number) => {},
};

// ── Imports (after Tauri mock) ─────────────────────────────────────────────
import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import '../gn-commit-panel.ts';
import { settingsStore } from '../../../stores/settings.store.ts';

/* eslint-disable @typescript-eslint/no-explicit-any */

const REPO_PATH = '/test/repo';

interface Panel extends HTMLElement {
  updateComplete: Promise<unknown>;
}

let activeProvider: string | null = 'open_ai';

function generateButton(el: Panel): HTMLButtonElement {
  return el.shadowRoot!.querySelector('.generate-btn') as HTMLButtonElement;
}

function errorText(el: Panel): string | null {
  const node = el.shadowRoot!.querySelector('.error');
  return node ? node.textContent!.replace(/\s+/g, ' ').trim() : null;
}

/** A panel that already believes AI is usable — the state a user is in when
 * they turn offline mode on with the panel open. */
async function readyPanel(): Promise<Panel> {
  const el = await fixture<Panel>(html`
    <gn-commit-panel .repositoryPath=${REPO_PATH} .stagedCount=${2}></gn-commit-panel>
  `);
  await el.updateComplete;
  (el as any).aiAvailable = true;
  (el as any).codeReviewAiAvailable = true;
  (el as any).aiUnavailableReason = '';
  await el.updateComplete;
  return el;
}

describe('gn-commit-panel offline mode AI', () => {
  beforeEach(() => {
    invoked.length = 0;
    activeProvider = 'open_ai';
    settingsStore.setState({ offlineMode: false, confirmNetworkOps: false, remoteAllowlist: [] });
    mockInvoke = async (command: string) => {
      if (command === 'plugin:notification|is_permission_granted') return false;
      if (command === 'get_status') return { staged: [], unstaged: [], untracked: [] };
      if (command === 'get_active_ai_provider') return activeProvider;
      if (command === 'is_ai_available') return true;
      if (command === 'generate_commit_message') return { summary: 'feat: x', body: null };
      if (command === 'analyze_staged_changes') {
        return { findings: [], summary: 'ok', riskLevel: 'low', aiAnalysisRan: true, aiError: null };
      }
      if (command === 'suggest_commit_splits') {
        return { shouldSplit: false, groups: [], explanation: '' };
      }
      return null;
    };
  });

  afterEach(() => {
    settingsStore.setState({ offlineMode: false, confirmNetworkOps: false, remoteAllowlist: [] });
  });

  it('shows why Generate was refused and sends no diff', async () => {
    const el = await readyPanel();
    settingsStore.setState({ offlineMode: true });

    invoked.length = 0;
    generateButton(el).click();
    // click() does not await the async handler; wait for it to settle.
    await waitUntil(() => (el as any).generationError !== null, 'the refusal to be shown');
    await el.updateComplete;

    expect(invoked.includes('generate_commit_message'), 'the staged diff must not leave').to.equal(
      false,
    );
    const message = errorText(el);
    expect(message, 'a refused Generate must not be silent').to.not.be.null;
    expect(message!).to.contain('Offline mode');
    expect(message!, 'the refusal names the provider at fault').to.contain('OpenAI');
  });

  it('leaves the Generate button usable again after a refusal', async () => {
    const el = await readyPanel();
    settingsStore.setState({ offlineMode: true });

    await (el as any).handleGenerateMessage();
    await el.updateComplete;

    expect((el as any).isGenerating, 'the spinner must not be left running').to.equal(false);
    expect(generateButton(el).disabled).to.equal(false);
  });

  it('shows why Vibe Check and Suggest Splits were refused', async () => {
    const el = await readyPanel();
    settingsStore.setState({ offlineMode: true });

    invoked.length = 0;
    await (el as any).handleVibeCheck();
    await el.updateComplete;

    expect(invoked.includes('analyze_staged_changes')).to.equal(false);
    expect(errorText(el)).to.contain('Offline mode');
    expect((el as any).isAnalyzing).to.equal(false);

    (el as any).generationError = null;
    invoked.length = 0;
    await (el as any).handleSuggestSplits();
    await el.updateComplete;

    expect(invoked.includes('suggest_commit_splits')).to.equal(false);
    expect(errorText(el)).to.contain('Offline mode');
    expect((el as any).isAnalyzingSplit).to.equal(false);
  });

  it('still generates offline with a local provider selected', async () => {
    activeProvider = 'ollama';
    const el = await readyPanel();
    settingsStore.setState({ offlineMode: true });

    invoked.length = 0;
    await (el as any).handleGenerateMessage();
    await el.updateComplete;

    expect(invoked.includes('generate_commit_message'), 'Ollama is local').to.equal(true);
    expect(errorText(el)).to.equal(null);
  });

  it('reports AI as unavailable, with the reason on the button, once offline', async () => {
    settingsStore.setState({ offlineMode: true });

    const el = await fixture<Panel>(html`
      <gn-commit-panel .repositoryPath=${REPO_PATH} .stagedCount=${2}></gn-commit-panel>
    `);
    await el.updateComplete;
    await (el as any).checkAiAvailability();
    await el.updateComplete;

    expect((el as any).aiAvailable).to.equal(false);
    expect(generateButton(el).title).to.contain('Offline mode');
  });

  it('gates Vibe Check and Split Check on code_review tier independently of fast_text', async () => {
    const prevMock = mockInvoke;
    mockInvoke = async (command: string, args?: unknown) => {
      if (command === 'is_ai_available') {
        const tier = (args as { tier?: string } | undefined)?.tier;
        return tier === 'code_review';
      }
      if (command === 'ai_unavailable_reason') return null;
      return prevMock(command, args);
    };

    const el = await fixture<Panel>(html`
      <gn-commit-panel .repositoryPath=${REPO_PATH} .stagedCount=${2}></gn-commit-panel>
    `);
    await el.updateComplete;
    await (el as any).checkAiAvailability();
    await el.updateComplete;

    expect((el as any).aiAvailable).to.equal(false);
    expect((el as any).codeReviewAiAvailable).to.equal(true);
    const buttons = Array.from(el.shadowRoot!.querySelectorAll('.check-btn')).map((b) =>
      b.textContent?.trim(),
    );
    expect(buttons.some((t) => t?.includes('Vibe Check'))).to.equal(true);
    expect(buttons.some((t) => t?.includes('Split Check'))).to.equal(true);

    (el as any).splitSuggestion = {
      shouldSplit: true,
      groups: [{ name: 'g1', files: ['a.ts'], suggestedMessage: 'feat: a' }],
      explanation: 'unrelated changes',
    };
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('.split-result')).to.not.equal(null);

    // Concurrent checkAiAvailability calls: older slower probe must not clobber newer result
    const staleResolvers: Array<(v: unknown) => void> = [];
    let bothStaleCaptured!: () => void;
    const staleCapturedPromise = new Promise<void>((resolve) => {
      bothStaleCaptured = resolve;
    });
    let stalePhase = true;
    let resolveStaleReason!: (v: unknown) => void;
    let staleReasonCaptured!: () => void;
    const staleReasonCapturedPromise = new Promise<void>((resolve) => {
      staleReasonCaptured = resolve;
    });
    let delayReasonOnce = false;
    mockInvoke = async (command: string, args?: unknown) => {
      if (command === 'is_ai_available') {
        if (stalePhase) {
          return new Promise((resolve) => {
            staleResolvers.push(resolve);
            if (staleResolvers.length === 2) bothStaleCaptured();
          });
        }
        return true;
      }
      if (command === 'ai_unavailable_reason' && delayReasonOnce) {
        delayReasonOnce = false;
        return new Promise((resolve) => {
          resolveStaleReason = resolve;
          staleReasonCaptured();
        });
      }
      return prevMock(command, args);
    };
    const oldCheck = (el as any).checkAiAvailability();
    await staleCapturedPromise;
    expect(staleResolvers.length).to.equal(2);
    stalePhase = false;
    const newCheck = (el as any).checkAiAvailability();
    await newCheck;
    expect((el as any).aiAvailable).to.equal(true);
    expect((el as any).codeReviewAiAvailable).to.equal(true);
    while (staleResolvers.length > 0) staleResolvers.shift()!(false);
    await oldCheck;
    expect((el as any).aiAvailable).to.equal(true);
    expect((el as any).codeReviewAiAvailable).to.equal(true);

    // Also guard stale unavailable-reason probe when a newer check starts while reason is in flight
    delayReasonOnce = true;
    let fastResult = false;
    mockInvoke = async (command: string, args?: unknown) => {
      if (command === 'is_ai_available') return fastResult;
      if (command === 'ai_unavailable_reason' && delayReasonOnce) {
        delayReasonOnce = false;
        return new Promise((resolve) => {
          resolveStaleReason = resolve;
          staleReasonCaptured();
        });
      }
      return prevMock(command, args);
    };
    const staleReasonCheck = (el as any).checkAiAvailability();
    await staleReasonCapturedPromise;
    fastResult = true;
    await (el as any).checkAiAvailability();
    resolveStaleReason({ reason: 'stale reason', providerName: null });
    await staleReasonCheck;
    expect((el as any).aiUnavailableReason).to.equal('');

    // Startup polling keeps running when fast_text is ready but code_review is not yet ready,
    // stops once both tiers become available, and never reschedules after disconnect
    const origSetTimeout = globalThis.setTimeout;
    const origClearTimeout = globalThis.clearTimeout;
    let nextTimerId = 1;
    const scheduled = new Map<number, () => void>();
    const clearedIds: unknown[] = [];
    (globalThis as unknown as { setTimeout: typeof setTimeout }).setTimeout = ((fn: () => void) => {
      const id = nextTimerId++;
      scheduled.set(id, fn);
      return id as unknown as ReturnType<typeof setTimeout>;
    }) as typeof setTimeout;
    (globalThis as unknown as { clearTimeout: typeof clearTimeout }).clearTimeout = ((id: unknown) => {
      clearedIds.push(id);
      scheduled.delete(id as number);
    }) as typeof clearTimeout;
    try {
      let codeReviewReady = false;
      let holdPollProbe = false;
      let releasePollProbe!: (v: unknown) => void;
      let pollProbeStarted!: () => void;
      const pollProbeStartedPromise = new Promise<void>((resolve) => {
        pollProbeStarted = resolve;
      });
      mockInvoke = async (command: string, args?: unknown) => {
        if (command === 'is_ai_available') {
          const tier = (args as { tier?: string } | undefined)?.tier;
          if (holdPollProbe && tier === 'code_review') {
            holdPollProbe = false;
            return new Promise((resolve) => {
              releasePollProbe = resolve;
              pollProbeStarted();
            });
          }
          return tier === 'code_review' ? codeReviewReady : true;
        }
        return prevMock(command, args);
      };
      // Calling startAiAvailabilityPolling twice clears the prior retry timer
      (el as any).startAiAvailabilityPolling();
      const firstTimerId = [...scheduled.keys()][0];
      const stalePreDisconnectCb = scheduled.get(firstTimerId)!;
      (el as any).startAiAvailabilityPolling();
      expect(clearedIds).to.include(firstTimerId);
      expect(scheduled.size).to.equal(1);
      const runNextTimer = async () => {
        const [id, fn] = [...scheduled.entries()][0];
        scheduled.delete(id);
        await fn();
      };
      await runNextTimer();
      // Still polling because code_review is false
      expect(scheduled.size).to.equal(1);
      codeReviewReady = true;
      await runNextTimer();
      // Stopped polling once both fast_text and code_review are true
      expect(scheduled.size).to.equal(0);

      // Disconnecting clears an active timer and a poll check in flight must not schedule another retry
      codeReviewReady = false;
      (el as any).startAiAvailabilityPolling();
      const activeTimerBeforeDisconnect = [...scheduled.keys()][0];
      holdPollProbe = true;
      const inFlightPollPromise = runNextTimer();
      await pollProbeStartedPromise;
      // Schedule a synthetic pending retry id on the panel to verify disconnect clears active timer too
      (el as any).aiRetryTimer = activeTimerBeforeDisconnect;
      el.remove();
      expect(clearedIds).to.include(activeTimerBeforeDisconnect);
      releasePollProbe(false);
      await inFlightPollPromise;
      expect(scheduled.size).to.equal(0);

      // Stale pre-disconnect callback is also a no-op once disconnected
      await stalePreDisconnectCb();
      expect(scheduled.size).to.equal(0);

      // Disconnecting while connectedCallback() awaits initial probes must not install listeners
      const earlyInitResolvers: Array<(v: unknown) => void> = [];
      let bothEarlyCaptured!: () => void;
      const bothEarlyPromise = new Promise<void>((resolve) => {
        bothEarlyCaptured = resolve;
      });
      let postDetachAvailabilityCalls = 0;
      let afterDetach = false;
      mockInvoke = async (command: string, args?: unknown) => {
        if (command === 'is_ai_available') {
          if (afterDetach) {
            postDetachAvailabilityCalls++;
            return false;
          }
          return new Promise((resolve) => {
            earlyInitResolvers.push(resolve);
            if (earlyInitResolvers.length === 2) bothEarlyCaptured();
          });
        }
        return prevMock(command, args);
      };
      const detachedPanel = document.createElement('gn-commit-panel') as Panel;
      (detachedPanel as any).repositoryPath = REPO_PATH;
      document.body.appendChild(detachedPanel);
      await bothEarlyPromise;
      expect(earlyInitResolvers.length).to.equal(2);
      detachedPanel.remove();
      afterDetach = true;
      while (earlyInitResolvers.length > 0) earlyInitResolvers.shift()!(false);
      await new Promise((r) => origSetTimeout(r, 20));
      // Neither polling nor ai-settings-changed listener was registered after disconnect
      expect(scheduled.size).to.equal(0);
      window.dispatchEvent(new CustomEvent('ai-settings-changed'));
      await new Promise((r) => origSetTimeout(r, 10));
      expect(postDetachAvailabilityCalls).to.equal(0);
    } finally {
      (globalThis as unknown as { setTimeout: typeof setTimeout }).setTimeout = origSetTimeout;
      (globalThis as unknown as { clearTimeout: typeof clearTimeout }).clearTimeout = origClearTimeout;
    }
  });
});
