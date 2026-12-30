import { describe, it, expect, afterEach, vi } from "vitest";
import { render, screen, cleanup, fireEvent, waitFor } from "@testing-library/react";
import { CorrectionBox, LearntLine } from "./ReplyCorrectionView";

afterEach(cleanup);

describe("CorrectionBox", () => {
  it("teaches Goose the line typed, and says so when it was not kept", async () => {
    const onTeach = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValue(undefined);
    render(<CorrectionBox onTeach={onTeach} onClose={() => {}} />);
    const teach = screen.getByRole("button", { name: "Teach Goose" }) as HTMLButtonElement;
    expect(teach.disabled).toBe(true);

    fireEvent.change(screen.getByLabelText("What should Goose have done?"), {
      target: { value: "  not that TV, the bedroom one " },
    });
    fireEvent.click(teach);

    await waitFor(() => expect(screen.getByRole("alert")).toBeTruthy());
    expect(onTeach).toHaveBeenCalledWith("not that TV, the bedroom one");
    fireEvent.click(teach);
    await waitFor(() => expect(onTeach).toHaveBeenCalledTimes(2));
  });

  it("closes on Escape", () => {
    const onClose = vi.fn();
    render(<CorrectionBox onTeach={vi.fn()} onClose={onClose} />);
    fireEvent.keyDown(screen.getByLabelText("What should Goose have done?"), { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });
});

describe("LearntLine", () => {
  it("shows the lesson Goose kept and undoes it", async () => {
    const onUndo = vi.fn().mockResolvedValue(undefined);
    render(
      <LearntLine
        correction={{ text: "the bedroom one", lesson: { id: "l1", text: 'When asked "turn on the TV": the bedroom one' } }}
        onUndo={onUndo}
      />,
    );
    expect(screen.getByText('Goose learnt: When asked "turn on the TV": the bedroom one')).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    await waitFor(() => expect(onUndo).toHaveBeenCalled());
  });

  it("says when the lesson is no longer kept", () => {
    render(<LearntLine correction={{ text: "the bedroom one" }} onUndo={vi.fn()} />);
    expect(screen.getByText("You said: the bedroom one. This reply has no lesson of its own.")).toBeTruthy();
  });
});
