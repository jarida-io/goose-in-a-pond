import { useCallback, useEffect, useRef, useState } from "react";
import type { DashboardLink, DashboardLinkRequested } from "../api/types";
import "../styles/dashboard-link.css";

/** What the notice needs from the API, so a test can stand in for it. */
export interface DashboardLinkApi {
  dashboardLink(): Promise<DashboardLink>;
  requestDashboardLink(profileId: string): Promise<DashboardLinkRequested>;
}

interface Props {
  api: DashboardLinkApi;
  /** The dashboard became a member's: their conversations can be read now. */
  onLinked: () => void;
  /** How often a waiting request is checked, in ms. */
  pollMs?: number;
}

type Asked = { name: string; delivered: boolean };

/**
 * A dashboard that belongs to nobody reads only the conversations bound to nobody. This says so,
 * and lets the person ask to link it to one member, who approves on a phone of their own: standing
 * at the dashboard is never enough to read someone's conversations.
 */
export function DashboardLinkNotice({ api, onLinked, pollMs = 5000 }: Props) {
  const [link, setLink] = useState<DashboardLink | null>(null);
  const [asked, setAsked] = useState<Asked | null>(null);
  const [lapsed, setLapsed] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const linkedOnce = useRef(false);
  // The pond remembers a request across a reload; `asked` does not.
  const isWaiting = asked !== null || Boolean(link?.pending);

  const read = useCallback(async () => {
    try {
      const now = await api.dashboardLink();
      setLink(now);
      if (now.linked_to && !linkedOnce.current) {
        linkedOnce.current = true;
        if (isWaiting) onLinked();
      }
      return now;
    } catch (err) {
      // A paired phone or an older pond: nothing to offer, and nothing to show.
      console.warn("Could not read whether this dashboard is linked (non-fatal):", err);
      return null;
    }
  }, [api, isWaiting, onLinked]);

  useEffect(() => {
    void read();
    // Once, on arrival; the poll below takes over while a request waits.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (!isWaiting) return;
    const timer = setInterval(async () => {
      const now = await read();
      if (now && !now.linked_to && !now.pending) {
        setAsked(null);
        setLapsed(true);
      }
    }, pollMs);
    return () => clearInterval(timer);
  }, [isWaiting, pollMs, read]);

  if (!link || link.linked_to) return null;

  const ask = async (id: string, name: string) => {
    setFailure(null);
    setLapsed(false);
    try {
      const requested = await api.requestDashboardLink(id);
      setAsked({ name, delivered: requested.delivered });
    } catch (err) {
      console.warn("Could not ask to link this dashboard:", err);
      setFailure(`Could not ask ${name}. Try again.`);
    }
  };

  const waiting = asked ?? (link.pending ? { name: link.pending.name ?? "that member", delivered: true } : null);

  return (
    <section className="dlink" aria-live="polite">
      {waiting ? (
        <p className="dlink__text">
          {waiting.delivered
            ? `Asked ${waiting.name}. Approve it on ${waiting.name}'s phone, in Devices.`
            : `${waiting.name}'s phone could not be told. Open Devices on it to approve.`}
        </p>
      ) : (
        <>
          <p className="dlink__text">
            {lapsed
              ? "That was not approved in time. Ask again:"
              : "This dashboard isn't linked to anyone, so it shows only shared conversations. Link it to:"}
          </p>
          <div className="dlink__members" role="group" aria-label="Link this dashboard to">
            {link.members.map((m) => (
              <button key={m.id} type="button" className="dlink__member" onClick={() => void ask(m.id, m.name)}>
                {m.name}
              </button>
            ))}
          </div>
        </>
      )}
      {failure && <p className="dlink__text" role="alert">{failure}</p>}
    </section>
  );
}
