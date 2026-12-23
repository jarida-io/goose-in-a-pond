import { useRef, useState, type CSSProperties } from "react";
import { Check, ImagePlus, Trash2 } from "lucide-react";
import {
  useWallpaper,
  imageFileToDataUrl,
  WALLPAPER_PRESETS,
  VEIL_MIN,
  VEIL_MAX,
  VEIL_READABLE,
  type Wallpaper,
  type WallpaperPreset,
} from "../../state/wallpaperStore";
import { Switch } from "../../../components/Switch";
import "./wallpaper-card.css";

function same(a: Wallpaper, b: Wallpaper): boolean {
  if (a.kind !== b.kind) return false;
  if (a.kind === "preset" && b.kind === "preset") return a.preset === b.preset;
  return true;
}

function Tile({
  label,
  background,
  active,
  onSelect,
}: {
  label: string;
  background: string | null;
  active: boolean;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      className="wptile"
      data-active={active}
      aria-pressed={active}
      aria-label={`${label} wallpaper${active ? " (selected)" : ""}`}
      onClick={onSelect}
    >
      <span
        className="wptile__swatch"
        data-empty={background === null || undefined}
        style={background ? ({ background: `${background} center / cover no-repeat` } as CSSProperties) : undefined}
      >
        {active && <Check size={18} strokeWidth={3} aria-hidden="true" />}
      </span>
      <span className="wptile__name">{label}</span>
    </button>
  );
}

/** Appearance's wallpaper controls: a preset or your own picture, how dim, and whether softened. */
export function WallpaperCard() {
  const { wallpaper, veil, soften, setWallpaper, setVeil, setSoften } = useWallpaper();
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  function choose(w: Wallpaper) {
    setError(null);
    if (!setWallpaper(w)) setError("This device has no room left to keep that wallpaper.");
  }

  async function onFile(file: File | undefined) {
    if (!file) return;
    setBusy(true);
    setError(null);
    try {
      const dataUrl = await imageFileToDataUrl(file);
      if (!setWallpaper({ kind: "image", dataUrl })) {
        setError("That picture is too large to keep on this device. Try a smaller one.");
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : "That picture could not be read.");
    } finally {
      setBusy(false);
      if (input.current) input.current.value = "";
    }
  }

  const hasWallpaper = wallpaper.kind !== "none";
  const credit = wallpaper.kind === "preset" ? WALLPAPER_PRESETS[wallpaper.preset].credit : undefined;

  return (
    <div className="wpcard">
      <div className="wpcard__tiles">
        <Tile label="None" background={null} active={wallpaper.kind === "none"} onSelect={() => choose({ kind: "none" })} />
        {(Object.keys(WALLPAPER_PRESETS) as WallpaperPreset[]).map((id) => (
          <Tile
            key={id}
            label={WALLPAPER_PRESETS[id].name}
            background={WALLPAPER_PRESETS[id].css}
            active={same(wallpaper, { kind: "preset", preset: id })}
            onSelect={() => choose({ kind: "preset", preset: id })}
          />
        ))}
        {wallpaper.kind === "image" && (
          <Tile label="Your picture" background={`url("${wallpaper.dataUrl}")`} active onSelect={() => {}} />
        )}
      </div>

      <div className="wpcard__actions">
        <input
          ref={input}
          type="file"
          accept="image/*"
          className="wpcard__file"
          aria-label="Choose a picture for the wallpaper"
          onChange={(e) => onFile(e.target.files?.[0])}
        />
        <button type="button" className="wpcard__btn" onClick={() => input.current?.click()} disabled={busy}>
          <ImagePlus size={16} aria-hidden="true" />
          {busy ? "Preparing the picture…" : "Choose a picture"}
        </button>
        {wallpaper.kind === "image" && (
          <button type="button" className="wpcard__btn wpcard__btn--quiet" onClick={() => choose({ kind: "none" })}>
            <Trash2 size={15} aria-hidden="true" />
            Remove picture
          </button>
        )}
      </div>
      <p className="wpcard__hint">Kept on this device only, like the theme. A picture is scaled to fit a large screen first.</p>
      {credit && <p className="wpcard__hint">{credit}</p>}

      {error && (
        <p className="wpcard__error" role="alert">
          {error}
        </p>
      )}

      {hasWallpaper && (
        <>
          <div className="srow" style={{ cursor: "default" }}>
            <div className="srow__text">
              <label className="srow__label" htmlFor="wp-dim">Dim</label>
              <span className="srow__sub" id="wp-dim-hint">
                {veil < VEIL_READABLE
                  ? "Text outside the cards may be hard to read over some pictures"
                  : "How much of the page colour lies over the picture. 0% shows it as it is"}
              </span>
            </div>
            <div className="srow__control wpcard__dim">
              <input
                id="wp-dim"
                type="range"
                aria-describedby="wp-dim-hint"
                min={Math.round(VEIL_MIN * 100)}
                max={Math.round(VEIL_MAX * 100)}
                step={1}
                value={Math.round(veil * 100)}
                onChange={(e) => setVeil(Number(e.target.value) / 100)}
              />
              <span className="wpcard__pct">{Math.round(veil * 100)}%</span>
            </div>
          </div>
          <div className="srow" style={{ cursor: "default" }}>
            <div className="srow__text">
              <span className="srow__label">Soften</span>
              <span className="srow__sub">Blur the picture so it sits further back</span>
            </div>
            <div className="srow__control">
              <Switch checked={soften} onChange={setSoften} label="Soften the wallpaper" />
            </div>
          </div>
        </>
      )}
    </div>
  );
}
