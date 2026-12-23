import type { CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import {
  Bell, BellRing, CalendarClock, ChevronRight, CloudOff, Cpu, Download, Eye, Globe, HardDrive, Info, KeyRound,
  ListChecks, LockOpen, MessageCircle, Newspaper, Puzzle, ShoppingCart, Smartphone, Sparkles, TriangleAlert, Unplug,
  Wifi, WifiOff, type LucideIcon,
} from "lucide-react";
import { useNotificationFeed, type NotificationGo } from "./useNotificationFeed";
import {
  CATEGORY_COLOR,
  foldRepeats,
  groupNotifications,
  noticeIcon,
  relativeTime,
} from "../data/notifications";
import type {
  NoticeIcon,
  NotificationGroup,
  NotificationRow,
} from "../data/notifications";
import { ReliabilityCard } from "../../components/ReliabilityCard";
import "./notifications.css";

// ─── Icons ────────────────────────────────────────────────────────────────────
/** Each picture `noticeIcon` can choose, as the icon drawn for it. */
const ICON: Record<NoticeIcon, LucideIcon> = {
  unlocked: LockOpen,
  schedule: CalendarClock,
  routine: Sparkles,
  download: Download,
  downloadFailed: CloudOff,
  disk: HardDrive,
  diskLow: HardDrive,
  extensions: Puzzle,
  offline: WifiOff,
  online: Wifi,
  signIn: KeyRound,
  deviceRemoved: Unplug,
  devices: Smartphone,
  chat: MessageCircle,
  watch: Eye,
  models: Cpu,
  remote: Globe,
  todos: ListChecks,
  news: Newspaper,
  cart: ShoppingCart,
  info: Info,
  alert: TriangleAlert,
  request: BellRing,
};

// ─── Notification row ─────────────────────────────────────────────────────────
interface NRowProps {
  row: NotificationRow;
  onOpen: (row: NotificationRow) => void;
}

/**
 * One row of a day's list. Unread is said the way a mail inbox says it, by a dot in the gutter and
 * a heavier title, never by a coloured edge or a tinted card; read rows step back to muted text. An
 * alert or a request names its kind in its own colour beside the title. A run of identical notices
 * is one row that says how many times it happened.
 */
export function NRow({ row, onOpen }: NRowProps) {
  const { t } = useTranslation();
  const n = row.notification;
  const unread = row.members.some((m) => !m.read);
  const repeats = row.members.length;
  const flagged = n.category === "alert" || n.category === "action_required";
  const when = relativeTime(n.timestamp, new Date());
  const Icon = ICON[noticeIcon(n)];

  return (
    <article
      className="ncard"
      data-read={String(!unread)}
      data-category={n.category}
      style={{ "--nc": CATEGORY_COLOR[n.category] } as CSSProperties}
      role="article"
      aria-label={unread ? `${n.title}, ${t("notifications.unreadLabel")}` : n.title}
      onClick={() => onOpen(row)}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onOpen(row);
        }
      }}
      tabIndex={0}
    >
      <span className="ncard__dot" aria-hidden="true" />
      <span className="ncard__icon" aria-hidden="true">
        <Icon size={18} strokeWidth={1.9} />
      </span>
      <div className="ncard__body">
        <div className="ncard__line">
          <span className="ncard__title">{n.title}</span>
          {flagged && <span className="ncard__tag">{t(`notifications.category.${n.category}`)}</span>}
        </div>
        <div className="ncard__sub">{n.body}</div>
        {repeats > 1 && (
          <div className="ncard__repeats">{t("notifications.repeats", { count: repeats })}</div>
        )}
      </div>
      <div className="ncard__right">
        <time className="ncard__time" dateTime={n.timestamp}>{when}</time>
        {n.action && (
          <button
            className="ncard__cta"
            onClick={(e) => {
              e.stopPropagation();
              onOpen(row);
            }}
          >
            {n.action.label}
            <ChevronRight size={14} strokeWidth={2.25} aria-hidden="true" />
          </button>
        )}
      </div>
    </article>
  );
}

// ─── Notifications view ───────────────────────────────────────────────────────
interface NotificationsViewProps {
  go?: NotificationGo;
}

export function NotificationsView({ go }: NotificationsViewProps) {
  const { t } = useTranslation();
  const { items, unreadCount, markAllRead, open, saveFailed, serverOnline, noticeFeedFailed } =
    useNotificationFeed(go);
  const groups: NotificationGroup[] = groupNotifications(items);

  return (
    <div className="nfeed">
      {/* head */}
      <div className="nfeed__head">
        <div>
          <div className="nfeed__title">{t("notifications.title")}</div>
          <div className="nfeed__sub">
            {unreadCount > 0
              ? t("notifications.unread", { count: unreadCount })
              : t("notifications.caughtUp")}
          </div>
        </div>
        <button
          className="nfeed__mark-all"
          onClick={markAllRead}
          disabled={unreadCount === 0}
        >
          {t("notifications.markAllRead")}
        </button>
      </div>

      {/* offline note */}
      {!serverOnline && items.length === 0 && (
        <div className="nfeed__offline-note">{t("notifications.offline")}</div>
      )}

      {serverOnline && noticeFeedFailed && (
        <div className="nfeed__offline-note" role="status">
          {t("notifications.feedFailed")}
        </div>
      )}

      {saveFailed && (
        <div className="nfeed__offline-note" role="alert">
          {t("notifications.markReadFailed")}
        </div>
      )}

      {/* empty state */}
      {groups.length === 0 && (
        <div className="nfeed__empty">
          <div className="nfeed__empty-icon">
            <Bell size={24} color="var(--pp)" strokeWidth={2} />
          </div>
          <div className="nfeed__empty-title">{t("notifications.emptyTitle")}</div>
          <div className="nfeed__empty-body">{t("notifications.emptyBody")}</div>
        </div>
      )}

      {/* groups */}
      {groups.map((group) => (
        <section key={group.label} className="nfeed__group" aria-label={group.label}>
          <h2 className="nfeed__group-label">{group.label}</h2>
          <div className="nfeed__list">
            {foldRepeats(group.items).map((row) => (
              <NRow key={`${row.notification.source}-${row.notification.id}`} row={row} onOpen={open} />
            ))}
          </div>
        </section>
      ))}

      <ReliabilityCard />
    </div>
  );
}
