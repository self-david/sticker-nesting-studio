import { useEffect, useRef, useState } from "react";
import type { FacetCount, TagCount } from "../types";
import { useI18n } from "../lib/i18n";

interface Props {
  series: FacetCount[];
  tipos: FacetCount[];
  tags: TagCount[];
  activeSerie: string | null;
  activeTipo: string | null;
  activeTags: string[];
  /** Only the stickers whose cut line is their own rectangle. */
  rectOnly: boolean;
  /** The scan is running: the count is not known yet. */
  rectBusy: boolean;
  /** How many stickers the scan found, or null until it has run. */
  rectCount: number | null;
  onSelectSerie: (value: string | null) => void;
  onSelectTipo: (value: string | null) => void;
  onToggleTag: (tag: string) => void;
  onClearTags: () => void;
  onToggleRect: () => void;
  /** Alt+click: forget the decisions and scan the whole library again. */
  onRecalcRect: () => void;
}

export function FacetFilters({
  series,
  tipos,
  tags,
  activeSerie,
  activeTipo,
  activeTags,
  rectOnly,
  rectBusy,
  rectCount,
  onSelectSerie,
  onSelectTipo,
  onToggleTag,
  onClearTags,
  onToggleRect,
  onRecalcRect,
}: Props) {
  const { t } = useI18n();
  const [tagsOpen, setTagsOpen] = useState(false);
  const tagsRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!tagsOpen) return;
    const handler = (event: MouseEvent) => {
      if (!tagsRef.current?.contains(event.target as Node)) setTagsOpen(false);
    };
    document.addEventListener("mousedown", handler);
    return () => document.removeEventListener("mousedown", handler);
  }, [tagsOpen]);

  return (
    <div className="facet-filters">
      <label className="facet-filter">
        <span className="facet-filter-label">{t("facet.series")}</span>
        <select
          className="facet-select"
          value={activeSerie === null ? "__all__" : activeSerie}
          onChange={(e) => {
            const v = e.target.value;
            if (v === "__all__") onSelectSerie(null);
            else onSelectSerie(v);
          }}
        >
          <option value="__all__">{t("facet.all")}</option>
          {series.map((item) => (
            <option key={item.value || "none"} value={item.value}>
              {item.value || t("facet.noSerie")} ({item.count})
            </option>
          ))}
        </select>
      </label>
      {activeSerie !== null && (
        <button className="link-btn" onClick={() => onSelectSerie(null)}>
          {t("facet.clear")}
        </button>
      )}
      <label className="facet-filter">
        <span className="facet-filter-label">{t("facet.tipos")}</span>
        <select
          className="facet-select"
          value={activeTipo === null ? "__all__" : activeTipo}
          onChange={(e) => {
            const v = e.target.value;
            if (v === "__all__") onSelectTipo(null);
            else onSelectTipo(v);
          }}
        >
          <option value="__all__">{t("facet.all")}</option>
          {tipos.map((item) => (
            <option key={item.value || "none"} value={item.value}>
              {item.value || t("facet.noTipo")} ({item.count})
            </option>
          ))}
        </select>
      </label>
      {activeTipo !== null && (
        <button className="link-btn" onClick={() => onSelectTipo(null)}>
          {t("facet.clear")}
        </button>
      )}

      <button
        type="button"
        className={`facet-rect${rectOnly ? " is-on" : ""}`}
        aria-pressed={rectOnly}
        title={t("facet.rectHint")}
        onClick={(event) => {
          // Alt+click forgets the stored answers, for artwork that changed
          // outside the app or for a retuned outline check.
          if (event.altKey) onRecalcRect();
          else onToggleRect();
        }}
        disabled={rectBusy}
      >
        {t("facet.rect")}
        {rectCount !== null ? ` (${rectCount})` : rectBusy ? " …" : ""}
      </button>

      <div className="facet-filter facet-tags" ref={tagsRef}>
        <button
          className="facet-tags-btn"
          type="button"
          onClick={() => setTagsOpen((o) => !o)}
        >
          {t("tags.title")}
          {activeTags.length > 0 ? ` (${activeTags.length})` : ""}
        </button>
        {tagsOpen && (
          <div className="facet-tags-popover">
            {tags.length === 0 && <p className="muted small">{t("tags.none")}</p>}
            {tags.map((tag) => (
              <label key={tag.tag} className="facet-tag-row">
                <input
                  type="checkbox"
                  checked={activeTags.includes(tag.tag)}
                  onChange={() => onToggleTag(tag.tag)}
                />
                <span className="facet-tag-name">{tag.tag}</span>
                <span className="tag-count">{tag.count}</span>
              </label>
            ))}
            {activeTags.length > 0 && (
              <button className="link-btn" onClick={onClearTags}>
                {t("tags.clear")}
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
