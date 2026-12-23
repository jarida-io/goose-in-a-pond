/**
 * Theme, accent and density, persisted and written inline on <html> before first paint: the app's
 * only writer of design tokens (`InkProvider` runs in `context` mode). Inline beats `:root`, so
 * `design-tokens.css` still governs the tokens Ink doesn't define.
 */
import { useSyncExternalStore } from "react";
import {
  ACCENTS,
  createTheme,
  cssVariables,
  grounds,
  ratio,
  readable,
  type AccentName,
  type InkTheme,
} from "@jarida/ink";
import { CHRISTMAS_BG, christmasTheme, EVERGREEN } from "./christmas";

// ─── Types ────────────────────────────────────────────────────────────────────

export type ThemeChoice = "Light" | "Dark" | "Auto";
export type DensityChoice = "Comfortable" | "Compact";

export type { AccentName };

export interface ThemeState {
  theme: ThemeChoice;
  accent: AccentName;
  density: DensityChoice;
  /** Christmas colours over the chosen theme; `accent` is kept, and returns when this goes off. */
  christmas: boolean;
  /** Whether Christmas snows; means nothing while `christmas` is off. */
  snowfall: boolean;
  /** Auto resolved by time of day. */
  resolvedTheme: "light" | "dark";
  /** Resolved theme for `InkProvider` and JS token reads; built here so DOM and context never disagree. */
  ink: InkTheme;
}

// ─── Accent palettes ──────────────────────────────────────────────────────────

/**
 * `@jarida/ink`'s `[base, pressed, tint, paper]` ramps. Purple's base is #7C3AED, not the mark's
 * #8C4BFF: collapsing the two either dulls the logo or fails text contrast.
 */
export const ACCENT_PALETTES = ACCENTS;

/** design-tokens.css's `--color-bg`, which ships in place of ink's because `applyToDOM` strips ink's. */
export const SHIPPED_BG = { light: "#FAF3E1", dark: "#131119" } as const;

/** Every ground an ink edge lands on, as shipped: ink's panels and the stylesheet's page. */
export function shippedGrounds(ink: InkTheme, bg: string = SHIPPED_BG[ink.scheme]): string[] {
  return grounds({ ...ink.color, bg });
}

// ─── localStorage keys ────────────────────────────────────────────────────────

const KEY_THEME   = "goosehub_theme";
const KEY_ACCENT  = "goosehub_accent";
const KEY_DENSITY = "goosehub_density";
const KEY_CHRISTMAS = "goosehub_christmas";
const KEY_SNOWFALL = "goosehub_snowfall";

// ─── Helpers ──────────────────────────────────────────────────────────────────

function resolveTheme(theme: ThemeChoice): "light" | "dark" {
  if (theme === "Dark") return "dark";
  if (theme === "Light") return "light";
  // Auto: dark between 19:00 and 05:59
  const h = new Date().getHours();
  return h >= 19 || h < 6 ? "dark" : "light";
}

function isThemeChoice(v: unknown): v is ThemeChoice {
  return v === "Light" || v === "Dark" || v === "Auto";
}

function isAccentName(v: unknown): v is AccentName {
  return v === "Purple" || v === "Blue" || v === "Teal" || v === "Coral" || v === "Magenta";
}

function isDensityChoice(v: unknown): v is DensityChoice {
  return v === "Comfortable" || v === "Compact";
}

type Choices = Pick<ThemeState, "theme" | "accent" | "density" | "christmas" | "snowfall">;

function readFromStorage(): Choices {
  try {
    const t = localStorage.getItem(KEY_THEME);
    const a = localStorage.getItem(KEY_ACCENT);
    const d = localStorage.getItem(KEY_DENSITY);
    return {
      theme:   isThemeChoice(t)   ? t : "Light",
      accent:  isAccentName(a)    ? a : "Purple",
      density: isDensityChoice(d) ? d : "Comfortable",
      christmas: localStorage.getItem(KEY_CHRISTMAS) === "1",
      snowfall: localStorage.getItem(KEY_SNOWFALL) !== "0",
    };
  } catch {
    return { theme: "Light", accent: "Purple", density: "Comfortable", christmas: false, snowfall: true };
  }
}

function buildInk({ theme, accent, density, christmas }: Choices): InkTheme {
  const ink = createTheme({
    scheme: resolveTheme(theme),
    accent,
    density: density === "Compact" ? "compact" : "comfortable",
  });
  return christmas ? christmasTheme(ink, shippedGrounds(ink, CHRISTMAS_BG[ink.scheme])) : ink;
}

