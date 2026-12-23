import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { act, renderHook } from "@testing-library/react";
import { afterAll, describe, expect, it, vi } from "vitest";
import { ACCENT_NAMES, ACCENTS, ratio } from "@jarida/ink";
import { CHRISTMAS_BG } from "./christmas";
import { SHIPPED_BG, useTheme } from "./themeStore";

const css = readFileSync(
  resolve(dirname(fileURLToPath(import.meta.url)), "../../styles/design-tokens.css"),
  "utf8",
);

function stylesheetToken(selector: string, name: string): string {
  const start = css.indexOf(selector);
  const block = css.slice(start, css.indexOf("\n}", start));
  const match = block.match(new RegExp(`^\\s*${name}\\s*:\\s*([^;]+);`, "m"));
  if (start < 0 || !match) throw new Error(`${name} is missing from ${selector} in design-tokens.css`);
  return match[1].trim();
}

const SCHEMES = {
  light: { selector: ":root {", choice: "Light" },
  dark: { selector: ':root[data-theme="dark"] {', choice: "Dark" },
} as const;

const GROUND_TOKENS = ["--color-bg", "--color-surface", "--color-content", "--color-sidebar"];

const root = document.documentElement;
const { setTheme, setAccent, setChristmas, setSnowfall } = renderHook(() => useTheme()).result.current;
const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
afterAll(() => warn.mockRestore());

/** Inline beats the stylesheet, so a ground is ink's value where themeStore wrote one. */
function shippedGround(selector: string, name: string): string {
  return root.style.getPropertyValue(name) || stylesheetToken(selector, name);
}

describe("themeStore's ink edge", () => {
  for (const [scheme, { selector, choice }] of Object.entries(SCHEMES)) {
    for (const accent of ACCENT_NAMES) {
      it(`clears 3:1 on every ${scheme} ground with ${accent}`, () => {
        act(() => setTheme(choice));
        warn.mockClear();
        act(() => setAccent(accent));

        const edge = root.style.getPropertyValue("--border-ink");
        for (const name of GROUND_TOKENS) {
          const ground = shippedGround(selector, name);
          expect(ratio(edge, ground), `${edge} on ${name} ${ground}`).toBeGreaterThanOrEqual(3);
        }
        expect(root.style.getPropertyValue("--shadow-ink")).toContain(edge);
        expect(warn).toHaveBeenCalledTimes(edge === ACCENTS[accent][0] ? 0 : 1);
      });
    }
  }

  it("leaves Purple in light as the accent", () => {
    act(() => setTheme("Light"));
    act(() => setAccent("Purple"));
    expect(root.style.getPropertyValue("--border-ink")).toBe("#7C3AED");
  });

  it("measures the page the stylesheet ships, not ink's", () => {
    for (const [scheme, { selector, choice }] of Object.entries(SCHEMES)) {
      act(() => setTheme(choice));
      expect(root.style.getPropertyValue("--color-bg")).toBe("");
      expect(SHIPPED_BG[scheme as keyof typeof SHIPPED_BG].toLowerCase()).toBe(
        stylesheetToken(selector, "--color-bg").toLowerCase(),
      );
    }
  });
});

describe("Christmas", () => {
  afterAll(() => act(() => { setChristmas(false); setSnowfall(true); setTheme("Light"); setAccent("Purple"); }));

  for (const [scheme, { selector, choice }] of Object.entries(SCHEMES)) {
    it(`keeps text and edges legible on every ${scheme} ground`, () => {
      act(() => { setTheme(choice); setChristmas(true); });
      const token = (name: string) => shippedGround(selector, name);
      const page = CHRISTMAS_BG[scheme as keyof typeof CHRISTMAS_BG];
      expect(token("--color-bg")).toBe(page);
      expect(ratio(token("--color-text"), page)).toBeGreaterThanOrEqual(4.5);
      expect(ratio("#FFFFFF", token("--color-accent")), "white on a berry button").toBeGreaterThanOrEqual(4.5);
      for (const name of GROUND_TOKENS) {
        expect(ratio(token("--border-ink"), token(name)), `edge on ${name}`).toBeGreaterThanOrEqual(3);
      }
    });
  }

  it("gives the household's own accent and page back when it goes off", () => {
    act(() => { setTheme("Light"); setAccent("Teal"); setChristmas(true); });
    expect(root.style.getPropertyValue("--color-accent")).not.toBe(ACCENTS.Teal[0]);
    act(() => setChristmas(false));
    expect(root.style.getPropertyValue("--color-accent")).toBe(ACCENTS.Teal[0]);
    expect(root.style.getPropertyValue("--color-bg")).toBe("");
    expect(root.hasAttribute("data-christmas")).toBe(false);
  });

  it("snows only at Christmas, and not when snowfall is off", () => {
    act(() => { setChristmas(true); setSnowfall(true); });
    expect(root.hasAttribute("data-snowfall")).toBe(true);
    act(() => setSnowfall(false));
    expect(root.hasAttribute("data-snowfall")).toBe(false);
    act(() => { setSnowfall(true); setChristmas(false); });
    expect(root.hasAttribute("data-snowfall")).toBe(false);
  });
});
