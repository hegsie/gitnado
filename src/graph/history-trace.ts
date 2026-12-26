import type { HistoryIndex } from './history-index.ts';

export interface Route {
  status: 'on-target' | 'integrated' | 'no-path' | 'incomplete' | 'excluded';
  stops: string[];
  integration?: string;
  /** Index into the next stop's actual ordered parents, never a synthetic link. */
  parentNumbers: number[];
  alternatives: string[];
}

/** Walk backwards from the target, visiting the entire first-parent side before incoming work. */
export function traceToTarget(
  history: HistoryIndex,
  visible: ReadonlySet<string>,
  source: string,
  target: string,
  via?: string,
): Route {
  const route: Route = { status: 'incomplete', stops: [], parentNumbers: [], alternatives: [] };
  if (!history.byOid.has(source) || !history.byOid.has(target)) return route;
  const mainline = new Set<string>();
  for (let id = target; id && !mainline.has(id); id = history.byOid.get(id)?.parentIds[0] ?? '') {
    mainline.add(id);
  }
  const next = new Map<string, string>();
  const pending = [{ id: target, child: '' }];
  let incomplete = false;
  while (pending.length) {
    const { id, child } = pending.pop()!;
    if (next.has(id)) continue;
    const commit = history.byOid.get(id);
    if (!commit) {
      incomplete = true;
      continue;
    }
    next.set(id, child);
    if (commit.shallowParentIds?.length) incomplete = true;
    for (let i = commit.parentIds.length - 1; i >= 0; i--) {
      pending.push({ id: commit.parentIds[i], child: id });
    }
  }
  if (!visible.has(source) || !visible.has(target)) route.status = 'excluded';
  else if (!next.has(source)) route.status = incomplete ? 'incomplete' : 'no-path';
  else {
    // A gap before the candidate merge could conceal an earlier integration.
    let integration = source;
    while (!mainline.has(integration)) integration = next.get(integration)!;
    let provisional = false;
    if (incomplete && integration !== source) {
      const base = history.byOid.get(integration)!.parentIds[0];
      const earlier = history.ancestry([base]);
      const sourceHistory = history.ancestry([source]);
      // A boundary already known to be older than the source cannot hide it.
      provisional = [...earlier.missing].some(
        (id) => !sourceHistory.missing.has(id) && !(id !== source && sourceHistory.loaded.has(id)),
      );
    }
    if (!provisional) route.integration = integration;
    route.alternatives = history.childrenOf(source).filter((id) => next.has(id));
    if (via && route.alternatives.includes(via)) next.set(source, via);
    route.status = provisional ? 'incomplete' : mainline.has(source) ? 'on-target' : 'integrated';
    for (let id = source; id; id = next.get(id)!) {
      if (!visible.has(id)) route.status = 'excluded';
      route.stops.push(id);
      const child = next.get(id);
      if (child) route.parentNumbers.push(history.byOid.get(child)!.parentIds.indexOf(id) + 1);
    }
  }
  return route;
}
