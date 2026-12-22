import { render, cleanup } from "@testing-library/react";
import { describe, expect, it, onTestFinished, beforeEach } from "vitest";
import { WeatherScene } from "./WeatherScene";
import { WeatherGlyph } from "./WeatherGlyph";
import { intensityFor, isPartlyCloudy, rainTile, seededRandom, snowTile } from "./weatherSky";

beforeEach(() => onTestFinished(cleanup));

const base = { phase: "day", intensity: "moderate", partly: false, foggy: false, compact: false } as const;

describe("intensityFor", () => {
  it("reads drizzle as light, a thunderstorm as heavy, plain rain as moderate", () => {
    expect(intensityFor("drizzle", "Light drizzle")).toBe("light");
    expect(intensityFor("storm", "Thunderstorm")).toBe("heavy");
    expect(intensityFor("rain", "Rain")).toBe("moderate");
  });
});

describe("isPartlyCloudy", () => {
  it("is true for the sun or moon behind a cloud, not for overcast", () => {
    expect(isPartlyCloudy("cloudSun", "Partly cloudy")).toBe(true);
    expect(isPartlyCloudy("cloud", "Overcast")).toBe(false);
  });
});

describe("seededRandom", () => {
  it("gives the same sequence for the same seed, so the sky never reshuffles", () => {
    const a = seededRandom(7);
    const b = seededRandom(7);
    expect([a(), a(), a()]).toEqual([b(), b(), b()]);
  });
});

describe("precipitation tiles", () => {
  it("draw every streak twice, a tile apart, so the sheet loops without a seam", () => {
    const tile = decodeURIComponent(rainTile(3, 4, 10, 0.5));
    expect(tile.split("<line").length - 1).toBe(8);
  });

  it("draw more streaks for a heavier fall", () => {
    const lines = (n: number) => decodeURIComponent(rainTile(5, n, 12, 0.8)).split("<line").length - 1;
    expect(lines(9)).toBeGreaterThan(lines(3));
  });

  it("are the same for the same seed", () => {
    expect(snowTile(11, 5, 2)).toBe(snowTile(11, 5, 2));
  });
});

describe("WeatherScene", () => {
  it("rains: a near and a far sheet of rain under clouds, no sun", () => {
    const { container } = render(<WeatherScene {...base} sky="rain" />);
    expect(container.querySelectorAll(".wxs__precip--rain .wxs__sheet").length).toBe(2);
    expect(container.querySelector(".wxs__cloud")).not.toBeNull();
    expect(container.querySelector(".wxs__sun")).toBeNull();
  });

  it("places the drops identically on every render", () => {
    const first = render(<WeatherScene {...base} sky="rain" />).container.innerHTML;
    cleanup();
    const second = render(<WeatherScene {...base} sky="rain" />).container.innerHTML;
    expect(second).toBe(first);
  });

  it("storms with lightning and heavy rain", () => {
    const { container } = render(<WeatherScene {...base} sky="storm" />);
    expect(container.querySelector(".wxs__flash")).not.toBeNull();
    expect(container.querySelectorAll(".wxs__precip--rain .wxs__sheet").length).toBe(2);
  });

  it("shows the sun on a clear day and the moon on a clear night, without clouds", () => {
    const day = render(<WeatherScene {...base} sky="clear" />).container;
    expect(day.querySelector(".wxs__sun")).not.toBeNull();
    expect(day.querySelector(".wxs__cloud")).toBeNull();
    cleanup();
    const night = render(<WeatherScene {...base} sky="clear" phase="night" />).container;
    expect(night.querySelector(".wxs__moon")).not.toBeNull();
    expect(night.querySelector(".wxs__sun")).toBeNull();
  });

  it("snows flakes, not rain", () => {
    const { container } = render(<WeatherScene {...base} sky="snow" />);
    expect(container.querySelectorAll(".wxs__precip--snow .wxs__sheet").length).toBe(2);
    expect(container.querySelector(".wxs__precip--rain")).toBeNull();
  });

  it("is hidden from assistive technology: the card's label already says the weather", () => {
    const { container } = render(<WeatherScene {...base} sky="rain" />);
    expect(container.firstElementChild?.getAttribute("aria-hidden")).toBe("true");
  });
});

describe("WeatherGlyph", () => {
  it("draws rain with three falling drops", () => {
    const { container } = render(<WeatherGlyph iconKey="rain" size={44} />);
    expect(container.querySelectorAll(".wxg__drop").length).toBe(3);
  });

  it("falls back to a drifting cloud for an icon it does not animate", () => {
    const { container } = render(<WeatherGlyph iconKey="cloudSun" size={16} />);
    expect(container.querySelector(".wxg__cloud path")).not.toBeNull();
  });
});
