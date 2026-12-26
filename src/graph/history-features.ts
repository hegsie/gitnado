export interface FeatureEvidence {
  oid: string;
  subject: string;
  paths: string[];
}

export interface FeatureMatch {
  name: string;
  evidence: string;
  direct: boolean;
  related: string[];
}

const noise = new Set(
  `a an the and or in on to of by from with into for as at is not all this that new
  add added fix fixes feat feature change changes update updates remove use make improve
  after before keep restore correct refine reduce refresh drop during through across
  refactor chore build ci docs test tests spec perf style version release merge branch
  pull main master origin remote tracking review reviews findings finding comments address
  resolve code round follow up commit bump deps dev dependabot npm yarn lock patch minor
  src lib app web core api index readme package config generated common shared services
  sec unanimous approve potential adversarial audit copilot claude github git hub page project deploy`.split(
    /\s+/,
  ),
);

function words(text: string): string[] {
  return text
    .replace(/DevOps/gi, 'devops')
    .replace(/(\p{Ll})(\p{Lu})/gu, '$1 $2')
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .map((word) => (word.length < 3 || noise.has(word) || /\d/.test(word) ? '' : word));
}

function phrases(text: string) {
  const tokens = words(text);
  const result = new Set<string>();
  for (const [i, word] of tokens.entries()) {
    if (!word) continue;
    result.add(word);
    const next = tokens[i + 1];
    if (next && next !== word) result.add(`${word} ${next}`);
  }
  return result;
}

/** A topic must recur in history; one bulk edit cannot join unrelated areas. */
export function inferFeatures(rows: FeatureEvidence[]): Map<string, FeatureMatch> {
  const support = new Map<string, number>();
  const corroborated = new Map<string, number>();
  const prevalence = new Map<string, number>();
  const acronyms = new Set<string>();
  function signals({ subject, paths }: FeatureEvidence) {
    const titles = phrases(subject.replace(/^merge pull request #\d+ from [^/]+\//i, ''));
    const files = new Map<string, string>();
    for (const path of paths) {
      for (const term of phrases(path.replace(/\.[^/.]+$/, ''))) files.set(term, path);
    }
    return { titles, files };
  }
  // Don't keep every path's token set alive for the entire loaded history.
  for (const row of rows) {
    for (const word of row.subject.match(/\b[A-Z]{3,6}\b/g) ?? []) acronyms.add(word.toLowerCase());
    const { titles, files } = signals(row);
    for (const term of files.keys()) prevalence.set(term, (prevalence.get(term) ?? 0) + 1);
    for (const term of titles) {
      support.set(term, (support.get(term) ?? 0) + 1);
      if (files.has(term)) corroborated.set(term, (corroborated.get(term) ?? 0) + 1);
    }
  }

  const weights = new Map<string, number>();
  for (const [term, count] of support) {
    const agreement = corroborated.get(term) ?? 0;
    const pair = term.includes(' ');
    if (count < 2 || (!pair && !agreement)) continue;
    // A namespace in most paths but few subjects is usually the repository name.
    if ((prevalence.get(term) ?? 0) > Math.max(count * 2, rows.length * 0.4)) continue;
    weights.set(term, (count + 2 * agreement) * (pair ? 8 : 1));
  }
  const topics: string[] = [];
  for (const term of [...weights.keys()].sort(
    (a, b) => weights.get(b)! - weights.get(a)! || (a < b ? -1 : 1),
  )) {
    // Keep "Database access" and "Database tags" distinct, but don't add a
    // competing catch-all "Database" when either has stronger support.
    if (topics.some((other) => other.split(' ').includes(term) || term.split(' ').includes(other)))
      continue;
    topics.push(term);
    if (topics.length === 11) break;
  }

  const matches = new Map<string, FeatureMatch>();
  const label = (term: string) =>
    term
      .split(' ')
      .map((part) => {
        if (part === 'devops') return 'DevOps';
        if (acronyms.has(part)) return part.toUpperCase();
        return part.replace(/^\p{L}/u, (letter) => letter.toUpperCase());
      })
      .join(' ');
  const associations = new Map<string, Map<string, number>>();
  const unmatched: FeatureEvidence[] = [];
  for (const row of rows) {
    const { oid, subject, paths } = row;
    const { titles, files } = signals(row);
    const direct = topics.filter((term) => titles.has(term));
    const related = topics.filter((term) => files.has(term) && !titles.has(term));
    const [name, ...rest] = [...direct, ...related];
    if (!name) {
      if (paths.length <= 8) unmatched.push(row);
      continue;
    }
    if (!direct.length && (related.length > 1 || paths.length > 8)) continue;
    matches.set(oid, {
      name: label(name),
      direct: direct.length > 0,
      evidence: direct.length ? subject : files.get(name)!,
      related: rest.map(label),
    });
    if (paths.length > 8 || direct.length !== 1) continue;
    for (const path of new Set(paths)) {
      const votes = associations.get(path) ?? new Map<string, number>();
      votes.set(name, (votes.get(name) ?? 0) + 1);
      associations.set(path, votes);
    }
  }
  // Propagate once, only through repeated, unambiguous file associations.
  for (const { oid, paths } of unmatched) {
    const links = new Map<string, string>();
    for (const path of paths) {
      const votes = associations.get(path);
      if (votes?.size !== 1) continue;
      const [[term, count]] = votes;
      if (count >= 2) links.set(term, path);
    }
    if (links.size === 1) {
      const [[term, evidence]] = links;
      matches.set(oid, { name: label(term), evidence, direct: false, related: [] });
    }
  }
  return matches;
}
