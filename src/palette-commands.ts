import { msg, str } from '@lit/localize';
import type { Commit } from './types/git.types.ts';
import type { IntegrationType } from './types/integration-accounts.types.ts';
import type { OpenRepository } from './stores/index.ts';
import type { PaletteCommand } from './components/dialogs/gn-command-palette.ts';
import type { SearchDialogMode } from './components/dialogs/gn-search-dialog.ts';
import type { GnGraphCanvas } from './components/graph/gn-graph-canvas.ts';
import type { GnCreateTagDialog } from './components/dialogs/gn-create-tag-dialog.ts';
import type { GnCreateBranchDialog } from './components/dialogs/gn-create-branch-dialog.ts';
import type { GnExportImportDialog } from './components/dialogs/gn-export-import-dialog.ts';
import type { GnDescribeDialog } from './components/dialogs/gn-describe-dialog.ts';
import type { GnCompareBranchesDialog } from './components/dialogs/gn-compare-branches-dialog.ts';
import { dialogs } from './stores/dialog.store.ts';
import { repositoryStore, uiStore } from './stores/index.ts';
import { showToast } from './services/notification.service.ts';
import { showConfirm, showPrompt } from './services/dialog.service.ts';
import {
  openRepositoryInEditor,
  openRepositoryInFileManager,
  openRepositoryInTerminal,
} from './services/open-location.service.ts';
import { createCheckpoint } from './services/git/checkpoints.ts';
import { HISTORY_COMMANDS, keyboardService } from './services/keyboard.service.ts';

/**
 * What the command table needs from app-shell.
 *
 * The table is ~500 lines of the shell's own operations wrapped in palette
 * entries; lifting it out keeps app-shell to the behaviour and leaves one
 * place to read the full list of commands. This interface is the exact
 * dependency surface — the members it names are the only reason those
 * app-shell members are not private.
 */
export interface PaletteCommandHost {
  readonly activeRepository: OpenRepository | null;
  readonly selectedCommit: Commit | null;
  readonly shadowRoot: ShadowRoot | null;

  readonly graphCanvas?: GnGraphCanvas;
  readonly createTagDialog?: GnCreateTagDialog;
  readonly createBranchDialog?: GnCreateBranchDialog;
  readonly exportImportDialog?: GnExportImportDialog;
  readonly describeDialog?: GnDescribeDialog;
  readonly compareBranchesDialog?: GnCompareBranchesDialog;

  /** Wrap an action so it toasts "open a repository first" when there is none. */
  requiresRepository(action: () => void): () => void;
  warnRepositoryBusy(): void;
  claimRefOperation(repoPath: string): boolean;
  releaseRefOperation(repoPath: string): void;

  handleFetch(): Promise<void>;
  handlePull(pinnedRepoPath?: string): Promise<void>;
  handlePush(): Promise<void>;
  handleRefresh(): Promise<void>;
  handleStageAll(): void;
  handleUnstageAll(): void;
  handleCreateStash(): Promise<void>;
  handleToggleSearch(): void;
  openSettings(): void;
  openLaunchpad(): void;
  jumpToHeadInGraph(): void;
  handleRunGc(aggressive?: boolean): Promise<void>;
  handleRunFsck(): Promise<void>;
  handleRunPrune(): Promise<void>;
  openBranchCleanup(): Promise<void>;
  /** Check out the branch one level up or down the current branch's stack. */
  navigateStack(direction: 'up' | 'down'): Promise<void>;
  /** Put the branch back to before the last Commit Composer run ("Revert last recompose"). */
  undoLastRecompose(): Promise<void>;
  openSearchDialog(mode: SearchDialogMode): void;
  openIntegrationStandalone(type: IntegrationType): void;
  refreshConflictDialogRepo(pinnedPath: string | null): void;
  revealCommitInGraph(oid: string): void;
  activateRepositoryCenterPane(): void;
  toggleLeftPanel(): void;
  toggleOutputPanel(): void;
  toggleTerminalPanel(): void;
  openNewTerminal(): void;
}

