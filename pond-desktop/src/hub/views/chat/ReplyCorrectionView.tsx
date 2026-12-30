import { useState } from "react";
import type { ReplyCorrection } from "../../../api/types";

const NOT_SAVED = "That correction was not kept. Check the pond is running, then try again.";
const NOT_UNDONE = "The lesson is still kept. Check the pond is running, then try again.";

/** One line telling Goose what a reply got wrong; it opens with a thumbs down. */
export function CorrectionBox({
  onTeach,
  onClose,
}: {
  onTeach: (text: string) => Promise<void>;
  onClose: () => void;
}) {
  const [text, setText] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const teach = async () => {
    if (!text.trim() || saving) return;
    setSaving(true);
    setError(null);
    try {
      await onTeach(text.trim());
    } catch {
      setError(NOT_SAVED);
      setSaving(false);
    }
  };

  return (
    <form
      className="ch-correction"
      onSubmit={(e) => {
        e.preventDefault();
        void teach();
      }}
    >
      <input
        className="ch-correction__input"
        aria-label="What should Goose have done?"
        placeholder="What should Goose have done? e.g. not that TV, the bedroom one"
        maxLength={200}
        autoFocus
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") onClose();
        }}
      />
      <button type="submit" className="turn-limit__btn" disabled={!text.trim() || saving}>
        Teach Goose
      </button>
      <button type="button" className="turn-limit__btn" onClick={onClose}>
        Not now
      </button>
      {error && <span className="ch-correction__error" role="alert">{error}</span>}
    </form>
  );
}

/** What Goose took from a correction, and the way to take it back. */
export function LearntLine({
  correction,
  onUndo,
}: {
  correction: ReplyCorrection;
  onUndo: () => Promise<void>;
}) {
  const [undoing, setUndoing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const undo = async () => {
    setUndoing(true);
    setError(null);
    try {
      await onUndo();
    } catch {
      setError(NOT_UNDONE);
      setUndoing(false);
    }
  };

  return (
    <div className="ch-correction">
      <span className="ch-correction__note">
        {correction.lesson
          ? `Goose learnt: ${correction.lesson.text}`
          : `You said: ${correction.text}. This reply has no lesson of its own.`}
      </span>
      <button type="button" className="turn-limit__btn" disabled={undoing} onClick={() => void undo()}>
        Undo
      </button>
      {error && <span className="ch-correction__error" role="alert">{error}</span>}
    </div>
  );
}
