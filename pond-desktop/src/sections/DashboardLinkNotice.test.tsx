import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DashboardLink } from "../api/types";
import { DashboardLinkNotice, type DashboardLinkApi } from "./DashboardLinkNotice";

afterEach(cleanup);

const nobodys: DashboardLink = {
  device_id: "pond-desktop-c6fb8577",
  name: "Pond dashboard",
  device_type: "desktop",
  linked_to: null,
  pending: null,
  members: [
    { id: "emmanuel", name: "Emmanuel" },
    { id: "arlene", name: "Arlene" },
  ],
};

function fakeApi(states: DashboardLink[], delivered = true): DashboardLinkApi & { asked: string[] } {
  const asked: string[] = [];
  let i = 0;
  return {
    asked,
    dashboardLink: () => Promise.resolve(states[Math.min(i++, states.length - 1)]),
    requestDashboardLink: (id: string) => {
      asked.push(id);
      return Promise.resolve({ request_id: "r1", expires_at: "2026-12-17T01:10:00Z", delivered });
    },
  };
}

describe("DashboardLinkNotice", () => {
  it("says nothing on a dashboard that is already someone's", async () => {
    const api = fakeApi([{ ...nobodys, linked_to: { id: "emmanuel", name: "Emmanuel" }, members: [] }]);
    const { container } = render(<DashboardLinkNotice api={api} onLinked={() => {}} />);
    await waitFor(() => expect(container.innerHTML).toBe(""));
  });

  it("offers the members, asks the one chosen, and reloads once that member approves", async () => {
    const onLinked = vi.fn();
    const api = fakeApi([
      nobodys,
      { ...nobodys, pending: { request_id: "r1", profile_id: "emmanuel", name: "Emmanuel", expires_at: "x" } },
      { ...nobodys, linked_to: { id: "emmanuel", name: "Emmanuel" }, members: [] },
    ]);
    render(<DashboardLinkNotice api={api} onLinked={onLinked} pollMs={10} />);
    fireEvent.click(await screen.findByRole("button", { name: "Emmanuel" }));
    expect(await screen.findByText(/Asked Emmanuel\. Approve it on Emmanuel's phone/)).toBeTruthy();
    expect(api.asked).toEqual(["emmanuel"]);
    await waitFor(() => expect(onLinked).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.queryByText(/Asked Emmanuel/)).toBeNull());
  });

  it("keeps watching a request made before the page was reloaded", async () => {
    const onLinked = vi.fn();
    const api = fakeApi([
      { ...nobodys, pending: { request_id: "r1", profile_id: "emmanuel", name: "Emmanuel", expires_at: "x" } },
      { ...nobodys, linked_to: { id: "emmanuel", name: "Emmanuel" }, members: [] },
    ]);
    render(<DashboardLinkNotice api={api} onLinked={onLinked} pollMs={10} />);
    expect(await screen.findByText(/Asked Emmanuel/)).toBeTruthy();
    await waitFor(() => expect(onLinked).toHaveBeenCalledTimes(1));
  });

  it("says so when the member's phone could not be told", async () => {
    render(<DashboardLinkNotice api={fakeApi([nobodys], false)} onLinked={() => {}} />);
    fireEvent.click(await screen.findByRole("button", { name: "Arlene" }));
    expect(await screen.findByText("Arlene's phone could not be told. Open Devices on it to approve.")).toBeTruthy();
  });

  it("offers the members again when the request lapses unanswered", async () => {
    const api = fakeApi([nobodys]);
    render(<DashboardLinkNotice api={api} onLinked={() => {}} pollMs={10} />);
    const emmanuel = await screen.findByRole("button", { name: "Emmanuel" });
    await act(async () => {
      fireEvent.click(emmanuel);
    });
    expect(await screen.findByText("That was not approved in time. Ask again:")).toBeTruthy();
  });
});
