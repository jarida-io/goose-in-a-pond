import type { Page } from "@playwright/test";

export const VOICE_SETTINGS = {
  assistant_name: "Pond",
  user_name: "Jerry",
  chat_provider: "llamafile",
  chat_model: "llama3.2",
  agent_memory_inject: false,
  prompt_style: "balanced",
  voice_wake_word: "", // no wake word -> idle state shows "Start Listening"
  active_whisper_model: "ggml-base.bin",
  voice_tts_voice: "en_US-lessac-medium.onnx",
};

/** Mocks the routes a browser voice turn touches; `settings` overrides VOICE_SETTINGS. */
export async function setupRoutes(
  page: Page,
  onTranscribe: () => void,
  onChatStream: () => void = () => {},
  settings: Record<string, unknown> = {},
) {
  await page.route("**/api/v1/health", (r) => r.fulfill({ json: { status: "ok", version: "test" } }));
  await page.route("**/api/v1/handshake", (r) => r.fulfill({ json: { token: "e2e-test-token", session_id: "e2e-session" } }));
  await page.route("**/api/v1/onboard/status", (r) =>
    r.fulfill({ json: { onboarded: true, current_step: "Completed", steps_completed: 9, total_steps: 9 } }),
  );
  await page.route("**/api/v1/sessions", (r) => r.fulfill({ json: { sessions: [] } }));
  await page.route("**/api/v1/sessions/*/messages", (r) => r.fulfill({ json: { messages: [] } }));
  await page.route("**/api/v1/devices", (r) => r.fulfill({ json: { devices: [] } }));
  await page.route("**/api/v1/memories", (r) => r.fulfill({ json: [] }));
  await page.route("**/api/v1/schedules", (r) => r.fulfill({ json: [] }));
  await page.route("**/api/v1/settings", (r) => r.fulfill({ json: { ...VOICE_SETTINGS, ...settings } }));
  await page.route("**/api/v1/tts", (r) => r.fulfill({ status: 503, json: { error: "off" } }));

  // One text token, so the TTFT console.info fires.
  await page.route("**/api/v1/chat/stream", (r) => {
    onChatStream();
    return r.fulfill({
      status: 200,
      headers: { "Content-Type": "text/event-stream" },
      body: 'data: {"type":"text","content":"ok"}\ndata: {"done":true}\n\n',
    });
  });

  await page.route("**/api/v1/transcribe", async (r) => {
    onTranscribe();
    await new Promise((res) => setTimeout(res, 200)); // simulate realistic whisper latency
    return r.fulfill({ json: { text: "hello goose" } });
  });
}

/** A silent microphone; `window.__setMicGain(0.05)` speaks, `0` stops. */
export async function mockMic(page: Page) {
  await page.addInitScript(() => {
    const realGetUserMedia = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
    let activeGain: GainNode | null = null;
    (window as unknown as { __setMicGain: (v: number) => void }).__setMicGain = (v: number) => {
      if (activeGain) activeGain.gain.value = v;
    };
    navigator.mediaDevices.getUserMedia = async (constraints?: MediaStreamConstraints) => {
      if (!constraints?.audio) return realGetUserMedia(constraints);
      const ctx = new AudioContext();
      const osc = ctx.createOscillator();
      osc.frequency.value = 440;
      const gain = ctx.createGain();
      gain.gain.value = 0;
      activeGain = gain;
      osc.connect(gain);
      const dest = ctx.createMediaStreamDestination();
      gain.connect(dest);
      osc.start();
      await ctx.resume();
      return dest.stream;
    };
  });
}
