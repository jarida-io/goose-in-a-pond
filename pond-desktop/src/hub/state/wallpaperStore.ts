// The household's wallpaper, kept per device as the theme is. It paints behind both shells under a
// veil of the page colour (wallpaper.css), which the household sets anywhere from none to nearly solid.

import { useSyncExternalStore } from "react";
import earthset from "../../assets/earthset.jpg";

export type WallpaperPreset = "earthset" | "lagoon" | "sunrise" | "savanna" | "night";

export type Wallpaper =
  | { kind: "none" }
  | { kind: "preset"; preset: WallpaperPreset }
  | { kind: "image"; dataUrl: string };

export interface WallpaperState {
  wallpaper: Wallpaper;
  /** How much of the page colour lies over the picture, 0..1. */
  veil: number;
  soften: boolean;
}

/**
 * Earthset is NASA's art002e009285, which NASA asks to be credited for; the rest are gradients, with
 * no file to ship or license.
 */
export const WALLPAPER_PRESETS: Record<WallpaperPreset, { name: string; css: string; credit?: string }> = {
  earthset: { name: "Earthset", css: `url("${earthset}")`, credit: "Photo: NASA, Artemis II crew" },
  lagoon:  { name: "Lagoon",  css: "linear-gradient(160deg, #14b8a6 0%, #0e7490 45%, #312e81 100%)" },
  sunrise: { name: "Sunrise", css: "linear-gradient(160deg, #fdba74 0%, #f472b6 50%, #7c3aed 100%)" },
  savanna: { name: "Savanna", css: "linear-gradient(170deg, #fde68a 0%, #f59e0b 45%, #9a3412 100%)" },
  night:   { name: "Night",   css: "radial-gradient(circle at 20% 15%, #4338ca 0%, #1e1b4b 45%, #020617 100%)" },
};

/** What a device shows until its household chooses, None included. */
export const WALLPAPER_DEFAULT: Wallpaper = { kind: "preset", preset: "earthset" };

/** No veil at all: the picture as it is. */
export const VEIL_MIN = 0;
/**
 * From here up, the page colour over the worst picture (pure black under the light ground, pure
 * white under the dark one) gives text on it 4.5:1. Below it legibility depends on the picture, and
 * Appearance says so.
 */
export const VEIL_READABLE = 0.65;
export const VEIL_MAX = 0.95;
export const VEIL_DEFAULT = 0.75;

/** The longest edge an uploaded picture keeps: sharp on a 1440p screen, small enough to store. */
export const IMAGE_MAX_EDGE = 2560;

const KEY_WALLPAPER = "goosehub_wallpaper";
const KEY_VEIL = "goosehub_wallpaper_veil";
const KEY_SOFTEN = "goosehub_wallpaper_soften";

export function clampVeil(v: number): number {
  if (!Number.isFinite(v)) return VEIL_DEFAULT;
  return Math.min(VEIL_MAX, Math.max(VEIL_MIN, v));
}

/** Reads a stored value back; nothing stored, or anything unrecognised, is the default. */
export function parseWallpaper(raw: string | null): Wallpaper {
  if (raw === "none") return { kind: "none" };
  if (raw?.startsWith("data:image/")) return { kind: "image", dataUrl: raw };
  const preset = raw?.startsWith("preset:") ? raw.slice("preset:".length) : "";
  return Object.hasOwn(WALLPAPER_PRESETS, preset)
    ? { kind: "preset", preset: preset as WallpaperPreset }
    : WALLPAPER_DEFAULT;
}

export function serializeWallpaper(w: Wallpaper): string {
  if (w.kind === "preset") return `preset:${w.preset}`;
  return w.kind === "image" ? w.dataUrl : "none";
}

/** The value of `--wallpaper-image`, or null for none. */
export function wallpaperCss(w: Wallpaper): string | null {
  if (w.kind === "preset") return WALLPAPER_PRESETS[w.preset].css;
  if (w.kind === "image") return `url("${w.dataUrl}")`;
  return null;
}

function read(): WallpaperState {
  try {
    const veil = Number(localStorage.getItem(KEY_VEIL));
    return {
      wallpaper: parseWallpaper(localStorage.getItem(KEY_WALLPAPER)),
      veil: localStorage.getItem(KEY_VEIL) === null ? VEIL_DEFAULT : clampVeil(veil),
      soften: localStorage.getItem(KEY_SOFTEN) === "1",
    };
  } catch {
    return { wallpaper: WALLPAPER_DEFAULT, veil: VEIL_DEFAULT, soften: false };
  }
}

function apply(s: WallpaperState): void {
  const root = document.documentElement;
  const css = wallpaperCss(s.wallpaper);
  if (css === null) {
    delete root.dataset.wallpaper;
    root.style.removeProperty("--wallpaper-image");
  } else {
    root.dataset.wallpaper = s.wallpaper.kind;
    root.style.setProperty("--wallpaper-image", css);
  }
  root.style.setProperty("--wallpaper-veil", String(s.veil));
  root.dataset.wallpaperVeil = s.veil < VEIL_READABLE ? "thin" : "full";
  root.dataset.wallpaperSoften = s.soften ? "on" : "off";
}

let _state = read();
const _listeners = new Set<() => void>();

function commit(next: WallpaperState): void {
  _state = next;
  apply(_state);
  _listeners.forEach((fn) => fn());
}

/** Saves the wallpaper; false when the device has no room left to keep it. */
function setWallpaper(w: Wallpaper): boolean {
  try {
    localStorage.setItem(KEY_WALLPAPER, serializeWallpaper(w));
  } catch {
    return false;
  }
  commit({ ..._state, wallpaper: w });
  return true;
}

function setVeil(v: number): void {
  const veil = clampVeil(v);
  try { localStorage.setItem(KEY_VEIL, String(veil)); } catch { /* ignore */ }
  commit({ ..._state, veil });
}

function setSoften(soften: boolean): void {
  try { localStorage.setItem(KEY_SOFTEN, soften ? "1" : "0"); } catch { /* ignore */ }
  commit({ ..._state, soften });
}

/** Scales a chosen picture down to [`IMAGE_MAX_EDGE`] and re-encodes it as a JPEG data URL. */
export async function imageFileToDataUrl(file: File): Promise<string> {
  if (!file.type.startsWith("image/")) throw new Error("That file is not a picture.");
  const bitmap = await createImageBitmap(file);
  const scale = Math.min(1, IMAGE_MAX_EDGE / Math.max(bitmap.width, bitmap.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(bitmap.width * scale);
  canvas.height = Math.round(bitmap.height * scale);
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("This browser cannot resize the picture.");
  ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  bitmap.close();
  return canvas.toDataURL("image/jpeg", 0.85);
}

apply(_state);

function subscribe(listener: () => void): () => void {
  _listeners.add(listener);
  return () => _listeners.delete(listener);
}

function snapshot(): WallpaperState {
  return _state;
}

export function useWallpaper(): WallpaperState & {
  setWallpaper: (w: Wallpaper) => boolean;
  setVeil: (v: number) => void;
  setSoften: (s: boolean) => void;
} {
  const state = useSyncExternalStore(subscribe, snapshot, snapshot);
  return { ...state, setWallpaper, setVeil, setSoften };
}
