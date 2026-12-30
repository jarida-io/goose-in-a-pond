import { test, expect, type Page } from "@playwright/test";
import { mockAllApiRoutes } from "./helpers/api-mocks";

async function openAppearance(page: Page) {
  await page.addInitScript(() => {
    localStorage.setItem("giap-section", "hub");
    localStorage.setItem("giap-force-hub", "1");
    localStorage.setItem("goosehub_route", "appearance");
  });
  await page.goto("/");
  await expect(page.getByRole("switch", { name: "Christmas theme" })).toBeVisible({ timeout: 15_000 });
}

const accent = (page: Page) =>
  page.evaluate(() => document.documentElement.style.getPropertyValue("--color-accent"));

test.beforeEach(async ({ page }) => {
  await mockAllApiRoutes(page);
});

test("Christmas recolours and snows, snowfall goes off by itself, and both choices last", async ({ page }) => {
  await openAppearance(page);
  const own = await accent(page);
  await expect(page.locator(".snowfall")).toHaveCount(0);
  await expect(page.getByRole("switch", { name: "Snowfall" })).toHaveCount(0);

  await page.getByRole("switch", { name: "Christmas theme" }).click();
  await expect(page.locator(".snowfall")).toHaveCount(2);
  expect(await accent(page)).not.toBe(own);

  await page.getByRole("switch", { name: "Snowfall" }).click();
  await expect(page.locator(".snowfall")).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("switch", { name: "Christmas theme" })).toBeChecked({ timeout: 15_000 });
  await expect(page.locator(".snowfall")).toHaveCount(0);

  await page.getByRole("switch", { name: "Christmas theme" }).click();
  expect(await accent(page)).toBe(own);
});

test("the snow falls, and never takes a click", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("goosehub_christmas", "1"));
  await page.goto("/");
  await expect(page.locator(".dash")).toBeVisible({ timeout: 15_000 });
  const y = () => page.locator(".snowfall--front .snowfall__sheet").first().evaluate((el) => el.getBoundingClientRect().top);
  const before = await y();
  await expect.poll(y).not.toBe(before);
  const hit = await page.evaluate(() => {
    const seen: boolean[] = [];
    for (let x = 20; x < innerWidth; x += 60) for (let v = 20; v < innerHeight; v += 60) seen.push(!!document.elementFromPoint(x, v)?.closest(".snowfall"));
    return seen.some(Boolean);
  });
  expect(hit).toBe(false);
});

test("asked for less motion, the snow hangs still and none crosses the page", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.addInitScript(() => localStorage.setItem("goosehub_christmas", "1"));
  await page.goto("/");
  await expect(page.locator(".dash")).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(".snowfall--front")).toBeHidden();
  await expect(page.locator(".snowfall--behind .snowfall__sheet").first()).toHaveCSS("animation-name", "none");
});
