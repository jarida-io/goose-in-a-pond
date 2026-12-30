import { useMemo, type CSSProperties } from "react";
import { snowTile } from "../hub/primitives/weatherSky";
import { useTheme } from "../hub/state/themeStore";
import { crystalTile } from "./crystalTile";
import "./snowfall.css";

interface Sheet {
  seed: number;
  count: number;
  size: number;
  /** The tile's side in px; each differs, so the sheets never line up into a visible grid. */
  side: number;
  /** Seconds to fall one tile. */
  secs: number;
  tile: (seed: number, count: number, size: number, side: number, rgb: string) => string;
}

const BEHIND: Sheet[] = [
  { seed: 21, count: 14, size: 2.4, side: 420, secs: 26, tile: snowTile },
  { seed: 23, count: 11, size: 7, side: 520, secs: 24, tile: crystalTile },
];
const IN_FRONT: Sheet[] = [{ seed: 29, count: 5, size: 11, side: 700, secs: 20, tile: crystalTile }];

/** White snow is lost on a pale page, so there it is drawn in its own shade. */
const FLAKE = { light: "122,164,196", dark: "255,255,255" } as const;

function Sheets({ sheets, rgb }: { sheets: Sheet[]; rgb: string }) {
  const styles = useMemo(
    () => sheets.map((s) => ({
      backgroundImage: s.tile(s.seed, s.count, s.size, s.side, rgb),
      "--snow-tile": `${s.side}px`,
      "--snow-secs": `${s.secs}s`,
    }) as CSSProperties),
    [sheets, rgb],
  );
  return styles.map((style, i) => <span key={i} className="snowfall__sheet" style={style} />);
}

/** Christmas snow over the whole window: most of it behind the page, a few flakes in front. */
export function Snowfall() {
  const { christmas, snowfall, resolvedTheme } = useTheme();
  if (!christmas || !snowfall) return null;
  const rgb = FLAKE[resolvedTheme];
  return (
    <>
      <div className="snowfall snowfall--behind" aria-hidden="true"><Sheets sheets={BEHIND} rgb={rgb} /></div>
      <div className="snowfall snowfall--front" aria-hidden="true"><Sheets sheets={IN_FRONT} rgb={rgb} /></div>
    </>
  );
}
