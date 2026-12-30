import { createRef } from "react";
import { render, screen, cleanup, fireEvent } from "@testing-library/react";
import { describe, expect, it, beforeEach, onTestFinished, vi } from "vitest";
import "../i18n";
import type { HouseholdNotice } from "../api/types";

const appState = {
  serverOnline: true,
  scheduleRuns: [],
  householdNotices: [] as HouseholdNotice[],
  noticeFeedFailed: false,
};
const dispatch = vi.fn();
const markNotificationsRead = vi.fn();

vi.mock("../state/useAppContext", () => ({
  useAppState: () => appState,
  useAppDispatch: () => dispatch,
}));

vi.mock("../api/PondApiClient", () => ({
  api: { markNotificationsRead: (ids: string[]) => markNotificationsRead(ids) },
}));

import { NotificationsPopover } from "./NotificationsPopover";

function notice(over: Partial<HouseholdNotice> = {}): HouseholdNotice {
  return {
    id: "n1",
    category: "info",
    title: "Model downloaded",
    body: '"qwen3" finished downloading and is ready to use.',
    timestamp: new Date().toISOString(),
    data: { open: "models", kind: "model_downloaded" },
    read: false,
    ...over,
  };
}

function mount(onClose = vi.fn(), go = vi.fn(), onSeeAll = vi.fn()) {
  const anchorRef = createRef<HTMLButtonElement>();
  render(<NotificationsPopover anchorRef={anchorRef} onClose={onClose} go={go} onSeeAll={onSeeAll} />);
  return { onClose, go, onSeeAll };
}

beforeEach(() => {
  appState.householdNotices = [];
  dispatch.mockReset();
  markNotificationsRead.mockReset().mockResolvedValue({ marked: 1 });
  onTestFinished(cleanup);
});

describe("NotificationsPopover", () => {
  it("opens on Unread and lists only unread notices there", () => {
    appState.householdNotices = [
      notice(),
      notice({ id: "n2", title: "Disk is fine", read: true, data: {} }),
    ];
    mount();
    expect(screen.getByRole("tab", { name: /Unread/ }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByText("Model downloaded")).toBeTruthy();
    expect(screen.queryByText("Disk is fine")).toBeNull();

    fireEvent.click(screen.getByRole("tab", { name: /All/ }));
    expect(screen.getByText("Disk is fine")).toBeTruthy();
  });

  it("opens on All when nothing is unread", () => {
    appState.householdNotices = [notice({ read: true })];
    mount();
    expect(screen.getByRole("tab", { name: /All/ }).getAttribute("aria-selected")).toBe("true");
  });

  it("opening a row with an action marks it read, follows it and closes", () => {
    appState.householdNotices = [notice()];
    const { onClose, go } = mount();
    fireEvent.click(screen.getByText("Model downloaded"));
    expect(markNotificationsRead).toHaveBeenCalledWith(["n1"]);
    expect(go).toHaveBeenCalledWith("models", undefined);
    expect(onClose).toHaveBeenCalled();
  });

  it("closes on Escape and on a press outside, not on one inside", () => {
    appState.householdNotices = [notice()];
    const { onClose } = mount();
    fireEvent.mouseDown(screen.getByRole("dialog"));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.mouseDown(document.body);
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("See all hands over to the full page", () => {
    const { onSeeAll } = mount();
    fireEvent.click(screen.getByRole("button", { name: "See all notifications" }));
    expect(onSeeAll).toHaveBeenCalled();
  });
});
