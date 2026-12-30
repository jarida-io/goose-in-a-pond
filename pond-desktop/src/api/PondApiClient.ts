import {
  RecoveryRequest,
  type NgrokTunnelConfig,
  type NgrokTunnelState,
  type RemoteRouteState,
  ApiError,
  type AddExtensionRequest,
  type AgentRecipe,
  type AgentSuggestion,
  type AgentTool,
  type CalibrateResponse,
  type ChallengeResponse,
  type ChatEvent,
  type ChatStreamRequest,
  type ResearchAnswer,
  type AudioAttachment,
  type CleanupResponse,
  type CompactionReport,
  type ContextIndexHealth,
  type ContextIndexRebuild,
  type DeepResearchAvailability,
  type LaneRunResult,
  type LaneStatus,
  type AccountSyncSummary,
  type ContextItem,
  type ContextSource,
  type Device,
  type DiskUsage,
  type DownloadControlResult,
  type DownloadEntry,
  type DownloadStarted,
  type Extension,
  type FaceModelsResponse,
  type FactoryResetStatus,
  type HandshakeResponse,
  type HealthResponse,
  type HouseholdProfile,
  type HouseholdRole,
  type HfModel,
  type HfModelFile,
  type ImageAttachment,
  type ActiveRun,
  type LlamafileRelease,
  type LogEntry,
  type MarketplaceExtension,
  type MatterStatus,
  type MemoryFragment,
  type MeshPeer,
  type MeshPeerCapabilities,
  type MeshSettlementStatus,
  type MeshSelf,
  type LongTask,
  type LongTaskArtifactBody,
  type LongTaskExportFormat,
  type LongTaskReport,
  type LongTaskSource,
  type NewSavedItem,
  type ReportImage,
  type ReportOption,
  type SavedCollection,
  type SavedItem,
  type SavedItemEdit,
  type SavedKind,
  type WebWatch,
  type WebWatchDetail,
  type WebWatchEdit,
  type ModelActiveRoles,
  type ModelEntry,
  type ModelEngine,
  type ModelMemoryStatus,
  type OllamaModel,
  type PairingCodeBinding,
  type OfferAnswer,
  type PairingLock,
  type PairingRequest,
  type ReliabilityReport,
  type PairingCodeResponse,
  type PrefillReport,
  type PromptTemplate,
  type RecipeValidation,
  type Room,
  type RetitleOneResult,
  type RetitleResult,
  type Schedule,
  type ScheduleRun,
  type NotificationHistoryResponse,
  type SecretRequirement,
  type SessionMessage,
  type SessionMessageToolCall,
  type ProposalDecision,
  type ProposalList,
  type SuggestionList,
  type SessionSummary,
  type DashboardLink,
  type DashboardLinkRequested,
  type MusicControlAction,
  type NowPlayingApiResponse,
  type Settings,
  type AudioDeviceStatus,
  type Connections,
  type SetupStatus,
  type WifiJoinRequest,
  type WifiJoinResult,
  type WifiNetwork,
  type UsageSummary,
  type TranscribeResponse,
  type UserSkill,
  type WeatherApiResponse,
  type WebSearchKeyStored,
  type WebSearchState,
  type ZoneChoice,
  type DetectedPlace,
  type Anchor,
  type NewAnchor,
  type StopAnchor,
  type Deliverable,
  type RejectDeliverable,
  type IdeaCard,
  type IdeaCardDismissal,
  type IdeaCardDeeper,
  type IdeaCardDone,
  type IdeaCardSet,
  type IdeaCardSetState,
  type QuestionBatch,
  type QuestionAnswer,
  type BatchAnswer,
  type EngineLogJob,
  type FactSheet,
  type FactCategory,
  type FactLine,
  type FactPatch,
  type DontRule,
  type Specialist,
  type SpecialistId,
  type Intention,
  type ReplyCorrection,
} from "./types";
import { filenameFromDisposition } from "../lib/saveFile";
import { voiceTitle } from "../voice/voiceCatalogue";
import { parseSse, type SseFrame } from "../player/sse";
import type { PlayerReply, PlayerState } from "../player/types";
import { hostCredential, isSignInRequired } from "./hostCredential";
import { isDesktopShell } from "../shell";

// All REST calls MUST go through PondApiClient; no fetch() elsewhere.

declare global {
  interface Window {
    __GIAP_SERVER_URL__?: string;
  }
}

/** Shell-injected URL, else the serving page's origin (LAN access, no CORS), else localhost. */
export function defaultServerUrl(): string {
  if (typeof window !== "undefined") {
    if (window.__GIAP_SERVER_URL__) return window.__GIAP_SERVER_URL__;
    // The shell's app://giap origin is not a server; only an http(s) page origin is.
    if (window.location?.origin?.startsWith("http")) {
      return window.location.origin;
    }
  }
  return "http://127.0.0.1:4000";
}

/**
 * The OAuth redirect URI the server sends a provider when this client starts a sign-in from
 * `serverUrl`, which is what a household's own Spotify app must register. The server follows an
 * `http` loopback origin's port and always writes the host as 127.0.0.1, the loopback form Spotify
 * accepts (`redirect_uri_for` in `oauth_callback.rs`). Any other origin gets the port the server
 * bound, which this client can only take to be the one in `serverUrl`.
 */
export function oauthRedirectUri(serverUrl: string): string {
  let port = "4000";
  try {
    const url = new URL(serverUrl);
    port = url.port || (url.protocol === "https:" ? "443" : "80");
  } catch {
    /* the server's default port */
  }
  return `http://127.0.0.1:${port}/api/v1/oauth/callback`;
}

/** Just above the server's 180s pairing timeout, so the server's error surfaces, not an abort. */
const COMMISSION_TIMEOUT_MS = 190_000;
/** A scan answers within 15s and a join within 45s; the margin lets the server's refusal arrive first. */
const WIFI_SCAN_TIMEOUT_MS = 20_000;
const WIFI_JOIN_TIMEOUT_MS = 60_000;

/** Whether an error body carries the pond's own `error` sentence, which an unknown route's 404 does not. */
function hasErrorSentence(body: unknown): boolean {
  return typeof body === "object" && body !== null && typeof (body as { error?: unknown }).error === "string";
}

function isSource(value: unknown): value is LongTaskSource {
  const v = value as Partial<LongTaskSource> | null;
  return typeof v === "object" && v !== null && typeof v.url === "string" && typeof v.title === "string";
}

/** What the pond answered, in the report's shape, or `null` for an answer that is not a report. */
function readReport(answer: unknown, id: string): LongTaskReport | null {
  if (typeof answer !== "object" || answer === null) return null;
  const r = answer as Record<string, unknown>;
  if (typeof r.markdown !== "string") return null;
  return {
    id: typeof r.id === "string" ? r.id : id,
    title: typeof r.title === "string" && r.title.trim() !== "" ? r.title : "Report",
    state: r.state as LongTaskReport["state"],
    kind: r.kind === "research" ? "research" : "general",
    markdown: r.markdown,
    sections: typeof r.sections === "number" ? r.sections : 0,
    sources: Array.isArray(r.sources) ? r.sources.filter(isSource) : [],
    calendar_events: typeof r.calendar_events === "number" ? r.calendar_events : 0,
    options: Array.isArray(r.options) ? r.options.flatMap(readOption) : [],
    images: Array.isArray(r.images) ? r.images.flatMap(readImage) : [],
  };
}

const nonBlank = (v: unknown): string | undefined => (typeof v === "string" && v.trim() !== "" ? v : undefined);

function readOption(value: unknown): ReportOption[] {
  if (typeof value !== "object" || value === null) return [];
  const o = value as Record<string, unknown>;
  const title = nonBlank(o.title);
  if (!title) return [];
  const fields = Array.isArray(o.fields)
    ? o.fields.filter((f): f is [string, string] => Array.isArray(f) && f.length === 2 && f.every((x) => typeof x === "string"))
    : [];
  return [{
    title,
    price: nonBlank(o.price),
    link: nonBlank(o.link),
    why: nonBlank(o.why),
    fields,
    sources: Array.isArray(o.sources) ? o.sources.filter(isSource) : [],
  }];
}

/** The only pictures a report may draw are the pond's own copies. */
const REPORT_IMAGE_PATH = /^\/api\/v1\/report-images\/[0-9a-fA-F]{16,64}$/;

export function isReportImagePath(src: string): boolean {
  return REPORT_IMAGE_PATH.test(src);
}

function readImage(value: unknown): ReportImage[] {
  if (typeof value !== "object" || value === null) return [];
  const i = value as Record<string, unknown>;
  const src = nonBlank(i.src);
  const credit = nonBlank(i.credit);
  if (!src || !credit || !isReportImagePath(src)) return [];
  return [{
    src,
    credit,
    page: nonBlank(i.page) ?? "",
    licence: nonBlank(i.licence),
    caption: nonBlank(i.caption),
    file_page: nonBlank(i.file_page),
  }];
}

/** A refusal body's text and code: its sentence where it has one beside the code (the onboarding
 *  guard's `{error: "onboarding_required", message}`), else its `error`. */
function refusalOf(body: unknown, fallback: string): { msg: string; code?: string } {
  const b = (body ?? {}) as { error?: unknown; message?: unknown; code?: unknown };
  const error = typeof b.error === "string" ? b.error : undefined;
  const message = typeof b.message === "string" ? b.message : undefined;
  const code = typeof b.code === "string" ? b.code : undefined;
  return { msg: message ?? error ?? fallback, code: code ?? (message !== undefined ? error : undefined) };
}

export class PondApiClient {
  /** Mutable: the shell can correct this when the sidecar binds a fallback port. */
  private base: string;
  private token: string | null;
  private refreshToken: string | null = null;
  private tokenExpiresAt: number | null = null;
  private refreshPromise: Promise<void> | null = null;
  // In-flight re-auth after a 401, shared so a burst of 401s re-pairs once.
  private reauthPromise: Promise<string | null> | null = null;
  /**
   * The refusal a browser tab got when it tried to re-pair with its host credential. A tab keeps
   * the credential its sign-in link gave it, so asking again cannot succeed; this tab waits for
   * another tab to store a session instead of re-pairing on every 401.
   */
  private signInRefusal: ApiError | null = null;
  private signInListeners = new Set<(required: boolean) => void>();

  private static readonly LS_SESSION = "giap-session-token";
  private static readonly LS_REFRESH = "giap-refresh-token";
  private static readonly LS_EXPIRES = "giap-token-expires-at";
  private static readonly LS_CLIENT_ID = "giap-client-id";

  /**
   * Persisted per-install client id. Pairing revokes earlier sessions for the same id, so separate
   * clients need distinct ids; tabs in one profile share one (and its session).
   */
  private cachedClientId: string | null = null;
  private clientId(): string {
    if (this.cachedClientId) return this.cachedClientId;
    let id: string | null;
    try {
      id = localStorage.getItem(PondApiClient.LS_CLIENT_ID);
      if (!id) {
        id = `pond-desktop-${PondApiClient.randomId()}`;
        localStorage.setItem(PondApiClient.LS_CLIENT_ID, id);
      }
    } catch {
      // No localStorage (tests / SSR): fall back to a fresh id for this process.
      id = `pond-desktop-${PondApiClient.randomId()}`;
    }
    this.cachedClientId = id;
    return id;
  }

  private static randomId(): string {
    try {
      if (typeof crypto !== "undefined" && crypto.randomUUID) {
        return crypto.randomUUID().slice(0, 8);
      }
    } catch {
      /* fall through */
    }
    return Math.random().toString(36).slice(2, 10);
  }

  constructor(base?: string, token?: string | null) {
    this.base = (base ?? defaultServerUrl()).replace(/\/$/, "");
    this.token = token ?? null;
    // Persisted tokens survive restarts without re-pairing; an explicit token wins.
    if (!this.token) this.loadPersistedTokens();
    // Tabs in one profile share the stored session; take the one another tab has just written.
    if (typeof window !== "undefined") {
      window.addEventListener("storage", (e) => this.followStoredSession(e));
    }
  }

  /**
   * Notified with `true` when this tab needs signing in again before it can have a session, and
   * with `false` when another tab's session has made that unnecessary. Returns the unsubscribe.
   */
  onSignInRequired(listener: (required: boolean) => void): () => void {
    this.signInListeners.add(listener);
    return () => {
      this.signInListeners.delete(listener);
    };
  }

  private static storedSession(): string | null {
    try {
      return localStorage.getItem(PondApiClient.LS_SESSION);
    } catch {
      return null;
    }
  }

  /** Another tab wrote, rotated or dropped the shared session: follow it instead of re-pairing. */
  private followStoredSession(e: StorageEvent): void {
    const keys = [PondApiClient.LS_SESSION, PondApiClient.LS_REFRESH, PondApiClient.LS_EXPIRES];
    if (e.key === null || !keys.includes(e.key)) return;
    const stored = PondApiClient.storedSession();
    if (stored) {
      if (stored !== this.token) {
        console.info("[auth] adopted the session another tab stored", { kind: "session_adopted" });
      }
      this.loadPersistedTokens();
      if (this.signInRefusal) {
        this.signInRefusal = null;
        console.info("[auth] another tab's session lifts this tab's sign-in notice", {
          kind: "sign_in_lifted",
        });
        this.signInListeners.forEach((l) => l(false));
      }
    } else if (e.key === PondApiClient.LS_SESSION && this.token && this.token === e.oldValue) {
      // Only ever cleared once rejected, so the copy this tab holds is no good either.
      this.token = null;
      console.info("[auth] another tab dropped the rejected session this tab shared", {
        kind: "session_dropped",
      });
    }
  }

  /**
   * Forget a rejected session. Compare-and-clear: the stored copy goes only while it is still
   * the one rejected, so a stale tab cannot erase a session another tab has since stored.
   */
  private forgetSession(rejected: string | null): void {
    this.token = null;
    try {
      if (rejected && localStorage.getItem(PondApiClient.LS_SESSION) === rejected) {
        localStorage.removeItem(PondApiClient.LS_SESSION);
      }
    } catch {
      /* no localStorage (tests / SSR) */
    }
  }

  /** Load session/refresh/expiry from localStorage (no-op if unavailable). */
  private loadPersistedTokens(): void {
    try {
      this.token = localStorage.getItem(PondApiClient.LS_SESSION);
      this.refreshToken = localStorage.getItem(PondApiClient.LS_REFRESH);
      const exp = localStorage.getItem(PondApiClient.LS_EXPIRES);
      this.tokenExpiresAt = exp ? Number(exp) || null : null;
    } catch {
      /* no localStorage (tests / SSR) */
    }
  }

