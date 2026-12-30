import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { nextTrail, useBackTarget } from "./backTrail";

type Page = "home" | "recipes" | "logs" | "models";

describe("nextTrail", () => {
  it("remembers the page left, and steps back on returning to it", () => {
    const there = nextTrail<Page>(["home"], "recipes", "logs", "home");
    expect(there).toEqual(["home", "recipes"]);
    expect(nextTrail<Page>(there, "logs", "recipes", "home")).toEqual(["home"]);
  });

  it("clears on Home", () => {
    expect(nextTrail<Page>(["home", "recipes"], "logs", "home", "home")).toEqual([]);
  });

  it("stays bounded", () => {
    let trail: string[] = [];
    for (let i = 0; i < 60; i++) trail = nextTrail(trail, `p${i}`, `p${i + 1}`, "home");
    expect(trail).toHaveLength(20);
    expect(trail.at(-1)).toBe("p59");
  });
});

describe("useBackTarget", () => {
  beforeEach(() => sessionStorage.clear());

  const mount = (page: Page) =>
    renderHook(({ current }) => useBackTarget<Page>("trail", current, "home"), { initialProps: { current: page } });

  it("walks back through the pages visited and ends at Home", () => {
    const { result, rerender } = mount("home");
    expect(result.current).toBeNull();
    act(() => rerender({ current: "recipes" }));
    act(() => rerender({ current: "logs" }));
    expect(result.current).toBe("recipes");
    act(() => rerender({ current: "recipes" }));
    expect(result.current).toBe("home");
    act(() => rerender({ current: "home" }));
    expect(result.current).toBeNull();
  });

  it("goes Home from a page opened with no trail", () => {
    expect(mount("models").result.current).toBe("home");
  });

  it("keeps the trail across a remount", () => {
    const first = mount("home");
    act(() => first.rerender({ current: "recipes" }));
    act(() => first.rerender({ current: "logs" }));
    first.unmount();
    expect(mount("logs").result.current).toBe("recipes");
  });
});
