import { useEffect, useRef } from "react";
import { useI18n } from "../lib/i18n";

interface Props {
  /** Where the right click landed, in window pixels. */
  x: number;
  y: number;
  onCopy: () => void;
  onSave: () => void;
  onReveal: () => void;
  onClose: () => void;
}

/**
 * What a right click offers about one sticker: its own file, kept as it was
 * imported, and where that file lives. Never the preview.
 */
export function ContextMenu({ x, y, onCopy, onSave, onReveal, onClose }: Props) {
  const { t } = useI18n();
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onDown = (event: PointerEvent) => {
      if (!ref.current?.contains(event.target as Node)) onClose();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    document.addEventListener("pointerdown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [onClose]);

  // Kept inside the window, so a card at the right edge still opens it whole.
  const left = Math.max(8, Math.min(x, window.innerWidth - 232));
  const top = Math.max(8, Math.min(y, window.innerHeight - 108));

  const pick = (action: () => void) => {
    onClose();
    action();
  };

  return (
    <div className="context-menu" role="menu" style={{ left, top }} ref={ref}>
      <button role="menuitem" onClick={() => pick(onCopy)}>
        {t("menu.copy")}
      </button>
      <button role="menuitem" onClick={() => pick(onSave)}>
        {t("menu.saveOriginal")}
      </button>
      <button role="menuitem" onClick={() => pick(onReveal)}>
        {t("menu.reveal")}
      </button>
    </div>
  );
}
