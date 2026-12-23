/**
 * Browser fallback's recordWithVad(): transcribe fires when silence starts, overlapping the
 * confirmation wait; its result and the speculative chat/stream are reused, not refetched.
 */
import { test, expect } from "@playwright/test";
import { mockMic, setupRoutes } from "./helpers/voice-mocks";

const SILENCE_TIMEOUT_MS = 900; // matches DEFAULT_VAD_CONFIG.silenceTimeoutMs

test.describe("Q2-26 — browser fallback speculative overlap", () => {
  test("transcribe fires on first silence dip, not after confirmation; exactly once", async ({ page }) => {
    const transcribeTimestamps: number[] = [];
    const chatStreamTimestamps: number[] = [];

    // Capture [Q2-26 TTFT] console.info lines emitted by WebVoiceBackend.streamChat
    const ttftLogs: string[] = [];
    page.on("console", (msg) => {
      const t = msg.text();
      if (t.includes("[Q2-26 TTFT]")) ttftLogs.push(t);
    });

    await setupRoutes(
      page,
      () => transcribeTimestamps.push(Date.now()),
      () => chatStreamTimestamps.push(Date.now()),
    );
    await mockMic(page);
    await page.addInitScript(() => localStorage.setItem("giap-mode", "voice"));

    await page.goto("/");
    const startBtn = page.getByRole("button", { name: /Start Listening/i });
    await expect(startBtn).toBeVisible({ timeout: 10_000 });
    await startBtn.click();

    // Speak for 300ms (well past the 60ms onset confirmation).
    await page.evaluate(() => (window as unknown as { __setMicGain: (v: number) => void }).__setMicGain(0.05));
    await page.waitForTimeout(300);

    const silenceStart = Date.now();
    await page.evaluate(() => (window as unknown as { __setMicGain: (v: number) => void }).__setMicGain(0));

    // .first(): the transcript shows in both the live line and the chat bubble (strict mode).
    await expect(page.getByText("hello goose").first()).toBeVisible({ timeout: 5_000 });

    // ── ASR speculation assertions ─────────────────────────────────────────
    expect(transcribeTimestamps, "exactly one transcribe call — speculative result must be reused, not refetched").toHaveLength(1);

    const asrFireDelay = transcribeTimestamps[0] - silenceStart;
    console.log(`transcribe fired ${asrFireDelay}ms after silence started (confirmation window is ${SILENCE_TIMEOUT_MS}ms)`);
    expect(asrFireDelay, "transcribe must fire near silence onset, not after the confirmation wait").toBeLessThan(SILENCE_TIMEOUT_MS - 150);

    // ── LLM speculation assertions ─────────────────────────────────────────
    // The speculative LLM fires when ASR resolves, well inside the confirmation window.
    expect(chatStreamTimestamps, "exactly one chat/stream call").toHaveLength(1);

    const llmFireDelay = chatStreamTimestamps[0] - silenceStart;
    console.log(`chat/stream fired ${llmFireDelay}ms after silence started (confirmation window is ${SILENCE_TIMEOUT_MS}ms)`);
    expect(llmFireDelay, "speculative LLM must fire before silence confirmation window closes").toBeLessThan(SILENCE_TIMEOUT_MS);

    // ── TTFT console log ────────────────────────────────────────────────────
    expect(ttftLogs.length, "TTFT log must be emitted at least once").toBeGreaterThan(0);
    expect(ttftLogs[0], "TTFT log must carry speculative marker").toContain("speculative");
  });
});
