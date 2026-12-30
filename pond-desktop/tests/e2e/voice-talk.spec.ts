/** Hold to talk on Home, in a browser: what is said is sent, whatever the recording-length setting says. */
import { test, expect, type Page } from "@playwright/test";
import { mockMic, setupRoutes } from "./helpers/voice-mocks";

const speak = (page: Page, gain: number) =>
  page.evaluate((v) => (window as unknown as { __setMicGain: (v: number) => void }).__setMicGain(v), gain);

/** Opens Home, presses Hold to talk and waits for the recorder; returns the chat requests seen. */
async function pressTalk(page: Page, wakeWord = "goose"): Promise<{ chats: number }> {
  const seen = { chats: 0 };
  // 3 is the pond's factory recording length.
  await setupRoutes(page, () => {}, () => { seen.chats += 1; }, { voice_wake_word: wakeWord, voice_recording_duration_secs: 3 });
  await mockMic(page);
  await page.goto("/");
  await page.locator(".hcomposer__talk").first().click();
  await expect(page.locator(".vm-state-label")).toHaveText("Listening\u2026", { timeout: 10_000 });
  await page.waitForTimeout(300);
  return seen;
}

test("a request longer than the recording-length setting is heard to its end and sent", async ({ page }) => {
  const seen = await pressTalk(page);
  await speak(page, 0.05);
  await page.waitForTimeout(4_500);
  await expect(page.locator(".vm-state-label")).toHaveText("Listening\u2026");
  expect(seen.chats).toBe(0);
  await speak(page, 0);
  await expect(page.getByText("hello goose").first()).toBeVisible({ timeout: 5_000 });
  await expect.poll(() => seen.chats).toBe(1);
  // The reply ("ok", from the mock) is written out, under the question.
  await expect(page.locator(".vm-transcript")).toHaveText(/hello goose[\s\S]*ok/, { timeout: 5_000 });
});

test("Send sends what was said without waiting for silence", async ({ page }) => {
  const seen = await pressTalk(page);
  await speak(page, 0.05);
  await page.waitForTimeout(800);
  await page.getByRole("button", { name: "Send" }).click();
  await expect(page.getByText("hello goose").first()).toBeVisible({ timeout: 5_000 });
  await expect.poll(() => seen.chats).toBe(1);
});

test("saying nothing goes back to waiting and sends nothing", async ({ page }) => {
  const seen = await pressTalk(page);
  await expect(page.locator(".vm-state-label")).toHaveText(/wake word/, { timeout: 12_000 });
  expect(seen.chats).toBe(0);
});

test("Talk records on a pond with no wake word too", async ({ page }) => {
  const seen = await pressTalk(page, "");
  await speak(page, 0.05);
  await page.waitForTimeout(600);
  await speak(page, 0);
  await expect(page.getByText("hello goose").first()).toBeVisible({ timeout: 5_000 });
  await expect.poll(() => seen.chats).toBe(1);
});

test("a pause mid-sentence does not send the half said so far", async ({ page }) => {
  const seen = await pressTalk(page);
  let transcribed = 0;
  // Slower than the pause, as a pond on a CPU is: the first half's words arrive after speech resumes.
  await page.route("**/api/v1/transcribe", async (r) => {
    transcribed += 1;
    await new Promise((res) => setTimeout(res, 1_200));
    await r.fulfill({ json: { text: "hello goose" } });
  });
  await speak(page, 0.05);
  await page.waitForTimeout(600);
  await speak(page, 0);
  await expect.poll(() => transcribed, { intervals: [20] }).toBe(1);
  await speak(page, 0.05);
  await page.waitForTimeout(1_800);
  expect(seen.chats).toBe(0);
  await speak(page, 0);
  await expect(page.getByText("hello goose").first()).toBeVisible({ timeout: 8_000 });
  await expect.poll(() => seen.chats).toBe(1);
  expect(transcribed).toBe(2);
});
