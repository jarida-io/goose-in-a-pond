import { test, expect } from "@playwright/test";
import { mockAllApiRoutes } from "./helpers/api-mocks";
import { navigateTo } from "./helpers/nav";

const back = { name: "Go back", exact: true };

test.beforeEach(async ({ page }) => {
  await mockAllApiRoutes(page);
});

test("Back retraces the pages visited and disappears on Home", async ({ page }) => {
  await page.goto("/");
  await expect(page.locator(".dash")).toBeVisible({ timeout: 15_000 });
  await expect(page.getByRole("button", back)).toHaveCount(0);

  await navigateTo(page, "Recipes");
  await navigateTo(page, "Skills");
  await page.getByRole("button", back).click();
  await expect(page.locator(".screen--recipes")).toBeVisible();
  await page.getByRole("button", back).click();
  await expect(page.locator(".dash")).toBeVisible();
  await expect(page.getByRole("button", back)).toHaveCount(0);
});

test("the hub has one Back per screen: its own on a settings detail, the shell bar's elsewhere", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("giap-section", "hub");
    localStorage.setItem("giap-force-hub", "1");
    localStorage.setItem("goosehub_route", "home");
  });
  await page.goto("/");
  await expect(page.locator(".ghub .dash")).toBeVisible({ timeout: 15_000 });
  await expect(page.getByRole("button", back)).toHaveCount(0);

  await navigateTo(page, "Settings");
  await expect(page.locator(".set")).toBeVisible();
  await page.locator(".ghub__main").getByRole("button", { name: /^Models/ }).first().click();
  await expect(page.getByRole("button", { name: "Back to Settings" })).toBeVisible();
  await expect(page.getByRole("button", back)).toHaveCount(0);

  await page.getByRole("button", { name: "Back to Settings" }).click();
  await expect(page.locator(".set")).toBeVisible();
  await page.getByRole("button", back).click();
  await expect(page.locator(".ghub .dash")).toBeVisible();
});

test("a wallpaper at 0% dim shows through the page unveiled", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("goosehub_wallpaper", "preset:lagoon");
    localStorage.setItem("goosehub_wallpaper_veil", "0");
  });
  await page.goto("/");
  await expect(page.locator(".dash")).toBeVisible({ timeout: 15_000 });
  const layers = await page.evaluate(() => ({
    picture: getComputedStyle(document.body, "::before").backgroundImage,
    veil: getComputedStyle(document.body, "::after").opacity,
    shell: getComputedStyle(document.querySelector(".app-shell")!).backgroundColor,
  }));
  expect(layers.picture).toContain("linear-gradient");
  expect(layers.veil).toBe("0");
  expect(layers.shell).toBe("rgba(0, 0, 0, 0)");
});

test("a device that never chose shows Earthset, and choosing None lasts", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("giap-section", "hub");
    localStorage.setItem("giap-force-hub", "1");
    localStorage.setItem("goosehub_route", "appearance");
  });
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Earthset wallpaper (selected)" })).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText("Photo: NASA, Artemis II crew")).toBeVisible();
  const picture = () => page.evaluate(() => getComputedStyle(document.body, "::before").backgroundImage);
  const url = (await picture()).match(/url\("(.+)"\)/)![1];
  expect((await page.request.get(url)).headers()["content-type"]).toBe("image/jpeg");

  await page.getByRole("button", { name: "None wallpaper" }).click();
  await page.reload();
  await expect(page.getByRole("button", { name: "None wallpaper (selected)" })).toBeVisible({ timeout: 15_000 });
  expect(await picture()).toBe("none");
});
