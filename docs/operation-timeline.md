# Operation timeline

**Operation Timeline** (command palette) lists what happened to the open
repository, newest first, and shows what each step changed. It only reads:
HEAD, the index, the working tree and the logs themselves stay as they are, and
nothing is sent anywhere.

| Kind | Where it comes from |
| --- | --- |
| Undo history | HEAD's reflog in this worktree, which Undo and Redo step through |
| Other refs | Reflogs of local and remote-tracking branches, and HEAD of other worktrees |
| Stashes | The stash list |
| Checkpoints | Working tree snapshots, with the agent session they were taken for |

Git records a commit in both HEAD's reflog and the branch's. Such a step is
listed once, under Undo history.

Entries with the same time are listed in the order of the table, and entries of
one log always keep that log's order.

## Diffs

Select an entry to see the files that differ from the state before it: the
previous position of the ref, the commit a stash was made on, or HEAD when a
checkpoint was taken. Untracked files saved in a stash are included.

There is no diff when an entry did not move to another commit, when it is the
first record of a ref, or when Git has already removed one of the commits. The
preview says which.

## Going back to a state

The timeline does not restore anything. Use the undo history (reflog), the stash
list or **Checkpoints** for that.
