import { useEffect, useRef, useState } from "react";
import type { AiFailure, AiStatus, ImportProgress, Sticker } from "../types";
import {
  aiDescribe,
  aiStatus,
  aiTagSuggestions,
  mergeTags,
  onClassifyProgress,
} from "../lib/api";
import { useI18n } from "../lib/i18n";
import { MergeSuggestions } from "./MergeSuggestions";

interface Props {
  open: boolean;
  /** Every sticker that has never been processed by the AI. */
  pending: Sticker[];
  total: number;
  onClose: () => void;
  /** Reloads the library once the run is over. */
  onUpdated: () => Promise<void> | void;
  /** Stickers the text classifier has not looked at yet. */
  unclassified: number;
  /** Runs the text-only classification and reports back through a toast. */
  onClassify: () => Promise<void>;
  /** Keys and models live in the settings view, not in this dialog. */
  onOpenConfig: () => void;
}

export function AiPanel({
  open,
  pending,
  total,
  onClose,
  onUpdated,
  unclassified,
  onClassify,
  onOpenConfig,
}: Props) {
  const { t } = useI18n();
  const [status, setStatus] = useState<AiStatus | null>(null);
  const [keyError, setKeyError] = useState<string | null>(null);
  const [running, setRunning] = useState(false);
  const [classifying, setClassifying] = useState(false);
  const [done, setDone] = useState(0);
  const [goal, setGoal] = useState(0);
  /** How far the series and type pass has got, straight from the backend. */
  const [classifyProgress, setClassifyProgress] = useState<ImportProgress | null>(null);
  const [failures, setFailures] = useState<AiFailure[]>([]);
  const [summary, setSummary] = useState<{
    updated: number;
    failed: number;
    cancelled: boolean;
    cached: number;
  } | null>(null);
  const cancelRef = useRef(false);

  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    setKeyError(null);
    setSummary(null);
    setFailures([]);
    setDone(0);
    aiStatus()
      .then((next) => {
        if (!cancelled) setStatus(next);
      })
      .catch((err) => {
        if (!cancelled) setKeyError(String(err));
      });
    return () => {
      cancelled = true;
    };
  }, [open]);

  // Esc closes the dialog, like the ✕: not while a batch is halfway through.
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || running || classifying) return;
      onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, running, classifying, onClose]);

  if (!open) return null;

  const keys = status?.keys ?? [];
  const configured = keys.length > 0;

  const classify = async () => {
    setClassifying(true);
    // The bar follows the batches the backend answers, the same way naming does.
    setClassifyProgress({ done: 0, total: unclassified });
    const stop = await onClassifyProgress(setClassifyProgress).catch(() => () => {});
    try {
      await onClassify();
    } finally {
      stop();
      setClassifyProgress(null);
      setClassifying(false);
    }
  };

  // One sticker at a time; each request takes the next key in the list.
  const run = async () => {
    if (!configured || !pending.length || running) return;
    cancelRef.current = false;
    setRunning(true);
    setDone(0);
    setGoal(pending.length);
    setFailures([]);
    setSummary(null);

    const queue = pending.map((s) => s.id);
    const failed: AiFailure[] = [];
    let processed = 0;
    let cached = 0;
    let stop = false;

    while (queue.length && !cancelRef.current && !stop) {
      const id = queue.shift();
      if (!id) break;
      try {
        const report = await aiDescribe([id]);
        cached += report.cached;
        for (const failure of report.failures) {
          failed.push(failure);
          if (/api key|clave/i.test(failure.message)) stop = true;
        }
      } catch (err) {
        const message = String(err);
        failed.push({ id, message });
        if (/api key|clave/i.test(message)) stop = true;
      }
      processed += 1;
      setDone(processed);
    }

    setRunning(false);
    setFailures(failed);
    setSummary({
      updated: processed - failed.length,
      failed: failed.length,
      cancelled: cancelRef.current || stop,
      cached,
    });
    await onUpdated();
  };

  const remaining = pending.length;

  return (
    <div
      className="ai-backdrop"
      onPointerDown={(e) => {
        if (e.target === e.currentTarget && !running && !classifying) onClose();
      }}
    >
      <div className="ai-panel" role="dialog" aria-modal="true" aria-label={t("ai.title")}>
        <header className="ai-head">
          <div>
            <h2>{t("ai.title")}</h2>
            <p className="muted small">{t("ai.subtitle")}</p>
          </div>
          <button className="icon-btn" onClick={onClose} title={t("ai.close")} disabled={running}>
            ✕
          </button>
        </header>

        <div className="ai-body">
          {keyError && <span className="err">{keyError}</span>}

          <section className="ai-field">
            <div className="ai-field-head">
              <span className="field-label">{t("ai.keysTitle")}</span>
              <button className="link-btn" onClick={onOpenConfig}>
                {t("ai.keysManage")}
              </button>
            </div>
            {status === null ? (
              <span className="ai-status warn">{t("ai.loading")}</span>
            ) : configured ? (
              <span className="ai-status">
                <span className="ok">{t("ai.keysCount", { n: keys.length })}</span>
              </span>
            ) : (
              <span className="ai-status warn">{t("ai.keysMissing")}</span>
            )}
          </section>

          {(running || summary) && (
            <section className="ai-progress-box">
              <div
                className="ai-progress"
                role="progressbar"
                aria-valuemin={0}
                aria-valuemax={goal}
                aria-valuenow={done}
              >
                <span style={{ width: `${goal ? Math.round((done / goal) * 100) : 0}%` }} />
              </div>
              <span className="muted small">
                {running
                  ? t("ai.running", { done, n: goal })
                  : summary?.cancelled
                    ? t("ai.cancelled", { n: done })
                    : summary && summary.cached > 0
                      ? t("ai.doneCached", {
                          n: summary.updated,
                          cached: summary.cached,
                        })
                      : t("ai.done", { n: summary?.updated ?? 0 })}
              </span>
              {!running && (summary?.failed ?? 0) > 0 && (
                <span className="err small">{t("ai.failed", { n: summary?.failed ?? 0 })}</span>
              )}
              {failures.length > 0 && (
                <ul className="ai-errors">
                  {failures.slice(0, 4).map((failure, index) => (
                    <li key={`${failure.id}-${index}`}>{failure.message}</li>
                  ))}
                </ul>
              )}
            </section>
          )}

          <section className="ai-field">
            <div className="ai-field-head">
              <span className="field-label">{t("ai.classifyTitle")}</span>
            </div>
            <span className="muted small">{t("ai.classifyNote")}</span>
            <button
              className="ghost-btn"
              onClick={() => void classify()}
              disabled={running || classifying || unclassified === 0}
              title={configured ? undefined : t("ai.needKey")}
            >
              {classifying
                ? t("ai.classifying")
                : unclassified === 0
                  ? t("ai.classifyNone")
                  : t("ai.classify", { n: unclassified })}
            </button>
            {classifying && classifyProgress && (
              <>
                <div
                  className="ai-progress"
                  role="progressbar"
                  aria-valuemin={0}
                  aria-valuemax={classifyProgress.total}
                  aria-valuenow={classifyProgress.done}
                >
                  <span
                    style={{
                      width: `${
                        classifyProgress.total
                          ? Math.round(
                              (classifyProgress.done / classifyProgress.total) * 100,
                            )
                          : 0
                      }%`,
                    }}
                  />
                </div>
                <span className="muted small">
                  {t("ai.running", {
                    done: classifyProgress.done,
                    n: classifyProgress.total,
                  })}
                </span>
              </>
            )}
          </section>

          <MergeSuggestions
            disabled={running || classifying}
            scan={aiTagSuggestions}
            apply={async (group) => {
              const moved = await mergeTags(group.variantes, group.canonico);
              await onUpdated();
              return t("ai.tagsMerged", { n: moved, name: group.canonico });
            }}
            keys={{
              title: "ai.tagsTitle",
              note: "ai.tagsNote",
              scan: "ai.tagsScan",
              scanning: "ai.tagsScanning",
              none: "ai.tagsNone",
              apply: "ai.tagsApply",
              applying: "ai.tagsApplying",
              failed: "ai.tagsFailed",
            }}
          />
        </div>

        <section className="ai-run">
          <div>
            <strong>
              {remaining === 0
                ? t("ai.pendingNone")
                : t("ai.pending", { n: remaining, total })}
            </strong>
            <p className="muted small ai-note">{t("ai.note")}</p>
          </div>
          {!running ? (
            <button
              className="primary-btn"
              onClick={() => void run()}
              disabled={!configured || remaining === 0}
              title={configured ? undefined : t("ai.needKey")}
            >
              {t("ai.run", { n: remaining })}
            </button>
          ) : (
            <button className="ghost-btn" onClick={() => (cancelRef.current = true)}>
              {t("ai.cancel")}
            </button>
          )}
        </section>
      </div>
    </div>
  );
}
