import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { ratio } from "@jarida/ink";
import { SHIPPED_BG } from "./themeStore";
import {
  clampVeil,
  parseWallpaper,
  serializeWallpaper,
  wallpaperCss,
  VEIL_DEFAULT,
  VEIL_MAX,
  VEIL_MIN,
  VEIL_READABLE,
  WALLPAPER_DEFAULT,
  WALLPAPER_PRESETS,
} from "./wallpaperStore";

describe("wallpaper storage", () => {
  it("round-trips a preset, a picture and the choice of none", () => {
    for (const w of [
      { kind: "preset", preset: "lagoon" } as const,
      { kind: "image", dataUrl: "data:image/jpeg;base64,AAAA" } as const,
      { kind: "none" } as const,
    ]) {
      expect(parseWallpaper(serializeWallpaper(w))).toEqual(w);
    }
  });

  it("reads nothing, an unknown preset or a non-image as the default, Earthset", () => {
    expect(WALLPAPER_DEFAULT).toEqual({ kind: "preset", preset: "earthset" });
    for (const raw of [null, "", "preset:volcano", "preset:toString", "https://example.com/a.jpg"]) {
      expect(parseWallpaper(raw)).toEqual(WALLPAPER_DEFAULT);
    }
  });
});

describe("text on the ground, over the worst picture the veil promises to cover", () => {
  const css = readFileSync(resolve(dirname(fileURLToPath(import.meta.url)), "../../styles/design-tokens.css"), "utf8");
  const channels = (hex: string) => [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
  const mix = (over: string, under: string, share: number) =>
    "#" + channels(over).map((c, i) => Math.round(c * share + channels(under)[i] * (1 - share)).toString(16).padStart(2, "0")).join("");

  it.each([
    ["light", ":root {", "#000000"],
    ["dark", ':root[data-theme="dark"] {', "#FFFFFF"],
  ] as const)("keeps primary and secondary text at 4.5:1 in %s", (scheme, selector, picture) => {
    const text = css.slice(css.indexOf(selector)).match(/--color-text\s*:\s*(#[0-9a-f]{6})/i)![1];
    const ground = mix(SHIPPED_BG[scheme], picture, VEIL_READABLE);
    expect(ratio(text, ground)).toBeGreaterThanOrEqual(4.5);
    expect(ratio(mix(text, SHIPPED_BG[scheme], 0.94), ground)).toBeGreaterThanOrEqual(4.5);
  });
});

describe("wallpaperCss", () => {
  it("is the preset's own background, a url() for a picture, null for none", () => {
    expect(wallpaperCss({ kind: "preset", preset: "night" })).toBe(WALLPAPER_PRESETS.night.css);
    expect(wallpaperCss({ kind: "image", dataUrl: "data:image/png;base64,QQ" })).toBe('url("data:image/png;base64,QQ")');
    expect(wallpaperCss({ kind: "none" })).toBeNull();
  });
});

describe("clampVeil", () => {
  it("allows no veil at all, and bounds anything outside the range", () => {
    expect(clampVeil(0)).toBe(0);
    expect(clampVeil(-1)).toBe(VEIL_MIN);
    expect(clampVeil(1)).toBe(VEIL_MAX);
    expect(clampVeil(0.8)).toBe(0.8);
    expect(clampVeil(Number.NaN)).toBe(VEIL_DEFAULT);
  });
});