  /** Persist the current token triple (no-op if localStorage is unavailable). */
  private persistTokens(): void {
    try {
      const set = (k: string, v: string | null) =>
        v ? localStorage.setItem(k, v) : localStorage.removeItem(k);
      set(PondApiClient.LS_SESSION, this.token);
      set(PondApiClient.LS_REFRESH, this.refreshToken);
      set(
        PondApiClient.LS_EXPIRES,
        this.tokenExpiresAt ? String(this.tokenExpiresAt) : null,
      );
    } catch {
      /* ignore */
    }
  }

  /** How this client introduces itself when it pairs, and so how the devices list names it.
   *  The browser dashboard and the desktop app share `client_type: "desktop"`, so only the
   *  name tells them apart. */
  private deviceName = isDesktopShell() ? "Pond Desktop" : "Pond dashboard";

  setDeviceName(name: string): void {
    this.deviceName = name;
  }

  /** Requests read `this.base` per call, so this retargets the whole singleton. */
  setBase(url: string): void {
    this.base = url.replace(/\/$/, "");
  }

  /** The pond this client talks to, e.g. to link to a page the pond serves. */
  serverUrl(): string {
    return this.base;
  }

  /** `expiresAt` (RFC3339) arms proactive refresh; omit to keep the expiry, `null` to clear it. */
  setToken(token: string | null, expiresAt?: string | null): void {
    this.token = token;
    if (expiresAt !== undefined) {
      this.tokenExpiresAt =
        token && expiresAt ? Date.parse(expiresAt) || null : null;
    }
    this.persistTokens();
  }

  private async ensureTokenFresh(): Promise<void> {
    if (!this.token || !this.tokenExpiresAt) return;
    if (Date.now() < this.tokenExpiresAt - 60_000) return;
    if (!this.refreshToken) return;
    if (this.refreshPromise) return this.refreshPromise;
    // handshakeFetch is token-less, so this cannot recurse into ensureTokenFresh via request().
    this.refreshPromise = this.handshakeFetch<HandshakeResponse>(
      "POST",
      "/api/v1/handshake/refresh",
      {
        refresh_token: this.refreshToken,
      },
    )
      .then((res) => {
        if (res.accepted && res.session_token) {
          this.refreshToken = res.refresh_token ?? this.refreshToken;
          this.setToken(res.session_token, res.expires_at ?? null); // persists all three
        }
      })
      .catch(() => {
        /* refresh failed — continue with current token */
      })
      .finally(() => {
        this.refreshPromise = null;
      });
    return this.refreshPromise;
  }

  // ── Internal helpers ───────────────────────────────────────

  private headers(
    method: string,
    extra?: Record<string, string>,
  ): Record<string, string> {
    // Content-Type on a bodyless GET forces a CORS preflight; only bodies need it.
    const h: Record<string, string> =
      method === "GET"
        ? { ...extra }
        : { "Content-Type": "application/json", ...extra };
    if (this.token) h["Authorization"] = `Bearer ${this.token}`;
    return h;
  }

  /** One authenticated request with the response unread, shared by JSON and bytes calls. */
  private async send(
    method: string,
    path: string,
    body?: unknown,
    timeout?: number,
    _retry = false,
    extra?: Record<string, string>,
  ): Promise<Response> {
    await this.ensureTokenFresh();
    const controller = new AbortController();
    const timeoutId = setTimeout(() => controller.abort(), timeout ?? 30_000);
    const sent = this.token;
    try {
      const res = await fetch(`${this.base}${path}`, {
        method,
        headers: this.headers(method, extra),
        body: body !== undefined ? JSON.stringify(body) : undefined,
        signal: controller.signal,
      });
      clearTimeout(timeoutId);
      if (res.status === 401 && !_retry) {
        // Token rejected (e.g. rotated): re-pair once, coalesced, then retry.
        await this.reauthenticate(sent);
        return this.send(method, path, body, timeout, true, extra);
      }
      if (!res.ok) {
        let msg = res.statusText;
        let code: string | undefined;
        let body: unknown;
        try {
          body = await res.json();
          ({ msg, code } = refusalOf(body, msg));
        } catch {
          /* ignore */
        }
        throw new ApiError(res.status, msg, code, body);
      }
      return res;
    } catch (e) {
      clearTimeout(timeoutId);
      if (e instanceof DOMException && e.name === "AbortError") {
        throw new ApiError(408, "Request timed out");
      }
      throw e;
    }
  }

  private async request<T>(
    method: string,
    path: string,
    body?: unknown,
    timeout?: number,
    extra?: Record<string, string>,
  ): Promise<T> {
    const res = await this.send(method, path, body, timeout, false, extra);
    const ct = res.headers.get("content-type") ?? "";
    if (res.status === 204 || !ct.includes("json"))
      return undefined as unknown as T;
    return res.json() as Promise<T>;
  }

  private get<T>(path: string): Promise<T> {
    return this.request<T>("GET", path);
  }
  private post<T>(path: string, body?: unknown, timeout?: number): Promise<T> {
    return this.request<T>("POST", path, body, timeout);
  }
  private put<T>(path: string, body?: unknown): Promise<T> {
    return this.request<T>("PUT", path, body);
  }
  private patch<T = void>(path: string, body?: unknown): Promise<T> {
    return this.request<T>("PATCH", path, body);
  }
  private del<T = void>(path: string): Promise<T> {
    return this.request<T>("DELETE", path);
  }

  /**
   * Headers for routes that also need the host credential: pairing codes, remote access,
   * onboarding reset, and speech synthesis by a caller without a token.
   */
  async hostHeaders(): Promise<Record<string, string>> {
    const credential = await hostCredential();
    return credential ? { "X-Pond-Host-Credential": credential } : {};
  }
  private async hostRequest<T>(method: string, path: string, body?: unknown, timeout?: number): Promise<T> {
    return this.request<T>(method, path, body, timeout, await this.hostHeaders());
  }

  /** Members who connected their own Uber account on this pond (host only). */
  uberAccounts(): Promise<{ connected: string[] }> { return this.hostRequest('GET', '/api/v1/uber/accounts'); }
  /** Start a member's Uber sign-in; open `auth_url`, then follow `state` with `getOAuthStatus`. */
  /** `origin` tells the server where this browser reaches it, so Uber sends the browser back there. */
  connectUber(profileId: string): Promise<{ auth_url: string; state: string }> { return this.hostRequest('POST', '/api/v1/uber/accounts/connect', { profile_id: profileId, origin: this.base }); }
  disconnectUber(profileId: string): Promise<void> { return this.hostRequest('DELETE', `/api/v1/uber/accounts/${encodeURIComponent(profileId)}`); }
  remoteStatus(): Promise<{ state: string; authUrl?: string }> { return this.hostRequest('GET', '/api/v1/remote-access'); }
  prepareRemoteIdentity(): Promise<{ household: string; publicKey: string }> { return this.hostRequest('POST', '/api/v1/remote-access/identity', {}); }
  enableRemoteAccess(config: { enabled: boolean; controlUrl: string; enrollmentUrl: string }): Promise<unknown> { return this.hostRequest('POST', '/api/v1/remote-access', config); }
  remoteRecoveryRequests(): Promise<RecoveryRequest[]> { return this.hostRequest('GET', '/api/v1/remote-access/recovery-requests'); }
  approveRemoteRecovery(id: string): Promise<unknown> { return this.hostRequest('POST', `/api/v1/remote-access/recovery-requests/${encodeURIComponent(id)}`, {}); }
  /** `invite` is needed only the first time this household registers with a coordinator. */
  registerRemotePond(invite?: string): Promise<unknown> { return this.hostRequest('POST', '/api/v1/remote-access/register', invite ? { invite } : {}); }
  /** Whether this Pond was provisioned with a device certificate, which admits it without an invite. */
  remoteDevice(): Promise<{ provisioned: boolean; serial?: string; registered: boolean }> { return this.hostRequest('GET', '/api/v1/remote-access/device'); }
  disableRemoteAccess(): Promise<unknown> { return this.hostRequest('DELETE', '/api/v1/remote-access'); }
  ngrokTunnel(): Promise<NgrokTunnelState> { return this.hostRequest('GET', '/api/v1/remote-access/ngrok'); }
  configureNgrokTunnel(config: NgrokTunnelConfig): Promise<NgrokTunnelState> { return this.hostRequest('PUT', '/api/v1/remote-access/ngrok', config); }
  setNgrokAuthtoken(authtoken: string): Promise<NgrokTunnelState> { return this.hostRequest('PUT', '/api/v1/remote-access/ngrok/token', { authtoken }); }
  forgetNgrokAuthtoken(): Promise<NgrokTunnelState> { return this.hostRequest('DELETE', '/api/v1/remote-access/ngrok/token'); }
  remoteRoute(): Promise<RemoteRouteState> { return this.hostRequest('GET', '/api/v1/remote-access/route'); }
  /** Switch the way in and keep one on: the Pond starts the new route before stopping the old. */
  chooseRemoteRoute(route: 'built_in' | 'ngrok'): Promise<RemoteRouteState> { return this.hostRequest('PUT', '/api/v1/remote-access/route', { route }); }

  // ── Health ────────────────────────────────────────────────

  health(): Promise<HealthResponse> {
    return this.get("/api/v1/health");
  }

  getSystemInfo(): Promise<{
    hostname: string;
    /** LAN IPv4 for phones that cannot resolve `<hostname>.local`; null without a LAN route. */
    lan_address: string | null;
    /** Tailscale IPv4, reachable from outside the house. Null unless this Pond is on a tailnet. */
    tailnet_address: string | null;
    https_port: number | null;
    tls_spki_sha256: string | null;
    port: number;
    version: string;
    platform: string;
    arch: string;
  }> {
    return this.get("/api/v1/system/info");
  }

  // ── Onboarding ────────────────────────────────────────────

  getOnboardingStatus(): Promise<{
    onboarded: boolean;
    current_step: string;
    steps_completed: number;
    total_steps: number;
  }> {
    return this.get("/api/v1/onboard/status");
  }

  /** `step`: an `OnboardingStep` variant name. Progress is monotonic; an earlier step is a no-op. */
  recordOnboardingStep(
    step: string,
  ): Promise<{
    onboarded: boolean;
    current_step: string;
    steps_completed: number;
    total_steps: number;
  }> {
    return this.post(`/api/v1/onboard/step/${encodeURIComponent(step)}`);
  }

  completeOnboarding(): Promise<{ status: string }> {
    return this.post("/api/v1/onboard/complete");
  }

  /** "Start over": clears progress and re-arms the guard so the wizard shows again. */
  resetOnboarding(): Promise<{
    onboarded: boolean;
    current_step: string;
    steps_completed: number;
    total_steps: number;
  }> {
    // Once set up, a reset from the host needs the host credential (or a token the server checks).
    return this.hostRequest("POST", "/api/v1/onboard/reset");
  }

  /**
   * Wipes this Pond's household data and reopens onboarding. `pondName` must match the Pond's
   * real name exactly, or the server refuses with `ApiError.message === "pond_name_mismatch"`;
   * a held mesh-credit balance refuses with `"payments_held"`.
   */
  factoryReset(pondName: string): Promise<{ routines: Schedule[] }> {
    return this.hostRequest("POST", "/api/v1/admin/factory-reset", { pond_name: pondName });
  }

  /** Which step a reset in progress has reached; poll this while {@link factoryReset} is in flight. */
  factoryResetStatus(): Promise<FactoryResetStatus> {
    return this.hostRequest("GET", "/api/v1/admin/factory-reset/status");
  }

  /** WAV bytes for `text`; throws {@link ApiError} (e.g. 503) when no TTS backend runs. */
  async synthesizeSpeech(text: string): Promise<ArrayBuffer> {
    await this.ensureTokenFresh();
    // The wizard previews voices before any token exists; then only the credential admits it.
    const res = await fetch(`${this.base}/api/v1/tts`, {
      method: "POST",
      headers: this.headers("POST", await this.hostHeaders()),
      body: JSON.stringify({ text, last: true }),
    });
    if (!res.ok) {
      let msg = res.statusText;
      try {
        msg = refusalOf(await res.json(), msg).msg;
      } catch {
        /* ignore */
      }
      throw new ApiError(res.status, msg);
    }
    return res.arrayBuffer();
  }

  // ── Settings ──────────────────────────────────────────────

  getSettings(): Promise<Settings> {
    return this.get("/api/v1/settings");
  }

  /**
   * Send ONLY changed keys (`diffSettings`): each is marked `is_user_set` for good and clobbers
   * other surfaces' writes (docs/developer/settings-defaults-and-user-intent.md). Floats return
   * f32-rounded: fold the sent patch into any baseline; epsilon compares break integers > 2^24.
   */
  updateSettings(patch: Partial<Settings>): Promise<Settings> {
    return this.put("/api/v1/settings", patch);
  }

  // ── Audio devices ─────────────────────────────────────────

  getAudioDevices(): Promise<AudioDeviceStatus> {
    return this.get("/api/v1/audio/devices");
  }

  /** Test every device again and use what works. `chime` makes the speaker test audible. */
  testAudioDevices(chime = false): Promise<AudioDeviceStatus> {
    // A full test can wait on a slow Bluetooth microphone and the voice session's answer.
    return this.post("/api/v1/audio/devices/test", { chime }, 30_000);
  }

  // ── Weather ───────────────────────────────────────────────

  getWeather(): Promise<WeatherApiResponse> {
    return this.get("/api/v1/weather");
  }

  // ── Music ─────────────────────────────────────────────────

  getNowPlaying(): Promise<NowPlayingApiResponse> {
    return this.get("/api/v1/music/now-playing");
  }

  controlMusic(action: MusicControlAction): Promise<{ ok: boolean }> {
    return this.post("/api/v1/music/control", { action });
  }

  // ── Devices ───────────────────────────────────────────────

  listDevices(): Promise<Device[]> {
    return this.get<{ devices: Device[] } | Device[]>("/api/v1/devices").then(
      (r) =>
        Array.isArray(r) ? r : ((r as { devices: Device[] }).devices ?? []),
    );
  }

  registerDevice(req: {
    name: string;
    device_type: string;
    hostname?: string;
    capabilities: string[];
    room_id?: string;
  }): Promise<Device> {
    return this.post<Device>("/api/v1/devices", req);
  }

