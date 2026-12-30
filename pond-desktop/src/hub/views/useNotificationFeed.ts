import { useState, useCallback, useMemo } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { useAppDispatch, useAppState } from "../../state/useAppContext";
import { api } from "../../api/PondApiClient";
import type { HouseholdNotice, ScheduleRunNotification } from "../../api/types";
import { listedNotices, openSection, openSessionId, openWatchId } from "../../state/householdNotices";
import { noticeCategory } from "../data/notifications";
import type { Notification, NotificationRow } from "../data/notifications";
import { markdownToPlainText } from "../../lib/markdownBlocks";

/** The most ids one mark-read request may name (`HISTORY_MARK_READ_MAX` on the Pond). */
const MARK_READ_BATCH = 500;

// ─── Helpers ──────────────────────────────────────────────────────────────────
function formatRunBody(run: ScheduleRunNotification): string {
  if (run.status === "failed") return `Failed${run.error ? ` — ${run.error.slice(0, 80)}` : ""}`;
  if (run.recipe === "routine" && run.result) {
    try {
      const arr = JSON.parse(run.result);
      if (Array.isArray(arr)) return (arr as string[]).join(" · ");
    } catch { /* fall through */ }
  }
  if (run.result !== null) return markdownToPlainText(run.result).slice(0, 100);
  return run.excerpt ?? `Completed${run.durationMs ? ` in ${Math.round(run.durationMs / 1000)}s` : ""}`;
}

function buildNotificationFromRun(run: ScheduleRunNotification): Notification {
  const isRoutine = run.recipe === "routine";
  return {
    id: `run-${run.id}`,
    source: "run",
    category: isRoutine ? "routine" : "schedule",
    title: `${run.scheduleName} ${isRoutine ? "ran" : "triggered"}`,
    body: formatRunBody(run),
    timestamp: run.startedAt,
    read: run.read,
    action: { label: "View on Canvas", route: "canvas", run },
  };
}

function buildNotificationFromNotice(notice: HouseholdNotice, t: TFunction): Notification {
  const section = openSection(notice);
  const n: Notification = {
    id: notice.id,
    source: "notice",
    category: noticeCategory(notice.category),
    title: notice.title,
    body: notice.body,
    timestamp: notice.timestamp,
    read: notice.read,
  };
  const kind = notice.data?.kind;
  if (typeof kind === "string") n.kind = kind;
  const open = notice.data?.open;
  if (typeof open === "string") n.open = open;
  if (section) {
    n.action = { label: t(`notifications.open.${section}`), route: section };
    const sessionId = openSessionId(notice);
    if (sessionId) n.action.sessionId = sessionId;
    const watchId = openWatchId(notice);
    if (watchId) n.action.watchId = watchId;
  }
  return n;
}

// ─── The feed, shared by the page and the bell's popover ─────────────────────
export type NotificationGo = (route: string, run?: ScheduleRunNotification) => void;

export function useNotificationFeed(go?: NotificationGo) {
  const { t } = useTranslation();
  const dispatch = useAppDispatch();
  const { serverOnline, scheduleRuns, householdNotices, noticeFeedFailed } = useAppState();
  const [saveFailed, setSaveFailed] = useState(false);

  // Both lists are kept fresh by AppContext, so nothing is fetched here.
  const items = useMemo<Notification[]>(() => {
    return [
      ...scheduleRuns.map(buildNotificationFromRun),
      ...listedNotices(householdNotices, scheduleRuns).map((n) =>
        buildNotificationFromNotice(n, t),
      ),
    ].sort((a, b) => new Date(b.timestamp).getTime() - new Date(a.timestamp).getTime());
  }, [scheduleRuns, householdNotices, t]);

  const unreadCount = items.filter((n) => !n.read).length;

  /** Marks notices read here at once, and on the Pond so a reload agrees. */
  const markNoticesRead = useCallback(
    (ids: string[]) => {
      if (ids.length === 0) return;
      dispatch({ type: "MARK_NOTICES_READ", payload: ids });
      const batches: string[][] = [];
      for (let i = 0; i < ids.length; i += MARK_READ_BATCH) {
        batches.push(ids.slice(i, i + MARK_READ_BATCH));
      }
      Promise.all(batches.map((batch) => api.markNotificationsRead(batch)))
        .then(() => setSaveFailed(false))
        .catch((err) => {
          console.warn("[notifications] read state could not be saved:", err);
          setSaveFailed(true);
        });
    },
    [dispatch],
  );

  const markAllRead = useCallback(() => {
    dispatch({ type: "MARK_ALL_RUNS_READ" });
    // Folded schedule notices too: their run's card has just been read.
    markNoticesRead(householdNotices.filter((n) => !n.read).map((n) => n.id));
  }, [dispatch, householdNotices, markNoticesRead]);

  /** Opening a row reads everything it stands for, then goes where its newest member points. */
  function open(row: NotificationRow) {
    const unreadNotices: string[] = [];
    for (const m of row.members) {
      if (m.read) continue;
      if (m.source === "run" && m.action?.run) dispatch({ type: "MARK_RUN_READ", payload: m.action.run.id });
      else if (m.source === "notice") unreadNotices.push(m.id);
    }
    markNoticesRead(unreadNotices);
    const n = row.notification;
    if (!n.action) return;
    if (n.action.sessionId) dispatch({ type: "REQUEST_CONVERSATION", payload: n.action.sessionId });
    if (n.action.watchId) dispatch({ type: "REQUEST_WATCH", payload: n.action.watchId });
    go?.(n.action.route, n.action.run);
  }

  return { items, unreadCount, markAllRead, open, saveFailed, serverOnline, noticeFeedFailed };
}
