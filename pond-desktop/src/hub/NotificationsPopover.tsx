import { useEffect, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Bell, CheckCheck, ChevronRight, X } from "lucide-react";
import { foldRepeats, groupNotifications } from "./data/notifications";
import type { NotificationRow } from "./data/notifications";
import { NRow } from "./views/Notifications";
import { useNotificationFeed, type NotificationGo } from "./views/useNotificationFeed";
import "./views/notifications.css";
import "./notificationsPopover.css";

export interface NotificationsPopoverProps {
  onClose: () => void;
  /** A row's call to action, as the full page takes it. */
  go: NotificationGo;
  onSeeAll: () => void;
  /** The bell: a press on it is its own toggle, not an outside click, and focus returns to it. */
  anchorRef: RefObject<HTMLButtonElement | null>;
}

type Tab = "unread" | "all";

export function NotificationsPopover({ onClose, go, onSeeAll, anchorRef }: NotificationsPopoverProps) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  const { items, unreadCount, markAllRead, open, saveFailed, serverOnline, noticeFeedFailed } =
    useNotificationFeed(go);
  // Opens on Unread when there is something new, else on everything.
  const [tab, setTab] = useState<Tab>(() => (unreadCount > 0 ? "unread" : "all"));

  useEffect(() => {
    function onPointer(e: MouseEvent) {
      const target = e.target as Node;
      if (ref.current?.contains(target) || anchorRef.current?.contains(target)) return;
      onClose();
    }
    function onKey(e: KeyboardEvent) {
      if (e.key !== "Escape") return;
      onClose();
      anchorRef.current?.focus();
    }
    document.addEventListener("mousedown", onPointer);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointer);
      document.removeEventListener("keydown", onKey);
    };
  }, [onClose, anchorRef]);

  useEffect(() => {
    ref.current?.focus();
  }, []);

  const shown = tab === "unread" ? items.filter((n) => !n.read) : items;
  const groups = groupNotifications(shown);

  function openRow(row: NotificationRow) {
    open(row);
    if (row.notification.action) onClose();
  }

  return (
    <div
      ref={ref}
      className="npop"
      role="dialog"
      aria-labelledby="npop-title"
      tabIndex={-1}
    >
      <header className="npop__head">
        <div>
          <h2 id="npop-title" className="npop__title">{t("notifications.title")}</h2>
          <div className="npop__sub">
            {unreadCount > 0
              ? t("notifications.unread", { count: unreadCount })
              : t("notifications.caughtUp")}
          </div>
        </div>
        <div className="npop__tools">
          <button
            type="button"
            className="npop__tool"
            onClick={markAllRead}
            disabled={unreadCount === 0}
            aria-label={t("notifications.markAllRead")}
            title={t("notifications.markAllRead")}
          >
            <CheckCheck size={18} strokeWidth={2} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="npop__tool"
            onClick={() => {
              onClose();
              anchorRef.current?.focus();
            }}
            aria-label={t("notifications.close")}
            title={t("notifications.close")}
          >
            <X size={18} strokeWidth={2} aria-hidden="true" />
          </button>
        </div>
      </header>

      <div className="npop__tabs" role="tablist" aria-label={t("notifications.show")}>
        <span className="npop__thumb" data-at={tab} aria-hidden="true" />
        {(
          [
            ["unread", unreadCount],
            ["all", items.length],
          ] as const
        ).map(([value, count]) => (
          <button
            key={value}
            type="button"
            role="tab"
            className="npop__tab"
            aria-selected={tab === value}
            onClick={() => setTab(value)}
          >
            {t(`notifications.tab.${value}`)}
            <span className="npop__tab-count">{count}</span>
          </button>
        ))}
      </div>

      <div className="npop__body" role="tabpanel">
        {!serverOnline && items.length === 0 && (
          <div className="nfeed__offline-note">{t("notifications.offline")}</div>
        )}
        {serverOnline && noticeFeedFailed && (
          <div className="nfeed__offline-note" role="status">{t("notifications.feedFailed")}</div>
        )}
        {saveFailed && (
          <div className="nfeed__offline-note" role="alert">{t("notifications.markReadFailed")}</div>
        )}

        {groups.length === 0 ? (
          <div className="nfeed__empty npop__empty">
            <div className="nfeed__empty-icon">
              <Bell size={22} color="var(--pp)" strokeWidth={2} />
            </div>
            <div className="nfeed__empty-title">
              {tab === "unread" ? t("notifications.caughtUp") : t("notifications.emptyTitle")}
            </div>
            <div className="nfeed__empty-body">
              {tab === "unread" ? t("notifications.emptyUnreadBody") : t("notifications.emptyBody")}
            </div>
          </div>
        ) : (
          groups.map((group) => (
            <section key={group.label} className="nfeed__group" aria-label={group.label}>
              <h3 className="nfeed__group-label">{group.label}</h3>
              <div className="nfeed__list">
                {foldRepeats(group.items).map((row) => (
                  <NRow
                    key={`${row.notification.source}-${row.notification.id}`}
                    row={row}
                    onOpen={openRow}
                  />
                ))}
              </div>
            </section>
          ))
        )}
      </div>

      <footer className="npop__foot">
        <button type="button" className="npop__see-all" onClick={onSeeAll}>
          {t("notifications.seeAll")}
          <ChevronRight size={15} strokeWidth={2.25} aria-hidden="true" />
        </button>
      </footer>
    </div>
  );
}