  /** `name` is also written to the device. Own timeout: the server allows 180s to pair. */
  commissionDevice(
    code: string,
    name?: string,
  ): Promise<{ id: string; name: string; node_id: number }> {
    return this.request(
      "POST",
      "/api/v1/devices/commission",
      name ? { code, name } : { code },
      COMMISSION_TIMEOUT_MS,
    );
  }

  /** Polled while the Matter controller starts up; the settings save does not wait for it. */
  getMatterStatus(): Promise<MatterStatus> {
    return this.get<MatterStatus>("/api/v1/matter/status");
  }

  unregisterDevice(id: string): Promise<void> {
    return this.del(`/api/v1/devices/${encodeURIComponent(id)}`);
  }

  /** Mark a device online ("Turn on" in the Devices UI) — refreshes its heartbeat. */
  markDeviceOnline(id: string): Promise<void> {
    return this.post(`/api/v1/devices/${encodeURIComponent(id)}/heartbeat`, {});
  }

  /**
   * Refreshes this client's registry row, which reads offline five minutes after `last_seen`.
   * Uses `clientId()`: the row is keyed on the handshake id, and any other id refreshes nothing.
   */
  heartbeatSelf(): Promise<void> {
    return this.markDeviceOnline(this.clientId());
  }

  /** Mark a device offline ("Turn off" in the Devices UI). */
  markDeviceOffline(id: string): Promise<void> {
    return this.post(`/api/v1/devices/${encodeURIComponent(id)}/offline`, {});
  }

  /**
   * Save edits from the Devices "Configure" panel (name, hostname, room). With the host
   * credential, because another phone's row is only the host's or that phone's to change.
   * `room_id: null` clears it (shows under "Unassigned"); omit the key to leave it as is.
   */
  updateDevice(
    id: string,
    req: { name: string; hostname?: string; room_id?: string | null },
  ): Promise<Device> {
    return this.hostRequest<Device>("PUT", `/api/v1/devices/${encodeURIComponent(id)}`, req);
  }

  // ── Rooms ─────────────────────────────────────────────────

  listRooms(): Promise<Room[]> {
    return this.get<{ rooms: Room[] }>("/api/v1/rooms").then((r) => r.rooms ?? []);
  }

  createRoom(name: string): Promise<Room> {
    return this.post<Room>("/api/v1/rooms", { name });
  }

  renameRoom(id: string, name: string): Promise<Room> {
    return this.put<Room>(`/api/v1/rooms/${encodeURIComponent(id)}`, { name });
  }

  deleteRoom(id: string): Promise<void> {
    return this.del(`/api/v1/rooms/${encodeURIComponent(id)}`);
  }

  /** Whether an unidentified guest voice may use devices in this room. */
  setRoomGuestAccess(id: string, accessible: boolean): Promise<Room> {
    return this.put<Room>(`/api/v1/rooms/${encodeURIComponent(id)}/guest-access`, { accessible });
  }

  // ── Connections ───────────────────────────────────────────

  /** Every link at once: Wi-Fi, Ethernet, Bluetooth, and whether this caller may change them. */
  getConnections(): Promise<Connections> {
    return this.get("/api/v1/connections");
  }

  /** Scans now, strongest first. Takes a paired token; hidden networks are not listed. */
  scanWifi(): Promise<WifiNetwork[]> {
    return this.request<{ networks: WifiNetwork[] }>(
      "GET",
      "/api/v1/connections/wifi/networks",
      undefined,
      WIFI_SCAN_TIMEOUT_MS,
    ).then((r) => r?.networks ?? []);
  }

  /**
   * Waits for the pond to join. A wrong passphrase answers 422 since contract v1.2, but a v1.1 pond
   * answers 401, which `send` would take for an expired token, re-pair and then repeat the join with
   * the passphrase, so the retry is made here and only for a 401 that is not that refusal.
   */
  async joinWifi(req: WifiJoinRequest): Promise<WifiJoinResult> {
    const headers = await this.hostHeaders();
    const sent = this.token;
    const attempt = () =>
      this.send("POST", "/api/v1/connections/wifi/join", req, WIFI_JOIN_TIMEOUT_MS, true, headers);
    let res: Response;
    try {
      res = await attempt();
    } catch (e) {
      if (!(e instanceof ApiError) || e.status !== 401 || e.message === "wrong_password") throw e;
      await this.reauthenticate(sent);
      res = await attempt();
    }
    return res.json() as Promise<WifiJoinResult>;
  }

  /** Forgetting the network the pond is on needs `confirm`; without it the pond answers `in_use`. */
  forgetWifi(ssid: string, confirm = false): Promise<void> {
    return this.hostRequest<void>(
      "DELETE",
      `/api/v1/connections/wifi/networks/${encodeURIComponent(ssid)}${confirm ? "?confirm=true" : ""}`,
    );
  }

  /** Whether the setup card has been claimed. Never carries its code. */
  getSetupStatus(): Promise<SetupStatus> {
    return this.get("/api/v1/setup/status");
  }

  // ── Mesh ──────────────────────────────────────────────────

  listMeshPeers(): Promise<MeshPeer[]> {
    return this.get<{ peers: MeshPeer[] }>("/api/v1/mesh/peers").then(
      (r) => r?.peers ?? [],
    );
  }

  addMeshPeer(req: {
    peer_id: string;
    trust_scope: "self_owned" | "circle";
    address?: string;
  }): Promise<{ peer_id: string; trust_scope: string }> {
    return this.post("/api/v1/mesh/peers", req);
  }

  removeMeshPeer(peerId: string): Promise<void> {
    return this.del(`/api/v1/mesh/peers/${encodeURIComponent(peerId)}`);
  }

  /** Manual top-up standing in for real Lightning settlement — not built yet. */
  topUpMeshPeer(
    peerId: string,
    amountMillisats: number,
  ): Promise<{ peer_id: string; credit_balance_millisats: number }> {
    return this.post(
      `/api/v1/mesh/peers/${encodeURIComponent(peerId)}/credit`,
      {
        amount_millisats: amountMillisats,
      },
    );
  }

  getMeshSelf(): Promise<MeshSelf> {
    return this.get("/api/v1/mesh/self");
  }

  /** Queried live, never cached (offers can flip between calls); 503 when mesh is off. */
  getMeshPeerCapabilities(peerId: string): Promise<MeshPeerCapabilities> {
    return this.get(
      `/api/v1/mesh/peers/${encodeURIComponent(peerId)}/capabilities`,
    );
  }

  /** Read-only; `MeshSettlementStatus` explains why there is no setter. */
  getMeshSettlementStatus(): Promise<MeshSettlementStatus> {
    return this.get("/api/v1/mesh/settlement");
  }

  // ── Schedules ─────────────────────────────────────────────

  listSchedules(): Promise<Schedule[]> {
    return this.get<Array<Record<string, unknown>>>("/api/v1/schedules").then(
      (items) =>
        (Array.isArray(items) ? items : []).map((t) => {
          // Extract prompt from kind.prompt or legacy payload.prompt
          const kind = t.kind as Record<string, unknown> | undefined;
          const payload = t.payload as Record<string, unknown> | undefined;
          const prompt =
            (kind?.prompt as string) ?? (payload?.prompt as string) ?? "";
          return {
            id: t.id as string,
            name: (t.label ?? t.name ?? "") as string,
            cron: t.cron as string,
            fire_at: t.fire_at as string | null | undefined,
            prompt,
            enabled:
              t.paused !== undefined
                ? !(t.paused as boolean)
                : ((t.enabled as boolean) ?? true),
            timezone: (t.timezone as string) ?? "UTC",
            kind: t.kind as Schedule["kind"],
            last_run: t.last_run as string | undefined,
            next_run: t.next_run as string | undefined,
            created_at: t.created_at as string | undefined,
          };
        }),
    );
  }

  createSchedule(
    body: Omit<Schedule, "id" | "created_at"> & {
      /** Fire once at `cron`'s next occurrence instead of recurring. */
      once?: boolean;
    },
  ): Promise<Schedule> {
    return this.post<Record<string, unknown>>("/api/v1/schedules", {
      name: body.name,
      cron: body.cron,
      prompt: body.prompt,
      timezone: body.timezone ?? "UTC",
      once: body.once ?? false,
    }).then((t) => {
      const kind = t.kind as Record<string, unknown> | undefined;
      const prompt = (kind?.prompt as string) ?? body.prompt;
      return {
        id: t.id as string,
        name: (t.label ?? t.name ?? body.name) as string,
        cron: t.cron as string,
        fire_at: t.fire_at as string | null | undefined,
        prompt,
        enabled: t.paused !== undefined ? !(t.paused as boolean) : true,
        timezone: (t.timezone as string) ?? body.timezone ?? "UTC",
        kind: t.kind as Schedule["kind"],
        created_at: t.created_at as string | undefined,
      };
    });
  }

  deleteSchedule(id: string): Promise<void> {
    return this.del(`/api/v1/schedules/${encodeURIComponent(id)}`);
  }

  async updateSchedule(
    id: string,
    patch: {
      name?: string;
      cron?: string;
      prompt?: string;
      timezone?: string;
      once?: boolean;
    },
  ): Promise<Schedule> {
    const t = await this.put<Record<string, unknown>>(
      `/api/v1/schedules/${encodeURIComponent(id)}`,
      patch,
    );
    const kind = t.kind as Record<string, unknown> | undefined;
    const prompt = (kind?.prompt as string) ?? patch.prompt ?? "";
    return {
      id: t.id as string,
      name: ((t.label ?? t.name) as string) || "",
      cron: t.cron as string,
      fire_at: t.fire_at as string | null | undefined,
      prompt,
      enabled: t.paused !== undefined ? !(t.paused as boolean) : true,
      timezone: (t.timezone as string) ?? "UTC",
      kind: t.kind as Schedule["kind"],
      last_run: t.last_run as string | undefined,
      next_run: t.next_run as string | undefined,
      created_at: t.created_at as string | undefined,
    };
  }

  getScheduleRuns(id: string, limit = 10): Promise<ScheduleRun[]> {
    return this.get<ScheduleRun[]>(
      `/api/v1/schedules/${encodeURIComponent(id)}/runs?limit=${limit}`,
    );
  }

  getUpcomingSchedules(limit = 10): Promise<Schedule[]> {
    return this.get<Schedule[]>(`/api/v1/schedules/upcoming?limit=${limit}`);
  }

  /** Fetch recent runs across all schedules, merged and sorted by start time. */
  async getAllRecentRuns(
    perScheduleLimit = 5,
  ): Promise<Array<ScheduleRun & { schedule_name: string }>> {
    const schedules = await this.listSchedules();
    const runSets = await Promise.all(
      schedules.map(async (s) => {
        try {
          const runs = await this.getScheduleRuns(s.id, perScheduleLimit);
          return runs.map((r) => ({
            ...r,
            schedule_name: s.name || s.label || s.id,
          }));
        } catch {
          return [];
        }
      }),
    );
    return runSets
      .flat()
      .sort((a, b) => (a.started_at < b.started_at ? 1 : -1));
  }

  // ── MCP Apps ──────────────────────────────────────────────

  /** Fetch an MCP App resource by its ui:// URI. Returns the HTML content. */
  async getMcpResource(uri: string): Promise<string> {
    const res = await this.get<{ contents: Array<{ text?: string }> }>(
      `/api/v1/mcp/resources?uri=${encodeURIComponent(uri)}`,
    );
    return res.contents?.[0]?.text ?? "";
  }

  async callTool(
    name: string,
    args: Record<string, unknown>,
  ): Promise<unknown> {
    return this.post<unknown>("/api/v1/mcp/tools/call", {
      name,
      arguments: args,
    });
  }

  /** Runs an MCP tool directly, bypassing the LLM (the Hub actuates devices without a chat turn). */
  async invokeTool(req: {
    server: string;
    tool: string;
    args: Record<string, unknown>;
  }): Promise<{ tool: string; success: boolean; content: string }> {
    return this.post("/api/v1/tools/invoke", {
      server: req.server,
      tool: req.tool,
      args: req.args,
    });
  }

  // ── Usage ─────────────────────────────────────────────────

  getUsageSummary(): Promise<UsageSummary> {
    return this.get<UsageSummary>("/api/v1/usage/summary");
  }

  // ── Memory ────────────────────────────────────────────────

  listMemories(limit = 20): Promise<MemoryFragment[]> {
    return this.get(`/api/v1/memories?limit=${limit}`);
  }

  addMemory(
    content: string,
    tags?: string[],
    segment?: import("./types").MemorySegment,
    importance?: number,
    tier?: import("./types").MemoryTier,
  ): Promise<MemoryFragment> {
    return this.post("/api/v1/memories", {
      content,
      ...(tags !== undefined && { tags }),
      ...(segment !== undefined && { segment }),
      ...(importance !== undefined && { importance }),
      ...(tier !== undefined && { tier }),
    });
  }

  deleteMemory(id: string): Promise<void> {
    return this.del(`/api/v1/memories/${id}`);
  }

  // ── Consolidation ─────────────────────────────────────────