/**
 * Every entry of the command palette, in display order.
 *
 * Also the source of truth the native menu bar resolves its item ids against,
 * so an entry's `id` and its `action` are a contract, not an implementation
 * detail: renaming an id here silently unwires the menu item that points at it.
 */
export function buildPaletteCommands(shell: PaletteCommandHost): PaletteCommand[] {
  const isMac = navigator.platform.includes('Mac');
  const mod = isMac ? '⌘' : 'Ctrl';

  const commands: PaletteCommand[] = [
    {
      id: 'fetch',
      label: 'Fetch from remote',
      category: 'action',
      icon: 'fetch',
      action: shell.requiresRepository(() => shell.handleFetch()),
    },
    {
      id: 'pull',
      label: 'Pull from remote',
      category: 'action',
      icon: 'pull',
      action: shell.requiresRepository(() => shell.handlePull()),
    },
    {
      id: 'push',
      label: 'Push to remote',
      category: 'action',
      icon: 'push',
      action: shell.requiresRepository(() => shell.handlePush()),
    },
    {
      id: 'refresh',
      label: 'Refresh repository',
      category: 'action',
      icon: 'refresh',
      shortcut: `${mod}R`,
      action: () => shell.handleRefresh(),
    },
    ...HISTORY_COMMANDS.map(({ command, label }): PaletteCommand => {
      const id = `history-${command}`;
      return {
        id,
        // The shell memoises command objects across tab switches and rebinds.
        get label() {
          return shell.graphCanvas?.historyMode === command ? msg(str`${label()} (current)`) : label();
        },
        get shortcut() {
          const binding = keyboardService.getBinding(id);
          return binding && keyboardService.formatShortcut(binding);
        },
        category: 'navigation',
        icon: 'commit',
        action: shell.requiresRepository(() => {
          shell.activateRepositoryCenterPane();
          shell.graphCanvas?.historyCommand(command);
        }),
      };
    }),
    {
      id: 'graph-jump-head',
      label: 'Graph: Jump to HEAD',
      category: 'navigation',
      icon: 'commit',
      action: shell.requiresRepository(() => {
        shell.jumpToHeadInGraph();
      }),
    },
    {
      id: 'toggle-output-panel',
      label: 'Toggle Output Panel',
      category: 'action',
      icon: 'terminal',
      // The panel is rendered only inside the active-repository layout, so
      // toggling it with nothing open would flip a flag no one can see — and
      // pop the panel open on the next repository the user opened.
      action: shell.requiresRepository(() => shell.toggleOutputPanel()),
    },
    {
      id: 'toggle-terminal',
      label: 'Toggle Terminal',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(() => shell.toggleTerminalPanel()),
    },
    {
      id: 'start-agent-task',
      label: 'Start agent on a task',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(() => { dialogs.open('startAgent'); }),
    },
    {
      id: 'agent-change-feed',
      label: 'Review agent changes (live feed)',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(() => { dialogs.open('changeFeed'); }),
    },
    {
      id: 'new-terminal',
      label: 'New Terminal',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(() => shell.openNewTerminal()),
    },
    {
      id: 'stash',
      label: 'Create stash',
      category: 'action',
      icon: 'stash',
      action: shell.requiresRepository(() => shell.handleCreateStash()),
    },
    {
      id: 'create-branch',
      label: 'Create branch',
      category: 'action',
      icon: 'branch',
      shortcut: `${mod}⇧N`,
      action: shell.requiresRepository(() => shell.createBranchDialog?.open()),
    },
    {
      id: 'create-tag',
      label: 'Create tag',
      category: 'action',
      icon: 'tag',
      action: shell.requiresRepository(() => shell.createTagDialog?.open()),
    },
    {
      id: 'export-archive',
      label: 'Export archive…',
      category: 'action',
      icon: 'file',
      action: shell.requiresRepository(() => shell.exportImportDialog?.open({ tab: 'archive' })),
    },
    {
      id: 'create-patch',
      label: 'Create patch from commits…',
      category: 'action',
      icon: 'commit',
      action: shell.requiresRepository(() =>
        shell.exportImportDialog?.open({
          tab: 'patch',
          patchMode: 'create',
          commitOid: shell.selectedCommit?.oid,
        }),
      ),
    },
    {
      id: 'apply-patch',
      label: 'Apply patch file…',
      category: 'action',
      icon: 'commit',
      action: shell.requiresRepository(() =>
        shell.exportImportDialog?.open({ tab: 'patch', patchMode: 'apply' }),
      ),
    },
    {
      id: 'create-bundle',
      label: 'Create bundle…',
      category: 'action',
      icon: 'file',
      action: shell.requiresRepository(() =>
        shell.exportImportDialog?.open({ tab: 'bundle', bundleMode: 'create' }),
      ),
    },
    {
      id: 'import-bundle',
      label: 'Import bundle…',
      category: 'action',
      icon: 'file',
      action: shell.requiresRepository(() =>
        shell.exportImportDialog?.open({ tab: 'bundle', bundleMode: 'import' }),
      ),
    },
    {
      id: 'settings',
      label: 'Open settings',
      category: 'action',
      icon: 'settings',
      shortcut: `${mod},`,
      action: () => shell.openSettings(),
    },
    {
      id: 'remotes',
      label: 'Manage remotes',
      category: 'action',
      icon: 'globe',
      action: shell.requiresRepository(() => { dialogs.open('remotes'); }),
    },
    {
      id: 'changelog',
      label: 'Generate Changelog',
      category: 'action',
      icon: 'tag',
      action: shell.requiresRepository(() => {
        const dialog = shell.shadowRoot?.querySelector('gn-changelog-dialog');
        if (dialog) (dialog as import('./components/dialogs/gn-changelog-dialog.ts').GnChangelogDialog).open();
      }),
    },
    {
      id: 'commit-composer',
      label: 'Recompose commits (Commit Composer)',
      category: 'action',
      icon: 'git-commit',
      action: shell.requiresRepository(() => { dialogs.open('commitComposer'); }),
    },
    {
      id: 'undo-recompose',
      label: 'Revert last recompose',
      category: 'action',
      icon: 'git-commit',
      action: shell.requiresRepository(() => { void shell.undoLastRecompose(); }),
    },
    {
      id: 'smart-undo',
      label: 'Smart Undo (AI)',
      category: 'action',
      icon: 'undo',
      action: shell.requiresRepository(async () => {
        // Captured BEFORE the prompt/AI/confirm awaits (all yield): the
        // reflog reset must run on the repo it was invoked on, even if the
        // user switches tabs while any of those dialogs/calls are pending.
        const repoPath = shell.activeRepository!.repository.path;
        const query = await showPrompt('Smart Undo (AI)', 'Describe what you want to undo (e.g., "before the rebase", "undo last 3 commits"):');
        if (!query) return;

        const result = await import('./services/ai.service.ts').then(m =>
          m.findReflogEntry(repoPath, query)
        );

        if (result.success && result.data) {
          const match = result.data;

          // Resolve the index to a commit BEFORE the confirm. An AI round
          // trip plus a prompt plus a confirm all elapse between the reflog
          // being read and the reset firing, and any commit or checkout in
          // that window renumbers every entry. Pinning the oid means the
          // reset either lands on the commit named here or is refused.
          const git = await import('./services/git.service.ts');
          const reflog = await git.getReflog(repoPath);
          const target = reflog.success ? reflog.data?.[match.index] : undefined;

          if (!target) {
            showToast('Could not resolve that reflog entry — try again', 'error');
            return;
          }

          const confirmed = await showConfirm(
            'Smart Undo',
            `${match.description}\n\nReset to ${target.shortId} (HEAD@{${match.index}})?\n\n` +
              `This branch will point at ${target.shortId}. Any commit no longer ` +
              `reachable from it is recoverable only through the reflog. Your ` +
              `changes remain staged.`,
            'warning'
          );
          if (confirmed) {
            // The other caller of reset_to_reflog — gn-reflog-dialog — claims
            // the shared working-tree lock; this palette route to the same
            // command was missed by that sweep. The expected_oid pin guards
            // against a STALE index, not against a checkout moving the branch
            // underneath the reset.
            // runRefExclusive returns silently when the lock is held, which
            // suits context-menu items whose buttons carry a ?disabled
            // binding. This one sits behind a prompt, an AI call and a
            // confirm, so a silent return reads as "the reset happened".
            if (!shell.claimRefOperation(repoPath)) {
              shell.warnRepositoryBusy();
              return;
            }
            try {
              const resetResult = await git.resetToReflog(
                repoPath,
                match.index,
                'soft',
                target.oid
              );
              if (resetResult.success) {
                showToast('Undo successful', 'success');
                shell.refreshConflictDialogRepo(repoPath);
              } else {
                showToast(resetResult.error?.message ?? 'Undo failed', 'error');
              }
            } finally {
              shell.releaseRefOperation(repoPath);
            }
          }
        } else {
          showToast(result.error?.message ?? 'Could not find matching reflog entry', 'error');
        }
      }),
    },
    {
      id: 'clean',
      label: 'Clean working directory',
      category: 'action',
      icon: 'trash',
      action: shell.requiresRepository(() => { dialogs.open('clean'); }),
    },
    {
      id: 'branch-cleanup',
      label: 'Clean up branches',
      category: 'action',
      icon: 'git-branch',
      action: shell.requiresRepository(() => { void shell.openBranchCleanup(); }),
    },
    {
      id: 'stack-up',
      label: 'Stack: check out the branch above',
      category: 'action',
      icon: 'git-branch',
      action: shell.requiresRepository(() => { void shell.navigateStack('up'); }),
    },
    {
      id: 'stack-down',
      label: 'Stack: check out the branch below',
      category: 'action',
      icon: 'git-branch',
      action: shell.requiresRepository(() => { void shell.navigateStack('down'); }),
    },
    {
      id: 'bisect',
      label: 'Start bisect (find bug)',
      category: 'action',
      icon: 'search',
      action: shell.requiresRepository(() => { dialogs.open('bisect'); }),
    },
    {
      id: 'submodules',
      label: 'Manage submodules',
      category: 'action',
      icon: 'folder',
      action: shell.requiresRepository(() => { dialogs.open('submodules'); }),
    },
    {
      id: 'subtrees',
      label: 'Manage subtrees',
      category: 'action',
      icon: 'folder',
      action: shell.requiresRepository(() => { dialogs.open('subtrees'); }),
    },
    {
      id: 'worktrees',
      label: 'Manage worktrees',
      category: 'action',
      icon: 'folder',
      action: shell.requiresRepository(() => { dialogs.open('worktrees'); }),
    },
    {
      id: 'lfs',
      label: 'Manage Git LFS',
      category: 'action',
      icon: 'folder',
      action: shell.requiresRepository(() => { dialogs.open('lfs'); }),
    },
    {
      id: 'gpg',
      label: 'GPG Signing Settings',
      category: 'action',
      icon: 'key',
      action: shell.requiresRepository(() => { dialogs.open('gpg'); }),
    },
    {
      id: 'ssh',
      label: 'SSH Key Management',
      category: 'action',
      icon: 'key',
      action: () => { dialogs.open('ssh'); },
    },
    {
      id: 'config',
      label: 'Git Configuration',
      category: 'action',
      icon: 'settings',
      action: shell.requiresRepository(() => { dialogs.open('config'); }),
    },
    {
      id: 'credentials',
      label: 'Credential Management',
      category: 'action',
      icon: 'key',
      action: shell.requiresRepository(() => { dialogs.open('credentials'); }),
    },
    {
      id: 'gc',
      label: 'Run Garbage Collection',
      category: 'action',
      icon: 'trash',
      action: shell.requiresRepository(() => shell.handleRunGc()),
    },
    {
      id: 'gc-aggressive',
      label: 'Run Garbage Collection (Aggressive)',
      category: 'action',
      icon: 'trash',
      action: shell.requiresRepository(() => shell.handleRunGc(true)),
    },
    {
      id: 'fsck',
      label: 'Check Repository Integrity',
      category: 'action',
      icon: 'search',
      action: shell.requiresRepository(() => shell.handleRunFsck()),
    },
    {
      id: 'prune',
      label: 'Prune Unreachable Objects',
      category: 'action',
      icon: 'trash',
      action: shell.requiresRepository(() => shell.handleRunPrune()),
    },
    {
      id: 'repository-health',
      label: 'Repository Health & Maintenance',
      category: 'action',
      icon: 'activity',
      action: shell.requiresRepository(() => { dialogs.open('repositoryHealth'); }),
    },
    {
      id: 'github',
      label: 'GitHub Integration',
      category: 'action',
      icon: 'github',
      // Account connection is repo-independent; only PR/issue/pipeline tabs guard themselves.
      action: () => shell.openIntegrationStandalone('github'),
    },
    {
      id: 'gitlab',
      label: 'GitLab Integration',
      category: 'action',
      icon: 'gitlab',
      action: () => shell.openIntegrationStandalone('gitlab'),
    },
    {
      id: 'bitbucket',
      label: 'Bitbucket Integration',
      category: 'action',
      icon: 'bitbucket',
      action: () => shell.openIntegrationStandalone('bitbucket'),
    },
    {
      id: 'azure-devops',
      label: 'Azure DevOps Integration',
      category: 'action',
      icon: 'azure',
      action: () => shell.openIntegrationStandalone('azure-devops'),
    },
    {
      id: 'oidc',
      label: 'Enterprise SSO (OIDC) Integration',
      category: 'action',
      icon: 'key',
      action: () => shell.openIntegrationStandalone('oidc'),
    },
    {
      id: 'profiles',
      label: 'Profiles & Accounts',
      category: 'action',
      icon: 'user',
      action: () => { dialogs.open('profileManager'); },
    },
    {
      id: 'search',
      label: 'Search commits',
      category: 'action',
      icon: 'search',
      shortcut: `${mod}F`,
      action: () => shell.handleToggleSearch(),
    },
    {
      id: 'search-in-files',
      label: 'Search in files',
      category: 'action',
      icon: 'search',
      action: shell.requiresRepository(() => shell.openSearchDialog('files')),
    },
    {
      id: 'search-in-diff',
      label: 'Search in current diff',
      category: 'action',
      icon: 'search',
      action: shell.requiresRepository(() => shell.openSearchDialog('diff')),
    },
    {
      id: 'search-commit-content',
      label: 'Find commits that changed text',
      category: 'action',
      icon: 'search',
      action: shell.requiresRepository(() => shell.openSearchDialog('commits')),
    },
    // "all" means "everything the Changes list is showing" — the same set the
    // section header button acts on, so the palette, the s/u shortcuts and the
    // button can never disagree. The label stays unqualified because the path
    // filter is a transient state and this table is built once (see
    // app-shell's getPaletteCommands memoisation); gn-file-status reports the
    // narrowed scope in a toast when a filter was in force.
    {
      id: 'stage-all',
      label: 'Stage all changes',
      category: 'action',
      icon: 'commit',
      action: shell.requiresRepository(() => shell.handleStageAll()),
    },
    {
      id: 'unstage-all',
      label: 'Unstage all changes',
      category: 'action',
      icon: 'commit',
      action: shell.requiresRepository(() => shell.handleUnstageAll()),
    },
    {
      id: 'toggle-left-panel',
      label: 'Toggle left panel',
      category: 'navigation',
      shortcut: `${mod}B`,
      action: () => shell.toggleLeftPanel(),
    },
    {
      id: 'toggle-right-panel',
      label: 'Toggle right panel',
      category: 'navigation',
      shortcut: `${mod}J`,
      action: () => uiStore.getState().togglePanel('right'),
    },
    {
      id: 'undo',
      label: 'Undo (open reflog)',
      category: 'action',
      icon: 'refresh',
      shortcut: `${mod}Z`,
      action: shell.requiresRepository(() => { dialogs.open('reflog'); }),
    },
    {
      id: 'undo-last-action',
      label: 'Undo Last Git Action',
      category: 'action',
      icon: 'undo',
      action: shell.requiresRepository(async () => {
        const repoPath = shell.activeRepository!.repository.path;
        if (!shell.claimRefOperation(repoPath)) {
          shell.warnRepositoryBusy();
          return;
        }
        try {
          const git = await import('./services/git.service.ts');
          const result = await git.undoLastAction(repoPath);
          if (result.success && result.data) {
            showToast(`Undid action: ${result.data.description}`, 'success');
            await shell.handleRefresh();
          } else {
            showToast(result.error?.message ?? 'Nothing to undo', 'info');
          }
        } finally {
          shell.releaseRefOperation(repoPath);
        }
      }),
    },
    {
      id: 'redo-last-action',
      label: 'Redo Last Git Action',
      category: 'action',
      icon: 'refresh',
      action: shell.requiresRepository(async () => {
        const repoPath = shell.activeRepository!.repository.path;
        if (!shell.claimRefOperation(repoPath)) {
          shell.warnRepositoryBusy();
          return;
        }
        try {
          const git = await import('./services/git.service.ts');
          const result = await git.redoLastAction(repoPath);
          if (result.success && result.data) {
            showToast(`Redid action: ${result.data.description}`, 'success');
            await shell.handleRefresh();
          } else {
            showToast(result.error?.message ?? 'Nothing to redo', 'info');
          }
        } finally {
          shell.releaseRefOperation(repoPath);
        }
      }),
    },
    {
      id: 'bookmark-repository',
      label: 'Toggle Bookmark for Current Repository',
      category: 'action',
      icon: 'tag',
      action: shell.requiresRepository(async () => {
        const repo = shell.activeRepository!.repository;
        const git = await import('./services/git.service.ts');
        const existingRes = await git.getBookmarks();
        const isBookmarked =
          existingRes.success && existingRes.data?.some(b => b.path === repo.path);
        if (isBookmarked) {
          const removeRes = await git.removeBookmark(repo.path);
          if (removeRes.success) {
            showToast(`Removed bookmark for ${repo.name}`, 'info');
          } else {
            showToast(removeRes.error?.message ?? 'Failed to remove bookmark', 'error');
          }
        } else {
          const result = await git.addBookmark(repo.path, repo.name);
          if (result.success) {
            showToast(`Bookmarked ${repo.name}`, 'success');
          } else {
            showToast(result.error?.message ?? 'Failed to bookmark repository', 'error');
          }
        }
      }),
    },
    {
      id: 'open-bookmarked-repository',
      label: 'Open Bookmarked Repository…',
      category: 'navigation',
      icon: 'folder',
      action: async () => {
        const git = await import('./services/git.service.ts');
        const res = await git.getBookmarks();
        if (!res.success || !res.data || res.data.length === 0) {
          showToast('No bookmarked repositories yet', 'info');
          return;
        }
        const names = res.data.map(b => `${b.name} (${b.path})`).join(', ');
        const chosen = await showPrompt('Open Bookmarked Repository', `Choose bookmark by name or path (${names}):`);
        if (!chosen) return;
        const needle = chosen.trim().toLowerCase();
        const match = res.data.find(
          b => b.name.toLowerCase() === needle || b.path.toLowerCase() === needle
        );
        if (!match) {
          showToast(`Bookmark "${chosen}" not found`, 'error');
          return;
        }
        const openRes = await git.openRepository({ path: match.path });
        if (openRes.success && openRes.data) {
          repositoryStore.getState().addRepository(openRes.data);
          showToast(`Opened ${match.name}`, 'success');
        } else {
          showToast(openRes.error?.message ?? `Failed to open ${match.name}`, 'error');
        }
      },
    },
    {
      id: 'create-custom-action',
      label: 'Create Custom Action…',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(async () => {
        const repoPath = shell.activeRepository!.repository.path;
        const name = await showPrompt('Create Custom Action', 'Action name:');
        if (!name || !name.trim()) return;
        const command = await showPrompt('Create Custom Action', `Shell command for "${name.trim()}":`);
        if (!command || !command.trim()) return;
        const git = await import('./services/git.service.ts');
        const id = name.trim().toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '') || `action-${Date.now()}`;
        const saveRes = await git.saveCustomAction(repoPath, {
          id,
          name: name.trim(),
          command: command.trim(),
          arguments: null,
          workingDirectory: null,
          shortcut: null,
          showInToolbar: false,
          openInTerminal: false,
          confirmBeforeRun: false,
        });
        if (saveRes.success) {
          showToast(`Saved custom action "${name.trim()}"`, 'success');
        } else {
          showToast(saveRes.error?.message ?? 'Failed to save custom action', 'error');
        }
      }),
    },
    {
      id: 'delete-custom-action',
      label: 'Delete Custom Action…',
      category: 'action',
      icon: 'trash',
      action: shell.requiresRepository(async () => {
        const repoPath = shell.activeRepository!.repository.path;
        const git = await import('./services/git.service.ts');
        const actionsRes = await git.getCustomActions(repoPath);
        if (!actionsRes.success || !actionsRes.data || actionsRes.data.length === 0) {
          showToast('No custom actions configured for this repository', 'info');
          return;
        }
        const names = actionsRes.data.map(a => a.name).join(', ');
        const chosen = await showPrompt('Delete Custom Action', `Action to delete (${names}):`);
        if (!chosen) return;
        const match = actionsRes.data.find(
          a => a.name.toLowerCase() === chosen.trim().toLowerCase() || a.id === chosen.trim()
        );
        if (!match) {
          showToast(`Custom action "${chosen}" not found`, 'error');
          return;
        }
        const delRes = await git.deleteCustomAction(repoPath, match.id);
        if (delRes.success) {
          showToast(`Deleted custom action "${match.name}"`, 'info');
        } else {
          showToast(delRes.error?.message ?? 'Failed to delete custom action', 'error');
        }
      }),
    },
    {
      id: 'run-custom-action',
      label: 'Run Custom Action…',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(async () => {
        const repoPath = shell.activeRepository!.repository.path;
        const git = await import('./services/git.service.ts');
        const actionsRes = await git.getCustomActions(repoPath);
        if (!actionsRes.success || !actionsRes.data || actionsRes.data.length === 0) {
          showToast('No custom actions configured for this repository', 'info');
          return;
        }
        const names = actionsRes.data.map(a => a.name).join(', ');
        const chosen = await showPrompt('Run Custom Action', `Available actions (${names}):`);
        if (!chosen) return;
        const match = actionsRes.data.find(
          a => a.name.toLowerCase() === chosen.trim().toLowerCase() || a.id === chosen.trim()
        );
        if (!match) {
          showToast(`Custom action "${chosen}" not found`, 'error');
          return;
        }
        if (match.confirmBeforeRun) {
          const ok = await showConfirm('Run Custom Action', `Run "${match.name}" (${match.command})?`, 'warning');
          if (!ok) return;
        }
        const runRes = await git.runCustomAction(repoPath, match.id);
        if (runRes.success && runRes.data?.success) {
          showToast(`Completed "${match.name}"`, 'success');
          await shell.handleRefresh();
        } else {
          showToast(runRes.error?.message ?? runRes.data?.stderr ?? `Custom action "${match.name}" failed`, 'error');
        }
      }),
    },
    {
      id: 'agent-sessions',
      label: 'Agent Sessions (running coding agents)',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(() => { dialogs.open('agentSessions'); }),
    },
    {
      id: 'checkpoints',
      label: 'Checkpoints (working tree snapshots)',
      category: 'action',
      icon: 'refresh',
      action: shell.requiresRepository(() => { dialogs.open('checkpoints'); }),
    },
    {
      id: 'timeline',
      label: 'Operation Timeline (undo, reflog, stashes, checkpoints)',
      category: 'action',
      icon: 'refresh',
      action: shell.requiresRepository(() => { dialogs.open('timeline'); }),
    },
    {
      id: 'create-checkpoint',
      label: 'Create checkpoint',
      category: 'action',
      icon: 'refresh',
      action: shell.requiresRepository(() => {
        const repoPath = shell.activeRepository!.repository.path;
        void createCheckpoint(repoPath).then((result) => {
          if (result.success && result.data) {
            showToast(`Checkpoint "${result.data.label}" created`, 'success');
          } else {
            showToast(
              `Failed to create checkpoint: ${result.error?.message ?? 'Unknown error'}`,
              'error',
            );
          }
        });
      }),
    },
    {
      id: 'describe',
      label: 'Describe commit (git describe)',
      category: 'action',
      icon: 'tag',
      action: shell.requiresRepository(() => { shell.describeDialog?.open(); }),
    },
    {
      id: 'compare-branches',
      label: 'Compare branches',
      category: 'action',
      icon: 'branch',
      action: shell.requiresRepository(() => { shell.compareBranchesDialog?.open(); }),
    },
    {
      id: 'launchpad',
      label: 'Launchpad (reviews and failing checks)',
      category: 'action',
      icon: 'activity',
      action: () => shell.openLaunchpad(),
    },
    {
      id: 'workspaces',
      label: 'Manage workspaces',
      category: 'action',
      icon: 'folder',
      action: () => { dialogs.open('workspaceManager'); },
    },
    {
      id: 'hooks',
      label: 'Manage git hooks',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(() => { dialogs.open('hooks'); }),
    },
    {
      id: 'gitignore',
      label: 'Edit .gitignore & .gitattributes',
      category: 'action',
      icon: 'file',
      action: shell.requiresRepository(() => { dialogs.open('gitignore'); }),
    },
    // The palette acts on the ACTIVE repository; the same three actions are
    // on the repository tab context menu for any open tab. Failures (no
    // terminal emulator, a path that has gone away, an editor that cannot be
    // spawned) are toasted by the shared service with the backend message.
    {
      id: 'open-in-terminal',
      label: 'Open in Terminal',
      category: 'action',
      icon: 'terminal',
      action: shell.requiresRepository(() => {
        void openRepositoryInTerminal(shell.activeRepository!.repository.path);
      }),
    },
    {
      id: 'reveal-in-file-manager',
      label: 'Reveal in File Manager',
      category: 'action',
      icon: 'folder',
      action: shell.requiresRepository(() => {
        void openRepositoryInFileManager(shell.activeRepository!.repository.path);
      }),
    },
    {
      id: 'open-in-editor',
      label: 'Open in Editor',
      category: 'action',
      icon: 'file',
      action: shell.requiresRepository(() => {
        void openRepositoryInEditor(shell.activeRepository!.repository.path);
      }),
    },
  ];

  return commands;
}
