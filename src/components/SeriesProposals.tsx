import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { FacetCount, MergeGroup } from "../types";
import { aiSeriesSuggestions } from "../lib/api";
import { localSeriesGroups } from "../lib/correlate";
import { useI18n } from "../lib/i18n";

interface Props {
  /** Series in use and how many stickers carry each one. */
  series: FacetCount[];
  /** A merge is in flight: no second click and no closing. */
  busy: boolean;
  onMerge: (from: string[], into: string) => Promise<void> | void;
}

/**
 * The correlations the merge panel opens with: the library pairs the names it
 * can prove are the same work, the AI adds franquicia and spelling matches, and
 * every group waits for the user's tick before anything moves.
 */
export function SeriesProposals({ series, busy, onMerge }: Props) {
  const { t } = useI18n();
  const [aiGroups, setAiGroups] = useState<MergeGroup[]>([]);
  const [scanning, setScanning] = useState(false);
  const [scanError, setScanError] = useState<string | null>(null);
  const [picked, setPicked] = useState<string[]>([]);
  const [applying, setApplying] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // One text request per opening: cheap, and the answer is never cached because
  // the series list changes with every merge.
  const scan = useCallback(async () => {
    if (series.length < 2) return;
    setScanning(true);
    setScanError(null);
    try {
      setAiGroups(await aiSeriesSuggestions());
    } catch (err) {
      // Without keys or network the library's own pairs are still offered.
      setScanError(String(err));
    } finally {
      setScanning(false);
    }
  }, [series.length]);

  // Once per opening: a merge changes the list, and that must not cost another
  // request. The button above is there to ask again on purpose.
  const scanned = useRef(false);
  useEffect(() => {
    if (scanned.current) return;
    scanned.current = true;
    void scan();
  }, [scan]);

  const counts = useMemo(
    () => new Map(series.map((facet) => [facet.value, facet.count])),
    [series],
  );

  // A name that no longer exists (merged a moment ago) takes its group with it.
  const known = useMemo(() => new Set(series.map((facet) => facet.value)), [series]);
  const local = useMemo(() => localSeriesGroups(series), [series]);

  const proposals = useMemo(() => {
    const candidates = [
      ...local,
      ...aiGroups.filter((group) =>
        [group.canonico, ...group.variantes].every((name) => known.has(name)),
      ),
    ].sort((a, b) => b.variantes.length - a.variantes.length);
    // Two proposals cannot share a name: the wider one is kept.
    const claimed = new Set<string>();
    const out: MergeGroup[] = [];
    for (const group of candidates) {
      const names = [group.canonico, ...group.variantes];
      if (!names.length || names.some((name) => claimed.has(name))) continue;
      for (const name of names) claimed.add(name);
      out.push(group);
    }
    return out;
  }, [aiGroups, known, local]);

  const chosen = useMemo(
    () => proposals.filter((group) => picked.includes(group.canonico)),
    [picked, proposals],
  );
  const allPicked = proposals.length > 0 && chosen.length === proposals.length;

  const toggle = (canonico: string) =>
    setPicked((prev) =>
      prev.includes(canonico) ? prev.filter((name) => name !== canonico) : [...prev, canonico],
    );

  const apply = async () => {
    if (!chosen.length || applying || busy) return;
    setApplying(true);
    setError(null);
    setNote(null);
    try {
      for (const group of chosen) {
        await onMerge(group.variantes, group.canonico);
      }
      const moved = new Set(chosen.flatMap((group) => [group.canonico, ...group.variantes]));
      setAiGroups((prev) =>
        prev.filter((group) => ![group.canonico, ...group.variantes].some((n) => moved.has(n))),
      );
      setPicked([]);
      setNote(t("series.proposeDone", { n: chosen.length }));
    } catch (err) {
      setError(String(err));
    } finally {
      setApplying(false);
    }
  };

  return (
    <section className="merge-suggest">
      <div className="ai-field-head">
        <span className="field-label">{t("series.proposeTitle")}</span>
        <button
          className="link-btn"
          onClick={() => void scan()}
          disabled={scanning || busy || series.length < 2}
        >
          {t("series.proposeRescan")}
        </button>
      </div>
      <span className="muted small">{t("series.proposeNote")}</span>

      {scanning && <span className="ai-status warn">{t("series.proposeScanning")}</span>}
      {scanError && <span className="err small">{scanError}</span>}
      {proposals.length === 0 && !scanning && (
        <span className="muted small">{t("series.proposeNone")}</span>
      )}

      {proposals.length > 0 && (
        <>
          <ul className="merge-suggest-list series-proposals">
            {proposals.map((group) => {
              // The names fold into one series: the stickers they carry, added up.
              const names = [group.canonico, ...group.variantes];
              const figures = names.map((name) => counts.get(name) ?? 0);
              return (
                <li
                  key={group.canonico}
                  className={`merge-suggest-row${picked.includes(group.canonico) ? " is-picked" : ""}`}
                >
                  <label className="series-proposal">
                    <input
                      type="checkbox"
                      checked={picked.includes(group.canonico)}
                      disabled={applying || busy}
                      onChange={() => toggle(group.canonico)}
                    />
                    <span className="series-proposal-names">
                      <strong>{group.canonico}</strong>
                      <span
                        className="muted small series-proposal-variants"
                        title={names.map((name, i) => `${name} (${figures[i]})`).join(" · ")}
                      >
                        {"← "}
                        {group.variantes.join(" · ")}
                      </span>
                    </span>
                  </label>
                  <span className="merge-total">
                    {figures.join(" + ")} = <b>{figures.reduce((sum, n) => sum + n, 0)}</b>
                  </span>
                </li>
              );
            })}
          </ul>

          <div className="series-proposal-actions">
            <button
              className="link-btn"
              disabled={applying || busy}
              onClick={() =>
                setPicked(allPicked ? [] : proposals.map((group) => group.canonico))
              }
            >
              {allPicked ? t("series.proposeClear") : t("series.proposeMarkAll")}
            </button>
            <button
              className="ghost-btn"
              disabled={!chosen.length || applying || busy}
              onClick={() => void apply()}
            >
              {applying
                ? t("series.proposeApplying")
                : t("series.proposeApply", { n: chosen.length })}
            </button>
          </div>
        </>
      )}

      {note && <span className="muted small">{note}</span>}
      {error && <span className="err">{error}</span>}
    </section>
  );
}
