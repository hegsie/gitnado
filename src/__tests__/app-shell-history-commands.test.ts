import { expect, fixture, html, waitUntil } from '@open-wc/testing';
import type { AppShell } from '../app-shell.ts';
import '../app-shell.ts';
import type { PaletteCommand } from '../components/dialogs/gn-command-palette.ts';
import { clearHistoryTabs } from '../graph/history-navigation.ts';
import { commit, oid } from '../graph/__tests__/history-fixture.ts';
import { keyboardService } from '../services/keyboard.service.ts';
import { setAppLocale } from '../i18n/index.ts';
import { repositoryStore, uiStore } from '../stores/index.ts';
import { pushOverlay, resetOverlayStack } from '../utils/overlay-stack.ts';

interface CommandRoutes {
  getPaletteCommands(): PaletteCommand[];
  handleAppMenuAction(id: string): void;
}

const menuModes: Array<string | null> = [];
let menuLabels: Record<string, string>;
let cb = 0;
(globalThis as Record<string, unknown>).__TAURI_INTERNALS__ = {
  metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
  invoke: (
    command: string,
    args: { historyMode: string | null; historyLabels: Record<string, string> },
  ) => {
    if (command === 'sync_app_menu') {
      menuModes.push(args.historyMode);
      menuLabels = args.historyLabels;
    }
    if (['get_stashes', 'get_tags', 'get_branches', 'get_commit_history'].includes(command)) {
      return Promise.resolve([]);
    }
    return Promise.resolve(null);
  },
  transformCallback: () => cb++,
};
(globalThis as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
  unregisterListener: () => undefined,
};

function open(name: string): void {
  repositoryStore.getState().addRepository({
    path: `/history/${name}`,
    name,
    isValid: true,
    isBare: false,
    headRef: 'main',
    detachedHeadOid: null,
    state: 'clean',
    isShallow: false,
    isPartialClone: false,
    cloneFilter: null,
  });
}

