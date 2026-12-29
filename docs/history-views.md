# Four views of one Git history

Choose a view in the history toolbar, **View → History view**, or the command
palette. Narrow panes show the active name in a menu. Press **1–4** for the
views below, **N/P** to cycle, **,/.** for Back/Forward, or **0** to clear this
worktree's saved choice and return to Classic. Bindings can be changed in
Settings. The target selector changes the layout and trace, not the checkout.

| View | Use it to | Screenshot |
| --- | --- | --- |
| **1 Classic** | Read rows, use columns and the minimap, or export the graph. This is the first-visit default. | [Classic](screenshots/history-classic.png) |
| **2 River** | Follow work from left to right in topological order, not elapsed time. Overview and Work fold simple runs of up to 100 and 6 commits respectively. Pick a count or use **Reveal commit** to expand without selecting the entire run. | [River](screenshots/history-river.png) |
| **3 Atlas** | Explore inferred **Features** or switch to **Folders**. Pick a card to browse commits, or a sample to select it. Use **Why here?** to inspect the evidence. Turn on **Ancestry** for actual parent links. | [Atlas](screenshots/history-atlas.png) |
| **4 Metro** | Choose a line to list its stops, then **Trace to target**. Diamonds indicate merges; dashed connections are incoming parents. A crossing is not a station. | [Metro](screenshots/history-metro.png) |

For example, find `75d2b6c` in Atlas, highlight `src-tauri/.cargo/audit.toml`
and trace to `34d0eb1` via `baee6cb`. Switch to River to see the merge in
context and Classic to inspect the same object. The screenshots use this
22-commit slice of Gitnado with local history replayed through the browser
test harness, not production layout coordinates.

On a map, drag or scroll to pan; Ctrl/Cmd+wheel zooms around the pointer.
Use **Alt+arrows** to pan, **+/-** to zoom, **Up/Down** to traverse commits,
and **Left/Right** to follow a line in River or Metro. Enter or Space opens
a group or selects a station. Shift+F10 opens the commit menu. The **Line**
or **Region** and **Commits** selectors provide text navigation; **Commit and
links** exposes the full OID, parents in Git order, children and refs. **Fit**
frames the layout; **Reset** resets the current map, not the repository.
When individual stops would overlap at Fit, River and Metro show commit
counts for ranges instead. Click a range to zoom in.

## What the maps mean

**Atlas → Features** groups changes across folders, locally. It ranks repeated
words and two-word phrases from commit subjects and refs. Matching path terms
add weight; a single word must also occur in a changed path. It drops common
Git boilerplate and widespread project prefixes. Up to eleven distinct topics
are shown. A subject match takes priority over a path match. A file associated
with the same topic in at least two small changes can also connect an otherwise
unlabelled commit. This uses up to twelve non-generated paths per commit;
changes touching more than eight sampled paths don't propagate a topic.

These are hints, not PR assignments. Each commit counts once. **Unclassified**
includes weak, conflicting or missing evidence and topics outside the strongest
eleven. Names and membership may change as more history is loaded. **Why here?**
shows the matching subject, ref or file and links to secondary topics.
Select a card heading for the file breakdown and a paged list of its commits.
Choose a path to highlight it across groups without filtering history. The
list's **+** zooms to individual commits, even in a large group.

**Atlas → Folders** counts distinct changed paths under each top-level directory (`./`
for root files). A path normally contributes one vote. Generated, vendor,
build, lock and minified paths contribute 0.01; each region is capped at
eight votes. Ties use directory name order. Only the winner counts the
commit; **Why here?** lists secondary regions. Dense districts show a count
until markers can be picked separately. Proximity is not ancestry.

Summaries compare trees to parent one, or the empty tree for true roots.
Renames contribute both names without following them; binary files contribute
paths, not line counts. Atlas reads at most 128 paths per commit in batches
of 100. Truncated lists are marked and can miss matches. Unavailable evidence
stays unclassified. Cancel stops further batches; Resume continues indexing.
This uses local objects, not a fetch or an AI provider.

