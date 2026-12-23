import { useLayoutEffect, useRef, useState } from "react";
import { forecastFit, type ForecastFit } from "./forecastFit";
import { useHomeData } from "../state/hubDataStore";
import { useNow } from "../state/useNow";
import { WeatherGlyph } from "./WeatherGlyph";
import { WeatherScene } from "./WeatherScene";
import { dayPhaseFor, intensityFor, isFoggy, isPartlyCloudy, skyConditionFor } from "./weatherSky";

interface WeatherWidgetProps {
  variant?: "card" | "hero";
}

/**
 * The icon for the sky now, after dark as well: the Pond names the sky only, since it does not
 * know this dashboard's hour, and a clear night showed the sun.
 */
function skyIconKey(iconKey: string, phase: string): string {
  if (phase !== "night") return iconKey;
  if (iconKey === "sun") return "moon";
  if (iconKey === "cloudSun") return "cloudMoon";
  return iconKey;
}

export function WeatherWidget({ variant = "card" }: WeatherWidgetProps) {
  const w = useHomeData().weather;
  // Ticks, so a never-reloaded dashboard still crosses into dusk/night.
  const now = useNow();
  const phase = dayPhaseFor(w.sunrise, w.sunset, now);
  const sky = skyConditionFor(w.icon, w.cond);
  const days = w.forecast.length;

  // The strip shows as many days as the card has room for: a card stretched by its row's tallest
  // neighbour fills the extra height with more of the week instead of empty sky. Null until
  // measured (and in jsdom, which lays nothing out), when every day is rendered.
  const strip = useRef<HTMLDivElement>(null);
  const [fit, setFit] = useState<ForecastFit | null>(null);
  useLayoutEffect(() => {
    const el = strip.current;
    // The small card hides the strip; there is nothing to fit.
    if (el === null || variant !== "hero" || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      // One tile's height is the strip's min-height (hub.css's --wx-day-h): a rendered tile is no
      // measure, since the rows stretch to share out spare height once every day is showing.
      const tileHeight = parseFloat(getComputedStyle(el).minHeight);
      if (!(tileHeight > 0) || el.clientWidth === 0) return;
      const next = forecastFit(days, el.clientWidth, el.clientHeight, tileHeight);
      setFit((prev) =>
        prev?.shown === next.shown && prev.columns === next.columns ? prev : next,
      );
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [variant, days]);
  const shownDays = fit === null ? w.forecast : w.forecast.slice(0, fit.shown);

  return (
    <div
      className={`wx wx--${variant} wx--${phase} wx--sky-${sky}`}
      // In words as well as colour, for anyone who can't see the sky (DESIGN.md §6).
      aria-label={`${w.cond}, ${w.temp} degrees Celsius, ${phase}`}
    >
      <WeatherScene
        sky={sky}
        phase={phase}
        intensity={intensityFor(w.icon, w.cond)}
        partly={isPartlyCloudy(w.icon, w.cond)}
        foggy={isFoggy(w.icon, w.cond)}
        compact={variant === "card"}
      />
      <div className="wx__main">
        <span className="wx__icon">
          {/* Strokes in currentColor: .wx sets color: #fff for the dark sky in both themes. */}
          <WeatherGlyph iconKey={skyIconKey(w.icon, phase) || "cloud"} size={variant === "hero" ? 44 : 34} />
        </span>
        {/* The Pond asks open-meteo for Celsius, and says so. */}
        <div className="wx__temp">{w.temp}<span>°C</span></div>
        <div className="wx__meta">
          <span className="wx__cond">{w.cond}</span>
          <span className="wx__range">H:{w.hi}°C L:{w.lo}°C</span>
        </div>
      </div>
      <div
        ref={strip}
        className="wx__fc"
        style={fit === null ? undefined : { gridTemplateColumns: `repeat(${fit.columns}, minmax(0, 1fr))` }}
      >
        {shownDays.map((f) => (
          <div key={f.d} className="wx__fday">
            <span>{f.d}</span>
            <WeatherGlyph iconKey={f.i} size={16} />
            <strong>{f.t}°C</strong>
          </div>
        ))}
      </div>
    </div>
  );
}
