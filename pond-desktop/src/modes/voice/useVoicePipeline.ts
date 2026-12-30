// Voice-mode orchestration for the browser path; the desktop shell uses useVoiceSession.

import { useState, useEffect, useRef, useCallback } from "react";
import { useAppState, useAppDispatch } from "../../state/useAppContext";
import { nextTranscriptId } from "../../state/reducer";
import { api } from "../../api/PondApiClient";
import { resolveVoiceDecision } from "../../voiceSummon";
import {
  createVoiceBackend,
  type VoiceBackend,
  type VoiceState,
} from "./VoiceBackend";
import { asksForAnAnswer } from "./wakePhrase";

/** The least a recording may run: the recorder ends on silence, so a short setting only cuts speech off. */
const MIN_RECORDING_SECS = 30;

export interface VoicePipelineAPI {
  audioLevel: number;
  waitingMessage: string | null;
  wakeWord: string;
  maxSecs: number;
  secsLeft: number;
  startRecording(): void;
  stopAndSend(): void;
  abort(): void;
  clearConversation(): void;
}

export function useVoicePipeline(): VoicePipelineAPI {
  const state = useAppState();
  const dispatch = useAppDispatch();

  const [audioLevel, setAudioLevel] = useState(0);
  const [waitingMessage, setWaitingMessage] = useState<string | null>(null);
  const [wakeWord, setWakeWord] = useState("");
  const [maxSecs, setMaxSecs] = useState(MIN_RECORDING_SECS);
  const [secsLeft, setSecsLeft] = useState(MIN_RECORDING_SECS);

  // The backend is imported lazily and the settings are fetched, in either order: the wake listener needs both.
  const [backendReady, setBackendReady] = useState(false);
  const [settingsLoaded, setSettingsLoaded] = useState(false);

  const backendRef = useRef<VoiceBackend | null>(null);
  const prevStateRef = useRef<VoiceState>("idle");
  const bargedInRef = useRef(false);
  const countdownTimerRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const wakeVariantsRef = useRef<string[]>([]);
  // `voice_thinking_tone_enabled`, read in effect closures (hence a ref); undefined until loaded = on.
  const thinkingToneRef = useRef<boolean | undefined>(undefined);

  const stateRef = useRef(state);
  stateRef.current = state;

  // Re-arms the wake listener on paths back to "wait" that skip runPipeline (whose finally does it).
  // A ref reassigned each render, so effect closures never see a stale `wakeWord`.
  const restartWakeListenerRef = useRef<() => void>(() => {});
  restartWakeListenerRef.current = () => {
    const backend = backendRef.current;
    if (backend && wakeWord) backend.startWakeListener(wakeWord, wakeVariantsRef.current);
  };

  // Talk on Home asks the screen to record at once; taken right after the wake listener is up, as
  // the listener's own start would otherwise put the screen back to waiting over the recording.
  const startRecordingRef = useRef<() => void>(() => {});
  const takeRecordingRequestRef = useRef<() => void>(() => {});
  takeRecordingRequestRef.current = () => {
    if (!stateRef.current.requestedRecording) return;
    dispatch({ type: "TAKE_RECORDING_REQUEST" });
    startRecordingRef.current();
  };

  // ── Cleanup helpers ────────────────────────────────────

  const clearTimers = useCallback(() => {
    if (countdownTimerRef.current) { clearInterval(countdownTimerRef.current); countdownTimerRef.current = null; }
    setSecsLeft(maxSecs);
  }, [maxSecs]);

  // ── Backend creation + callback wiring ─────────────────

  useEffect(() => {
    let destroyed = false;
    const serverUrl = state.serverUrl || "http://127.0.0.1:4000";

    createVoiceBackend(serverUrl).then((backend) => {
      if (destroyed) { backend.destroy(); return; }
      backendRef.current = backend;

      backend.onAudioLevel = (level) => setAudioLevel(level);

      backend.onWaiting = setWaitingMessage;

      backend.onStateChange = (s) => {
        dispatch({ type: "SET_VOICE_STATE", payload: s });
      };

      backend.onTranscript = (text) => {
        dispatch({
          type: "APPEND_TRANSCRIPT",
          payload: { id: nextTranscriptId(), role: "user", text, timestamp: Date.now() },
        });
        // The reply's tokens go to the last message, so its empty bubble follows the question.
        dispatch({
          type: "APPEND_TRANSCRIPT",
          payload: { id: nextTranscriptId(), role: "agent", text: "", timestamp: Date.now() },
        });
      };

      backend.onAgentToken = (token, done) => {
        if (done) {
          dispatch({ type: "APPEND_AGENT_TOKEN", payload: { token: "", done: true } });
        } else if (token) {
          dispatch({ type: "APPEND_AGENT_TOKEN", payload: { token, done: false } });
        }
      };

      backend.onToolCall = (data) => {
        dispatch({
          type: "PUSH_CONTEXT_CARD",
          payload: { id: Date.now(), tool: data.tool, data: data.data, timestamp_ms: Date.now() },
        });
      };

      backend.onError = (msg) => {
        dispatch({ type: "SET_VOICE_ERROR", payload: msg });
        dispatch({ type: "SET_VOICE_STATE", payload: "error" });
      };

      backend.onSessionId = (id) => {
        dispatch({ type: "SET_SESSION_ID", payload: id });
      };

      backend.onResponseMeta = (meta) => {
        dispatch({
          type: "SET_LAST_RESPONSE_META",
          payload: {
            modelName: meta.modelName,
            modelRole: meta.modelRole,
            completionTokens: meta.completionTokens,
          },
        });
      };

      backend.onWakeDetected = async (wav) => {
        dispatch({ type: "SET_VOICE_STATE", payload: "thinking" });
        const s = stateRef.current;
        await backend.runPipeline(wav, {
          stripWakeWord: wakeWord || undefined,
          sessionId: s.sessionId ?? undefined,
          authToken: s.sessionToken ?? undefined,
          serverUrl,
          thinkingTone: thinkingToneRef.current,
        });
      };

      backend.onWakeInterrupt = () => {
        // Barge-in: pipeline was cancelled by wake listener
        bargedInRef.current = true;
        dispatch({ type: "SET_VOICE_STATE", payload: "idle" });
      };

      backend.onDismissed = (isExit) => {
        dispatch({ type: "SET_VOICE_STATE", payload: "idle" });
        if (!isExit && wakeWord) {
          setTimeout(() => {
            dispatch({ type: "SET_VOICE_STATE", payload: "wait" });
            restartWakeListenerRef.current();
          }, 500);
        }
      };

      setBackendReady(true);
    });

    return () => {
      destroyed = true;
      backendRef.current?.destroy();
      backendRef.current = null;
      setBackendReady(false);
    };
  }, [state.serverUrl]); // eslint-disable-line react-hooks/exhaustive-deps

  // ── Load settings ──────────────────────────────────────

  useEffect(() => {
    api.getSettings().then((s) => {
      const dur = s.voice_recording_duration_secs;
      if (typeof dur === "number" && dur > MIN_RECORDING_SECS) { setMaxSecs(dur); setSecsLeft(dur); }

      const ww = s.voice_wake_word;
      if (typeof ww === "string" && ww.trim()) setWakeWord(ww.trim());

      if (typeof s.voice_thinking_tone_enabled === "boolean") {
        thinkingToneRef.current = s.voice_thinking_tone_enabled;
      }
    }).catch(() => {}).finally(() => setSettingsLoaded(true));
  }, []);

  // ── Wake word listener management ──────────────────────

  useEffect(() => {
    const backend = backendRef.current;
    if (!backendReady || !settingsLoaded || !backend) return;
    if (!wakeWord) { takeRecordingRequestRef.current(); return; }

    // Load calibrated variants
    api.getSettings().then((s) => {
      const variants: string[] = s.voice_wake_word_transcriptions ?? [];
      wakeVariantsRef.current = variants;
      backend.startWakeListener(wakeWord, variants);
      dispatch({ type: "SET_VOICE_STATE", payload: "wait" });
      takeRecordingRequestRef.current();
    }).catch(() => {
      wakeVariantsRef.current = [];
      backend.startWakeListener(wakeWord, []);
      dispatch({ type: "SET_VOICE_STATE", payload: "wait" });
      takeRecordingRequestRef.current();
    });

    return () => { backend.stopWakeListener(); };
  }, [backendReady, settingsLoaded, wakeWord, dispatch]);

  // ── Conversational turn-taking ─────────────────────────
  // After a barge-in, or a reply that asked something, auto-record the next turn. "thinking" ->
  // "idle" counts too: that is a barge-in mid-thought, because onWakeInterrupt jumps to "idle".

  useEffect(() => {
    const prev = prevStateRef.current;
    const curr = state.voiceState;
    prevStateRef.current = curr;

    if ((prev === "speaking" || prev === "thinking") && curr === "idle") {
      const backend = backendRef.current;
      if (!backend) return;
      const bargedIn = bargedInRef.current;
      bargedInRef.current = false;
      const reply = [...stateRef.current.transcript].reverse().find((m) => m.role === "agent")?.text ?? "";
      // A room keeps talking after a reply; that talk is not for the pond unless it asked.
      if (!bargedIn && !asksForAnAnswer(reply)) {
        if (wakeWord) {
          dispatch({ type: "SET_VOICE_STATE", payload: "wait" });
          restartWakeListenerRef.current();
        }
        return;
      }

      startRecordingRef.current();
    }
  }, [state.voiceState, wakeWord, dispatch]);

  // ── Hotkey activation ──────────────────────────────────

  useEffect(() => {
    if (state.voiceRequestId === 0) return;
    const decision = resolveVoiceDecision({
      serverHealthy: state.serverOnline,
      isRecording: state.voiceState === "recording",
      isProcessing: state.voiceState === "thinking" || state.voiceState === "speaking",
    });
    if (decision === "start-recording") startRecording();
    else if (decision === "stop-and-send") stopAndSend();
  }, [state.voiceRequestId]); // eslint-disable-line react-hooks/exhaustive-deps

  // ── Countdown cleanup on state change ──────────────────

  useEffect(() => {
    if (state.voiceState !== "recording") clearTimers();
  }, [state.voiceState, clearTimers]);

  // ── Unmount cleanup ────────────────────────────────────

  useEffect(() => {
    return () => clearTimers();
  }, [clearTimers]);

  // ── Public API ─────────────────────────────────────────

  startRecordingRef.current = startRecording;
  function startRecording() {
    const backend = backendRef.current;
    if (!backend) return;

    clearTimers();
    dispatch({ type: "SET_VOICE_STATE", payload: "recording" });

    setSecsLeft(maxSecs);
    countdownTimerRef.current = setInterval(() => {
      setSecsLeft((s) => Math.max(0, s - 1));
    }, 1000);

    backend.recordWithVad(
      stateRef.current.sessionToken ?? undefined,
      stateRef.current.sessionId ?? undefined,
      maxSecs * 1000,
    ).then((blob) => {
      clearTimers();
      if (blob) {
        dispatch({ type: "SET_VOICE_STATE", payload: "thinking" });
        const s = stateRef.current;
        backend.runPipeline(blob, {
          sessionId: s.sessionId ?? undefined,
          authToken: s.sessionToken ?? undefined,
          serverUrl: s.serverUrl || "http://127.0.0.1:4000",
          thinkingTone: thinkingToneRef.current,
        });
      } else {
        dispatch({ type: "SET_VOICE_STATE", payload: wakeWord ? "wait" : "idle" });
        restartWakeListenerRef.current();
      }
    });
  }

  function stopAndSend() {
    clearTimers();
    backendRef.current?.finishRecording();
  }

  function abort() {
    clearTimers();
    const backend = backendRef.current;
    if (!backend) return;
    backend.abortRecording();
    backend.cancelPipeline();
    dispatch({ type: "SET_VOICE_STATE", payload: wakeWord ? "wait" : "idle" });
    restartWakeListenerRef.current();
  }

  function clearConversation() {
    dispatch({ type: "CLEAR_TRANSCRIPT" });
    dispatch({ type: "CLEAR_CONTEXT_CARDS" });
  }

  return {
    audioLevel,
    waitingMessage,
    wakeWord,
    maxSecs,
    secsLeft,
    startRecording,
    stopAndSend,
    abort,
    clearConversation,
  };
}