Metro walks back from the target in Git parent order, exploring the
first-parent side first. **Via** changes the displayed route, not the earliest
known integration. **All stops** includes ordinary commits between merge hops.
**Same patch** requests stable patch IDs only for loaded, visible single-parent
commits. An ellipsis beside a stop marks a parent outside the map. **Commit
and links** distinguishes filtered, missing and shallow parents. A route can
be proven even when earlier history is missing; in that case the trace shows
**History incomplete** instead of claiming a first integration.
Binary, unavailable or oversized comparisons (over 32 files or 1 MiB
of combined blob data) may not have a patch ID. A matching ID is evidence of
similar content, never an ancestry edge.

## Declared stacks

A stack declared with **Stack on...** keeps one lane and one color in Classic,
from its top commit to the point where it leaves its base. A line marks the tip
of each branch, dashed where the branch needs a restack. The lane is never
shared while the stack runs through it. Checking out another branch of the same
stack does not move it: lane 0 then follows the stack's base instead of HEAD.

Only the lane is chosen this way. Rows, commits and parent links are the ones
Git reports. When a branch of the stack does not descend from the commits drawn
below it (siblings, or a parent that was amended), its line bends around them.
A branch claims the commits on its first-parent line that its parent does not
already have, so merged-in branches keep lanes of their own.

The stack bar above every view lists one stack from bottom to top: the selected
commit's, else the checked-out one, else the first. Pick a branch to select its
tip; the branch list marks the same branch. **Down** and **Up** check out the
neighbor, like the palette's stack commands. A branch whose declared parent is
gone keeps its ordinary lane and gets a dashed tip marker. Branches without
unique commits also retain their tip markers. If the stacks can't be read,
the graph draws without them and the branch list reports the error.

### Merging the bottom review

**Merge Bottom** requires a unique review from the tracked branch in the
same repository. If several reviews share the source branch, resolve the
ambiguity on the provider first. Synchronize your local tip with the review
before merging. Gitnado shows both commit IDs and checks them again before
sending the merge. The provider still enforces branch protection.

Only the dependent reviews in the preview can be updated. If a dependent
changes or is replaced, review the new plan with **Sync PRs**. After a
successful merge, **Retry Update** can retry failed updates without merging
another review.

## Loaded history

`gn-graph-canvas` hosts the loaded history. A presentation switch does not
reload history, write to Git or emit `graph-commits-changed`. Only the active
renderer is mounted. Map layouts use a worker from 1,000 commits, with one
cached scene per mode for the current visible revision up to 10,000 commits.
Above that only the current scene is retained. Per-worktree visits
are capped at 50; only the versioned view preference survives closing the tab.

- `HistoryIndex` indexes the loaded `Commit` objects by full OID. Classic's
  `GraphCommit` array is a drawing projection, not the source for details,
  ref lookup or selection. A short ID, subject, patch or row is not an identity.
- A repository change clears the index. A cached page or successful reload
  replaces it; pagination appends to it. The host uses `loadVersion` to reject
  superseded requests and publishes commits, refs and search hits together.
  `graph-commits-changed` subscribers read the settled page via `getLoadedCommits()`
  and `getTagTips()`.
- `revision` is local to the index and changes on replace or append. Do not
  retain a map reference as a snapshot. Layout results also depend on the
  worktree, filters, target and presentation options, which can change without
  a new page.
- `visibleOids()` walks from visible branch tips, HEAD and tags. A `null`
  result means unrestricted history; an empty set means nothing is visible.
  Search hits highlight commits without adding edges or changing reachability.

## Navigation and selection

`selectCommit(oid)` reveals a visible commit. On failure, `hasLoadedCommit(oid)`
distinguishes an object hidden by branch visibility from one absent from the
loaded page. Absence alone does not prove a rewrite or a shallow boundary.

For a shallow clone, **Deepen** fetches an additional number of commits and
**Fetch full history** requests the remaining history. Both use the current
branch's fetch remote (otherwise the sole remote or `origin`), its configured
account, and the network timeout. When a remote has several URLs, confirmation
and account selection use Git's first effective fetch URL. Changing the remote
after confirmation cannot redirect a running fetch. The selected remote's
tracking refspecs, pruning settings, tag options, proxy, upload-pack command and
partial-clone filter still apply. Fetching full history in a blobless clone
does not download every historical file version.

Cancel from the progress row. If Git leaves `shallow.lock` behind, wait for
all Git processes in every linked worktree to finish. Only after confirming
the lock is stale, move that lock file aside and retry. Keep `shallow` intact.

