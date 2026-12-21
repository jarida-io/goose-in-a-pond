// The weather card's moving backdrop: the sky the card reports, drawn behind the scrim that keeps its
// text legible (dashboard-grid.css), so nothing here can cost contrast.
//
// Rain and snow are tiled sheets, not one element per drop: each sheet is a single composited layer
// sliding by one tile.

import { useMemo, type CSSProperties } from "react";
import {
  PRECIP_TILE,
  rainTile,
  snowTile,
  type DayPhase,
  type Intensity,
  type SkyCondition,
} from "./weatherSky";
import "./weatherScene.css";

interface WeatherSceneProps {
  sky: SkyCondition;
  phase: DayPhase;
  intensity: Intensity;
  partly: boolean;
  foggy: boolean;
  /** The small square card gets fewer streaks: the same sky, not a denser one. */
  compact: boolean;
}

interface Sheet {
  depth: "far" | "near";
  style: CSSProperties;
}

/** Streaks per tile and seconds to fall one tile, far sheet then near sheet. */
const RAIN: Record<Intensity, { count: [number, number]; secs: [number, number]; len: [number, number] }> = {
  light:    { count: [5, 3],  secs: [1.1, 0.8],   len: [6, 9] },
  moderate: { count: [9, 6],  secs: [0.55, 0.38], len: [9, 14] },
  heavy:    { count: [14, 9], secs: [0.42, 0.28], len: [11, 18] },
};

const SNOW: Record<Intensity, { count: [number, number]; secs: [number, number] }> = {
  light:    { count: [4, 2],  secs: [9, 6] },
  moderate: { count: [7, 4],  secs: [8, 5] },
  heavy:    { count: [11, 7], secs: [6, 4] },
};

function sheetStyle(image: string, secs: number): CSSProperties {
  return {
    backgroundImage: image,
    backgroundSize: `${PRECIP_TILE}px ${PRECIP_TILE}px`,
    animationDuration: `${secs}s`,
  };
}

export function WeatherScene({ sky, phase, intensity, partly, foggy, compact }: WeatherSceneProps) {
  const night = phase === "night";
  const wet = sky === "rain" || sky === "storm";

  const sheets = useMemo<Sheet[]>(() => {
    const thin = (n: number) => Math.max(1, Math.round(compact ? n / 2 : n));
    if (wet) {
      const r = RAIN[sky === "storm" ? "heavy" : intensity];
      return [
        { depth: "far", style: sheetStyle(rainTile(3, thin(r.count[0]), r.len[0], 0.45), r.secs[0]) },
        { depth: "near", style: sheetStyle(rainTile(5, thin(r.count[1]), r.len[1], 0.8), r.secs[1]) },
      ];
    }
    if (sky === "snow") {
      const s = SNOW[intensity];
      return [
        { depth: "far", style: sheetStyle(snowTile(11, thin(s.count[0]), 1.4), s.secs[0]) },
        { depth: "near", style: sheetStyle(snowTile(13, thin(s.count[1]), 2.4), s.secs[1]) },
      ];
    }
    return [];
  }, [wet, sky, intensity, compact]);

  const showSun = !night && (sky === "clear" || partly);
  const showMoon = night && (sky === "clear" || partly);
  const clouds = sky !== "clear" || partly;

  return (
    <div className="wxs" data-sky={sky} data-phase={phase} aria-hidden="true">
      {showSun && (
        <>
          <span className="wxs__rays" />
          <span className="wxs__sun" />
        </>
      )}
      {showMoon && <span className="wxs__moon" />}

      {clouds && (
        <div className="wxs__clouds" data-partly={partly || undefined}>
          <span className="wxs__cloud wxs__cloud--1" />
          <span className="wxs__cloud wxs__cloud--2" />
          <span className="wxs__cloud wxs__cloud--3" />
          {!partly && <span className="wxs__cloud wxs__cloud--4" />}
        </div>
      )}

      {foggy && (
        <>
          <span className="wxs__fog wxs__fog--1" />
          <span className="wxs__fog wxs__fog--2" />
        </>
      )}

      {sheets.length > 0 && (
        <div className={`wxs__precip wxs__precip--${wet ? "rain" : "snow"}`}>
          {sheets.map((s) => (
            <span key={s.depth} className={`wxs__sheet wxs__sheet--${s.depth}`} style={s.style} />
          ))}
        </div>
      )}

      {sky === "storm" && <span className="wxs__flash" />}
    </div>
  );
}
