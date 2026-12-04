import { useEffect } from "react";
import { useI18n } from "../lib/i18n";

export interface FailureItem {
  name: string;
  message: string;
}

interface Props {
  /** Heading, e.g. «No se pudieron leer 5 archivos». */
  title: string;
  /** One entry per file the pass skipped, with the reason it was skipped. */
  failures: FailureItem[];
  onClose: () => void;
}

/**
 * The list behind a failed pass. The toast only has room for the count, so the
 * names and reasons are here: the user can fix or remove exactly those files
 * instead of guessing which ones the count meant.
 */
export function FailurePanel({ title, failures, onClose }: Props) {
  const { t } = useI18n();

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div className="picker-backdrop" onPointerDown={onClose}>
      <div
        className="picker failure-panel"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onPointerDown={(event) => event.stopPropagation()}
      >
        <header className="picker-head">
          <div className="series-headtext">
            <span className="field-label">{title}</span>
            <p className="muted small series-note">{t("library.failuresNote")}</p>
          </div>
          <button className="icon-btn" onClick={onClose} aria-label={t("detail.close")}>
            ✕
          </button>
        </header>

        <ul className="picker-list failure-list">
          {failures.map((failure, index) => (
            <li className="failure-row" key={`${failure.name}-${index}`}>
              <span className="failure-name" title={failure.name}>
                {failure.name}
              </span>
              <span className="failure-message" title={failure.message}>
                {failure.message}
              </span>
            </li>
          ))}
        </ul>

        <footer className="picker-foot">
          <span className="muted small">
            {t("library.failuresCount", { n: failures.length })}
          </span>
          <button className="ghost-btn" onClick={onClose}>
            {t("common.done")}
          </button>
        </footer>
      </div>
    </div>
  );
}
