import type { ImportProgress, LibraryInfo } from "../types";
import { useI18n } from "../lib/i18n";
import { fmtBytes } from "../lib/format";

interface Props {
  view: "library" | "sheet" | "config";
  onViewChange: (view: "library" | "sheet" | "config") => void;
  info: LibraryInfo | null;
  sheetCount: number;
  onOpenFolder: () => void;
  onRecalcDpi: () => void;
  /** A density pass over the library is running. */
  recalcBusy: boolean;
  /** The single storage pass: PNG lossless, then lossy where it is needed. */
  onOptimize: () => void;
  optimizeBusy: boolean;
  /** How far the running storage pass has got. */
  optimizeProgress: ImportProgress | null;
  onExportLibrary: () => void;
  onImportLibrary: () => void;
  /** A whole-library export or import is running. */
  archiveBusy: boolean;
  aiPending: number;
  onOpenAi: () => void;
  /** The series merge panel, kept in this bar so it is easy to find. */
  onOpenMerge: () => void;
}

export function Sidebar({
  view,
  onViewChange,
  info,
  sheetCount,
  onOpenFolder,
  onRecalcDpi,
  recalcBusy,
  onOptimize,
  optimizeBusy,
  optimizeProgress,
  onExportLibrary,
  onImportLibrary,
  archiveBusy,
  aiPending,
  onOpenAi,
  onOpenMerge,
}: Props) {
  const { t, lang, setLang } = useI18n();

  return (
    <aside className="sidebar">
      <div className="brand">
        <div className="brand-mark" aria-hidden="true">
          <svg viewBox="0 0 32 32" width="28" height="28">
            <rect x="2.5" y="2.5" width="16" height="16" rx="4.5" fill="none" stroke="currentColor" strokeWidth="2" />
            <rect x="13.5" y="13.5" width="16" height="16" rx="4.5" fill="none" stroke="currentColor" strokeWidth="2" opacity="0.55" />
          </svg>
        </div>
        <div className="brand-text">
          <strong>{t("app.name")}</strong>
          <span>{t("app.tagline")}</span>
        </div>
      </div>

      <nav className="nav">
        <button
          className={`nav-item${view === "library" ? " is-active" : ""}`}
          onClick={() => onViewChange("library")}
        >
          <span className="nav-dot" />
          {t("nav.library")}
          {info && <span className="nav-count">{info.count}</span>}
        </button>
        <button
          className={`nav-item${view === "sheet" ? " is-active" : ""}`}
          onClick={() => onViewChange("sheet")}
        >
          <span className="nav-dot" />
          {t("nav.sheet")}
          {sheetCount > 0 && <span className="nav-pill">{sheetCount}</span>}
        </button>
        <button className="nav-item" onClick={onOpenAi}>
          <span className="nav-dot" />
          {t("nav.ai")}
          {aiPending > 0 && <span className="nav-count">{aiPending}</span>}
        </button>
        <button className="nav-item" onClick={onOpenMerge}>
          <span className="nav-dot" />
          {t("nav.merge")}
        </button>
        <button
          className={`nav-item${view === "config" ? " is-active" : ""}`}
          onClick={() => onViewChange("config")}
        >
          <span className="nav-dot" />
          {t("nav.settings")}
        </button>
      </nav>


      <div className="sidebar-footer">
        <div className="lang-switch" role="group">
          <button className={lang === "es" ? "is-active" : ""} onClick={() => setLang("es")}>
            ES
          </button>
          <button className={lang === "en" ? "is-active" : ""} onClick={() => setLang("en")}>
            EN
          </button>
        </div>
        {info && (
          <>
            <div className="storage-line">
              <span>{t("library.size", { size: fmtBytes(info.bytes) })}</span>
            </div>
            <button className="ghost-btn" onClick={onOpenFolder}>
              {t("library.openFolder")}
            </button>
            <button
              className="ghost-btn"
              onClick={onRecalcDpi}
              disabled={recalcBusy || info.count === 0}
              title={t("library.recalcTitle")}
            >
              {recalcBusy ? t("library.recalcBusy") : t("library.recalc")}
            </button>
            <button
              className="ghost-btn"
              onClick={onOptimize}
              disabled={optimizeBusy || info.count === 0}
              title={t("library.optimizeTitle")}
            >
              {optimizeBusy
                ? optimizeProgress
                  ? t("library.optimizeProgress", {
                      done: optimizeProgress.done,
                      total: optimizeProgress.total,
                    })
                  : t("library.optimizeBusy")
                : t("library.optimize")}
            </button>
            <button
              className="ghost-btn"
              onClick={onExportLibrary}
              disabled={archiveBusy || info.count === 0}
            >
              {archiveBusy ? t("library.archiving") : t("library.export")}
            </button>
            <button className="ghost-btn" onClick={onImportLibrary} disabled={archiveBusy}>
              {t("library.import")}
            </button>
          </>
        )}
      </div>
    </aside>
  );
}
