// Where the shell bar's Back goes: the pages visited since Home, kept for the tab so a refresh or
// a visit to the voice screen does not lose them.

import { useEffect, useState } from "react";

const TRAIL_MAX = 20;

/** The trail after moving `from` one page `to` another. Returning to the last page steps back; Home clears it. */
export function nextTrail<T extends string>(trail: T[], from: T, to: T, home: T): T[] {
  if (to === from) return trail;
  if (to === home) return [];
  if (trail.at(-1) === to) return trail.slice(0, -1);
  return [...trail, from].slice(-TRAIL_MAX);
}

function readTrail<T extends string>(key: string): T[] {
  try {
    const stored: unknown = JSON.parse(sessionStorage.getItem(key) ?? "[]");
    return Array.isArray(stored) ? stored.filter((s): s is T => typeof s === "string") : [];
  } catch {
    return [];
  }
}

/** The page Back returns to, or null on Home. */
export function useBackTarget<T extends string>(key: string, current: T, home: T): T | null {
  const [trail, setTrail] = useState<T[]>(() => readTrail<T>(key));
  const [seen, setSeen] = useState(current);
  if (current !== seen) {
    setSeen(current);
    setTrail(nextTrail(trail, seen, current, home));
  }

  useEffect(() => {
    try { sessionStorage.setItem(key, JSON.stringify(trail)); } catch { /* ignore */ }
  }, [key, trail]);

  return current === home ? null : (trail.at(-1) ?? home);
}
