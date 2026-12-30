import { seededRandom, svgTile } from "../hub/primitives/weatherSky";

/** One arm of a six-armed flake, 10 units long, with two pairs of side branches. */
const ARM = "M0 0V-10M0 -4L2.6 -6.4M0 -4L-2.6 -6.4M0 -7L1.8 -8.8M0 -7L-1.8 -8.8";

/** A seamless tile of six-armed snowflakes; each keeps clear of the edges, so none needs wrapping. */
export function crystalTile(seed: number, count: number, size: number, side: number, rgb: string): string {
  const r = seededRandom(seed);
  let body = "";
  for (let i = 0; i < count; i++) {
    const radius = size * (0.7 + r() * 0.6);
    const x = radius + r() * (side - 2 * radius);
    const y = radius + r() * (side - 2 * radius);
    const turn = r() * 60;
    const a = (0.6 + r() * 0.35).toFixed(2);
    const arms = [0, 60, 120, 180, 240, 300].map((deg) => `<path d='${ARM}' transform='rotate(${deg})'/>`).join("");
    body += `<g transform='translate(${x.toFixed(1)} ${y.toFixed(1)}) rotate(${turn.toFixed(0)}) scale(${(radius / 10).toFixed(2)})' fill='none' stroke='rgb(${rgb})' stroke-opacity='${a}' stroke-width='1.3' stroke-linecap='round'>${arms}</g>`;
  }
  return svgTile(body, side);
}
