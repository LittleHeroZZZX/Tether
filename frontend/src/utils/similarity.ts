import type { Project, ReminderListInfo, RemindersProjectMapping } from '../types';

function normalizeRaw(input: string): string {
  return input
    .replace(/^ssh:\s*/i, '')
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .toLowerCase()
    .trim();
}

function tokenize(input: string): string[] {
  const norm = normalizeRaw(input);
  const rawTokens = norm
    .split(/[\s_\-/:·.,()[\]{}]+/)
    .map((s) => s.trim())
    .filter(Boolean);
  // Drop generic noise tokens when more specific tokens exist
  const noise = new Set(['dev', 'repo', 'repos', 'project', 'projects', 'app', 'container', 'ssh']);
  const filtered = rawTokens.filter((tk) => !noise.has(tk));
  return filtered.length > 0 ? filtered : rawTokens;
}

function compactForm(input: string): string {
  return normalizeRaw(input).replace(/[\s_\-/:·.,()[\]{}]+/g, '');
}

function bigrams(str: string): string[] {
  const chars = Array.from(str);
  if (chars.length <= 1) return chars;
  const out: string[] = [];
  for (let i = 0; i < chars.length - 1; i++) {
    out.push(chars[i] + chars[i + 1]);
  }
  return out;
}

function diceCoefficient(a: string, b: string): number {
  if (!a || !b) return 0;
  if (a === b) return 1;
  const ba = bigrams(a);
  const bb = bigrams(b);
  if (ba.length === 0 || bb.length === 0) return 0;
  const counts = new Map<string, number>();
  for (const g of ba) {
    counts.set(g, (counts.get(g) ?? 0) + 1);
  }
  let overlap = 0;
  for (const g of bb) {
    const c = counts.get(g) ?? 0;
    if (c > 0) {
      overlap += 1;
      counts.set(g, c - 1);
    }
  }
  return (2 * overlap) / (ba.length + bb.length);
}

/**
 * Computes bilingual (CJK + Latin + snake_case/kebab-case/camelCase) name similarity in [0, 1].
 */
export function scoreNameSimilarity(a: string, b: string): number {
  const na = normalizeRaw(a);
  const nb = normalizeRaw(b);
  if (!na || !nb) return 0;
  if (na === nb) return 1;

  const ca = compactForm(a);
  const cb = compactForm(b);
  if (ca && ca === cb) return 0.96;

  // Token overlap (F1 + partial prefix/containment)
  const ta = tokenize(a);
  const tb = tokenize(b);
  let tokenScore = 0;
  if (ta.length > 0 && tb.length > 0) {
    let matchedA = 0;
    for (const tokA of ta) {
      let best = 0;
      for (const tokB of tb) {
        if (tokA === tokB) {
          best = 1;
          break;
        }
        if (tokA.length >= 2 && tokB.length >= 2 && (tokA.includes(tokB) || tokB.includes(tokA))) {
          const ratio = Math.min(tokA.length, tokB.length) / Math.max(tokA.length, tokB.length);
          best = Math.max(best, 0.65 + 0.3 * ratio);
        }
      }
      matchedA += best;
    }
    let matchedB = 0;
    for (const tokB of tb) {
      let best = 0;
      for (const tokA of ta) {
        if (tokB === tokA) {
          best = 1;
          break;
        }
        if (tokA.length >= 2 && tokB.length >= 2 && (tokA.includes(tokB) || tokB.includes(tokA))) {
          const ratio = Math.min(tokA.length, tokB.length) / Math.max(tokA.length, tokB.length);
          best = Math.max(best, 0.65 + 0.3 * ratio);
        }
      }
      matchedB += best;
    }
    const p = matchedA / ta.length;
    const r = matchedB / tb.length;
    tokenScore = p + r > 0 ? (2 * p * r) / (p + r) : 0;
  }

  // Substring containment bonus
  let containScore = 0;
  if (ca.length >= 2 && cb.length >= 2 && (ca.includes(cb) || cb.includes(ca))) {
    const ratio = Math.min(ca.length, cb.length) / Math.max(ca.length, cb.length);
    containScore = 0.62 + 0.28 * ratio;
  }

  // Character bigram Dice score (handles CJK & typos)
  const dice = diceCoefficient(ca, cb);

  return Math.min(0.95, Math.max(tokenScore, containScore, dice * 0.92));
}

export interface ReminderListSuggestion {
  list: ReminderListInfo;
  score: number;
}

export function findBestReminderListMatch(
  projectName: string,
  lists: ReminderListInfo[],
  threshold = 0.35,
  excludedListIds?: Set<string>
): ReminderListSuggestion | null {
  let best: ReminderListSuggestion | null = null;
  for (const list of lists) {
    if (excludedListIds?.has(list.id)) continue;
    const score = scoreNameSimilarity(projectName, list.title);
    if (score >= threshold && (!best || score > best.score)) {
      best = { list, score };
    }
  }
  return best;
}

export function sortReminderListsBySimilarity(
  projectName: string,
  lists: ReminderListInfo[],
  threshold = 0.35,
  occupiedListIds?: Set<string>
): Array<{ list: ReminderListInfo; score: number; isRecommended: boolean; isOccupied: boolean }> {
  const scored = lists.map((list) => ({
    list,
    score: scoreNameSimilarity(projectName, list.title),
    isOccupied: Boolean(occupiedListIds?.has(list.id)),
  }));
  scored.sort((x, y) => {
    if (x.isOccupied !== y.isOccupied) return x.isOccupied ? 1 : -1;
    const diff = y.score - x.score;
    if (Math.abs(diff) > 0.05) return diff;
    return x.list.title.localeCompare(y.list.title);
  });
  const firstAvailable = scored.find((e) => !e.isOccupied);
  const topScore = firstAvailable?.score ?? 0;
  return scored.map((entry) => ({
    ...entry,
    isRecommended:
      !entry.isOccupied &&
      firstAvailable?.list.id === entry.list.id &&
      topScore >= threshold,
  }));
}

/**
 * Strictly 1:1 greedy matching: each free Reminder list is recommended to at most ONE unlinked project
 * (highest similarity score wins).
 */
export function computeOneToOneRecommendations(
  projects: Project[],
  lists: ReminderListInfo[],
  existingMappings: RemindersProjectMapping[],
  threshold = 0.35
): Map<string, ReminderListSuggestion> {
  const mappedProjectIds = new Set(existingMappings.map((m) => m.project_id));
  const usedListIds = new Set(existingMappings.map((m) => m.reminder_list_id));

  const candidates: Array<{ projectId: string; list: ReminderListInfo; score: number }> = [];
  for (const p of projects) {
    if (mappedProjectIds.has(p.id)) continue;
    for (const l of lists) {
      if (usedListIds.has(l.id)) continue;
      const score = scoreNameSimilarity(p.name, l.title);
      if (score >= threshold) {
        candidates.push({ projectId: p.id, list: l, score });
      }
    }
  }
  candidates.sort((a, b) => b.score - a.score);

  const assigned = new Map<string, ReminderListSuggestion>();
  const claimedProjects = new Set<string>();
  const claimedLists = new Set<string>(usedListIds);

  for (const cand of candidates) {
    if (claimedProjects.has(cand.projectId) || claimedLists.has(cand.list.id)) continue;
    claimedProjects.add(cand.projectId);
    claimedLists.add(cand.list.id);
    assigned.set(cand.projectId, { list: cand.list, score: cand.score });
  }
  return assigned;
}
