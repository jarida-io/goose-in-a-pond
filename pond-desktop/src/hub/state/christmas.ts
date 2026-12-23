// Christmas over a theme Ink has built: berry for the accent, evergreen for the ink edge, frost for
// the ground. Everything else, type and geometry included, stays the household's own.

import { alpha, bestOn, readable, type InkTheme } from "@jarida/ink";

/** Berry: white text on it is 5.9:1 in light and 4.7:1 in dark, where it is lifted off the darker panels. */
const BERRY = {
  light: { base: "#C0262D", pressed: "#9B1C22" },
  dark: { base: "#D6363D", pressed: "#B3262D" },
  tint: "#FBE3E3",
  paper: "#FDF3F2",
} as const;

/** Before `readable()` moves it for the scheme's grounds. */
export const EVERGREEN = { light: "#1F6F43", dark: "#3E9B63" } as const;

/** The page under Christmas, in place of design-tokens.css's `--color-bg`. */
export const CHRISTMAS_BG = { light: "#E8EFF2", dark: "#0F1B18" } as const;

/** `grounds` are the ones a line can land on, page included. */
export function christmasTheme(ink: InkTheme, grounds: readonly string[]): InkTheme {
  const { base, pressed } = BERRY[ink.scheme];
  const line = readable(base, [...grounds], "text");
  return {
    ...ink,
    color: {
      ...ink.color,
      accent: base,
      accentPressed: pressed,
      accentSoft: alpha(base, 0.11),
      accentSofter: alpha(base, 0.06),
      brandTint: ink.scheme === "dark" ? alpha(base, 0.22) : BERRY.tint,
      brandSoft: ink.scheme === "dark" ? ink.color.brandSoft : BERRY.paper,
      accentLine: line,
      focus: line,
      textOnAccent: bestOn(["#171616", "#FFFFFF"], base),
    },
  };
}
