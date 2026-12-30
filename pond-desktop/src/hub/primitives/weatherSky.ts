// What the sky is doing and which part of the day it is, for the weather widget's backdrop.

export type DayPhase = "night" | "dawn" | "day" | "dusk";

/** Parses "HH:MM" into minutes-past-midnight. Returns null if malformed. */
function parseClock(t: string): number | null {
  const m = /^(\d{1,2}):(\d{2})$/.exec(t);
  if (!m) return null;
  return Number(m[1]) * 60 + Number(m[2]);
}

/** Day phase from the backend's location-accurate sunrise/sunset vs the device's local clock. */
export function dayPhaseFor(sunrise: string, sunset: string, now = new Date()): DayPhase {
  const sr = parseClock(sunrise);
  const ss = parseClock(sunset);
  if (sr === null || ss === null) return "day";

  const cur = now.getHours() * 60 + now.getMinutes();
  const TWILIGHT_MIN = 45;

  if (Math.abs(cur - sr) <= TWILIGHT_MIN) return "dawn";
  if (Math.abs(cur - ss) <= TWILIGHT_MIN) return "dusk";
  if (cur > sr + TWILIGHT_MIN && cur < ss - TWILIGHT_MIN) return "day";
  return "night";
}

/** What the sky is doing, as opposed to what time it is. */
export type SkyCondition = "clear" | "cloud" | "rain" | "snow" | "storm";

/** Sky from the forecast icon plus prose; anything unrecognised is "cloud", the sky that claims least. */
export function skyConditionFor(icon: string, cond: string): SkyCondition {
  const hay = `${icon} ${cond}`.toLowerCase();
  if (/thunder|storm|lightning/.test(hay)) return "storm";
  if (/snow|sleet|flurr|blizzard/.test(hay)) return "snow";
  if (/rain|drizzle|shower|pour/.test(hay)) return "rain";
  // Cloud before clear: `cloudSun` and "Partly cloudy" must read as cloud.
  if (/cloud|overcast|fog|mist|haze/.test(hay)) return "cloud";
  if (/clear|sunny|\bsun\b/.test(hay)) return "clear";
  return "cloud";
}

/** How hard it is coming down, for how dense and fast the animated rain or snow falls. */
export type Intensity = "light" | "moderate" | "heavy";

export function intensityFor(icon: string, cond: string): Intensity {
  const hay = `${icon} ${cond}`.toLowerCase();
  if (/heavy|violent|torrential|thunder|storm|blizzard/.test(hay)) return "heavy";
  if (/drizzle|light|slight|flurr/.test(hay)) return "light";
  return "moderate";
}

/** A cloud with the sun or moon showing through it, rather than an overcast sky. */
export function isPartlyCloudy(icon: string, cond: string): boolean {
  return /cloudSun|cloudMoon|partly|mainly clear|few clouds/i.test(`${icon} ${cond}`);
}

export function isFoggy(icon: string, cond: string): boolean {
  return /fog|mist|haze/i.test(`${icon} ${cond}`);
}

/** The side of one precipitation tile, in px; a sheet repeats it and slides by exactly this much. */
export const PRECIP_TILE = 160;

export function svgTile(body: string, side: number = PRECIP_TILE): string {
  const svg = `<svg xmlns='http://www.w3.org/2000/svg' width='${side}' height='${side}'>${body}</svg>`;
  return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
}

/**
 * One seamless tile of rain streaks. Each streak is drawn again a tile higher, so one running off
 * the bottom edge reappears at the top and the sheet loops without a seam.
 */
export function rainTile(seed: number, count: number, length: number, alpha: number): string {
  const r = seededRandom(seed);
  let body = "";
  for (let i = 0; i < count; i++) {
    const x = (r() * PRECIP_TILE).toFixed(1);
    const y = r() * PRECIP_TILE;
    const len = length * (0.7 + r() * 0.6);
    const a = (alpha * (0.6 + r() * 0.4)).toFixed(2);
    for (const dy of [0, -PRECIP_TILE]) {
      body += `<line x1='${x}' y1='${(y + dy).toFixed(1)}' x2='${x}' y2='${(y + dy + len).toFixed(1)}' stroke='rgba(225,238,255,${a})' stroke-width='1.4' stroke-linecap='round'/>`;
    }
  }
  return svgTile(body);
}

/** One seamless tile of snowflakes, drawn again across each edge they overlap. `rgb` is "r,g,b". */
export function snowTile(seed: number, count: number, size: number, side: number = PRECIP_TILE, rgb = "255,255,255"): string {
  const r = seededRandom(seed);
  let body = "";
  for (let i = 0; i < count; i++) {
    const x = r() * side;
    const y = r() * side;
    const rad = size * (0.6 + r() * 0.6);
    const a = (0.55 + r() * 0.4).toFixed(2);
    for (const dx of [-side, 0, side]) {
      for (const dy of [-side, 0, side]) {
        const cx = x + dx;
        const cy = y + dy;
        if (cx < -rad || cx > side + rad || cy < -rad || cy > side + rad) continue;
        body += `<circle cx='${cx.toFixed(1)}' cy='${cy.toFixed(1)}' r='${rad.toFixed(1)}' fill='rgba(${rgb},${a})'/>`;
      }
    }
  }
  return svgTile(body, side);
}

/** Mulberry32: the same seed gives the same sequence, so a re-mounted sky does not reshuffle. */
export function seededRandom(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
