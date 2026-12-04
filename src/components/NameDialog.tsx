import { useEffect, useRef, useState } from "react";
import { useI18n } from "../lib/i18n";

interface Props {
  title: string;
  initial: string;
  submitLabel: string;
  onCancel: () => void;
  onSubmit: (name: string) => void;
}

/** One short question in place, so saving a template does not leave the panel. */
export function NameDialog({ title, initial, submitLabel, onCancel, onSubmit }: Props) {
  const { t } = useI18n();
  const [name, setName] = useState(initial);
  const inputRef = useRef<HTMLInputElement>(null);
  const clean = name.trim();

  useEffect(() => {
    inputRef.current?.select();
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      onCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  return (
    <div className="picker-backdrop" onPointerDown={onCancel}>
      <form
        className="picker ask-panel"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onPointerDown={(event) => event.stopPropagation()}
        onSubmit={(event) => {
          event.preventDefault();
          if (clean) onSubmit(clean);
        }}
      >
        <p className="ask-text">{title}</p>
        <input
          ref={inputRef}
          className="text-input"
          value={name}
          maxLength={80}
          spellCheck={false}
          onChange={(event) => setName(event.target.value)}
        />
        <div className="archive-actions ask-actions">
          <button type="button" className="ghost-btn" onClick={onCancel}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="primary-btn" disabled={!clean}>
            {submitLabel}
          </button>
        </div>
      </form>
    </div>
  );
}