describe('app-shell history commands', () => {
  afterEach(() => {
    resetOverlayStack();
    keyboardService.resetAllBindings();
    uiStore.setState({ toasts: [] });
    repositoryStore.getState().reset();
    clearHistoryTabs();
    localStorage.removeItem('gitnado-history-view:/history/first');
    localStorage.removeItem('gitnado-history-view:/history/second');
    menuModes.length = 0;
  });

  it('routes every menu and palette action to the live graph, guarded by repository and overlay state', () => {
    const shell = document.createElement('gn-app-shell') as AppShell;
    const routes = shell as unknown as CommandRoutes;
    const commands = routes.getPaletteCommands().filter((item) => item.id.startsWith('history-'));
    const calls: string[] = [];
    const graph = {
      historyMode: 'classic',
      historyCommand: (command: string) => calls.push(command),
    };
    expect(commands.every((c) => !c.label.includes('(current)'))).to.be.true;
    expect(commands[0].shortcut).to.be.undefined;
    Object.defineProperty(shell, 'graphCanvas', {
      configurable: true,
      value: graph,
    });
    routes.handleAppMenuAction('history-reset');
    expect(uiStore.getState().toasts.at(-1)?.message).to.include('open a repository');
    expect(calls).to.be.empty;

    open('first');
    shell.activeRepository = repositoryStore.getState().getActiveRepository();
    pushOverlay(shell);
    routes.handleAppMenuAction('history-next');
    expect(calls).to.be.empty;
    resetOverlayStack();

    const actions = [
      'classic',
      'river',
      'atlas',
      'metro',
      'next',
      'previous',
      'reset',
      'back',
      'forward',
    ];
    for (const command of actions) {
      const id = `history-${command}`;
      const entry = commands.find((item) => item.id === id)!;
      expect(entry.label.toLowerCase()).to.include(command);
      entry.action();
      routes.handleAppMenuAction(id);
    }
    expect(calls).to.deep.equal(actions.flatMap((command) => [command, command]));
    graph.historyMode = 'metro';
    expect(commands.filter((c) => c.label.includes('(current)')).map((c) => c.id)).to.deep.equal([
      'history-metro',
    ]);
    Object.defineProperty(shell, 'graphCanvas', { value: undefined });
    expect(() => routes.handleAppMenuAction('history-forward')).not.to.throw();
  });

  it('shows shallow-history actions only while the active repository is shallow', async () => {
    const shell = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
    open('first');
    await waitUntil(() => shell.activeRepository?.repository.path === '/history/first');
    await shell.updateComplete;
    expect(shell.shadowRoot!.querySelector('gn-shallow-history')).to.be.null;
    const repo = shell.activeRepository!.repository;
    repositoryStore.getState().updateActiveRepository({ ...repo, isShallow: true });
    await waitUntil(() => !!shell.shadowRoot!.querySelector('gn-shallow-history'));
    const banner = shell.shadowRoot!.querySelector('gn-shallow-history') as HTMLElement & {
      repositoryPath: string;
    };
    expect(banner.repositoryPath).to.equal('/history/first');
    repositoryStore.getState().updateActiveRepository({ ...repo, isShallow: false });
    await waitUntil(() => !shell.shadowRoot!.querySelector('gn-shallow-history'));
  });

  it('synchronises the marked view across keyboard commands, tab changes, rebinds and closing', async () => {
    const shell = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
    const routes = shell as unknown as CommandRoutes;
    const entry = routes.getPaletteCommands().find((item) => item.id === 'history-river')!;
    open('first');
    await waitUntil(() => menuModes.at(-1) === 'classic');
    expect(entry.shortcut).to.equal('2');
    document.dispatchEvent(new KeyboardEvent('keydown', { key: '2', bubbles: true }));
    await waitUntil(() => menuModes.at(-1) === 'river');
    expect(shell.graphCanvas?.historyMode).to.equal('river');
    expect(entry.label).to.include('(current)');
    expect(keyboardService.rebind('history-river', { key: 'v' })).to.be.true;
    expect(entry.shortcut).to.equal('V');

    open('second');
    await waitUntil(() => menuModes.at(-1) === 'classic');
    expect(entry.label).not.to.include('(current)');
    repositoryStore.getState().setActiveIndex(0);
    await waitUntil(() => menuModes.at(-1) === 'river');
    repositoryStore.getState().reset();
    await waitUntil(() => menuModes.at(-1) === null);
  });

  it('keeps the live toolbar query scoped to one open worktree', async () => {
    const shell = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
    open('first');
    await waitUntil(() => !!shell.graphCanvas);
    const toolbar = shell.shadowRoot!.querySelector('gn-toolbar')!.shadowRoot!;
    await waitUntil(() => !!toolbar.querySelector('[aria-label="Search commits"]'));
    toolbar.querySelector<HTMLButtonElement>('[aria-label="Search commits"]')!.click();
    const input = () => toolbar.querySelector('gn-search-bar')?.shadowRoot?.querySelector('input');
    await waitUntil(() => !!input());
    const queries: unknown[] = [];
    shell.shadowRoot!.querySelector('gn-toolbar')!.addEventListener('search-change', (event) => {
      queries.push((event as CustomEvent).detail.filter?.query);
    });

    input()!.value = 'audit';
    input()!.dispatchEvent(new Event('input'));
    await waitUntil(() => shell.graphCanvas?.searchFilter?.query === 'audit');
    expect(queries).to.deep.equal(['audit']);
    open('second');
    await waitUntil(() => input()?.value === '');
    expect(shell.graphCanvas?.searchFilter).to.be.null;
    repositoryStore.getState().setActiveIndex(0);
    await waitUntil(() => input()?.value === 'audit');
    repositoryStore.getState().removeRepository('/history/first');
    await waitUntil(() => input()?.value === '');
    open('first');
    await waitUntil(() => shell.graphCanvas?.repositoryPath === '/history/first');
    expect(shell.graphCanvas?.searchFilter).to.be.null;
  });

  it('refreshes native labels and cached palette commands after changing language', async () => {
    const shell = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
    open('first');
    await waitUntil(() => menuModes.at(-1) === 'classic');
    const routes = shell as unknown as CommandRoutes;
    const active = routes.getPaletteCommands().find((item) => item.id === 'history-classic')!;
    try {
      await setAppLocale('fr');
      await waitUntil(() => menuLabels['history-next'] === 'Vue suivante de l’historique');
      expect(menuLabels['history-view']).not.to.equal('History view');
      expect(active.label).to.equal('Vue de l’historique : Classic (vue active)');
      expect(
        keyboardService.getAllBindings().find((b) => b.id === active.id)!.description,
      ).to.equal('Vue de l’historique : Classic');
    } finally {
      await setAppLocale('en');
    }
    expect(active.label).to.equal('History view: Classic (current)');
    expect(menuLabels['history-next']).to.equal('Next history view');
  });

  it('keeps a merge and its open patch on the same parent, ignoring obsolete panel events', async () => {
    const shell = await fixture<AppShell>(html`<gn-app-shell></gn-app-shell>`);
    open('first');
    await waitUntil(() => !!shell.graphCanvas);
    const merge = commit(22, 15, 21);
    shell.graphCanvas!.dispatchEvent(
      new CustomEvent('commit-selected', {
        detail: { commit: merge, commits: [merge], refs: [] },
      }),
    );
    await shell.updateComplete;
    const panel = shell.shadowRoot!.querySelector('gn-right-panel')!;
    const change = (parentOid: string, repositoryPath = '/history/first', commitOid = merge.oid) =>
      panel.dispatchEvent(
        new CustomEvent('diff-parent-changed', {
          bubbles: true,
          detail: { parentOid, repositoryPath, commitOid },
        }),
      );
    const select = (parentOid?: string) =>
      panel.dispatchEvent(
        new CustomEvent('commit-file-selected', {
          bubbles: true,
          detail: { commitOid: merge.oid, filePath: 'audit.toml', parentOid },
        }),
      );
    change(oid(15));
    select();
    await shell.updateComplete;
    const title = () => shell.shadowRoot!.querySelector('.diff-title')?.textContent;
    expect(title()).to.equal(`Commit ${merge.shortId}`);
    select(oid(15));
    change(oid(21));
    change(oid(15), '/history/second');
    change(oid(15), '/history/first', oid(12));
    await shell.updateComplete;
    expect(title()).to.equal(`Commit ${merge.shortId} vs ${oid(21).slice(0, 7)}`);
    const view = shell.shadowRoot!.querySelector('gn-diff-view') as HTMLElement & {
      commitFile: { parentOid: string };
    };
    expect(view.commitFile.parentOid).to.equal(oid(21));
    shell.shadowRoot!.querySelector<HTMLButtonElement>('.diff-close-btn')!.click();
  });
});
