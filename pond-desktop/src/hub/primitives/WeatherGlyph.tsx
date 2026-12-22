// A weather icon whose weather moves: the drops fall, the flakes drift, the bolt flickers. Same
// 24-unit Lucide geometry as HP_PATHS.

import type { CSSProperties } from "react";
import { HP_PATHS } from "./icons";
import "./weatherScene.css";

/** The cloud every precipitation icon in HP_PATHS shares. */
const WET_CLOUD = "M4 14.9A7 7 0 1 1 15.7 8h1.8a4.5 4.5 0 0 1 2.5 8.24";
const STORM_CLOUD = "M6 16.3A7 7 0 1 1 15.7 8h1.8a4.5 4.5 0 0 1 .5 8.97";

interface WeatherGlyphProps {
  /** An HP_PATHS weather key: sun, moon, cloud, rain, drizzle, snow, storm, fog, cloudSun, cloudMoon. */
  iconKey: string;
  size: number;
  sw?: number;
}

const stagger = (i: number, dur: string): CSSProperties =>
  ({ "--wxg-delay": `${(-i * 0.3).toFixed(2)}s`, "--wxg-dur": dur }) as CSSProperties;

function body(iconKey: string) {
  switch (iconKey) {
    case "sun":
      return (
        <>
          <circle cx="12" cy="12" r="4" />
          <path
            className="wxg__rays"
            d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4"
          />
        </>
      );
    case "moon":
      return <path className="wxg__moon" d={HP_PATHS.moon} />;
    case "rain":
      return (
        <>
          <path d={WET_CLOUD} />
          {["M8 18l-1 3", "M12 18l-1 3", "M16 18l-1 3"].map((d, i) => (
            <path key={d} className="wxg__drop" style={stagger(i, "0.9s")} d={d} />
          ))}
        </>
      );
    case "drizzle":
      return (
        <>
          <path d={WET_CLOUD} />
          {["M8 17v1", "M12 19v1", "M16 17v1", "M10 20v1", "M14 21v1"].map((d, i) => (
            <path key={d} className="wxg__drop" style={stagger(i, "1.4s")} d={d} />
          ))}
        </>
      );
    case "snow":
      return (
        <>
          <path d={WET_CLOUD} />
          {["M8 16h.01", "M12 18h.01", "M16 16h.01", "M10 20h.01", "M14 21h.01"].map((d, i) => (
            <path key={d} className="wxg__flake" style={stagger(i * 1.6, "2.4s")} d={d} />
          ))}
        </>
      );
    case "storm":
      return (
        <>
          <path d={STORM_CLOUD} />
          <path className="wxg__bolt" d="M13 12l-3 5h4l-3 5" />
        </>
      );
    default: {
      const d = HP_PATHS[iconKey as keyof typeof HP_PATHS] ?? HP_PATHS.cloud;
      return (
        <g className="wxg__cloud">
          <path d={d} />
        </g>
      );
    }
  }
}

export function WeatherGlyph({ iconKey, size, sw = 1.7 }: WeatherGlyphProps) {
  return (
    <svg
      className="wxg"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={sw}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {body(iconKey)}
    </svg>
  );
}
