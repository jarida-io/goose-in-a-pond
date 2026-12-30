import type { Locator } from "@playwright/test";

type Rgba = [number, number, number, number];

function channel(c: number): number {
  const s = c / 255;
  return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
}

function luminance([r, g, b]: number[]): number {
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

function parse(css: string): Rgba {
  const [r = 0, g = 0, b = 0, a = 1] = css.match(/[\d.]+/g)?.map(Number) ?? [];
  // color-mix() computes to color(srgb r g b), whose channels run 0..1.
  const scale = css.startsWith("color(srgb") ? 255 : 1;
  return [r * scale, g * scale, b * scale, a];
}

/**
 * WCAG contrast of an element's text over what is really behind it, with translucent
 * backgrounds composited down the ancestors and translucent text over the result. axe reports
 * these as incomplete, not as failures.
 */
export async function contrastOf(el: Locator): Promise<number> {
  const { color, backgrounds } = await el.evaluate((node) => {
    // Mid-fade a colour computes to oklab(), and the resting colour is the one a person reads.
    for (const a of node.getAnimations()) if (a instanceof CSSTransition) a.finish();
    const layers: string[] = [];
    for (let e: Element | null = node; e; e = e.parentElement) {
      layers.push(getComputedStyle(e).backgroundColor);
    }
    return { color: getComputedStyle(node).color, backgrounds: layers };
  });

  let behind: number[] = [255, 255, 255];
  for (const layer of backgrounds.map(parse).reverse()) {
    const alpha = layer[3];
    behind = [0, 1, 2].map((i) => layer[i] * alpha + behind[i] * (1 - alpha));
  }
  // A translucent text colour is seen over what is behind it, so it is measured over it.
  const [tr, tg, tb, ta] = parse(color);
  const text = [tr, tg, tb].map((v, i) => v * ta + behind[i] * (1 - ta));
  const [hi, lo] = [luminance(text), luminance(behind)].sort((a, b) => b - a);
  return (hi + 0.05) / (lo + 0.05);
}

/** WCAG contrast of an element's own fill over what is behind it: the 3:1 a control's boundary needs. */
export async function fillContrastOf(el: Locator): Promise<number> {
  const { fill, backgrounds } = await el.evaluate((node) => {
    const layers: string[] = [];
    for (let e: Element | null = node.parentElement; e; e = e.parentElement) {
      layers.push(getComputedStyle(e).backgroundColor);
    }
    return { fill: getComputedStyle(node).backgroundColor, backgrounds: layers };
  });
  let behind: number[] = [255, 255, 255];
  for (const layer of backgrounds.map(parse).reverse()) {
    const alpha = layer[3];
    behind = [0, 1, 2].map((i) => layer[i] * alpha + behind[i] * (1 - alpha));
  }
  const [hi, lo] = [luminance(parse(fill)), luminance(behind)].sort((a, b) => b - a);
  return (hi + 0.05) / (lo + 0.05);
}
