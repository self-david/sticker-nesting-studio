import { useEffect, useState } from "react";
import { useI18n } from "../lib/i18n";

interface Props {
  src: string;
  alt: string;
  ext?: string;
  className?: string;
  /** Hides the explanatory line, for tiny previews. */
  compact?: boolean;
  /** The angle chosen in the detail panel, so the preview reads sideways too. */
  turn?: number;
  /** Width ÷ height, used to shrink a diagonal turn back into its box. */
  aspect?: number;
  /** How much of the square box the artwork fills before turning. */
  fill?: number;
}

/** One drawn image: what it shows and how it is turned. */
interface View {
  src: string;
  turn: number;
  aspect: number;
}

/**
 * A turned image grows past its square box on a diagonal turn, so it is
 * scaled by just enough for the whole artwork to stay visible.
 */
function turnFit(aspect: number, deg: number, fill: number): number {
  const radians = (deg * Math.PI) / 180;
  const cos = Math.abs(Math.cos(radians));
  const sin = Math.abs(Math.sin(radians));
  if (sin === 0) return 1;
  const ratio = Number.isFinite(aspect) && aspect > 0 ? aspect : 1;
  const w = ratio >= 1 ? fill : fill * ratio;
  const h = ratio >= 1 ? fill / ratio : fill;
  const wide = w * cos + h * sin;
  const tall = w * sin + h * cos;
  return Math.min(1, 1 / Math.max(wide, tall));
}

function turnStyle(view: View, fill: number) {
  return {
    transform: `rotate(${view.turn}deg) scale(${turnFit(view.aspect, view.turn, fill)})`,
  };
}

/**
 * Image with a visible failure state. If the Tauri asset protocol cannot
 * serve the file, the user sees which sticker is missing its preview instead
 * of a silent broken image.
 *
 * Changing sticker fades the outgoing art into the incoming one: turning
 * between two different artworks read as the sticker itself spinning, which
 * it never did.
 */
export function Thumb({
  src,
  alt,
  ext,
  className,
  compact = false,
  turn = 0,
  aspect = 1,
  fill = 0.84,
}: Props) {
  const { t } = useI18n();
  const [failed, setFailed] = useState(false);
  const [shown, setShown] = useState<View>({ src, turn, aspect });
  const [leaving, setLeaving] = useState<View | null>(null);

  useEffect(() => {
    setFailed(false);
  }, [src]);

  // Same artwork, new angle: the image itself turns. Another artwork: a short
  // cross-fade, so the change of selection never looks like a spin.
  useEffect(() => {
    if (src === shown.src) {
      if (turn !== shown.turn || aspect !== shown.aspect) {
        setShown((prev) => ({ ...prev, turn, aspect }));
      }
      return;
    }
    setLeaving(shown);
    setShown({ src, turn, aspect });
  }, [src, turn, aspect, shown]);

  useEffect(() => {
    if (!leaving) return;
    const timer = window.setTimeout(() => setLeaving(null), 160);
    return () => window.clearTimeout(timer);
  }, [leaving]);

  if (!shown.src || failed) {
    return (
      <div
        className={`thumb-missing${compact ? " is-compact" : ""}`}
        role="img"
        aria-label={`${alt}: ${t("thumb.failed")}`}
      >
        <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
          <rect x="3" y="4.5" width="18" height="15" rx="2.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
          <path d="M3.5 16l5-5 4 4 3-3 5.5 5.5" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" />
        </svg>
        <span className="thumb-missing-ext">{ext ? ext.toUpperCase() : "IMG"}</span>
        {!compact && <span className="thumb-missing-text">{t("thumb.failed")}</span>}
      </div>
    );
  }

  return (
    <span className="thumb-stack">
      {leaving && (
        <img
          className={`thumb-leaving${className ? ` ${className}` : ""}`}
          src={leaving.src}
          alt=""
          aria-hidden="true"
          draggable={false}
          style={turnStyle(leaving, fill)}
        />
      )}
      <img
        key={shown.src}
        className={`thumb-arriving${className ? ` ${className}` : ""}`}
        src={shown.src}
        alt={alt}
        loading="lazy"
        decoding="async"
        draggable={false}
        onError={() => setFailed(true)}
        style={{ ...turnStyle(shown, fill), transition: "transform 0.16s ease-out" }}
      />
    </span>
  );
}