The host emits `commit-selected` with the primary `commit` (or `null`), the
ordered `commits` array and the primary commit's `refs`. `resolveSelection()`
looks these up without sorting by layout order or substituting another primary.
The host owns row navigation and the shift-click anchor. A presentation
change must preserve the primary, selected OIDs, anchor, comparison order,
search and details state. Camera, zoom and expanded groups belong to each view.

## Ancestry

`parentIds` retains Git's parent order. `childrenOf()` reverses only those
edges, including links to parents just beyond the loaded page. `ancestry()`
includes its tips and reports missing OIDs separately. `mergeAncestry()` takes
the union of non-first-parent ancestry and partitions it against first-parent
ancestry. Each incoming commit counts once; the merge itself is not counted.
If either walk encountered missing OIDs, the partition is provisional. It is
not a tree diff, a patch comparison or evidence that a branch still exists.

In **Details → Files Changed**, **Compare against** lists a merge's parents in
Git order, starting with parent one. Choosing another parent updates the file
list and any open patch for that merge, including image comparisons. Switching
history views retains the choice. The comparison uses the full parent OID,
even if the parent is outside the loaded page. Missing parent objects are
reported as unavailable, never treated as an empty tree.

The synthetic fixture in `src/graph/__tests__/history-fixture.ts` reproduces
the 22-node topology of `a38c477..34d0eb1` plus the base without requiring
those objects in CI. It deliberately uses colliding short IDs and skewed
timestamps. The nested merge brings in one commit and the outer merge six.

Run `cargo test --lib gitnado_history_oracle -- --ignored` from `src-tauri`
in a checkout containing the example. It checks the three distinct patch
copies and the outer merge's 26 versus 141 paths against parents one and two.
The other fixtures do not require this repository history. Future CI indicators
([#626](https://github.com/hegsie/gitnado/issues/626)) should join by full OID,
not by a line, group or row.

## Performance and evaluation limits

Initial Playwright pilot (before feature inference and the map redesign):
Apple M3 Max, 48 GiB, macOS 27.3, headless Chromium,
1650 × 900 window, development build. The history was already loaded. These
are renderer measurements with mocked IPC, not native Git or startup timings.
The first cycle opened River, Atlas, Metro and then remounted Classic. Usable
means the layout and indexing settled and a frame was drawn. Cold timings
are in River / Atlas / Metro / Classic order. Warm p95 pools 80 transitions
at 10k and 12 at each other size.

| Loaded / in scope | Cold first frame (ms) | Cold usable (ms) | Warm first frame p95 (ms) | Warm usable p95 (ms) |
| --- | --- | --- | ---: | ---: |
| 1,000 linear | 12 / 16 / 17 / 17 | 79 / 50 / 66 / 32 | 19 | 34 |
| 10,000 linear | 10 / 16 / 38 / 18 | 89 / 100 / 123 / 33 | 22 | 56 |
| 100,000 linear | 33 / 105 / 46 / 17 | 299 / 716 / 396 / 33 | 374 | 396 |
| 1,000 with 64-way fan-out | 7 / 19 / 17 / 17 | 69 / 66 / 67 / 33 | 18 | 34 |

The slowest of 15 pan/scroll samples per view was 18 ms at each size.
Post-GC JavaScript heap for the whole page (not process RSS) was 10.5, 27.3,
192.4 and 10.8 MiB respectively. Atlas indexed 100 commits per batch.

The linear default viewport contained 5 River targets, 1 dense Atlas region,
26 Metro targets and 38 Classic rows; fan-out showed 22 / 1 / 22 / 38.
At 100k, both cold Atlas (105 ms) and warm switching at p95 (374 ms)
exceeded the 100 ms first-frame goal. This pilot does not measure worst-case
Fit, ancestry overlay or arbitrary path distributions. There was one history
request per initial load, no additional history requests on mode changes,
and one menu sync per switch. Fifty alternating worktree changes with 200
more switches each revalidated history once per tab change. Listener count
remained 985, no discarded map survived forced GC, and heap grew from 10.5 to
11.2 MiB with the additional tabs and navigation history.

Native menu, trackpad and WebView checks across macOS, Windows and Linux,
physical 200% display scaling, and a counterbalanced participant comparison
with Classic remain release checks. Browser emulation is not evidence of
native behavior or a usability improvement.
