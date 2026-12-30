let cbId = 0;
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  invoke: (command: string) => {
    if (command === 'get_ai_providers' || command === 'list_diff_tools' || command === 'get_available_merge_tools') {
      return Promise.resolve([]);
    }
    return Promise.resolve(null);
  },
  transformCallback: () => cbId++,
};
(globalThis as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
  convertCallback: () => 0,
  unregisterListener: () => {},
};

import { expect, fixture, html } from '@open-wc/testing';
import type { AppShell } from '../app-shell.ts';
import '../app-shell.ts';
import { dialogs, repositoryStore, uiStore } from '../stores/index.ts';
import type { Repository } from '../types/git.types.ts';

function mockRepo(path: string, name: string): Repository {
  return {
    path,
    name,
    isValid: true,
    isBare: false,
    headRef: 'main',
    detachedHeadOid: null,
    state: 'clean',
    isShallow: false,
    isPartialClone: false,
    cloneFilter: null,
  };
}

/* eslint-disable @typescript-eslint/no-explicit-any */

describe('app-shell settings tab integration', () => {
  beforeEach(() => {
    repositoryStore.getState().reset();
    dialogs.close('settings');
  });

  afterEach(() => {
    repositoryStore.getState().reset();
    dialogs.close('settings');
  });

  it('opens settings in the center pane without a repo and closes via Escape or close event', async () => {
    const el = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
    await el.updateComplete;

    // Palette command routes through openSettings()
    const commands = (el as any).getPaletteCommands() as Array<{ id: string; action: () => void }>;
    const settingsCmd = commands.find((c) => c.id === 'settings')!;
    settingsCmd.action();
    await el.updateComplete;

    expect(dialogs.isOpen('settings')).to.be.true;
    expect((el as any).settingsActive).to.be.true;
    expect(el.shadowRoot!.querySelector('main.settings-pane gn-settings-dialog')).to.exist;
    expect(el.shadowRoot!.querySelector('gn-modal')).to.satisfy(
      () => !el.shadowRoot!.querySelector('gn-modal gn-settings-dialog'),
    );

    // Escape closes active settings tab
    (el as any).handleCloseOverlay();
    await el.updateComplete;
    expect(dialogs.isOpen('settings')).to.be.false;
    expect((el as any).settingsActive).to.be.false;
  });

  it('shows actionable Install & Restart toast on update-available and syncs version into Settings', async () => {
    const callbacks = new Map<number, (event: { payload: unknown }) => void>();
    const listeners = new Map<string, number>();
    let installShouldFail: false | string | 'empty' = false;
    let installCalls = 0;

    const internals = (globalThis as Record<string, any>).__TAURI_INTERNALS__;
    const origInvoke = internals.invoke;
    const origTransform = internals.transformCallback;
    internals.transformCallback = (fn: (event: { payload: unknown }) => void) => {
      const id = ++cbId;
      callbacks.set(id, fn);
      return id;
    };
    internals.invoke = (command: string, args?: Record<string, unknown>) => {
      if (command === 'plugin:event|listen') {
        listeners.set(args?.event as string, args?.handler as number);
        return Promise.resolve(args?.handler as number);
      }
      if (command === 'download_and_install_update') {
        installCalls++;
        if (installShouldFail === 'empty') {
          return Promise.reject({ code: 'UPDATE_ERROR', message: '' });
        }
        if (installShouldFail) {
          return Promise.reject(new Error(installShouldFail));
        }
        return Promise.resolve(null);
      }
      return origInvoke(command, args);
    };

    try {
      uiStore.setState({ toasts: [] });
      const el = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
      await el.updateComplete;
      await new Promise((r) => setTimeout(r, 0));

      const handlerId = listeners.get('update-available');
      expect(handlerId).to.be.a('number');
      const emit = callbacks.get(handlerId!)!;

      // Event with latestVersion sets availableUpdateVersion and shows Install & Restart toast
      emit({ payload: { updateAvailable: true, currentVersion: '1.3.1', latestVersion: '1.4.0' } });
      await el.updateComplete;

      expect((el as any).availableUpdateVersion).to.equal('1.4.0');
      const toast = uiStore.getState().toasts.find((t) => t.message.includes('v1.4.0'));
      expect(toast).to.exist;
      expect(toast?.action?.label).to.equal('Install & Restart');

      // Clicking Install & Restart invokes download_and_install_update (success branch)
      toast!.action!.callback();
      await new Promise((r) => setTimeout(r, 0));
      expect(installCalls).to.equal(1);

      // Error branch with message shows error toast
      installShouldFail = 'MSI launch failed';
      toast!.action!.callback();
      await new Promise((r) => setTimeout(r, 0));
      expect(uiStore.getState().toasts.some((t) => t.type === 'error' && t.message.includes('MSI launch failed'))).to.be.true;

      // Error branch with empty message uses fallback
      installShouldFail = 'empty';
      toast!.action!.callback();
      await new Promise((r) => setTimeout(r, 0));
      expect(uiStore.getState().toasts.some((t) => t.type === 'error' && t.message.includes('Failed to install update'))).to.be.true;

      // Event without latestVersion does not clobber availableUpdateVersion
      emit({ payload: { updateAvailable: true, currentVersion: '1.3.1' } });
      await el.updateComplete;
      expect((el as any).availableUpdateVersion).to.equal('1.4.0');
    } finally {
      internals.invoke = origInvoke;
      internals.transformCallback = origTransform;
      uiStore.setState({ toasts: [] });
    }
  });

  it('switches between repo tabs and settings tab, cycles with Ctrl+Tab, and closes active tab on Close Tab menu action', async () => {
    repositoryStore.getState().addRepository(mockRepo('/repo/one', 'one'));
    const el = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
    await el.updateComplete;

    // Single tab: cycleRepositoryTab is a no-op
    (el as any).cycleRepositoryTab(1);
    expect(repositoryStore.getState().activeIndex).to.equal(0);

    // Open settings via toolbar event
    const toolbar = el.shadowRoot!.querySelector('gn-toolbar')!;
    toolbar.dispatchEvent(new CustomEvent('open-settings'));
    await el.updateComplete;

    expect(dialogs.isOpen('settings')).to.be.true;
    expect((el as any).settingsActive).to.be.true;
    expect(el.shadowRoot!.querySelector<HTMLElement>('main.settings-pane')!.hidden).to.be.false;

    // Selecting repository tab hides settings pane while keeping settings tab open
    toolbar.dispatchEvent(new CustomEvent('select-repository'));
    await el.updateComplete;
    expect(dialogs.isOpen('settings')).to.be.true;
    expect((el as any).settingsActive).to.be.false;
    expect(el.shadowRoot!.querySelector<HTMLElement>('main.settings-pane')!.hidden).to.be.true;

    // Opening an unrelated dialog while settings is already open does not reactivate settings
    dialogs.open('shortcuts');
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.false;
    dialogs.close('shortcuts');
    await el.updateComplete;

    // Cmd/Ctrl+2 selects the Settings tab (index === openRepositories.length)
    const mod = navigator.platform.toLowerCase().includes('mac') ? { metaKey: true } : { ctrlKey: true };
    document.dispatchEvent(new KeyboardEvent('keydown', { key: '2', ...mod, bubbles: true }));
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;

    // Cmd/Ctrl+1 switches back to repo 0
    document.dispatchEvent(new KeyboardEvent('keydown', { key: '1', ...mod, bubbles: true }));
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.false;
    expect(repositoryStore.getState().activeIndex).to.equal(0);

    // Out-of-range tab index (Cmd/Ctrl+9) is a no-op
    document.dispatchEvent(new KeyboardEvent('keydown', { key: '9', ...mod, bubbles: true }));
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.false;
    expect(repositoryStore.getState().activeIndex).to.equal(0);

    // Cycle forward from repo 0 -> settings tab, and forward again -> repo 0
    (el as any).cycleRepositoryTab(1);
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;

    (el as any).cycleRepositoryTab(1);
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.false;
    expect(repositoryStore.getState().activeIndex).to.equal(0);

    // Cycle backward from repo 0 -> settings tab
    (el as any).cycleRepositoryTab(-1);
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;

    // Opening a new repository switches away from settings tab
    repositoryStore.getState().addRepository(mockRepo('/repo/two', 'two'));
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.false;

    // Close Tab menu action closes settings tab when settingsActive is true (without closing repos)
    (el as any).openSettings();
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;
    (el as any).appMenuShellHandlers().closeRepositoryTab();
    await el.updateComplete;
    expect(dialogs.isOpen('settings')).to.be.false;
    expect((el as any).settingsActive).to.be.false;
    expect(repositoryStore.getState().openRepositories).to.have.lengthOf(2);

    // Close Tab menu action closes active repository when settingsActive is false
    (el as any).appMenuShellHandlers().closeRepositoryTab();
    await el.updateComplete;
    expect(repositoryStore.getState().openRepositories).to.have.lengthOf(1);

    // Toolbar close-settings event closes settings tab
    (el as any).openSettings();
    await el.updateComplete;
    toolbar.dispatchEvent(new CustomEvent('close-settings'));
    await el.updateComplete;
    expect(dialogs.isOpen('settings')).to.be.false;

    // Opening settings directly through dialogStore also activates the settings tab
    dialogs.open('settings');
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;
    dialogs.close('settings');
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.false;
  });

  it('switches off settingsActive when opening repository center-pane views and preserves Settings across 0-repo transition', async () => {
    repositoryStore.getState().addRepository(mockRepo('/repo/alpha', 'alpha'));
    const el = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
    await el.updateComplete;

    // Right panel hidden & resize dragging branches
    (el as any).rightPanelVisible = false;
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('.right-panel')).to.equal(null);
    (el as any).rightPanelVisible = true;
    (el as any).resizing = 'right';
    await el.updateComplete;
    expect(el.shadowRoot!.querySelector('.resize-handle-h.dragging')).to.exist;
    (el as any).resizing = null;
    await el.updateComplete;

    const assertDeactivates = (trigger: () => void, label: string) => {
      (el as any).openSettings();
      expect((el as any).settingsActive, `before ${label}`).to.be.true;
      trigger();
      expect((el as any).settingsActive, `after ${label}`).to.be.false;
    };

    assertDeactivates(() => el.toggleOutputPanel(), 'toggleOutputPanel open');
    el.toggleOutputPanel(); // close branch
    assertDeactivates(() => el.toggleTerminalPanel(), 'toggleTerminalPanel open');
    el.toggleTerminalPanel(); // close branch
    assertDeactivates(() => el.openNewTerminal(), 'openNewTerminal');
    dialogs.close('terminalPanel');

    assertDeactivates(() => {
      (el as any).handleFileSelected(
        new CustomEvent('file-selected', {
          detail: { file: { path: 'a.txt', status: 'modified', isStaged: false, isConflicted: false } },
        }),
      );
    }, 'handleFileSelected');

    assertDeactivates(() => {
      (el as any).handleCommitFileSelected(
        new CustomEvent('commit-file-selected', {
          detail: { commitOid: 'abc123', filePath: 'a.txt' },
        }),
      );
    }, 'handleCommitFileSelected');

    assertDeactivates(() => {
      (el as any).handleShowBlame(new CustomEvent('show-blame', { detail: { filePath: 'a.txt' } }));
    }, 'handleShowBlame');

    assertDeactivates(() => {
      (el as any).handleShowFileHistory(new CustomEvent('show-file-history', { detail: { filePath: 'a.txt' } }));
    }, 'handleShowFileHistory');

    assertDeactivates(() => {
      el.handleToggleSearch();
    }, 'handleToggleSearch');

    assertDeactivates(() => {
      (el as any).handleSearchChange(
        new CustomEvent('search-change', {
          detail: {
            filter: {
              query: 'fix',
              author: '',
              dateFrom: '',
              dateTo: '',
              filePath: '',
              branch: '',
              searchMode: 'all',
            },
          },
        }),
      );
    }, 'handleSearchChange active filter');

    // Empty search filter does not force-close Settings
    (el as any).openSettings();
    (el as any).handleSearchChange(
      new CustomEvent('search-change', {
        detail: {
          filter: {
            query: '',
            author: '',
            dateFrom: '',
            dateTo: '',
            filePath: '',
            branch: '',
            searchMode: 'all',
          },
        },
      }),
    );
    expect((el as any).settingsActive).to.be.true;

    // Opening a same-repo file from workspace search deactivates Settings and shows blame
    await (el as any).handleWorkspaceOpenRepoFile(
      new CustomEvent('open-repo-file', {
        detail: { repoPath: '/repo/alpha', filePath: 'README.md', lineNumber: 1 },
      }),
    );
    expect((el as any).settingsActive).to.be.false;
    expect((el as any).blameFile).to.equal('README.md');
    dialogs.close('blame');

    // revealCommitInGraph & jumpToHeadInGraph wait for center pane to unhide when invoked from Settings
    const graphEvents: Array<{ fn: string; panelHidden: boolean }> = [];
    const centerPanel = () => el.shadowRoot!.querySelector<HTMLElement>('main.center-panel:not(.settings-pane)')!;
    const mockCanvas = {
      selectCommit: (oid: string) => {
        graphEvents.push({ fn: `select:${oid}`, panelHidden: Boolean(centerPanel().hidden) });
        return oid === 'found';
      },
      hasLoadedCommit: (oid: string) => oid === 'filtered',
      jumpToHead: () => {
        graphEvents.push({ fn: 'jumpToHead', panelHidden: Boolean(centerPanel().hidden) });
        return false;
      },
      getHeadOid: () => 'filtered',
      getLoadedCommits: () => [],
      getTagTips: () => [],
      repositoryPath: '/repo/alpha',
    };
    Object.defineProperty(el, 'graphCanvas', { value: mockCanvas, configurable: true });

    (el as any).openSettings();
    await el.updateComplete;
    expect(centerPanel().hidden).to.be.true;
    el.revealCommitInGraph('found');
    expect((el as any).settingsActive).to.be.false;
    await el.updateComplete;
    expect(graphEvents).to.deep.equal([{ fn: 'select:found', panelHidden: false }]);

    // Synchronous path when Settings is already inactive (covers filtered & not-loaded toast branches)
    el.revealCommitInGraph('filtered');
    el.revealCommitInGraph('missing');

    const jumpHeadCmd = (el as any).getPaletteCommands().find((c: { id: string }) => c.id === 'graph-jump-head');
    graphEvents.length = 0;
    (el as any).openSettings();
    await el.updateComplete;
    jumpHeadCmd.action();
    expect((el as any).settingsActive).to.be.false;
    await el.updateComplete;
    expect(graphEvents).to.deep.equal([
      { fn: 'jumpToHead', panelHidden: false },
      { fn: 'select:filtered', panelHidden: false },
    ]);

    // Launchpad hides the graph as well, so both deactivate the Launchpad tab first
    for (const [run, event] of [
      [() => el.revealCommitInGraph('found'), 'select:found'],
      [() => el.jumpToHeadInGraph(), 'jumpToHead'],
    ] as const) {
      graphEvents.length = 0;
      (el as any).openLaunchpad();
      await el.updateComplete;
      expect(centerPanel().hidden).to.be.true;
      run();
      await el.updateComplete;
      expect((el as any).launchpadActive).to.be.false;
      expect(centerPanel().hidden).to.be.false;
      expect(graphEvents[0]).to.deep.equal({ fn: event, panelHidden: false });
    }
    dialogs.close('launchpad');

    // jumpToHeadInGraph synchronous hit & undefined HEAD paths
    mockCanvas.getHeadOid = () => undefined as unknown as string;
    el.jumpToHeadInGraph();
    mockCanvas.jumpToHead = () => true;
    el.jumpToHeadInGraph();

    // Closing a background repository while Settings is active keeps Settings active
    repositoryStore.getState().addRepository(mockRepo('/repo/beta', 'beta'));
    await el.updateComplete;
    (el as any).openSettings();
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;
    repositoryStore.getState().removeRepository('/repo/beta');
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;

    // Keep Settings open in background while closing the last repo: same DOM instance survives & becomes active
    const settingsInstance = el.shadowRoot!.querySelector('gn-settings-dialog');
    expect(settingsInstance).to.exist;
    (el as any).settingsActive = false;
    await el.updateComplete;

    repositoryStore.getState().removeRepository('/repo/alpha');
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;
    expect(el.shadowRoot!.querySelector('gn-settings-dialog')).to.equal(settingsInstance);

    // handleToggleSearch with no repository open must keep Settings active
    el.handleToggleSearch();
    await el.updateComplete;
    expect((el as any).settingsActive).to.be.true;

    // Malformed search-change without detail.filter is ignored cleanly
    (el as any).handleSearchChange(new CustomEvent('search-change', { detail: {} }));
    expect((el as any).settingsActive).to.be.true;

    // Opening Settings moves focus into Settings search input and closing restores prior focus
    (el as any).handleCloseSettings();
    await el.updateComplete;
    const triggerBtn = document.createElement('button');
    document.body.appendChild(triggerBtn);
    try {
      triggerBtn.focus();
      expect(document.activeElement).to.equal(triggerBtn);

      (el as any).openSettings();
      await el.updateComplete;
      await Promise.resolve();
      const settingsDialog = el.shadowRoot!.querySelector('gn-settings-dialog')!;
      const searchInput = settingsDialog.shadowRoot!.querySelector('#settings-search-input');
      expect(settingsDialog.shadowRoot!.activeElement).to.equal(searchInput);

      // Re-invoking openSettings while already active preserves original restore target
      (el as any).openSettings();
      await el.updateComplete;

      (el as any).handleCloseSettings();
      await el.updateComplete;
      await Promise.resolve();
      expect(document.activeElement).to.equal(triggerBtn);

      // Closing Settings before openSettings focus microtask settles is a clean no-op
      (el as any).openSettings();
      (el as any).handleCloseSettings();
      await el.updateComplete;
      await Promise.resolve();
      expect(dialogs.isOpen('settings')).to.be.false;
      expect((el as any).settingsActive).to.be.false;
      expect(settingsDialog.shadowRoot!.activeElement).to.not.equal(searchInput);
      expect(document.activeElement).to.equal(triggerBtn);

      // In-flight openCommandPalette request is invalidated when openSettings() runs before it resolves
      repositoryStore.getState().addRepository(mockRepo('/repo/palette', 'palette'));
      await el.updateComplete;
      const prevInvoke = (globalThis as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
      }).__TAURI_INTERNALS__.invoke;
      const branchResolvers: Array<(val: unknown) => void> = [];
      (globalThis as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
      }).__TAURI_INTERNALS__.invoke = (cmd: string, args?: unknown) => {
        if (cmd === 'get_branches') {
          return new Promise((resolve) => {
            branchResolvers.push(resolve);
          });
        }
        return prevInvoke(cmd, args);
      };
      try {
        const pendingPalette = (el as any).openCommandPalette();
        await Promise.resolve();
        (el as any).openSettings();
        while (branchResolvers.length > 0) {
          branchResolvers.shift()!([]);
        }
        await pendingPalette;
        await el.updateComplete;
        expect(dialogs.isOpen('commandPalette')).to.be.false;
        expect(dialogs.isOpen('settings')).to.be.true;
        expect((el as any).settingsActive).to.be.true;

        // Explicit history palette/menu command activates the repository pane from Settings
        const seenHistoryCmds: string[] = [];
        (mockCanvas as { historyCommand?: (cmd: string) => void }).historyCommand = (cmd: string) =>
          seenHistoryCmds.push(cmd);
        const historyCmd = (el as any)
          .getPaletteCommands()
          .find((c: { id: string }) => c.id === 'history-classic');
        expect(historyCmd).to.exist;
        historyCmd.action();
        await el.updateComplete;
        expect((el as any).settingsActive).to.be.false;
        expect(seenHistoryCmds).to.deep.equal(['classic']);

        // Also safe when graphCanvas is not yet mounted
        Object.defineProperty(el, 'graphCanvas', { value: undefined, configurable: true });
        (el as any).openSettings();
        await el.updateComplete;
        historyCmd.action();
        await el.updateComplete;
        expect((el as any).settingsActive).to.be.false;
        Object.defineProperty(el, 'graphCanvas', { value: mockCanvas, configurable: true });
      } finally {
        while (branchResolvers.length > 0) {
          branchResolvers.shift()!([]);
        }
        (globalThis as unknown as {
          __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
        }).__TAURI_INTERNALS__.invoke = prevInvoke;
        repositoryStore.getState().removeRepository('/repo/palette');
        (el as any).handleCloseSettings();
        await el.updateComplete;
      }

      // Non-HTMLElement activeElement (e.g., focusable SVG) is skipped cleanly
      const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
      svg.setAttribute('tabindex', '0');
      document.body.appendChild(svg);
      try {
        svg.focus();
        (el as any).openSettings();
        await el.updateComplete;
        (el as any).handleCloseSettings();
        await el.updateComplete;
      } finally {
        svg.remove();
      }

      // Opening Settings while commandPalette is open dismisses palette and focuses Settings search
      dialogs.open('commandPalette');
      await el.updateComplete;
      (el as any).openSettings();
      await el.updateComplete;
      await Promise.resolve();
      expect(dialogs.isOpen('commandPalette')).to.be.false;
      const settingsEl = el.shadowRoot!.querySelector('gn-settings-dialog')!;
      expect(settingsEl.shadowRoot!.activeElement).to.equal(
        settingsEl.shadowRoot!.querySelector('#settings-search-input'),
      );
      (el as any).handleCloseSettings();
      await el.updateComplete;

      // Another open modal dialog prevents openSettings from stealing focus away from it
      const fakeModal = document.createElement('gn-modal');
      fakeModal.setAttribute('open', '');
      document.body.appendChild(fakeModal);
      try {
        triggerBtn.focus();
        (el as any).openSettings();
        await el.updateComplete;
        await Promise.resolve();
        expect(document.activeElement).to.equal(triggerBtn);
      } finally {
        fakeModal.remove();
        (el as any).handleCloseSettings();
        await el.updateComplete;
      }

      // Keyboard cycling & selectTab into Settings focus search; closing inactive Settings tab does NOT steal focus
      repositoryStore.getState().addRepository(mockRepo('/repo/gamma', 'gamma'));
      await el.updateComplete;
      triggerBtn.focus();
      (el as any).openSettings();
      await el.updateComplete;
      await Promise.resolve();

      // Switching back to repo via toolbar @select-repository clears saved focus
      el.shadowRoot!.querySelector('gn-toolbar')!.dispatchEvent(new CustomEvent('select-repository'));
      await el.updateComplete;
      expect((el as any).settingsActive).to.be.false;

      // Cycling to Settings focuses search
      triggerBtn.focus();
      (el as any).cycleRepositoryTab(1);
      await el.updateComplete;
      await Promise.resolve();
      expect((el as any).settingsActive).to.be.true;
      const settingsAfterCycle = el.shadowRoot!.querySelector('gn-settings-dialog')!;
      expect(settingsAfterCycle.shadowRoot!.activeElement).to.equal(
        settingsAfterCycle.shadowRoot!.querySelector('#settings-search-input'),
      );

      // Cycling back to repo clears saved focus, then closing inactive Settings tab does NOT restore triggerBtn
      (el as any).cycleRepositoryTab(1);
      await el.updateComplete;
      expect((el as any).settingsActive).to.be.false;

      const otherBtn = document.createElement('button');
      document.body.appendChild(otherBtn);
      try {
        otherBtn.focus();
        (el as any).handleCloseSettings();
        await el.updateComplete;
        await Promise.resolve();
        expect(document.activeElement).to.equal(otherBtn);
      } finally {
        otherBtn.remove();
      }
      repositoryStore.getState().removeRepository('/repo/gamma');
    } finally {
      triggerBtn.remove();
    }
  });
});