  /** Start manual consolidation. Returns an SSE stream of ConsolidationEvent. */
  async *streamConsolidation(): AsyncGenerator<
    import("./types").ConsolidationEvent
  > {
    const res = await fetch(`${this.base}/api/v1/memory/consolidate`, {
      method: "POST",
      headers: this.headers("POST"),
    });
    if (!res.ok || !res.body) return;
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      const lines = buffer.split("\n");
      buffer = lines.pop() ?? "";
      for (const line of lines) {
        if (!line.startsWith("data: ")) continue;
        const data = line.slice(6).trim();
        if (!data) continue;
        try {
          yield JSON.parse(data) as import("./types").ConsolidationEvent;
        } catch {
          /* skip malformed */
        }
      }
    }
  }

  stopConsolidation(): Promise<void> {
    return this.post("/api/v1/memory/consolidate/stop", {});
  }

  // ── Semantic index ────────────────────────────────────────

  /** No index or embedder answers `indexed: false`, not an error; counts are then absent, not 0. */
  getContextIndexHealth(): Promise<ContextIndexHealth> {
    return this.get<ContextIndexHealth>("/api/v1/context/index/health");
  }

  /**
   * Empties the index for the sweep to re-embed (the fix after an embedder, width or prefix change).
   * Answers once cleared, not when re-embedded: health reads near zero and climbs afterwards.
   */
  rebuildContextIndex(): Promise<ContextIndexRebuild> {
    return this.post<ContextIndexRebuild>("/api/v1/context/index/rebuild", {});
  }

  // ── The inference lane ────────────────────────────────────

  /** What every background job is doing and waiting for. */
  laneStatus(): Promise<LaneStatus> {
    return this.get<LaneStatus>("/api/v1/lane");
  }

  /** Wakes one background job's loop and returns at once; read the outcome from `laneStatus`. */
  runLaneJob(job: string): Promise<LaneRunResult> {
    return this.post<LaneRunResult>(
      `/api/v1/lane/jobs/${encodeURIComponent(job)}/run`,
      {},
    );
  }

  // ── Time and place ────────────────────────────────────────

  /** Every IANA zone with today's offset. Public: the wizard needs it. */
  listTimeZones(): Promise<{ zones: ZoneChoice[] }> {
    return this.get<{ zones: ZoneChoice[] }>("/api/v1/time/zones");
  }

  /** Locates the pond, cheapest source first; server-side so onboarding and Settings share it. */
  detectLocation(hints: {
    system_zone?: string;
    typed_name?: string;
    latitude?: number;
    longitude?: number;
  }): Promise<DetectedPlace> {
    return this.post<DetectedPlace>("/api/v1/location/detect", hints);
  }

  // ── Connected accounts ────────────────────────────────────

  /** Sources this session's speaker may see; scoped server-side, never filtered here. */
  listContextSources(sessionId: string): Promise<{ sources: ContextSource[] }> {
    return this.get(
      `/api/v1/context/sources?session_id=${encodeURIComponent(sessionId)}`,
    );
  }

  /** Sends no owner: the server derives it from session and device; a client-set owner is a hole. */
  connectContextSource(input: {
    kind: string;
    provider: string;
    sessionId: string;
    credentials?: { username: string; password: string; baseUrl?: string };
  }): Promise<{ id: string; kind: string; profile_id: string }> {
    return this.post("/api/v1/context/sources", {
      kind: input.kind,
      provider: input.provider,
      session_id: input.sessionId,
      ...(input.credentials
        ? {
            credentials: {
              username: input.credentials.username,
              password: input.credentials.password,
              ...(input.credentials.baseUrl
                ? { base_url: input.credentials.baseUrl }
                : {}),
            },
          }
        : {}),
    });
  }

  /** Items read from connected sources, newest first. Keyword search: people recall exact words. */
  listContextItems(
    sessionId: string,
    query?: string,
    limit = 200,
  ): Promise<{ items: ContextItem[] }> {
    const q = query?.trim() ? `&q=${encodeURIComponent(query.trim())}` : "";
    return this.get(
      `/api/v1/context/items?session_id=${encodeURIComponent(sessionId)}&limit=${limit}${q}`,
    );
  }

  /** Correct a memory's wording, keeping its identity. */
  updateMemory(id: string, content: string): Promise<void> {
    return this.put(`/api/v1/memories/${encodeURIComponent(id)}`, { content });
  }

  /** Syncs all accounts now rather than at the half-hourly sweep, reporting what the pass did. */
  syncContextSources(): Promise<AccountSyncSummary> {
    // Several round trips to third-party servers; the 30s default would fail a pass still running.
    return this.post("/api/v1/context/sync", {}, 120_000);
  }

  /** Disconnect a source. Its items go with it, and the reply says how many. */
  disconnectContextSource(
    id: string,
    sessionId: string,
  ): Promise<{ removed: number }> {
    return this.del(
      `/api/v1/context/sources/${encodeURIComponent(id)}?session_id=${encodeURIComponent(sessionId)}`,
    );
  }

  // ── Conversation titles ───────────────────────────────────

  /** Retitles now; slow (one model call per rename before it answers). Hand-typed names are kept. */
  retitleSessions(): Promise<RetitleResult> {
    return this.post("/api/v1/sessions/retitle", {});
  }

  /** Unlike the sweep, replaces even a fitting or hand-typed name: asking is consent. */
  retitleSession(sessionId: string): Promise<RetitleOneResult> {
    return this.post(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/retitle`,
      {},
    );
  }

  // ── Skills ────────────────────────────────────────────────

  listSkills(all = false): Promise<UserSkill[]> {
    return this.get(`/api/v1/skills${all ? "?all=true" : ""}`);
  }

  addSkill(
    name: string,
    description: string,
    content: string,
    icon = "sparkles",
  ): Promise<UserSkill> {
    return this.post("/api/v1/skills", { name, description, content, icon });
  }

  toggleSkill(id: string, currentEnabled: boolean): Promise<UserSkill> {
    return this.put(`/api/v1/skills/${id}`, { active: !currentEnabled });
  }

  updateSkill(
    id: string,
    patch: {
      name?: string;
      description?: string;
      content?: string;
      icon?: string;
    },
  ): Promise<UserSkill> {
    return this.put(`/api/v1/skills/${id}`, patch);
  }

  removeSkill(id: string): Promise<void> {
    return this.del(`/api/v1/skills/${id}`);
  }

  // ── Auth / Handshake ─────────────────────────────────────────

  /** Token-less, bypassing `request()`, so refresh and pairing cannot recurse. */
  private async handshakeFetch<T>(
    method: string,
    path: string,
    body?: unknown,
    hostOnly = false,
  ): Promise<T> {
    const res = await fetch(`${this.base}${path}`, {
      method,
      headers: {
        "Content-Type": "application/json",
        ...(hostOnly ? await this.hostHeaders() : {}),
      },
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    if (!res.ok) {
      // The server's `{error}` names the refusal, e.g. `host_credential_required`.
      const error = await res
        .json()
        .then((b: { error?: unknown }) => (typeof b.error === "string" ? b.error : null))
        .catch(() => null);
      throw new ApiError(res.status, error ?? res.statusText);
    }
    return res.json() as Promise<T>;
  }

  /** HMAC-SHA256(pairingCode, challenge ‖ clientId) → lowercase hex (Web Crypto). */
  private async computeMac(
    code: string,
    challengeB64: string,
    clientId: string,
  ): Promise<string> {
    const enc = new TextEncoder();
    const challenge = Uint8Array.from(atob(challengeB64), (c) =>
      c.charCodeAt(0),
    );
    const idBytes = enc.encode(clientId);
    const msg = new Uint8Array(challenge.length + idBytes.length);
    msg.set(challenge);
    msg.set(idBytes, challenge.length);
    const key = await crypto.subtle.importKey(
      "raw",
      enc.encode(code),
      { name: "HMAC", hash: "SHA-256" },
      false,
      ["sign"],
    );
    const sig = await crypto.subtle.sign("HMAC", key, msg);
    return Array.from(new Uint8Array(sig))
      .map((b) => b.toString(16).padStart(2, "0"))
      .join("");
  }

  /** Auto-pairs via the host-only pairing-code endpoint (loopback plus the host credential). */
  async pair(clientId?: string): Promise<HandshakeResponse> {
    clientId = clientId ?? this.clientId();
    // If the startup code (10 min) lapsed, mint one; both endpoints are host-only.
    let pc = await this.handshakeFetch<PairingCodeResponse>(
      "GET",
      "/api/v1/handshake/pairing-code",
      undefined,
      true,
    );
    if (!pc.code) {
      pc = await this.handshakeFetch<PairingCodeResponse>(
        "POST",
        "/api/v1/handshake/pairing-code",
        undefined,
        true,
      );
    }
    if (!pc.code) {
      throw new ApiError(
        409,
        "could not obtain a pairing code from the local server",
      );
    }
    const init = await this.handshakeFetch<ChallengeResponse>(
      "POST",
      "/api/v1/handshake/init",
      {
        client_id: clientId,
        client_type: "desktop",
        client_version: "1.0.0",
      },
    );
    const mac = await this.computeMac(pc.code, init.challenge, clientId);
    const res = await this.handshakeFetch<HandshakeResponse>(
      "POST",
      "/api/v1/handshake/verify",
      {
        challenge_id: init.challenge_id,
        mac,
        device_name: this.deviceName,
      },
    );
    if (res.accepted && res.session_token) {
      this.refreshToken = res.refresh_token ?? null;
      this.setToken(res.session_token, res.expires_at ?? null); // persists all three
    }
    return res;
  }

  /**
   * Re-auth after the server rejected `rejected`, coalesced: concurrent 401s share one re-pair.
   * A newer session, held here or stored by another tab, is used instead of re-pairing, since
   * pairing rotates the session every tab shares. A browser tab whose host credential was refused
   * stays refused until another tab stores a session, rather than asking again on every 401.
   */
  private reauthenticate(rejected: string | null): Promise<string | null> {
    if (this.reauthPromise) return this.reauthPromise;
    this.reauthPromise = (async () => {
      if (this.token && this.token !== rejected) return this.token;
      const stored = PondApiClient.storedSession();
      if (stored && stored !== rejected) {
        this.loadPersistedTokens();
        console.info("[auth] a rejected token is already replaced by another tab's session", {
          kind: "session_adopted",
        });
        return this.token;
      }
      this.forgetSession(rejected); // forces connect() past its "still-valid token" path
      if (this.signInRefusal) throw this.signInRefusal;
      try {
        return await this.connect();
      } catch (e) {
        if (isSignInRequired(e) && !isDesktopShell()) {
          this.signInRefusal = e as ApiError;
          console.warn("[auth] the Pond refused this tab's host credential; sign-in is needed", {
            kind: "sign_in_required",
          });
          this.signInListeners.forEach((l) => l(true));
        }
        throw e;
      }
    })().finally(() => {
      this.reauthPromise = null;
    });
    return this.reauthPromise;
  }

  /** Valid stored token, else a refresh, else a fresh pair. Resolves to the session token or null. */
  async connect(clientId?: string): Promise<string | null> {
    clientId = clientId ?? this.clientId();
    if (
      this.token &&
      this.tokenExpiresAt &&
      Date.now() < this.tokenExpiresAt - 60_000
    ) {
      return this.token;
    }
    // A refresh token lasts 30 days and needs no pairing code.
    if (this.refreshToken) {
      try {
        const r = await this.handshakeFetch<HandshakeResponse>(
          "POST",
          "/api/v1/handshake/refresh",
          {
            refresh_token: this.refreshToken,
          },
        );
        if (r.accepted && r.session_token) {
          this.refreshToken = r.refresh_token ?? this.refreshToken;
          this.setToken(r.session_token, r.expires_at ?? null);
          return r.session_token;
        }
      } catch {
        /* fall through to a fresh pair */
      }
    }
    const res = await this.pair(clientId);
    return res.accepted ? res.session_token : null;
  }

  // ── Pairing ───────────────────────────────────────────────

  /** Return the current unexpired pairing code, or null if none is active. Host-only. */
  getPairingCode(): Promise<PairingCodeResponse> {
    return this.handshakeFetch<PairingCodeResponse>(
      "GET",
      "/api/v1/handshake/pairing-code",
      undefined,
      true,
    );
  }

  /**
   * Issue a fresh pairing code, replacing any existing one. Host-only.
   *
   * `binding` decides whose the device that pairs with it becomes. Omitted, the Pond decides: a
   * household of one binds to that member, any other binds to nobody.
   */
  issuePairingCode(binding?: PairingCodeBinding): Promise<PairingCodeResponse> {
    return this.handshakeFetch<PairingCodeResponse>(
      "POST",
      "/api/v1/handshake/pairing-code",
      binding,
      true,
    );
  }

  // ── Models ────────────────────────────────────────────────

  listModels(): Promise<ModelEntry[]> {
    // The backend groups entries by category: { gguf: [...], llamafile: [...], tts: [...], ... }.
    return this.get<ModelEntry[] | Record<string, unknown[]>>(
      "/api/v1/models",
    ).then((r) => {
      if (Array.isArray(r)) return r;
      const entries: ModelEntry[] = [];
      for (const [category, items] of Object.entries(r)) {
        for (const item of items as Record<string, unknown>[]) {
          entries.push({
            id: (item.id as string | undefined) || `${category}/${item.name as string}`,
            provider: category,
            name: item.name as string,
            // Kokoro descriptions are sentences, so title from the id (af_heart -> Af_Heart).
            display_name:
              ((item.category as string | undefined) ?? category) ===
              "tts_kokoro"
                ? voiceTitle(item.name as string)
                : ((item.description as string | undefined) ??
                  (item.name as string)),
            is_active: (item.active as boolean | undefined) ?? false,
            ram_estimate_mb: item.ram_estimate_mb as number | undefined,
            recommended_role: item.recommended_role as string | undefined,
            context_length:
              (item.context_length as number | null | undefined) ?? undefined,
            quantization:
              (item.quantization as string | null | undefined) ?? undefined,
            downloaded: item.downloaded as boolean | undefined,
            description: item.description as string | undefined,
            size_mb: item.size_mb as number | undefined,
            category: (item.category as string | undefined) ?? category,
            filename: item.filename as string | undefined,
            url: item.url as string | undefined,
            asr_language: item.asr_language as string | undefined,
            asr_size: item.asr_size as string | undefined,
            tts_engine: item.tts_engine as string | undefined,
            config_filename: item.config_filename as string | undefined,
            title: (item.title as string | undefined) || undefined,
            engine: (item.engine as ModelEngine | null | undefined) ?? undefined,
            provenance: item.provenance as ModelEntry["provenance"],
            kind: item.kind as ModelEntry["kind"],
            acquire: item.acquire as ModelEntry["acquire"],
            recommended:
              (item.recommended as ModelEntry["recommended"] | null | undefined) ?? undefined,
            companions: (item.companions as ModelEntry["companions"] | undefined) ?? [],
            roles: item.roles as ModelEntry["roles"],
            section: item.section as ModelEntry["section"],
          });
        }
      }
      return entries;
    });
  }

  /** Applies saved voice settings to the running engine (built at boot), fetching missing voices. */
  applyTtsSettings(patch?: {
    voice?: string;
    speed?: number;
    quality?: string;
  }): Promise<{
    voice: string;
    speed: number;
    quality: string;
    downloaded_voice: boolean;
    downloaded_weights: boolean;
    engine_reloaded: boolean;
    installed_voices: string[];
  }> {
    return this.post("/api/v1/voice/tts/apply", patch ?? {});
  }

  getModelCapabilities(): Promise<import("./types").ModelCapabilities> {
    return this.get("/api/v1/models/capabilities");
  }

  getMemoryStatus(): Promise<ModelMemoryStatus> {
    return this.get("/api/v1/models/memory-status");
  }

  /** What the batch memory-extraction engine is doing, and why it is not. */
  getExtractionStatus(): Promise<import("./types").ExtractionStatus> {
    return this.get("/api/v1/memories/extraction-status");
  }

  /** Prefix warm-up status — is the pond ready for a first message yet. */
  getWarmupStatus(): Promise<import("./types").WarmupStatus> {
    return this.get("/api/v1/warmup");
  }

  /** Picture support for the active chat model — see `useVisionStatus`. */
  getVisionStatus(): Promise<import("./types").VisionStatus> {
    return this.get("/api/v1/models/vision-status");
  }

  getActiveRoles(): Promise<ModelActiveRoles> {
    // ASR/TTS roles may come as { model_id: "provider/name" } instead of { provider, model }.
    return this.get<Record<string, unknown>>(
      "/api/v1/models/active-roles",
    ).then((raw) => {
      function normalize(
        r: unknown,
        keepProvider = false,
      ): { provider: string; model: string } | null {
        if (!r || typeof r !== "object") return null;
        const obj = r as Record<string, unknown>;
        if (obj.provider && obj.model)
          return {
            provider: obj.provider as string,
            model: obj.model as string,
          };
        // A slot that reports its own provider and model (conversation) says nothing is chosen
        // when they are empty; an assignment that outlived the setting does not say otherwise.
        const reportsPair = typeof obj.provider === "string" && typeof obj.model === "string";
        // Memory runs on its provider's built-in model while none is named.
        if (keepProvider && reportsPair && obj.provider)
          return { provider: obj.provider as string, model: "" };
        if (reportsPair) return null;
        if (typeof obj.model_id === "string" && obj.model_id.includes("/")) {
          const [provider, ...rest] = obj.model_id.split("/");
          return { provider, model: rest.join("/") };
        }
        return null;
      }
      return {
        chat: normalize(raw.chat),
        tool: raw.tool ?? null,
        asr: normalize(raw.asr),
        tts: normalize(raw.tts),
        embedding: normalize(raw.embedding, true),
      } as ModelActiveRoles;
    });
  }

  activateModel(provider: string, name: string, role: string): Promise<void> {
    return this.post(
      `/api/v1/models/${encodeURIComponent(provider)}/${encodeURIComponent(name)}/activate`,
      { role },
    );
  }

  // ── Suggestions (proactive proposals) ─────────────────────
  // Session id is required, never defaulted: a default resolves to the whole household.

  listProposals(sessionId: string): Promise<ProposalList> {
    return this.get<ProposalList>(
      `/api/v1/proposals?session_id=${encodeURIComponent(sessionId)}`,
    );
  }

  /** `sessionId` is optional (null on a cold launch); passing one narrows the audience to personal. */
  listSuggestions(sessionId?: string | null): Promise<SuggestionList> {
    const q = sessionId ? `?session_id=${encodeURIComponent(sessionId)}` : "";
    return this.get<SuggestionList>(`/api/v1/suggestions${q}`);
  }

  decideProposal(
    id: string,
    sessionId: string,
    decision: ProposalDecision,
  ): Promise<unknown> {
    return this.post(`/api/v1/proposals/${encodeURIComponent(id)}/decide`, {
      session_id: sessionId,
      decision,
    });
  }

  // ── Linking this dashboard to its member ─────────────────

  /** Whose this dashboard is, any link it waits on, and whom it may ask while it is nobody's. */
  dashboardLink(): Promise<DashboardLink> {
    return this.get<DashboardLink>("/api/v1/devices/self/link");
  }

  /** Ask to become `profileId`'s; that member approves on a phone of theirs. */
  requestDashboardLink(profileId: string): Promise<DashboardLinkRequested> {
    return this.post<DashboardLinkRequested>("/api/v1/devices/self/link", { profile_id: profileId });
  }

  // ── Sessions ──────────────────────────────────────────────

  /** `surfaces` narrows to where conversations started; `unknown` matches rows with none. */
  listSessions(surfaces?: readonly string[]): Promise<SessionSummary[]> {
    const qs = surfaces && surfaces.length > 0 ? `?surface=${encodeURIComponent(surfaces.join(","))}` : "";
    return this.get<{ sessions: SessionSummary[] } | SessionSummary[]>(
      `/api/v1/sessions${qs}`,
    ).then((r) =>
      Array.isArray(r)
        ? r
        : ((r as { sessions: SessionSummary[] }).sessions ?? []),
    );
  }

  /** `limit` without `offset` returns the N most recent messages, not the oldest page. */
  getSessionMessages(
    sessionId: string,
    limit?: number,
  ): Promise<SessionMessage[]> {
    const qs =
      limit != null ? `?limit=${encodeURIComponent(String(limit))}` : "";
    return this.get<
      | { messages: Array<Record<string, unknown>> }
      | Array<Record<string, unknown>>
    >(`/api/v1/sessions/${encodeURIComponent(sessionId)}/messages${qs}`).then(
      (r) => {
        const raw = Array.isArray(r)
          ? r
          : ((r as { messages: Array<Record<string, unknown>> }).messages ??
            []);
        return raw.map(
          (m): SessionMessage =>
            ({
              id: m.id as string,
              session_id: m.session_id as string,
              role: m.role as SessionMessage["role"],
              content: (m.content as string) ?? "",
              created_at: m.created_at as string,
              tool_calls: m.tool_calls as SessionMessageToolCall[] | undefined,
              tool_call_id: m.tool_call_id as string | undefined,
              images: m.images as SessionMessage["images"],
              // As sent: absent and `[]` mean different things.
              thinking: m.thinking as SessionMessage["thinking"],
              transient: m.transient === true ? true : undefined,
              liked: m.liked as boolean | null | undefined,
              correction: m.correction as ReplyCorrection | undefined,
              note: m.note as SessionMessage["note"],
            }) satisfies Record<keyof SessionMessage, unknown>,
        );
      },
    );
  }

  /** 409 means the offer was already answered: reload the conversation. */
  answerOffer(sessionId: string, messageId: string, take: boolean): Promise<OfferAnswer> {
    return this.post(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/messages/${encodeURIComponent(messageId)}/offer`,
      { take },
    );
  }

  // ── Pairing lock ──────────────────────────────────────────

  /** The writes and the request list answer 403 to a caller that is not a member's paired device. */
  getPairingLock(): Promise<PairingLock> { return this.get("/api/v1/pairing/lock"); }
  setPairingLock(locked: boolean): Promise<PairingLock> { return this.put("/api/v1/pairing/lock", { locked }); }
  setRecoveryPin(pin: string): Promise<void> { return this.put("/api/v1/pairing/recovery-pin", { pin }); }
  clearRecoveryPin(): Promise<void> { return this.del("/api/v1/pairing/recovery-pin"); }
  listPairingRequests(): Promise<{ requests: PairingRequest[] }> { return this.get("/api/v1/pairing/requests"); }
  approvePairingRequest(id: string): Promise<void> { return this.post(`/api/v1/pairing/requests/${encodeURIComponent(id)}/approve`); }
  declinePairingRequest(id: string): Promise<void> { return this.post(`/api/v1/pairing/requests/${encodeURIComponent(id)}/decline`); }

  /** Needs My Pond unlocked on a member's device: a locked or non-member caller gets 403. */
  getReliability(days: number): Promise<ReliabilityReport> {
    return this.get(`/api/v1/admin/reliability?days=${encodeURIComponent(String(days))}`);
  }

  renameSession(sessionId: string, title: string): Promise<void> {
    return this.patch(`/api/v1/sessions/${encodeURIComponent(sessionId)}`, {
      title,
    });
  }

  deleteSession(sessionId: string): Promise<void> {
    return this.del(`/api/v1/sessions/${encodeURIComponent(sessionId)}`);
  }

  /** Refusals (e.g. "cooling_down") resolve normally and are common: render the reason. */
  compactSession(sessionId: string): Promise<CompactionReport> {
    return this.post(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/compact`,
    );
  }

  /** Deletes this message and all later ones: the primitive behind "edit" and "refresh". */
  deleteMessagesFrom(sessionId: string, messageId: string): Promise<void> {
    return this.del(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/messages/${encodeURIComponent(messageId)}`,
    );
  }

  /** Like (`true`), dislike (`false`) or clear (`null`) a message's training feedback. */
  setMessageFeedback(
    sessionId: string,
    messageId: string,
    liked: boolean | null,
  ): Promise<void> {
    return this.put(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/messages/${encodeURIComponent(messageId)}/feedback`,
      { liked },
    );
  }

  /** Correct a reply in one line; Goose keeps it as a lesson, replacing an earlier one. */
  correctReply(
    sessionId: string,
    messageId: string,
    text: string,
  ): Promise<{ correction: ReplyCorrection }> {
    return this.put(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/messages/${encodeURIComponent(messageId)}/correction`,
      { text },
    );
  }

  /** Undo a reply's correction, taking away the lesson Goose kept. The vote stays. */
  undoReplyCorrection(sessionId: string, messageId: string): Promise<void> {
    return this.del(
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/messages/${encodeURIComponent(messageId)}/correction`,
    );
  }

  // ── Prompts ───────────────────────────────────────────────

  listPrompts(): Promise<PromptTemplate[]> {
    return this.get("/api/v1/prompts");
  }

  getPrompt(name: string): Promise<PromptTemplate> {
    return this.get(`/api/v1/prompts/${name}`);
  }

  /** Omitting `description` keeps the stored one; pass it only to change it. */
  updatePrompt(
    name: string,
    content: string,
    description?: string,
  ): Promise<PromptTemplate> {
    return this.put(`/api/v1/prompts/${name}`, {
      content,
      ...(description === undefined ? {} : { description }),
    });
  }

  resetPrompt(name: string): Promise<PromptTemplate> {
    return this.post(`/api/v1/prompts/${name}/reset`);
  }

  listTools(): Promise<AgentTool[]> {
    return this.get("/api/v1/agent/tools");
  }

  // ── Recipes ───────────────────────────────────────────────

  listRecipes(): Promise<AgentRecipe[]> {
    return this.get("/api/v1/recipes");
  }

  getRecipe(name: string): Promise<AgentRecipe> {
    return this.get(`/api/v1/recipes/${name}`);
  }

  createRecipe(req: {
    name: string;
    description?: string;
    yaml: string;
  }): Promise<AgentRecipe> {
    return this.post("/api/v1/recipes", {
      name: req.name,
      description: req.description ?? "",
      yaml: req.yaml,
    });
  }

  updateRecipe(
    id: string,
    patch: { description?: string; yaml?: string; active?: boolean },
  ): Promise<AgentRecipe> {
    return this.put(`/api/v1/recipes/${encodeURIComponent(id)}`, patch);
  }

  removeRecipe(id: string): Promise<void> {
    return this.del(`/api/v1/recipes/${encodeURIComponent(id)}`);
  }

  /** This conversation's long tasks, newest first; without a session, every task the caller reaches. 404 on an older pond. */
  async listLongTasks(sessionId?: string | null): Promise<LongTask[]> {
    const query = sessionId ? `?session_id=${encodeURIComponent(sessionId)}` : "";
    const r = await this.get<LongTask[] | undefined>(`/api/v1/long-tasks${query}`);
    return Array.isArray(r) ? r : [];
  }

  /**
   * Whether the pond can run deep research for this caller. `null` from an older pond, which has no
   * such route (or answers a page that is not JSON), so the caller hides the item rather than guess.
   */
  async getDeepResearchAvailability(): Promise<DeepResearchAvailability | null> {
    let answer: unknown;
    try {
      answer = await this.get<unknown>("/api/v1/long-tasks/deep-research");
    } catch (e) {
      if (e instanceof ApiError && (e.status === 404 || e.status === 405 || e.status === 501)) return null;
      throw e;
    }
    if (typeof answer !== "object" || answer === null) return null;
    const { available, reason } = answer as { available?: unknown; reason?: unknown };
    if (available === true) return { available: true };
    // Any reason but "unidentified", including one a newer pond adds, hides the item.
    if (available === false) return { available: false, reason: reason === "unidentified" ? "unidentified" : "off" };
    return null;
  }

  /** One task, its steps and its artifacts. 404 for a task the caller does not reach. */
  getLongTask(id: string): Promise<LongTask> {
    return this.get(`/api/v1/long-tasks/${encodeURIComponent(id)}`);
  }

  /**
   * A task's whole report, joined from its sections. `null` from an older pond, which has no such
   * route (a 404 that says nothing in JSON, or a 405) or answers something that is not a report.
   * A 403 or a 404 with the pond's own sentence is a refusal, and throws.
   */
  async getLongTaskReport(id: string): Promise<LongTaskReport | null> {
    let answer: unknown;
    try {
      answer = await this.get<unknown>(`/api/v1/long-tasks/${encodeURIComponent(id)}/report`);
    } catch (e) {
      if (e instanceof ApiError && (e.status === 405 || (e.status === 404 && !hasErrorSentence(e.body)))) return null;
      throw e;
    }
    return readReport(answer, id);
  }

  /**
   * The report as a file. Fetched here because the route needs the bearer token, which a plain
   * link can't send. `filename` is the pond's, when the browser lets the page read its header.
   */
  async getLongTaskExport(id: string, format: LongTaskExportFormat): Promise<{ blob: Blob; filename: string | null }> {
    const res = await this.send("GET", `/api/v1/long-tasks/${encodeURIComponent(id)}/export?format=${format}`, undefined, 60_000);
    return { blob: await res.blob(), filename: filenameFromDisposition(res.headers.get("content-disposition")) };
  }

  /** A report picture's bytes. Fetched here because the route needs the bearer token, which an `<img>` can't send. */
  async getReportImage(src: string): Promise<Blob> {
    if (!isReportImagePath(src)) throw new Error("Not a picture the pond keeps.");
    const res = await this.send("GET", src);
    return res.blob();
  }

  /** The caller's own watches; an empty list for a device that is not a household member's. */
  listWebWatches(): Promise<WebWatch[]> {
    return this.get("/api/v1/web-watches");
  }

  /** One watch with its items and its 50 newest changes. 404 for one that is not the caller's. */
  getWebWatch(id: string): Promise<WebWatchDetail> {
    return this.get(`/api/v1/web-watches/${encodeURIComponent(id)}`);
  }

  /** Answers the watch as it now is. */
  editWebWatch(id: string, edit: WebWatchEdit): Promise<WebWatch> {
    return this.patch(`/api/v1/web-watches/${encodeURIComponent(id)}`, edit);
  }

  async deleteWebWatch(id: string): Promise<void> {
    await this.del(`/api/v1/web-watches/${encodeURIComponent(id)}`);
  }

  /** The caller's cards and the household's shared ones. */
  listSavedItems(filter: { collection?: string; kind?: SavedKind } = {}): Promise<SavedItem[]> {
    const query = new URLSearchParams();
    if (filter.collection) query.set("collection", filter.collection);
    if (filter.kind) query.set("kind", filter.kind);
    const qs = query.toString();
    return this.get(`/api/v1/saved-items${qs ? `?${qs}` : ""}`);
  }

  listSavedCollections(): Promise<SavedCollection[]> {
    return this.get("/api/v1/saved-items/collections");
  }

  /** 409 once the member keeps the most cards they may. */
  createSavedItem(card: NewSavedItem): Promise<SavedItem> {
    return this.post("/api/v1/saved-items", card);
  }

  /** 404 for a card that is not the caller's: only its owner changes it. */
  editSavedItem(id: string, edit: SavedItemEdit): Promise<SavedItem> {
    return this.patch(`/api/v1/saved-items/${encodeURIComponent(id)}`, edit);
  }

  async deleteSavedItem(id: string): Promise<void> {
    await this.del(`/api/v1/saved-items/${encodeURIComponent(id)}`);
  }

  /** "Watch price": a watch on a saved listing's or place's link, or the one already on it. */
  watchSavedItem(id: string, body: { max_price?: number; every_hours?: number } = {}): Promise<WebWatch> {
    return this.post(`/api/v1/saved-items/${encodeURIComponent(id)}/watch`, body);
  }

  // Every `/me` call acts for the calling device's member, else the household's only one; any
  // other caller is refused with 409 (`isUnknownCaller` in `mygoose/caller.ts`).

  /** Candidates and active anchors, each with its deliverables, open questions and open job. */
  async listAnchors(): Promise<Anchor[]> {
    const answer = await this.get<{ anchors?: Anchor[] }>("/api/v1/me/anchors");
    return answer.anchors ?? [];
  }

  /** One anchor whole: its open questions and its job's steps too. */
  getAnchor(id: string): Promise<Anchor> {
    return this.get(`/api/v1/me/anchors/${encodeURIComponent(id)}`);
  }

  /** 201 for a new one; 200 with the one already called that. */
  addAnchor(anchor: NewAnchor): Promise<Anchor> {
    return this.post("/api/v1/me/anchors", anchor);
  }

  confirmAnchor(id: string): Promise<Anchor> {
    return this.post(`/api/v1/me/anchors/${encodeURIComponent(id)}/confirm`, {});
  }

  /** A candidate only; an anchor already said yes to is stopped instead. */
  async dismissAnchor(id: string): Promise<void> {
    await this.post(`/api/v1/me/anchors/${encodeURIComponent(id)}/dismiss`, {});
  }

  async stopAnchor(id: string, stop: StopAnchor): Promise<void> {
    await this.post(`/api/v1/me/anchors/${encodeURIComponent(id)}/stop`, stop);
  }

  /** Replaces who the anchor is shared with; the pond leaves its owner out. */
  shareAnchor(id: string, profileIds: string[]): Promise<Anchor> {
    return this.put(`/api/v1/me/anchors/${encodeURIComponent(id)}/shares`, { profile_ids: profileIds });
  }

  getDeliverable(id: string): Promise<Deliverable> {
    return this.get(`/api/v1/me/deliverables/${encodeURIComponent(id)}`);
  }

  /** Queues a refresh ahead of the engine's own work, or finds the one already open. */
  refreshDeliverable(id: string): Promise<{ state: "queued" | "running" }> {
    return this.post(`/api/v1/me/deliverables/${encodeURIComponent(id)}/refresh`, {});
  }

  async rejectDeliverable(id: string, rejection: RejectDeliverable): Promise<void> {
    await this.post(`/api/v1/me/deliverables/${encodeURIComponent(id)}/reject`, rejection);
  }

  async markDeliverableSeen(id: string): Promise<void> {
    await this.post(`/api/v1/me/deliverables/${encodeURIComponent(id)}/seen`, {});
  }

  /** The body as a Markdown file. Fetched here because the route needs the bearer token. */
  async getDeliverableFile(id: string): Promise<{ blob: Blob; filename: string | null }> {
    const res = await this.send("GET", `/api/v1/me/deliverables/${encodeURIComponent(id)}/file`);
    return { blob: await res.blob(), filename: filenameFromDisposition(res.headers.get("content-disposition")) };
  }

  /** New and saved cards, newest set first, and where the next set is. */
  async listIdeaCards(): Promise<IdeaCardSet> {
    const answer = await this.get<Partial<IdeaCardSet>>("/api/v1/me/idea-cards");
    return { cards: answer.cards ?? [], set: answer.set ?? { state: "none", made_at: null } };
  }

  refreshIdeaCards(): Promise<{ state: IdeaCardSetState }> {
    return this.post("/api/v1/me/idea-cards/refresh", {});
  }

  /** Carries out the card's own action and marks it done. */
  doIdeaCard(id: string): Promise<IdeaCardDone> {
    return this.post(`/api/v1/me/idea-cards/${encodeURIComponent(id)}/do`, {});
  }

  /** Finds or makes the card's plan and queues its first deliverable, whatever the card's action. */
  goDeeperOnIdeaCard(id: string): Promise<IdeaCardDeeper> {
    return this.post(`/api/v1/me/idea-cards/${encodeURIComponent(id)}/deeper`, {});
  }

  saveIdeaCard(id: string): Promise<IdeaCard> {
    return this.post(`/api/v1/me/idea-cards/${encodeURIComponent(id)}/save`, {});
  }

  unsaveIdeaCard(id: string): Promise<IdeaCard> {
    return this.post(`/api/v1/me/idea-cards/${encodeURIComponent(id)}/unsave`, {});
  }

  async dismissIdeaCard(id: string, dismissal: IdeaCardDismissal): Promise<void> {
    await this.post(`/api/v1/me/idea-cards/${encodeURIComponent(id)}/dismiss`, dismissal);
  }

  /** Open and waiting batches, newest first; `sessionId` narrows them to one chat's. */
  async listQuestionBatches(sessionId?: string): Promise<QuestionBatch[]> {
    const query = sessionId ? `?session_id=${encodeURIComponent(sessionId)}` : "";
    const answer = await this.get<{ batches?: QuestionBatch[] }>(`/api/v1/me/questions${query}`);
    return answer.batches ?? [];
  }

  /** Answers several questions of a batch at once; a waiting chat turn carries on with them. */
  async answerQuestionBatch(batchId: string, answers: BatchAnswer[]): Promise<void> {
    await this.post(`/api/v1/me/questions/batches/${encodeURIComponent(batchId)}/answer`, { answers });
  }

  /** "Done": go ahead with what Goose has; the batch's open questions are passed on. */
  async questionsEnough(batchId: string): Promise<void> {
    await this.post(`/api/v1/me/questions/batches/${encodeURIComponent(batchId)}/enough`, {});
  }

  async answerQuestion(id: string, answer: QuestionAnswer): Promise<void> {
    await this.post(`/api/v1/me/questions/${encodeURIComponent(id)}/answer`, answer);
  }

  /** The asker's own questions only: a member an anchor is shared with may answer, not skip. */
  async skipQuestion(id: string): Promise<void> {
    await this.post(`/api/v1/me/questions/${encodeURIComponent(id)}/skip`, {});
  }

  async listEngineJobs(limit = 30): Promise<EngineLogJob[]> {
    const answer = await this.get<{ jobs?: EngineLogJob[] }>(`/api/v1/me/engine/jobs?limit=${limit}`);
    return answer.jobs ?? [];
  }

  listFacts(): Promise<FactSheet> {
    return this.get("/api/v1/me/facts");
  }

  /** Answers the whole sheet; writing a removed line again brings it back. */
  addFact(category: FactCategory, fact: string): Promise<FactSheet> {
    return this.post("/api/v1/me/facts", { category, fact });
  }

  /** Rewording a line makes it the member's own. 409 when another line already says that. */
  changeFact(id: string, patch: FactPatch): Promise<FactLine> {
    return this.patch(`/api/v1/me/facts/${encodeURIComponent(id)}`, patch);
  }

  /** Removed for good: no rebuild learns it again, and it goes on the don't-list. */
  async removeFact(id: string): Promise<void> {
    await this.del(`/api/v1/me/facts/${encodeURIComponent(id)}`);
  }

  rebuildFacts(): Promise<{ state: string }> {
    return this.post("/api/v1/me/facts/rebuild", {});
  }

  async listDontRules(): Promise<DontRule[]> {
    const answer = await this.get<{ rules?: DontRule[] }>("/api/v1/me/dont");
    return answer.rules ?? [];
  }

  async addDontRule(rule: string, strength: DontRule["strength"]): Promise<DontRule[]> {
    const answer = await this.post<{ rules?: DontRule[] }>("/api/v1/me/dont", { rule, strength });
    return answer.rules ?? [];
  }

  async removeDontRule(id: string): Promise<DontRule[]> {
    const answer = await this.del<{ rules?: DontRule[] } | undefined>(`/api/v1/me/dont/${encodeURIComponent(id)}`);
    return answer?.rules ?? [];
  }

  async listSpecialists(): Promise<Specialist[]> {
    const answer = await this.get<{ agents?: Specialist[] }>("/api/v1/me/agents");
    return answer.agents ?? [];
  }

  /** Off after an offer stays a no, so the pond does not offer it again. */
  async switchSpecialist(id: SpecialistId, on: boolean): Promise<Specialist[]> {
    const answer = await this.put<{ agents?: Specialist[] }>(`/api/v1/me/agents/${encodeURIComponent(id)}`, { on });
    return answer.agents ?? [];
  }

  async listIntentions(state: "waiting" | "settled" = "waiting"): Promise<Intention[]> {
    const answer = await this.get<{ intentions?: Intention[] }>(`/api/v1/me/intentions?state=${state}`);
    return answer.intentions ?? [];
  }

  /** 409 once it has been carried out or its time ran out. */
  async withdrawIntention(id: string): Promise<void> {
    await this.del(`/api/v1/me/intentions/${encodeURIComponent(id)}`);
  }

  /** An artifact's whole body, for "Read the result". */
  getLongTaskArtifact(id: string, artifactId: string): Promise<LongTaskArtifactBody> {
    return this.get(`/api/v1/long-tasks/${encodeURIComponent(id)}/artifacts/${encodeURIComponent(artifactId)}`);
  }

  /** Stops a task; a step already under way finishes first. 409 if it has already ended. */
  async cancelLongTask(id: string): Promise<void> {
    await this.post(`/api/v1/long-tasks/${encodeURIComponent(id)}/cancel`);
  }

  /** Gives a running task more time (15 minutes unless told). 409 if it has already ended. */
  async extendLongTask(id: string, minutes?: number): Promise<void> {
    await this.post(`/api/v1/long-tasks/${encodeURIComponent(id)}/extend`, minutes === undefined ? {} : { minutes });
  }

  /** Whether the pond is building agents' start-up copies now, and where each stands. 404 on an older pond. */
  getAgentPrefills(): Promise<PrefillReport> {
    return this.get("/api/v1/agents/prefills");
  }

  /** Throws the old copy away; the pond rebuilds it at its next quiet moment. 404 for an unknown agent. */
  async rebuildAgentPrefill(name: string): Promise<void> {
    await this.post(`/api/v1/agents/${encodeURIComponent(name)}/prefill/rebuild`);
  }

  /** The same for every agent. */
  async rebuildAllPrefills(): Promise<void> {
    await this.post("/api/v1/agents/prefills/rebuild");
  }

  /** Agent templates this pond could run, none switched on. A dismissed one is not listed again. */
  async listAgentSuggestions(): Promise<AgentSuggestion[]> {
    const r = await this.get<AgentSuggestion[] | { suggestions?: AgentSuggestion[] }>("/api/v1/agents/suggestions");
    return Array.isArray(r) ? r : (r?.suggestions ?? []);
  }

  /** Copies the template into the household's recipes, owned by the member who asked. 409 if it already is. */
  async enableAgentSuggestion(template: string): Promise<{ recipe: AgentRecipe }> {
    const r = await this.post<AgentRecipe | { recipe: AgentRecipe }>(
      `/api/v1/agents/suggestions/${encodeURIComponent(template)}/enable`,
    );
    // The route answers with the recipe itself; a wrapped one is read the same.
    return r && typeof r === "object" && "recipe" in r ? { recipe: r.recipe } : { recipe: r as AgentRecipe };
  }

  /** The card stays hidden for good. */
  dismissAgentSuggestion(template: string): Promise<void> {
    return this.post(`/api/v1/agents/suggestions/${encodeURIComponent(template)}/dismiss`);
  }

  /** Checks an agent's `giap_role` block without saving; a refused block is an answer, not an error. */
  validateRecipe(yaml: string, name?: string): Promise<RecipeValidation> {
    return this.post("/api/v1/recipes/validate", {
      yaml,
      ...(name ? { name } : {}),
    });
  }

  // ── Chat streaming ────────────────────────────────────────

  async *chatStream(
    message: string,
    sessionId?: string,
    token?: string,
    canvasMode?: boolean,
    images?: ImageAttachment[],
    resumable?: boolean,
    deepResearch?: boolean,
    deepResearchAnswer?: ResearchAnswer,
    audio?: AudioAttachment[],
  ): AsyncGenerator<ChatEvent> {
    const reqBody: ChatStreamRequest = {
      message,
      session_id: sessionId,
      canvas_mode: canvasMode ?? false,
      // Only when non-empty, so text-only bodies stay unchanged.
      ...(images && images.length > 0 ? { images } : {}),
      ...(audio && audio.length > 0 ? { audio } : {}),
      // Only when asked, so other bodies stay unchanged.
      ...(resumable ? { resumable: true } : {}),
      ...(deepResearch ? { deep_research: true } : {}),
      ...(deepResearch && deepResearchAnswer && deepResearchAnswer !== "auto"
        ? { deep_research_answer: deepResearchAnswer }
        : {}),
    };
    yield* this.streamSse("/api/v1/chat/stream", reqBody, token);
  }

  /** Live run to reattach to after a reload; `null` if none, as after a server restart. */
  async getActiveRun(sessionId: string): Promise<ActiveRun | null> {
    try {
      return await this.request<ActiveRun>(
        "GET",
        `/api/v1/sessions/${encodeURIComponent(sessionId)}/active-run`,
      );
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) return null;
      throw e;
    }
  }

  /** Replays from `afterSeq` then follows; with `epoch`, a restarted server answers 410, not 404. */
  async *reattachRun(
    runId: string,
    afterSeq: number,
    epoch?: string,
  ): AsyncGenerator<ChatEvent> {
    const q = new URLSearchParams({ after_seq: String(afterSeq) });
    if (epoch) q.set("epoch", epoch);
    yield* this.streamSse(
      `/api/v1/chat/runs/${encodeURIComponent(runId)}/events?${q}`,
      undefined,
      undefined,
      { method: "GET" },
    );
  }

  /** The only way to stop a run: hanging up does not. */
  async cancelRun(runId: string): Promise<void> {
    await this.request(
      "POST",
      `/api/v1/chat/runs/${encodeURIComponent(runId)}/cancel`,
    );
  }

  /** Stop whatever run this session is driving, without knowing its id. */
  async cancelSessionRun(sessionId: string): Promise<void> {
    await this.request(
      "DELETE",
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/active-run`,
    );
  }

  /**
   * One persisted chat image's bytes. Never use the URL as `<img src>`: the route needs a Bearer
   * header an image can't send. Callers show it through an object URL they own and revoke.
   */
  async getSessionAttachment(
    sessionId: string,
    attachmentId: string,
  ): Promise<Blob> {
    const res = await this.send(
      "GET",
      `/api/v1/sessions/${encodeURIComponent(sessionId)}/attachments/${encodeURIComponent(attachmentId)}`,
    );
    return res.blob();
  }

  /** Runs a recipe server-side, streaming the same SSE events as `chatStream`. */
  async *runRecipe(
    name: string,
    opts?: {
      sessionId?: string;
      voiceMode?: boolean;
      canvasMode?: boolean;
      token?: string;
      parameters?: Record<string, string>;
    },
  ): AsyncGenerator<ChatEvent> {
    const reqBody = {
      session_id: opts?.sessionId,
      voice_mode: opts?.voiceMode ?? false,
      canvas_mode: opts?.canvasMode ?? false,
      ...(opts?.parameters ? { parameters: opts.parameters } : {}),
    };
    yield* this.streamSse(
      `/api/v1/recipes/${encodeURIComponent(name)}/run`,
      reqBody,
      opts?.token,
    );
  }

  /** POSTs JSON to an SSE endpoint and yields each parsed event. */
  private async *streamSse(
    path: string,
    body: unknown,
    token?: string,
    opts?: { method?: "GET" | "POST" },
  ): AsyncGenerator<ChatEvent> {
    const method = opts?.method ?? "POST";
    await this.ensureTokenFresh();
    const headers: Record<string, string> = {
      "Content-Type": "application/json",
    };
    const tok = token ?? this.token;
    if (tok) headers["Authorization"] = `Bearer ${tok}`;

    // Retry initial connection on network-level failures (not HTTP errors).
    const controller = new AbortController();
    const timeoutId = setTimeout(() => controller.abort(), 120_000);
    let res!: Response;
    for (let attempt = 0; attempt <= 2; attempt++) {
      try {
        res = await fetch(`${this.base}${path}`, {
          method,
          headers,
          ...(method === "POST" ? { body: JSON.stringify(body) } : {}),
          signal: controller.signal,
        });
        clearTimeout(timeoutId);
        break;
      } catch (e) {
        clearTimeout(timeoutId);
        if (e instanceof DOMException && e.name === "AbortError") {
          throw new ApiError(408, "Request timed out");
        }
        if (attempt === 2) throw e;
        await new Promise((r) => setTimeout(r, 1000 * (attempt + 1)));
      }
    }

    // A 401 must not surface as a chat error: re-auth once (coalesced) and reconnect.
    if (res.status === 401) {
      const fresh = await this.reauthenticate(tok ?? null);
      if (fresh) {
        headers["Authorization"] = `Bearer ${fresh}`;
        const retryController = new AbortController();
        const retryTimeout = setTimeout(() => retryController.abort(), 120_000);
        try {
          res = await fetch(`${this.base}${path}`, {
            method,
            headers,
            ...(method === "POST" ? { body: JSON.stringify(body) } : {}),
            signal: retryController.signal,
          });
        } finally {
          clearTimeout(retryTimeout);
        }
      }
    }

    if (!res.ok) {
      let msg = res.statusText;
      let code: string | undefined;
      let body: unknown;
      try {
        body = await res.json();
        ({ msg, code } = refusalOf(body, msg));
      } catch {
        /* ignore */
      }
      throw new ApiError(res.status, msg, code, body);
    }

    const reader = res.body!.getReader();
    const decoder = new TextDecoder();
    let buffer = "";
    // The frame sequence rides in the SSE `id:` field, not the JSON; reattach resumes from it.
    let lastSeq: number | undefined;

    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;

        buffer += decoder.decode(value, { stream: true });
        const lines = buffer.split("\n");
        buffer = lines.pop() ?? "";

        for (const line of lines) {
          const trimmed = line.trim();
          if (trimmed.startsWith("id: ")) {
            const parsed = Number(trimmed.slice(4));
            if (Number.isFinite(parsed)) lastSeq = parsed;
            continue;
          }
          if (!trimmed || trimmed === "data: [DONE]") {
            if (trimmed === "data: [DONE]") yield { type: "done", done: true };
            continue;
          }
          const data = trimmed.startsWith("data: ")
            ? trimmed.slice(6)
            : trimmed;
          try {
            const event = JSON.parse(data) as ChatEvent;
            yield lastSeq === undefined ? event : { ...event, seq: lastSeq };
          } catch {
            // Malformed SSE line — skip
          }
        }
      }
    } finally {
      // Abandoning the generator must cancel the body: releaseLock() alone keeps the server's SSE
      // permit (one of four) held. cancel() after EOF is a no-op.
      try {
        await reader.cancel();
      } catch {
        // Already closed, or errored on the way down: nothing left to release.
      }
      reader.releaseLock();
    }
  }

  // ── Schedule actions ──────────────────────────────────────────

  pauseSchedule(id: string): Promise<void> {
    return this.post(`/api/v1/schedules/${encodeURIComponent(id)}/pause`);
  }

  resumeSchedule(id: string): Promise<void> {
    return this.post(`/api/v1/schedules/${encodeURIComponent(id)}/resume`);
  }

  runScheduleNow(id: string): Promise<void> {
    return this.post(`/api/v1/schedules/${encodeURIComponent(id)}/run-now`);
  }

  // ── GGUF / HuggingFace model search & download ────────────────

  searchGgufModels(q: string): Promise<{ models: HfModel[] }> {
    return this.get(`/api/v1/models/search/gguf?q=${encodeURIComponent(q)}`);
  }

  listHfModelFiles(repo: string): Promise<{ files: HfModelFile[] }> {
    return this.get(
      `/api/v1/models/search/gguf/files?repo=${encodeURIComponent(repo)}`,
    );
  }

  /** `pictures: false` leaves out the picture add-on a file with a known pairing would bring. */
  downloadModelFromUrl(
    url: string,
    category: string,
    filename: string,
    options?: { pictures?: boolean },
  ): Promise<DownloadStarted> {
    return this.post("/api/v1/models/download/url", {
      url,
      category,
      filename,
      ...(options?.pictures === undefined ? {} : { pictures: options.pictures }),
    });
  }

  /** Pause keeps a Hugging Face transfer's partial file to resume from; another host has no range resume,
   *  so its pause discards it. Cancel deletes it. */
  controlDownload(
    filename: string,
    action: "pause" | "resume" | "cancel",
  ): Promise<{ status: string }> {
    return this.post("/api/v1/models/download/control", { filename, action });
  }

  /** Pause, resume or stop every part of a model's download at once: stopping only its file would
   *  leave the picture add-on coming down for a model that will never arrive. */
  controlModelDownload(
    modelId: string,
    action: "pause" | "resume" | "cancel",
  ): Promise<DownloadControlResult> {
    return this.post("/api/v1/models/download/control", { model_id: modelId, action });
  }

  getDownloadProgress(): Promise<{ downloads: DownloadEntry[] }> {
    return this.get("/api/v1/models/download/progress");
  }

  scanModels(): Promise<{ found: number }> {
    return this.post("/api/v1/models/scan");
  }

  // Sweep unreferenced HF-cache blobs and stale resume files.
  cleanupModels(): Promise<CleanupResponse> {
    return this.post("/api/v1/models/cleanup");
  }

  // Per-category disk usage report (model dirs + hf_cache totals).
  getDiskUsage(): Promise<DiskUsage> {
    return this.get("/api/v1/models/disk-usage");
  }

  // Delete model file from disk (409 ApiError, in the server's words, if the model is active in a role
  // or another row names the same file)
  deleteModel(category: string, name: string): Promise<void> {
    return this.del(
      `/api/v1/models/${encodeURIComponent(category)}/${encodeURIComponent(name)}`,
    );
  }

  /** Starts a catalog model's download; the answer says what it will fetch. Picture support is
   *  included unless `pictures` is false. */
  downloadModel(
    category: string,
    name: string,
    options?: { pictures?: boolean },
  ): Promise<DownloadStarted> {
    return this.post(
      `/api/v1/models/${encodeURIComponent(category)}/${encodeURIComponent(name)}/download`,
      options?.pictures === undefined ? undefined : { pictures: options.pictures },
    );
  }

  /** Adds picture support to a model that is already on this device. */
  addPictures(category: string, name: string): Promise<DownloadStarted> {
    return this.post(
      `/api/v1/models/${encodeURIComponent(category)}/${encodeURIComponent(name)}/companions/pictures`,
    );
  }

  // ── Ollama ────────────────────────────────────────────────

  listOllamaModels(): Promise<{ models: OllamaModel[]; error?: string }> {
    return this.get("/api/v1/models/ollama");
  }

  pullOllamaModel(model: string): Promise<{ status: string }> {
    return this.post("/api/v1/models/ollama/pull", { model });
  }

  // ── Face Recognition (auto-managed; status only) ──────────
  // pond-server downloads these models on first boot when built with `--features face-onnx`.
  listFaceModels(): Promise<FaceModelsResponse> {
    return this.get("/api/v1/faces/models");
  }

  // ── Face enrollment / identification (Faces section) ──────
  // Face calls are multipart (postMultipart); without `face-onnx` the server answers 503.

  listProfiles(): Promise<{ profiles: HouseholdProfile[] }> {
    return this.get("/api/v1/profiles");
  }

  /** Owner-only; 409 if it would leave the household with no owner. */
  setProfileRole(
    profileId: string,
    role: HouseholdRole,
    guestUntil?: string | null,
  ): Promise<HouseholdProfile> {
    return this.put(`/api/v1/profiles/${encodeURIComponent(profileId)}/role`, {
      role,
      guest_until: guestUntil ?? null,
    });
  }

  /** Owner-only. The devices a guest profile may currently control. */
  listGuestDeviceAccess(profileId: string): Promise<{ device_ids: string[] }> {
    return this.get(`/api/v1/profiles/${encodeURIComponent(profileId)}/devices`);
  }

  /** Owner-only; 404 if the device doesn't exist. Returns the guest's updated allow-list. */
  allowGuestDevice(profileId: string, deviceId: string): Promise<{ device_ids: string[] }> {
    return this.put(
      `/api/v1/profiles/${encodeURIComponent(profileId)}/devices/${encodeURIComponent(deviceId)}`,
    );
  }

  /** Owner-only. Returns the guest's updated allow-list. */
  revokeGuestDevice(profileId: string, deviceId: string): Promise<{ device_ids: string[] }> {
    return this.del(
      `/api/v1/profiles/${encodeURIComponent(profileId)}/devices/${encodeURIComponent(deviceId)}`,
    );
  }

  /** A member's stored preferences, in the server's own snake_case spelling. */
  async getProfilePrefs(profileId: string): Promise<Record<string, string>> {
    const p = await this.get<{ preferences?: Record<string, string> }>(
      `/api/v1/profiles/${encodeURIComponent(profileId)}`,
    );
    return p.preferences ?? {};
  }

  createProfile(
    displayName: string,
    avatarEmoji?: string,
  ): Promise<{
    id: string;
    display_name: string;
    avatar_emoji: string;
    preferences: Record<string, string>;
  }> {
    return this.post("/api/v1/profiles", {
      display_name: displayName,
      ...(avatarEmoji ? { avatar_emoji: avatarEmoji } : {}),
    });
  }

  /**
   * Keys must be the snake_case names `particulars_for` (routes.rs) reads, from `PROFILE_PREF_KEYS`:
   * a camelCase key returns 200 yet never reaches the model.
   */
  updateProfilePrefs(
    profileId: string,
    preferences: Record<string, string>,
  ): Promise<{
    id: string;
    display_name: string;
    preferences: Record<string, string>;
  }> {
    return this.patch(`/api/v1/profiles/${encodeURIComponent(profileId)}`, {
      preferences,
    });
  }

  async registerFace(
    profileId: string,
    frame: Blob,
  ): Promise<{
    id: string;
    profile_id: string;
    model_dims: number;
    created_at: string;
  }> {
    const form = new FormData();
    form.append("profile_id", profileId);
    form.append("image", frame, "face.jpg");
    return this.postMultipart("/api/v1/faces/register", form);
  }

  async identifyFaceBurst(frames: Blob[]): Promise<{
    identified: boolean;
    profile_id: string | null;
    confidence: number | null;
    threshold: number;
    reason?: string;
  }> {
    const form = new FormData();
    frames.forEach((f, i) => form.append("image", f, `frame${i}.jpg`));
    return this.postMultipart("/api/v1/faces/identify-burst", form);
  }

  listFaceEnrollments(profileId: string): Promise<{
    profile_id: string;
    enrollments: Array<{
      id: string;
      profile_id: string;
      model_dims: number;
      created_at: string;
    }>;
    count: number;
  }> {
    return this.get(`/api/v1/faces/profile/${encodeURIComponent(profileId)}`);
  }

  deleteUserBiometrics(
    profileId: string,
  ): Promise<{ profile_id: string; face_embeddings_deleted: number }> {
    return this.del(
      `/api/v1/users/${encodeURIComponent(profileId)}/biometrics`,
    );
  }

  private async postMultipart<T>(path: string, form: FormData): Promise<T> {
    const headers: Record<string, string> = {};
    if (this.token) headers["Authorization"] = `Bearer ${this.token}`;
    const res = await fetch(`${this.base}${path}`, {
      method: "POST",
      headers,
      body: form,
    });
    if (!res.ok) {
      let message = `HTTP ${res.status}`;
      try {
        message = (await res.text()) || message;
      } catch {
        /* ignore */
      }
      throw new ApiError(res.status, message);
    }
    return res.json() as Promise<T>;
  }

  // ── Llamafile GitHub releases ─────────────────────────────

  searchLlamafileModels(q?: string): Promise<{ models: LlamafileRelease[] }> {
    const qs = q ? `?q=${encodeURIComponent(q)}` : "";
    return this.get(`/api/v1/models/search/llamafile${qs}`);
  }

  // ── Extensions ───────────────────────────────────────────

  listExtensions(): Promise<{ extensions: Extension[] }> {
    return this.get("/api/v1/extensions");
  }

  toggleExtension(name: string, enabled: boolean): Promise<void> {
    return this.patch(`/api/v1/extensions/${encodeURIComponent(name)}`, {
      enabled,
    });
  }

  addExtension(req: AddExtensionRequest): Promise<Extension> {
    return this.post("/api/v1/extensions", req);
  }

  removeExtension(name: string): Promise<void> {
    return this.del(`/api/v1/extensions/${encodeURIComponent(name)}`);
  }

  // ── Marketplace ─────────────────────────────────────────

  async listMarketplace(): Promise<MarketplaceExtension[]> {
    const res = await this.get<{ extensions: MarketplaceExtension[] }>(
      "/api/v1/marketplace",
    );
    return res.extensions;
  }

  async installMarketplaceExtension(
    id: string,
    secrets?: Record<string, string>,
  ): Promise<Extension> {
    const body = secrets ? { secrets } : undefined;
    return this.post<Extension>(
      `/api/v1/marketplace/${encodeURIComponent(id)}/install`,
      body,
    );
  }

  async getExtensionSecrets(
    name: string,
  ): Promise<{
    requirements: SecretRequirement[];
    fulfilled: Record<string, boolean>;
    /** What each `choice` is set to: the stored answer, or the one that applies until one is saved. */
    values?: Record<string, string>;
  }> {
    return this.get(`/api/v1/extensions/${encodeURIComponent(name)}/secrets`);
  }

  /**
   * Stores credentials and restarts the extension. `restarted: false` with no error means nothing to
   * restart (not installed, or disabled); a `restart_error` means stored but not running: surface it.
   */
  async setExtensionSecrets(
    name: string,
    secrets: Record<string, string>,
  ): Promise<{ stored: number; restarted: boolean; restart_error: string | null }> {
    return await this.post<{ stored: number; restarted: boolean; restart_error: string | null }>(
      `/api/v1/extensions/${encodeURIComponent(name)}/secrets`,
      secrets,
    );
  }

  // ── Web search ───────────────────────────────────────────

  /** An older pond answers with its web page, which `request` returns as undefined: callers guard. */
  getWebSearch(): Promise<WebSearchState> {
    return this.get("/api/v1/web-search");
  }

  /** Brave is asked once before anything is stored. A refused key is an ApiError with status 422. */
  setWebSearchKey(key: string): Promise<WebSearchKeyStored> {
    return this.put("/api/v1/web-search/key", { key });
  }

  deleteWebSearchKey(): Promise<void> {
    return this.del("/api/v1/web-search/key");
  }

  // ── Secrets ──────────────────────────────────────────────

  async listSecretKeys(): Promise<string[]> {
    const res = await this.get<{ keys: string[] }>("/api/v1/secrets");
    return res.keys;
  }

  async checkSecret(key: string): Promise<boolean> {
    const res = await this.get<{ exists: boolean }>(
      `/api/v1/secrets/${encodeURIComponent(key)}/exists`,
    );
    return res.exists;
  }

  async setSecret(key: string, value: string): Promise<void> {
    await this.put(`/api/v1/secrets/${encodeURIComponent(key)}`, { value });
  }

  async deleteSecret(key: string): Promise<void> {
    await this.del(`/api/v1/secrets/${encodeURIComponent(key)}`);
  }

  // ── Activity ──────────────────────────────────────────────

  listActivity(
    params?: import("./types").ActivityQueryParams,
  ): Promise<import("./types").ActivityResponse> {
    const qs = new URLSearchParams();
    if (params?.limit !== undefined) qs.set("limit", String(params.limit));
    if (params?.since) qs.set("since", params.since);
    if (params?.category) qs.set("category", params.category);
    if (params?.session_id) qs.set("session_id", params.session_id);
    const q = qs.toString();
    return this.get(`/api/v1/activity${q ? `?${q}` : ""}`);
  }

  getActivitySummary(
    window?: "hour" | "day" | "week",
  ): Promise<import("./types").ActivitySummary> {
    const q = window ? `?window=${window}` : "";
    return this.get(`/api/v1/activity/summary${q}`);
  }

  // ── Logs ─────────────────────────────────────────────────

  listLogs(params?: { limit?: number; level?: string }): Promise<LogEntry[]> {
    const qs = new URLSearchParams();
    if (params?.limit !== undefined) qs.set("limit", String(params.limit));
    if (params?.level) qs.set("level", params.level);
    const q = qs.toString();
    return this.get(`/api/v1/logs${q ? `?${q}` : ""}`);
  }

  exportLogsUrl(): string {
    return `${this.base}/api/v1/logs/export`;
  }

  // ── Transcription ─────────────────────────────────────────

  async transcribe(
    wav: ArrayBuffer,
    token?: string,
  ): Promise<TranscribeResponse> {
    const headers: Record<string, string> = {};
    const tok = token ?? this.token;
    if (tok) headers["Authorization"] = `Bearer ${tok}`;

    const form = new FormData();
    form.append("audio", new Blob([wav], { type: "audio/wav" }), "audio.wav");

    const res = await fetch(`${this.base}/api/v1/transcribe`, {
      method: "POST",
      headers,
      body: form,
    });

    if (!res.ok) {
      let msg = res.statusText;
      try {
        msg = refusalOf(await res.json(), msg).msg;
      } catch {
        /* ignore */
      }
      throw new ApiError(res.status, msg);
    }

    return res.json() as Promise<TranscribeResponse>;
  }

  // ── Wake-word calibration ────────────────────────────────────

  /** Submit one WAV recording as a calibration sample. */
  async calibrateWakeWord(wav: ArrayBuffer, prompt?: string): Promise<CalibrateResponse> {
    const headers: Record<string, string> = {};
    if (this.token) headers["Authorization"] = `Bearer ${this.token}`;

    const form = new FormData();
    form.append("audio", new Blob([wav], { type: "audio/wav" }), "sample.wav");
    if (prompt) form.append("prompt", prompt);

    const res = await fetch(`${this.base}/api/v1/voice/calibrate`, {
      method: "POST",
      headers,
      body: form,
    });

    if (!res.ok) {
      let msg = res.statusText;
      try {
        msg = refusalOf(await res.json(), msg).msg;
      } catch {
        /* ignore */
      }
      throw new ApiError(res.status, msg);
    }

    return res.json() as Promise<CalibrateResponse>;
  }

  /** Clear all calibration data. Detector reverts to raw wake-word phrase. */
  async resetWakeWordCalibration(): Promise<void> {
    await this.del("/api/v1/voice/calibrate");
  }

  /**
   * Forget one way of hearing the wake phrase, the one a take just added, and keep the rest.
   * Resolves to the variants left.
   */
  async removeWakeWordVariant(variant: string): Promise<string[]> {
    const res = await this.del<{ all_variants?: string[] }>(
      `/api/v1/voice/calibrate?variant=${encodeURIComponent(variant)}`,
    );
    return res?.all_variants ?? [];
  }

  // ── OAuth PKCE ──────────────────────────────────────────────

  /**
   * Start an OAuth PKCE flow. Returns the authorization URL to open in a browser.
   * `origin` is where this browser reaches the server (an SSH tunnel's local port, say), so the
   * provider sends the browser back somewhere it can reach; see `oauthRedirectUri`.
   */
  async initiateOAuth(
    provider: string,
    extensionId?: string,
  ): Promise<{ auth_url: string; state: string }> {
    return this.post("/api/v1/oauth/authorize", {
      provider,
      extension_id: extensionId,
      origin: this.base,
    });
  }

  /** `unknown`: this server never issued `state` (it restarted) or the outcome aged out. */
  async getOAuthStatus(
    state: string,
  ): Promise<import("./types").OAuthFlowStatus> {
    return this.get(`/api/v1/oauth/status/${encodeURIComponent(state)}`);
  }

  // ── Music player bridge ───────────────────────────────────

  /**
   * A long-lived server-sent event stream on `path`. No timeout: it ends when the server closes
   * it or `signal` aborts. `EventSource` cannot carry the Authorization header the server
   * requires, hence fetch; a refused token re-pairs once, as every other request does.
   */
  private async *streamEvents(
    path: string,
    signal: AbortSignal,
    what: string,
  ): AsyncGenerator<SseFrame> {
    await this.ensureTokenFresh();
    const url = `${this.base}${path}`;
    const open = (token: string | null) =>
      fetch(url, {
        headers: token ? { Authorization: `Bearer ${token}` } : {},
        signal,
      });

    const sent = this.token;
    let res = await open(sent);
    if (res.status === 401) {
      const fresh = await this.reauthenticate(sent);
      if (fresh) res = await open(fresh);
    }
    if (!res.ok || !res.body) {
      throw new ApiError(res.status, res.statusText || `The ${what} did not open`);
    }
    yield* parseSse(res.body, signal);
  }

  /** The player page's command stream. */
  streamPlayerEvents(service: string, signal: AbortSignal): AsyncGenerator<SseFrame> {
    return this.streamEvents(
      `/api/v1/player/events?service=${encodeURIComponent(service)}`,
      signal,
      "player stream",
    );
  }

  /** Schedule and rule runs as they start and finish (`ScheduleResultEvent` JSON per frame). */
  streamScheduleEvents(signal: AbortSignal): AsyncGenerator<SseFrame> {
    return this.streamEvents("/api/v1/schedules/events", signal, "schedule stream");
  }

  /**
   * This device's notices as the Pond raises them (`Notification` JSON per frame). `deviceId`
   * must be this client's own device, as `notificationHistory` names it.
   */
  streamNotifications(deviceId: string, signal: AbortSignal): AsyncGenerator<SseFrame> {
    return this.streamEvents(
      `/api/v1/notifications/stream?device_id=${encodeURIComponent(deviceId)}`,
      signal,
      "notification stream",
    );
  }

  /** The household's notices this device may read, newest first, with its own read state. */
  notificationHistory(limit = 100): Promise<NotificationHistoryResponse> {
    return this.get(`/api/v1/notifications/history?limit=${limit}`);
  }

  /** Mark these history notices read for this device only. */
  markNotificationsRead(ids: string[]): Promise<{ marked: number }> {
    return this.post("/api/v1/notifications/history/read", { ids });
  }

  playerReply(reply: PlayerReply): Promise<unknown> {
    return this.post("/api/v1/player/reply", reply);
  }

  playerState(service: string, state: PlayerState): Promise<unknown> {
    return this.post("/api/v1/player/state", { service, state });
  }

  /** What the player page last reported for a service, and whether a page is attached at all. */
  async getPlayerState(service: string): Promise<{ attached: boolean; state: PlayerState | null }> {
    const reply = await this.get<{ attached?: boolean; state?: PlayerState | null }>(
      `/api/v1/player/state?${new URLSearchParams({ service })}`,
    );
    // `request` can hand back an empty or HTML body, so nothing is assumed of the shape.
    return {
      attached: reply?.attached === true,
      state: reply?.state && typeof reply.state === "object" ? reply.state : null,
    };
  }

  /**
   * Whether Apple Music could work at all: a key is stored, or the shared credentials are on. Asked of
   * the pond alone: no token is signed or fetched and nothing leaves it. Rejects, with the pond's own
   * words, when nothing could supply a token.
   */
  async musickitDeveloperTokenAvailable(): Promise<void> {
    const reply = await this.get<{ available?: boolean }>(
      "/api/v1/musickit/developer-token?probe=true",
    );
    // `request` can hand back an empty or HTML body; only a plain yes counts.
    if (reply?.available !== true) throw new Error("Apple Music is not available on this pond.");
  }

  /** A developer token signed by the host, which holds the key. 400 says the key is not set up. */
  musickitDeveloperToken(): Promise<{ token: string; expires_at: number }> {
    return this.get("/api/v1/musickit/developer-token");
  }

  /**
   * Whether the pond's network setting lets the player page reach `url`: null when it does, else the
   * pond's reason. The page asks before it loads a service's script, since in a browser nothing else
   * stands between it and the internet; the pond also logs the request as the player's.
   */
  async playerNetworkAllows(url: string): Promise<string | null> {
    const reply = await this.post<{ allowed?: boolean; reason?: string }>(
      "/api/v1/player/egress-policy",
      { url, method: "GET" },
    );
    // `request` can hand back an empty or HTML body; only a plain yes counts as allowed.
    if (reply?.allowed === true) return null;
    return typeof reply?.reason === "string" && reply.reason !== ""
      ? reply.reason
      : "The pond's network setting does not allow the music player to reach the internet.";
  }

  /**
   * The page's access token for a service that signs in as the person (Spotify). 400 says they
   * have not signed in; `refresh` asks the service for a new token first, for when the SDK found
   * the last one stale.
   */
  async playerUserToken(service: string, refresh = false): Promise<{ token: string }> {
    const query = new URLSearchParams({ service });
    if (refresh) query.set("refresh", "true");
    const reply = await this.get<{ token?: string }>(`/api/v1/player/user-token?${query}`);
    // `request` can hand back an empty or HTML body; a token that is not a string is not a token.
    if (typeof reply?.token !== "string" || reply.token === "") {
      throw new Error(`The pond gave no ${service} token.`);
    }
    return { token: reply.token };
  }

  async refreshOAuth(provider: string): Promise<void> {
    await this.post("/api/v1/oauth/refresh", { provider });
  }

  async listOAuthProviders(): Promise<
    { id: string; display_name: string; scopes: string[] }[]
  > {
    const res = await this.get<{
      providers: { id: string; display_name: string; scopes: string[] }[];
    }>("/api/v1/oauth/providers");
    return res.providers;
  }
}

export const api = new PondApiClient();
