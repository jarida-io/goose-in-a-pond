// Hamburger and bell only: the design header's clock, weather and avatar belong to Home.

import { useRef, type ReactNode, type RefObject } from "react";
import { HubIco } from "./primitives/HubIco";
import { HP_PATHS } from "./primitives/icons";
import { SHELLBAR_END_ID } from "./shellbarSlot";
import "./hubDrawer.css";
import "./notificationsPopover.css";

export interface ShellBarProps {
  onMenu: () => void;
  onBell: () => void;
  /** Unread schedule runs. */
  unread: number;
  bellOpen?: boolean;
  /** Drawn under the bell while it is open; given the bell so it can return focus to it. */
  renderBellPanel?: (bell: RefObject<HTMLButtonElement | null>) => ReactNode;
}

export function ShellBar({ onMenu, onBell, unread, bellOpen = false, renderBellPanel }: ShellBarProps) {
  const bellRef = useRef<HTMLButtonElement>(null);
  return (
    <div className="shellbar">
      <button
        type="button"
        className="shellbar__btn"
        onClick={onMenu}
        aria-label="Open menu"
      >
        <i className="shellbar__bar" />
        <i className="shellbar__bar" />
        <i className="shellbar__bar" />
      </button>
      <div className="shellbar__bell">
        <button
          ref={bellRef}
          type="button"
          className="shellbar__btn"
          onClick={onBell}
          aria-label={unread > 0 ? `Notifications, ${unread} unread` : "Notifications"}
          aria-haspopup="dialog"
          aria-expanded={bellOpen}
        >
          <HubIco d={HP_PATHS.bell} size={20} color="var(--color-text)" sw={1.9} />
          {unread > 0 && (
            <span className="shellbar__count" aria-hidden="true">
              {unread > 99 ? "99+" : unread}
            </span>
          )}
        </button>
        {bellOpen && renderBellPanel?.(bellRef)}
      </div>
      <div className="shellbar__end" id={SHELLBAR_END_ID} />
    </div>
  );
}