function applyToDOM(choices: Choices): InkTheme {
  const { accent, density, christmas, snowfall } = choices;
  const ink = buildInk(choices);
  const resolved = ink.scheme;

  const root = document.documentElement;
  root.toggleAttribute("data-christmas", christmas);
  root.toggleAttribute("data-snowfall", christmas && snowfall);
  root.dataset.theme = resolved;
  root.dataset.density = density.toLowerCase();

  // Includes --pp/--pp-600/--pp-100/--pp-50, which existing stylesheets' `var(--pp, …)` rely on.
  for (const [name, value] of Object.entries(cssVariables(ink))) {
    root.style.setProperty(name, value);
  }

  // Ink's own --border-ink/--shadow-ink are a fixed brand purple regardless of accent
  // (see @jarida/ink's InkPalette.ink). Every hard-shadow/ink-edge component in this app
  // reads one of those two, so re-pointing them at the chosen accent here is what makes
  // the whole app's shadows track Appearance → Accent instead of only the elements that
  // read --color-accent directly.
  //
  // Floored at a UI boundary's 3:1 on every ground, not just the page: dark Purple clears the
  // page and fails the panel, and readable() returns the accent untouched when it clears.
  const edgeGrounds = shippedGrounds(ink, christmas ? CHRISTMAS_BG[resolved] : undefined);
  const edgeColor = readable(christmas ? EVERGREEN[resolved] : ink.color.accent, edgeGrounds, "nonText");
  if (!christmas && edgeColor !== ink.color.accent) {
    // A silent accent substitution is a hard debug later.
    const worst = Math.min(...edgeGrounds.map((g) => ratio(ink.color.accent, g)));
    console.warn(
      `[theme] ${accent} only clears ${worst.toFixed(2)}:1 on its ${resolved} grounds; ` +
        `moved --border-ink/--shadow-ink to ${edgeColor} for 3:1.`,
    );
  }
  root.style.setProperty("--border-ink", edgeColor);
  root.style.setProperty("--shadow-ink", `${ink.edge.rest}px ${ink.edge.rest}px 0 ${edgeColor}`);

  // The cssVariables() loop above just set --color-bg inline to the library's own
  // "#FFF9F9"/"#131119", which (inline always beats a stylesheet rule) silently
  // overrode whatever design-tokens.css said -- the reason editing that file's
  // --color-bg had no visible effect. Removing the inline value lets design-tokens.css's
  // own :root / :root[data-theme="dark"] rule win back, the same light/dark switch
  // `root.dataset.theme` above already drives for every other per-theme override there.
  if (christmas) root.style.setProperty("--color-bg", CHRISTMAS_BG[resolved]);
  else root.style.removeProperty("--color-bg");

  return ink;
}

// ─── Store internals ──────────────────────────────────────────────────────────

const initial = readFromStorage();

let _state: ThemeState = {
  ...initial,
  resolvedTheme: resolveTheme(initial.theme),
  ink: buildInk(initial),
};

const _listeners = new Set<() => void>();

function _notify(): void {
  _listeners.forEach((fn) => fn());
}

function _snapshot(): ThemeState {
  return _state;
}

// ─── Public setters ───────────────────────────────────────────────────────────

function setTheme(theme: ThemeChoice): void {
  try { localStorage.setItem(KEY_THEME, theme); } catch { /* ignore */ }
  _state = { ..._state, theme, resolvedTheme: resolveTheme(theme) };
  _state = { ..._state, ink: applyToDOM(_state) };
  _notify();
}

function setAccent(accent: AccentName): void {
  try { localStorage.setItem(KEY_ACCENT, accent); } catch { /* ignore */ }
  _state = { ..._state, accent };
  _state = { ..._state, ink: applyToDOM(_state) };
  _notify();
}

function setDensity(density: DensityChoice): void {
  try { localStorage.setItem(KEY_DENSITY, density); } catch { /* ignore */ }
  _state = { ..._state, density };
  _state = { ..._state, ink: applyToDOM(_state) };
  _notify();
}

function setChristmas(christmas: boolean): void {
  try { localStorage.setItem(KEY_CHRISTMAS, christmas ? "1" : "0"); } catch { /* ignore */ }
  _state = { ..._state, christmas };
  _state = { ..._state, ink: applyToDOM(_state) };
  _notify();
}

function setSnowfall(snowfall: boolean): void {
  try { localStorage.setItem(KEY_SNOWFALL, snowfall ? "1" : "0"); } catch { /* ignore */ }
  _state = { ..._state, snowfall };
  _state = { ..._state, ink: applyToDOM(_state) };
  _notify();
}

// ─── Bootstrap: apply immediately on module load ──────────────────────────────

_state = { ..._state, ink: applyToDOM(_state) };

// ─── useSyncExternalStore subscription ───────────────────────────────────────

function _subscribe(listener: () => void): () => void {
  _listeners.add(listener);
  return () => _listeners.delete(listener);
}

// ─── Hook ─────────────────────────────────────────────────────────────────────

export function useTheme(): ThemeState & {
  setTheme: (t: ThemeChoice) => void;
  setAccent: (a: AccentName) => void;
  setDensity: (d: DensityChoice) => void;
  setChristmas: (on: boolean) => void;
  setSnowfall: (on: boolean) => void;
} {
  const state = useSyncExternalStore(_subscribe, _snapshot, _snapshot);
  return { ...state, setTheme, setAccent, setDensity, setChristmas, setSnowfall };
}
