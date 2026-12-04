import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  FacetCount,
  ImportProgress,
  LibraryInfo,
  SortKey,
  Sticker,
  TagCount,
} from "./types";
import {
  PROJECT_EXTENSION,
  aiClassify,
  aiDescribe,
  cancelImport,
  deleteStickers,
  exportLibraryArchive,
  importLibraryArchive,
  inspectLibraryArchive,
  pickLibraryArchive,
  pickLibraryExport,
  type ArchiveAction,
  type ArchiveConflict,
  importPaths,
  isTauri,
  onImportProgress,
  onOptimizeProgress,
  libraryInfo,
  optimizeLibraryImages,
  rectangularStickers,
  recalcDpi,
  resetRectangular,
  listSeries,
  listStickers,
  listTags,
  listTipos,
  mergeSeries,
  deleteSavedSheet,
  listSavedSheets,
  openSavedSheet,
  openSheetProject,
  pickArtworkPath,
  copyArtwork,
  renameSavedSheet,
  revealArtwork,
  saveStickerOriginal,
  saveSavedSheet,
  type SavedSheet,
  pickImages,
  pickProjectFile,
  pickProjectFolder,
  pickProjectToOpen,
  revealLibrary,
  saveSheetProject,
  setStickerClassification,
  setStickersClassification,
  setStickerTags,
  updateSticker,
} from "./lib/api";
import { useI18n } from "./lib/i18n";
import { fmtBytes } from "./lib/format";
import { checkForUpdate } from "./lib/updater";
import { filterStickers, parseQuery } from "./lib/search";
import { groupStickers, visualOrder, type GroupBy } from "./lib/group";
import {
  forgetLastLocalSheet,
  forgetLastSheet,
  lastLocalSheet,
  lastSheet,
  rememberLastLocalSheet,
  rememberLastSheet,
} from "./lib/recent";
import {
  DEFAULT_SETTINGS,
  copiesFromSticker,
  newId,
  resizeCopiesToArea,
  resizeCopy,
  rotateCopy,
  sheetFileName,
  type SheetCopy,
  type SheetSettings,
} from "./lib/sheet";
import { ConfigView } from "./components/ConfigView";
import { Sidebar } from "./components/Sidebar";
import { FacetFilters } from "./components/FacetFilters";
import { StickerGrid } from "./components/StickerGrid";
import { DetailPanel } from "./components/DetailPanel";
import { SheetView } from "./components/SheetView";
import { SavedSheetsPanel } from "./components/SavedSheetsPanel";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { AiPanel } from "./components/AiPanel";
import { SeriesPanel } from "./components/SeriesPanel";
import { LibraryArchivePanel } from "./components/LibraryArchivePanel";
import { BulkClassification } from "./components/BulkClassification";
import { FailurePanel } from "./components/FailurePanel";
import { ContextMenu } from "./components/ContextMenu";

interface Toast {
  kind: "ok" | "err";
  text: string;
  /** Turns the whole toast into a shortcut for what the text points at. */
  onClick?: () => void;
}

interface CopySize {
  id: string;
  widthMm: number;
  heightMm: number;
}

export default function App() {
  const { t } = useI18n();
  const [view, setView] = useState<"library" | "sheet" | "config">("library");
  const [all, setAll] = useState<Sticker[]>([]);
  const [tags, setTags] = useState<TagCount[]>([]);
  const [info, setInfo] = useState<LibraryInfo | null>(null);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortKey>("recent");
  const [activeTags, setActiveTags] = useState<string[]>([]);
  const [series, setSeries] = useState<FacetCount[]>([]);
  const [tipos, setTipos] = useState<FacetCount[]>([]);
  const [activeSerie, setActiveSerie] = useState<string | null>(null);
  const [activeTipo, setActiveTipo] = useState<string | null>(null);
  // The «rectangular border» filter: the ids are scanned once and kept until
  // the library changes, so turning the filter on again is instant.
  const [rectOnly, setRectOnly] = useState(false);
  const [rectIds, setRectIds] = useState<Set<string> | null>(null);
  const [rectBusy, setRectBusy] = useState(false);
  const [groupBy, setGroupBy] = useState<GroupBy | "none">("none");
  // Group headers the user folded away; another grouping starts unfolded.
  const [collapsedGroups, setCollapsedGroups] = useState<string[]>([]);
  const [selection, setSelection] = useState<string[]>([]);
  const [loading, setLoading] = useState(true);
  const [importing, setImporting] = useState(false);
  const [importProgress, setImportProgress] = useState<ImportProgress | null>(null);
  const [dropping, setDropping] = useState(false);
  const [toast, setToast] = useState<Toast | null>(null);
  const [sheetCopies, setSheetCopies] = useState<SheetCopy[]>([]);
  // Sizes each copy had before the last bulk area change, so one click can
  // put them back.
  const [areaUndo, setAreaUndo] = useState<CopySize[] | null>(null);
  const [sheetSettings, setSheetSettings] = useState<SheetSettings>(DEFAULT_SETTINGS);
  // Sheets kept in the library: the id is set once saved, so saving again
  // rewrites the same one instead of piling up copies.
  const [savedSheets, setSavedSheets] = useState<SavedSheet[]>([]);
  const [sheetId, setSheetId] = useState<string | null>(null);
  const [sheetName, setSheetName] = useState("");
  const [sheetsPanel, setSheetsPanel] = useState<"open" | "save" | null>(null);
  // A question drawn by the app itself: the webview's own confirm returns
  // before the user answers, which let actions run without a yes.
  const [ask, setAsk] = useState<{ message: string; resolve: (value: boolean) => void } | null>(
    null,
  );
  const [sheetsBusy, setSheetsBusy] = useState(false);
  const [aiOpen, setAiOpen] = useState(false);
  const [seriesOpen, setSeriesOpen] = useState(false);
  const [merging, setMerging] = useState(false);
  const [archiveBusy, setArchiveBusy] = useState(false);
  const [recalcBusy, setRecalcBusy] = useState(false);
  const [optimizeBusy, setOptimizeBusy] = useState(false);
  const [optimizeProgress, setOptimizeProgress] = useState<ImportProgress | null>(null);
  const [archivePeek, setArchivePeek] = useState<{
    path: string;
    total: number;
    conflicts: ArchiveConflict[];
  } | null>(null);
  // Files a pass could not read: the list opens when the pass ends, so the
  // user can fix or drop exactly those instead of guessing which ones they are.
  const [failuresView, setFailuresView] = useState<{
    title: string;
    failures: { name: string; message: string }[];
  } | null>(null);
  // The small menu a right click on a sticker opens, at the click point.
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    file: { filePath: string; name: string; ext: string };
  } | null>(null);
  const [aiPending, setAiPending] = useState<Sticker[]>([]);
  const [aiBusyId, setAiBusyId] = useState<string | null>(null);
  const anchorRef = useRef<string | null>(null);
  // One notice per launch, however many times the language changes.
  const updateAnnounced = useRef(false);

  // The library sits in memory: typing filters it without another SQLite trip.
  const parsed = useMemo(() => parseQuery(query), [query]);
  const stickers = useMemo(() => {
    const found = filterStickers(all, parsed, {
      tags: activeTags,
      serie: activeSerie,
      tipo: activeTipo,
    });
    return rectOnly && rectIds
      ? found.filter((sticker) => rectIds.has(sticker.id))
      : found;
  }, [all, parsed, activeTags, activeSerie, activeTipo, rectOnly, rectIds]);
  // Grouping reorders what is painted, so shift-click walks the visual order.
  const groups = useMemo(() => {
    if (groupBy === "none") {
      return [{ key: "", label: "", items: stickers, collapsed: false }];
    }
    return groupStickers(stickers, groupBy).map((group) => ({
      key: group.key,
      items: group.items,
      label: group.key || (groupBy === "serie" ? t("facet.noSerie") : t("facet.noTipo")),
      collapsed: collapsedGroups.includes(group.key),
    }));
  }, [stickers, groupBy, collapsedGroups, t]);
  // Only what is painted takes part in a range selection.
  const ordered = useMemo(
    () => visualOrder(groups.filter((group) => !group.collapsed)),
    [groups],
  );

  const toggleGroup = useCallback((key: string) => {
    setCollapsedGroups((prev) =>
      prev.includes(key) ? prev.filter((value) => value !== key) : [...prev, key],
    );
  }, []);

  useEffect(() => {
    setCollapsedGroups([]);
  }, [groupBy]);

  const reload = useCallback(async () => {
    if (!isTauri) {
      setLoading(false);
      return;
    }
    try {
      const [list, tagList, serieList, tipoList, lib] = await Promise.all([
        listStickers("", [], sort),
        listTags(),
        listSeries(),
        listTipos(),
        libraryInfo(),
      ]);
      setAll(list);
      setTags(tagList);
      setSeries(serieList);
      setTipos(tipoList);
      setInfo(lib);
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    } finally {
      setLoading(false);
    }
  }, [sort]);

  useEffect(() => {
    void reload();
  }, [reload]);

  // One pass over the thumbnails, behind the «rectangular border» filter.
  // A library change can ask for another pass while one still runs, and the
  // older answer must never win: only the newest request is applied.
  const rectSeq = useRef(0);
  const scanRect = useCallback(async () => {
    if (!isTauri) return;
    const seq = ++rectSeq.current;
    setRectBusy(true);
    try {
      const ids = new Set(await rectangularStickers());
      if (seq === rectSeq.current) setRectIds(ids);
    } catch (err) {
      if (seq !== rectSeq.current) return;
      setRectIds(null);
      setRectOnly(false);
      setToast({ kind: "err", text: String(err) });
    } finally {
      if (seq === rectSeq.current) setRectBusy(false);
    }
  }, []);

  // Another import, deletion or replacement asks again, but the command only
  // decides the artwork that arrived since the last scan: the answer in hand
  // is kept while it runs, instead of showing the whole library again.
  const rectOn = useRef(rectOnly);
  rectOn.current = rectOnly;
  useEffect(() => {
    if (rectOn.current) void scanRect();
  }, [all, scanRect]);

  const toggleRectOnly = useCallback(async () => {
    if (rectOnly) {
      setRectOnly(false);
      return;
    }
    setRectOnly(true);
    if (rectIds || rectBusy) return;
    await scanRect();
  }, [rectOnly, rectIds, rectBusy, scanRect]);

  // Alt+click on the filter: forgets what the scan decided, for artwork that
  // changed outside the app or for a retuned outline check, and decides the
  // whole library again.
  const recalcRect = useCallback(async () => {
    if (!isTauri) return;
    try {
      await resetRectangular();
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
      return;
    }
    setRectIds(null);
    setRectOnly(true);
    await scanRect();
  }, [scanRect]);

  // Asked once per launch: a newer release is announced, and installed from
  // Settings, never behind the user's back.
  useEffect(() => {
    if (!isTauri || updateAnnounced.current) return;
    updateAnnounced.current = true;
    checkForUpdate()
      .then((update) => {
        if (update) {
          // Never talk over a toast that is already up: it may be an error.
          setToast(
            (prev) =>
              prev ?? {
                kind: "ok",
                text: t("update.toast", { version: update.version }),
                onClick: () => {
                  setToast(null);
                  setView("config");
                },
              },
          );
        }
      })
      .catch(() => {
        // Offline, or no release published yet: the check stays silent.
      });
  }, [t]);

  // Pending AI work is counted over the whole library, not the filtered view.
  const refreshPending = useCallback(async () => {
    if (!isTauri) return;
    try {
      const all = await listStickers("", [], "recent");
      setAiPending(all.filter((s) => !s.aiAt));
    } catch {
      // The library is not ready yet; the badge just stays empty.
    }
  }, []);

  useEffect(() => {
    void refreshPending();
  }, [refreshPending]);

  // Stickers imported before the density was read still carry the 300 dpi
  // assumption; this asks the files what they really declare.
  const recalcDensities = useCallback(async () => {
    if (!isTauri || recalcBusy) return;
    setRecalcBusy(true);
    try {
      const report = await recalcDpi();
      await reload();
      if (report.failures.length > 0) {
        // The list opens right away: a count alone does not say which files
        // have to be fixed or dropped.
        setFailuresView({
          title: t("library.recalcFailed", { n: report.failures.length }),
          failures: report.failures,
        });
        return;
      }
      const fixed = report.updated + report.keptSize;
      const done = t("library.recalcDone", { updated: fixed, checked: report.checked });
      setToast({
        kind: "ok",
        text:
          report.withoutDensity > 0
            ? `${done} · ${t("library.recalcNoDensity", { n: report.withoutDensity })}`
            : done,
      });
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    } finally {
      setRecalcBusy(false);
    }
  }, [recalcBusy, reload, t]);

  // One explicit pass over the stored artwork: PNG lossless, the SVGs left by
  // older libraries become PNGs, a large PNG that does not shrink is re-encoded
  // as WebP/JPEG, and the JPEG/WebP photos are recompressed with loss.
  const optimizeArtwork = useCallback(async () => {
    if (!isTauri || optimizeBusy) return;
    setOptimizeBusy(true);
    // Without the event bridge the pass still runs; it just shows no ticks.
    const stop = await onOptimizeProgress(setOptimizeProgress).catch(() => () => {});
    try {
      const report = await optimizeLibraryImages();
      await reload();
      if (report.failures.length > 0) {
        setFailuresView({
          title: t("library.optimizeFailed", { n: report.failures.length }),
          failures: report.failures,
        });
        return;
      }
      const saved = fmtBytes(Math.max(0, report.bytesBefore - report.bytesAfter));
      const done = t("library.optimizeDone", {
        n: report.compressed + report.converted,
        saved,
      });
      const notes = [
        report.converted > 0 ? t("library.optimizeConverted", { n: report.converted }) : "",
        report.lossy > 0 ? t("library.optimizeLossy", { n: report.lossy }) : "",
        report.skipped > 0 ? t("library.optimizeSkipped", { n: report.skipped }) : "",
      ].filter(Boolean);
      setToast({ kind: "ok", text: notes.length ? `${done} · ${notes.join(" · ")}` : done });
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    } finally {
      stop();
      setOptimizeProgress(null);
      setOptimizeBusy(false);
    }
  }, [optimizeBusy, reload, t]);

  useEffect(() => {
    if (!toast) return;
    const id = window.setTimeout(() => setToast(null), 4200);
    return () => window.clearTimeout(id);
  }, [toast]);

  const confirmAction = useCallback(
    (message: string) => new Promise<boolean>((resolve) => setAsk({ message, resolve })),
    [],
  );

  const answerConfirm = useCallback(
    (value: boolean) => {
      ask?.resolve(value);
      setAsk(null);
    },
    [ask],
  );

  const runImport = useCallback(
    async (paths: string[], allowDuplicates = false) => {
      if (!paths.length || !isTauri) return;
      setImporting(true);
      setImportProgress({ done: 0, total: paths.length });
      // Without the event bridge the import still runs; it just shows no ticks.
      const stop = await onImportProgress(setImportProgress).catch(() => () => {});
      try {
        let report = await importPaths(paths, allowDuplicates);
        // Files already in the library come back instead of being copied; the
        // user chooses whether the second copy is wanted anyway.
        if (!report.cancelled && report.duplicates.length > 0) {
          const again = await confirmAction(
            t("import.duplicatesAsk", { n: report.duplicates.length }),
          );
          if (again) {
            const second = await importPaths(report.duplicates, true);
            report = {
              ...report,
              importedIds: [...report.importedIds, ...second.importedIds],
              errors: [...report.errors, ...second.errors],
            };
          }
        }
        await reload();
        void refreshPending();
        if (report.cancelled) {
          setToast({ kind: "err", text: t("import.cancelled") });
        } else if (report.importedIds.length > 0) {
          setToast({ kind: "ok", text: t("import.imported", { n: report.importedIds.length }) });
        } else if (report.duplicates.length > 0) {
          setToast({
            kind: "ok",
            text: t("import.duplicatesKept", { n: report.duplicates.length }),
          });
        }
        if (report.errors.length > 0) {
          setToast({ kind: "err", text: t("import.someFailed", { n: report.errors.length }) });
          console.warn("Import errors", report.errors);
        }
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      } finally {
        stop();
        setImporting(false);
        setImportProgress(null);
      }
    },
    [confirmAction, reload, refreshPending, t],
  );

  const handleImportClick = useCallback(async () => {
    try {
      const paths = await pickImages();
      await runImport(paths);
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    }
  }, [runImport]);

  // Native drag & drop from Windows Explorer.
  useEffect(() => {
    if (!isTauri) return;
    let unlisten: (() => void) | undefined;
    let disposed = false;
    (async () => {
      try {
        const { getCurrentWebview } = await import("@tauri-apps/api/webview");
        const stop = await getCurrentWebview().onDragDropEvent((event) => {
          if (event.payload.type === "over") setDropping(true);
          else if (event.payload.type === "drop") {
            setDropping(false);
            void runImport(event.payload.paths);
          } else setDropping(false);
        });
        if (disposed) stop();
        else unlisten = stop;
      } catch (err) {
        console.warn("Drag & drop no disponible", err);
      }
    })();
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [runImport]);

  const handleSelect = useCallback(
    (id: string, event: React.MouseEvent) => {
      const additive = event.ctrlKey || event.metaKey;
      const range = event.shiftKey;
      setSelection((prev) => {
        if (additive) {
          anchorRef.current = id;
          return prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id];
        }
        if (range && anchorRef.current) {
          const a = ordered.findIndex((s) => s.id === anchorRef.current);
          const b = ordered.findIndex((s) => s.id === id);
          if (a >= 0 && b >= 0) {
            const [from, to] = a < b ? [a, b] : [b, a];
            return ordered.slice(from, to + 1).map((s) => s.id);
          }
        }
        anchorRef.current = id;
        return [id];
      });
    },
    [ordered],
  );

  const patchSticker = useCallback(
    async (id: string, patch: { name?: string; widthMm?: number; heightMm?: number }) => {
      try {
        await updateSticker(id, patch);
        setAll((prev) => prev.map((s) => (s.id === id ? { ...s, ...patch } : s)));
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
        await reload();
      }
    },
    [reload],
  );

  const updateTags = useCallback(
    async (id: string, next: string[]) => {
      try {
        const clean = await setStickerTags(id, next);
        setAll((prev) => prev.map((s) => (s.id === id ? { ...s, tags: clean } : s)));
        setTags(await listTags());
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      }
    },
    [],
  );

  // One sticker, straight from the right panel: always redoes the work.
  const describeOne = useCallback(
    async (id: string) => {
      setAiBusyId(id);
      try {
        // Redoing one sticker on purpose always asks the model, never the cache.
        const report = await aiDescribe([id], true);
        if (report.failures.length > 0) {
          setToast({ kind: "err", text: report.failures[0].message });
        } else {
          const all = await listStickers("", [], "recent");
          const updated = all.find((s) => s.id === id);
          setToast({ kind: "ok", text: t("ai.oneDone", { name: updated?.name ?? "" }) });
          setAiPending(all.filter((s) => !s.aiAt));
        }
        await reload();
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      } finally {
        setAiBusyId(null);
      }
    },
    [reload, t],
  );

  // A right click hands over the sticker's own file: the preview is not what
  // gets printed, so it is never the file this saves.
  const saveOriginalArtwork = useCallback(
    async (file: { filePath: string; name: string; ext: string }) => {
      if (!isTauri || !file.filePath) return;
      try {
        const destination = await pickArtworkPath(file.name, file.ext);
        if (!destination) return;
        const saved = await saveStickerOriginal(file.filePath, destination);
        setToast({ kind: "ok", text: t("detail.saved", { path: saved }) });
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      }
    },
    [t],
  );

  // One menu per right click, about that sticker only. A sticker whose file
  // is gone still shows nothing: there is no artwork to hand over.
  const openStickerMenu = useCallback(
    (file: { filePath: string; name: string; ext: string }, x: number, y: number) => {
      if (!isTauri || !file.filePath) return;
      setMenu({ x, y, file });
    },
    [],
  );

  const copyOriginalArtwork = useCallback(async (file: { filePath: string }) => {
    if (!isTauri || !file.filePath) return;
    try {
      await copyArtwork(file.filePath);
      setToast({ kind: "ok", text: t("menu.copied") });
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    }
  }, [t]);

  const revealOriginalArtwork = useCallback(async (file: { filePath: string }) => {
    if (!isTauri || !file.filePath) return;
    try {
      await revealArtwork(file.filePath);
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    }
  }, []);

  const patchClassification = useCallback(
    async (id: string, serie: string, tipo: string) => {
      try {
        await setStickerClassification(id, serie, tipo);
        setAll((prev) => prev.map((s) => (s.id === id ? { ...s, serie, tipo } : s)));
        setSeries(await listSeries());
        setTipos(await listTipos());
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      }
    },
    [],
  );

  // One serie or type for the whole selection, from the bar above the grid.
  const classifySelection = useCallback(
    async (patch: { serie?: string; tipo?: string }) => {
      if (!selection.length) return;
      try {
        const changed = await setStickersClassification(selection, patch);
        // One reload keeps cards and both facet lists in step with SQLite.
        await reload();
        setToast({ kind: "ok", text: t("selection.applied", { n: changed }) });
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      }
    },
    [reload, selection, t],
  );

  // Folding series into one name; the facet that was active follows the merge.
  const mergeInto = useCallback(
    async (from: string[], into: string) => {
      setMerging(true);
      try {
        const moved = await mergeSeries(from, into);
        const name = into.trim();
        if (activeSerie !== null && from.includes(activeSerie)) setActiveSerie(name);
        await reload();
        setToast({ kind: "ok", text: t("series.merged", { n: moved, name }) });
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      } finally {
        setMerging(false);
      }
    },
    [activeSerie, reload, t],
  );

  // The whole library travels as one .zip, artwork and manifest.
  const exportArchive = useCallback(async () => {
    try {
      const destination = await pickLibraryExport(
        t("library.exportTitle"),
        "biblioteca-stickers.zip",
      );
      if (!destination) return;
      setArchiveBusy(true);
      const saved = await exportLibraryArchive(destination);
      setToast({ kind: "ok", text: t("library.exported", { path: saved }) });
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    } finally {
      setArchiveBusy(false);
    }
  }, [t]);

  const runArchiveImport = useCallback(
    async (path: string, decisions: { id: string; action: ArchiveAction }[]) => {
      setArchiveBusy(true);
      try {
        const report = await importLibraryArchive(path, decisions);
        await reload();
        await refreshPending();
        setArchivePeek(null);
        if (report.failures.length > 0) {
          setToast({
            kind: "err",
            text: t("archive.failed", {
              n: report.failures.length,
              message: report.failures[0].message,
            }),
          });
        } else {
          setToast({
            kind: "ok",
            text: t("archive.done", {
              imported: report.imported,
              replaced: report.replaced,
              duplicated: report.duplicated,
              skipped: report.skipped,
            }),
          });
        }
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      } finally {
        setArchiveBusy(false);
      }
    },
    [reload, refreshPending, t],
  );

  // With no collisions the archive goes in straight away; otherwise the window
  // asks sticker by sticker before writing anything.
  const startArchiveImport = useCallback(async () => {
    let path: string | null = null;
    try {
      path = await pickLibraryArchive(t("library.importTitle"));
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
      return;
    }
    if (!path) return;
    setArchiveBusy(true);
    try {
      const peek = await inspectLibraryArchive(path);
      if (peek.conflicts.length === 0) {
        await runArchiveImport(path, []);
      } else {
        setArchivePeek({ path, total: peek.total, conflicts: peek.conflicts });
      }
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    } finally {
      setArchiveBusy(false);
    }
  }, [runArchiveImport, t]);

  // Text-only classification of the whole library: names and tags stay as they are.
  const classifyStickers = useCallback(async () => {
    try {
      const report = await aiClassify();
      await reload();
      if (report.updated.length > 0) {
        setToast({ kind: "ok", text: t("ai.classifyDone", { n: report.updated.length }) });
      } else if (report.failures.length > 0) {
        setToast({
          kind: "err",
          text: t("ai.classifyFailed", { message: report.failures[0].message }),
        });
      } else {
        setToast({ kind: "ok", text: t("ai.classifyNone") });
      }
    } catch (err) {
      setToast({ kind: "err", text: t("ai.classifyFailed", { message: String(err) }) });
    }
  }, [reload, t]);

  const removeSelection = useCallback(
    async (ids: string[]) => {
      if (!ids.length) return;
      const ok = await confirmAction(t("detail.deleteConfirm", { n: ids.length }));
      if (!ok) return;
      try {
        await deleteStickers(ids);
        setSelection([]);
        await reload();
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      }
    },
    [reload, t],
  );

  const toggleTag = useCallback((tag: string) => {
    setActiveTags((prev) => (prev.includes(tag) ? prev.filter((x) => x !== tag) : [...prev, tag]));
  }, []);

  const selectedSet = useMemo(() => new Set(selection), [selection]);

  const detailSticker = useMemo(() => {
    if (!selection.length) return null;
    const id = selection[selection.length - 1];
    return stickers.find((s) => s.id === id) ?? null;
  }, [selection, stickers]);

  const addSelectionToSheet = useCallback(
    (quantity: number) => {
      const chosen = stickers.filter((s) => selection.includes(s.id));
      if (!chosen.length) return;
      const added = chosen.flatMap((sticker) =>
        copiesFromSticker(sticker, quantity, sheetSettings.areaCm2),
      );
      setSheetCopies((prev) => [...prev, ...added]);
      setView("sheet");
    },
    [selection, sheetSettings.areaCm2, stickers],
  );

  // One entry point for adding: the library's quick button asks for one copy,
  // the sheet's picker asks for the quantity typed there.
  const addStickerCopies = useCallback(
    (sticker: Sticker, quantity: number) => {
      const added = copiesFromSticker(sticker, quantity, sheetSettings.areaCm2);
      const total = sheetCopies.length + added.length;
      setSheetCopies((prev) => [...prev, ...added]);
      setToast({
        kind: "ok",
        text:
          added.length === 1
            ? t("sheet.addedOne", { name: sticker.name, total })
            : t("sheet.addedMany", { n: added.length, name: sticker.name, total }),
      });
    },
    [sheetCopies.length, sheetSettings.areaCm2, t],
  );

  // Editing either dimension keeps the sticker's original proportions.
  const updateCopy = useCallback(
    (id: string, patch: Partial<Pick<SheetCopy, "widthMm" | "heightMm">>) => {
      setSheetCopies((prev) =>
        prev.map((copy) => (copy.id === id ? resizeCopy(copy, patch) : copy)),
      );
    },
    [],
  );

  // Evens out what is already on the sheet, so every piece ends up the same
  // size as the one a new sticker would get. The previous sizes are kept once.
  const applyAreaToCopies = useCallback(() => {
    const area = sheetSettings.areaCm2;
    if (!(area > 0) || sheetCopies.length === 0) return;
    setAreaUndo(
      sheetCopies.map((copy) => ({
        id: copy.id,
        widthMm: copy.widthMm,
        heightMm: copy.heightMm,
      })),
    );
    setSheetCopies((prev) => resizeCopiesToArea(prev, area));
    setToast({ kind: "ok", text: t("sheet.areaApplied", { n: sheetCopies.length, area }) });
  }, [sheetCopies, sheetSettings.areaCm2, t]);

  // Only the sizes go back: copies added or removed since keep their place.
  const undoArea = useCallback(() => {
    if (!areaUndo) return;
    const before = new Map(areaUndo.map((size) => [size.id, size]));
    setSheetCopies((prev) =>
      prev.map((copy) => {
        const size = before.get(copy.id);
        return size
          ? { ...copy, widthMm: size.widthMm, heightMm: size.heightMm }
          : copy;
      }),
    );
    setAreaUndo(null);
    setToast({ kind: "ok", text: t("sheet.areaUndone") });
  }, [areaUndo, t]);

  const duplicateCopy = useCallback((id: string) => {
    setSheetCopies((prev) => {
      const index = prev.findIndex((c) => c.id === id);
      if (index < 0) return prev;
      const clone = { ...prev[index], id: newId() };
      return [...prev.slice(0, index + 1), clone, ...prev.slice(index + 1)];
    });
  }, []);

  const spinCopy = useCallback((id: string) => {
    setSheetCopies((prev) => prev.map((c) => (c.id === id ? rotateCopy(c) : c)));
  }, []);

  const removeCopy = useCallback((id: string) => {
    setSheetCopies((prev) => prev.filter((c) => c.id !== id));
  }, []);

  // A cleared background stays cleared, so it has to reach the PDF too.
  const updateCopyBg = useCallback((id: string, bg: string | undefined) => {
    setSheetCopies((prev) =>
      prev.map((copy) => (copy.id === id ? { ...copy, bg } : copy)),
    );
  }, []);

  // Paints the sheet's background under every copy already placed.
  const applyBgToCopies = useCallback(() => {
    const bg = sheetSettings.stickerBg;
    setSheetCopies((prev) => prev.map((copy) => ({ ...copy, bg })));
  }, [sheetSettings.stickerBg]);

  // Saving keeps the sheet editable: one .sns file with the artwork and the
  // layout, no PDF.
  const saveProject = useCallback(async () => {
    if (!sheetCopies.length) {
      setToast({ kind: "err", text: t("sheet.saveEmpty") });
      return;
    }
    try {
      const destination = await pickProjectFile(
        t("sheet.saveProjectTitle"),
        sheetFileName(sheetName, "hoja-stickers", PROJECT_EXTENSION),
      );
      if (!destination) return;
      const saved = await saveSheetProject(destination, sheetSettings, sheetCopies);
      rememberLastSheet(saved);
      setToast({ kind: "ok", text: t("sheet.saved", { path: saved }) });
    } catch (err) {
      setToast({ kind: "err", text: String(err) });
    }
  }, [sheetCopies, sheetSettings, sheetName, t]);

  const refreshSheets = useCallback(async () => {
    if (!isTauri) return;
    try {
      setSavedSheets(await listSavedSheets());
    } catch {
      // The list is only a shortcut; failing to load it never blocks the sheet.
    }
  }, []);

  useEffect(() => {
    void refreshSheets();
  }, [refreshSheets]);

  // The library owns the artwork. The sheet stores the name and the path each
  // copy had when it was saved, so a compression pass (PNG to WebP) or a rename
  // would leave an old sheet pointing at a file that is no longer there: the
  // sticker id in the copy finds the current file, and old sheets keep working.
  const withLibraryArtwork = useCallback(async (copies: SheetCopy[]) => {
    try {
      const all = await listStickers("", [], "recent");
      const known = new Map(all.map((s) => [s.id, s]));
      return copies.map((copy) => {
        const sticker = known.get(copy.stickerId);
        if (!sticker) return copy;
        const name = sticker.name || copy.name;
        const filePath = sticker.filePath || copy.filePath;
        const thumbPath = sticker.thumbPath || copy.thumbPath;
        const ext = sticker.ext || copy.ext;
        if (
          name === copy.name &&
          filePath === copy.filePath &&
          thumbPath === copy.thumbPath &&
          ext === copy.ext
        ) {
          return copy;
        }
        return { ...copy, name, filePath, thumbPath, ext };
      });
    } catch {
      // The library is not ready; the saved names and paths are still usable.
      return copies;
    }
  }, []);

  // Replaces the sheet on screen. Anything already laid out is only dropped
  // after the user agrees, so a restore or an open never loses work silently.
  const loadProject = useCallback(
    async (path: string, announce: boolean) => {
      if (sheetCopies.length > 0 && !(await confirmAction(t("sheet.openConfirm")))) return;
      const project = await openSheetProject(path);
      const copies = await withLibraryArtwork(project.copies);
      setSheetId(null);
      setSheetName("");
      setAreaUndo(null);
      setSheetCopies(copies);
      setSheetSettings(project.settings);
      setView("sheet");
      rememberLastSheet(project.convertedTo ?? path);
      if (!announce) return;
      setToast({
        kind: "ok",
        text: project.convertedTo
          ? t("sheet.loadedConverted", { n: project.copies.length, path: project.convertedTo })
          : t("sheet.loaded", { n: project.copies.length }),
      });
    },
    [sheetCopies.length, t, withLibraryArtwork],
  );

  // Saves into the library database: nothing leaves the app and the sheet is
  // still editable next time it is opened.
  const saveLocalSheet = useCallback(
    async (name: string) => {
      if (!sheetCopies.length) {
        setToast({ kind: "err", text: t("sheet.saveEmpty") });
        return;
      }
      setSheetsBusy(true);
      try {
        const saved = await saveSavedSheet(sheetId, name, sheetSettings, sheetCopies);
        setSheetId(saved.id);
        setSheetName(saved.name);
        rememberLastLocalSheet(saved.id);
        setSheetsPanel(null);
        await refreshSheets();
        setToast({ kind: "ok", text: t("sheet.savedLocal", { name: saved.name }) });
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      } finally {
        setSheetsBusy(false);
      }
    },
    [refreshSheets, sheetCopies, sheetId, sheetSettings, t],
  );

  // An already saved sheet is overwritten in place; a new one asks for a name.
  const beginSaveLocal = useCallback(() => {
    if (!sheetCopies.length) {
      setToast({ kind: "err", text: t("sheet.saveEmpty") });
      return;
    }
    if (sheetId) void saveLocalSheet(sheetName);
    else setSheetsPanel("save");
  }, [saveLocalSheet, sheetCopies.length, sheetId, sheetName, t]);

  const openLocalSheet = useCallback(
    async (sheet: SavedSheet) => {
      if (sheetCopies.length > 0 && !(await confirmAction(t("sheet.openConfirm")))) return;
      setSheetsBusy(true);
      try {
        const project = await openSavedSheet(sheet.id);
        const copies = await withLibraryArtwork(project.copies);
        setAreaUndo(null);
        setSheetCopies(copies);
        setSheetSettings(project.settings);
        setSheetId(sheet.id);
        setSheetName(sheet.name);
        rememberLastLocalSheet(sheet.id);
        setSheetsPanel(null);
        setView("sheet");
        setToast({
          kind: "ok",
          text: t("sheet.openedLocal", { name: sheet.name, n: copies.length }),
        });
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      } finally {
        setSheetsBusy(false);
      }
    },
    [sheetCopies.length, t, withLibraryArtwork],
  );

  // Renaming touches the name only: the layout inside keeps its place.
  const renameLocalSheet = useCallback(
    async (sheet: SavedSheet, name: string) => {
      const clean = name.trim();
      if (!clean || clean === sheet.name) return;
      try {
        const renamed = await renameSavedSheet(sheet.id, clean);
        if (sheetId === renamed.id) setSheetName(renamed.name);
        await refreshSheets();
        setToast({ kind: "ok", text: t("sheet.renamed", { name: renamed.name }) });
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      }
    },
    [refreshSheets, sheetId, t],
  );

  // A new sheet: an empty workspace with no name yet, saved when asked.
  const newLocalSheet = useCallback(async () => {
    if (sheetCopies.length > 0 && !(await confirmAction(t("sheet.newSheetConfirm")))) return;
    setSheetCopies([]);
    setAreaUndo(null);
    setSheetId(null);
    setSheetName("");
    forgetLastLocalSheet();
    setSheetsPanel(null);
    setView("sheet");
    setToast({ kind: "ok", text: t("sheet.newSheetDone") });
  }, [confirmAction, sheetCopies.length, t]);

  // A group link built by the published site: the app owns the sheet it turns
  // into, so pasting it adds every sticker with the quantities it carries.
  const loadOrderIntoSheet = useCallback(
    (items: { stickerId: string; qty: number }[]) => {
      const byId = new Map(all.map((sticker) => [sticker.id, sticker]));
      const copies = items.flatMap((item) => {
        const sticker = byId.get(item.stickerId);
        return sticker ? copiesFromSticker(sticker, item.qty, sheetSettings.areaCm2) : [];
      });
      if (copies.length === 0) {
        setToast({ kind: "err", text: t("publish.orderMissing") });
        return;
      }
      setSheetCopies((prev) => [...prev, ...copies]);
      setView("sheet");
      setToast({ kind: "ok", text: t("publish.orderLoaded", { n: copies.length }) });
    },
    [all, sheetSettings.areaCm2, t],
  );

  const removeLocalSheet = useCallback(
    async (sheet: SavedSheet) => {
      if (!(await confirmAction(t("sheet.sheetsDeleteConfirm", { name: sheet.name })))) return;
      setSheetsBusy(true);
      try {
        await deleteSavedSheet(sheet.id);
        if (sheetId === sheet.id) {
          setSheetId(null);
          setSheetName("");
        }
        if (lastLocalSheet() === sheet.id) forgetLastLocalSheet();
        await refreshSheets();
        setToast({ kind: "ok", text: t("sheet.sheetDeleted", { name: sheet.name }) });
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      } finally {
        setSheetsBusy(false);
      }
    },
    [refreshSheets, sheetId, t],
  );

  // A `.sns` file, or a folder saved with the previous format (converted on open).
  const openProject = useCallback(
    async (source: "file" | "folder") => {
      try {
        const path =
          source === "file"
            ? await pickProjectToOpen(t("sheet.openProjectTitle"))
            : await pickProjectFolder(t("sheet.openFolderTitle"));
        if (!path) return;
        await loadProject(path, true);
      } catch (err) {
        setToast({ kind: "err", text: String(err) });
      }
    },
    [loadProject, t],
  );

  // Reopens the sheet from the last session as soon as the app starts: the one
  // saved inside the app or a `.sns` file, whichever was used last.
  const restoredRef = useRef(false);
  useEffect(() => {
    if (!isTauri || restoredRef.current) return;
    restoredRef.current = true;
    const localId = lastLocalSheet();
    const path = lastSheet();
    if (!localId && !path) return;
    void (async () => {
      if (localId) {
        try {
          const project = await openSavedSheet(localId);
          const sheets = await listSavedSheets();
          const sheet = sheets.find((item) => item.id === localId);
          if (!sheet) throw new Error("La hoja ya no está guardada");
          setSavedSheets(sheets);
          setAreaUndo(null);
          setSheetCopies(await withLibraryArtwork(project.copies));
          setSheetSettings(project.settings);
          setSheetId(sheet.id);
          setSheetName(sheet.name);
          setView("sheet");
          return;
        } catch {
          // Deleted or unreadable: fall back to a `.sns` from before, if any.
          forgetLastLocalSheet();
        }
      }
      if (!path) return;
      try {
        await loadProject(path, false);
      } catch {
        // The file was moved or deleted: start with an empty sheet and stop
        // looking for it on the next launch.
        forgetLastSheet();
        setToast({ kind: "err", text: t("sheet.restoreFailed", { path }) });
      }
    })();
  }, [loadProject, t, withLibraryArtwork]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // While a question is open, Escape belongs to it.
      if (ask) return;
      const target = e.target as HTMLElement | null;
      if (target && /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName)) return;
      if (e.key === "Escape") setSelection([]);
      if (e.key === "Delete" && view === "library" && selection.length) {
        void removeSelection(selection);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [ask, selection, removeSelection, view]);

  // Until the scan answers there is nothing to filter by yet: the list shows
  // the whole library, so the count must not claim it is a result set.
  const rectFiltering = rectOnly && rectIds !== null;
  const filtering =
    parsed.active ||
    activeTags.length > 0 ||
    activeSerie !== null ||
    activeTipo !== null ||
    rectFiltering;
  const countLabel = filtering
    ? t("library.countFiltered", { n: stickers.length, total: info?.count ?? 0 })
    : info && info.count === 1
      ? t("library.countOne")
      : t("library.count", { n: info?.count ?? 0 });

  return (
    <div className="app">
      <Sidebar
        view={view}
        onViewChange={setView}
        info={info}
        sheetCount={sheetCopies.length}
        onOpenFolder={() => void revealLibrary()}
        onRecalcDpi={() => void recalcDensities()}
        recalcBusy={recalcBusy}
        onOptimize={() => void optimizeArtwork()}
        optimizeBusy={optimizeBusy}
        optimizeProgress={optimizeProgress}
        onExportLibrary={() => void exportArchive()}
        onImportLibrary={() => void startArchiveImport()}
        archiveBusy={archiveBusy}
        aiPending={aiPending.length}
        onOpenAi={() => setAiOpen(true)}
        onOpenMerge={() => setSeriesOpen(true)}
      />

      <main className="main">
        {view === "sheet" ? (
          <SheetView
            copies={sheetCopies}
            settings={sheetSettings}
            onSettings={(patch) => setSheetSettings((prev) => ({ ...prev, ...patch }))}
            onAddSticker={addStickerCopies}
            onGoLibrary={() => setView("library")}
            onUpdateCopy={updateCopy}
            onUpdateBg={updateCopyBg}
            onApplyBg={applyBgToCopies}
            onDuplicate={duplicateCopy}
            onRotate={spinCopy}
            onApplyArea={applyAreaToCopies}
            onUndoArea={undoArea}
            canUndoArea={areaUndo !== null}
            sheetName={sheetName}
            onConfirm={confirmAction}
            onSaveLocal={beginSaveLocal}
            onOpenSheets={() => {
              setSheetsPanel("open");
              void refreshSheets();
            }}
            onSaveProject={() => void saveProject()}
            onOpenProject={() => void openProject("file")}
            onOpenProjectFolder={() => void openProject("folder")}
            onRemove={removeCopy}
            onMenu={(copy, x, y) =>
              openStickerMenu(
                { filePath: copy.filePath, name: copy.name, ext: copy.ext },
                x,
                y,
              )
            }
            onClear={() => setSheetCopies([])}
            onNotify={(text, kind) => setToast({ kind, text })}
          />
        ) : view === "config" ? (
          <ConfigView onOrder={loadOrderIntoSheet} />
        ) : (
          <>
            <header className="toolbar">
              <div className="search">
                <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true">
                  <circle cx="11" cy="11" r="7" fill="none" stroke="currentColor" strokeWidth="2" />
                  <path d="M16.5 16.5L21 21" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
                </svg>
                <input
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t("search.placeholder")}
                  title={t("search.hint")}
                  spellCheck={false}
                />
                {query && (
                  <button className="search-clear" onClick={() => setQuery("")} aria-label="limpiar">
                    ✕
                  </button>
                )}
              </div>

              <div className="toolbar-right">
                {view === "library" && (
                  <FacetFilters
                    series={series}
                    tipos={tipos}
                    tags={tags}
                    activeSerie={activeSerie}
                    activeTipo={activeTipo}
                    activeTags={activeTags}
                    rectOnly={rectOnly}
                    rectBusy={rectBusy}
                    rectCount={rectIds ? rectIds.size : null}
                    onSelectSerie={setActiveSerie}
                    onSelectTipo={setActiveTipo}
                    onToggleTag={toggleTag}
                    onClearTags={() => setActiveTags([])}
                    onToggleRect={() => void toggleRectOnly()}
                    onRecalcRect={() => void recalcRect()}
                  />
                )}
                <span className="count-label">{countLabel}</span>
                <label className="sort">
                  <span>{t("group.label")}</span>
                  <select
                    value={groupBy}
                    onChange={(e) => setGroupBy(e.target.value as GroupBy | "none")}
                  >
                    <option value="none">{t("group.none")}</option>
                    <option value="serie">{t("group.serie")}</option>
                    <option value="tipo">{t("group.tipo")}</option>
                  </select>
                </label>
                <label className="sort">
                  <span>{t("sort.label")}</span>
                  <select value={sort} onChange={(e) => setSort(e.target.value as SortKey)}>
                    <option value="recent">{t("sort.recent")}</option>
                    <option value="name">{t("sort.name")}</option>
                    <option value="size">{t("sort.size")}</option>
                  </select>
                </label>
                {importing && importProgress && (
                  <span className="import-progress">
                    {t("import.progress", {
                      done: importProgress.done,
                      total: importProgress.total,
                    })}
                    <button className="link-btn" onClick={() => void cancelImport()}>
                      {t("import.cancel")}
                    </button>
                  </span>
                )}
                <button className="primary-btn" onClick={handleImportClick} disabled={importing || !isTauri}>
                  {importing ? t("import.busy") : t("import.button")}
                </button>
              </div>
            </header>

            {selection.length > 0 && (
              <div className="selection-bar">
                <span>
                  {selection.length === 1
                    ? t("selection.one")
                    : t("selection.n", { n: selection.length })}
                </span>
                <BulkClassification
                  series={series}
                  onApply={(patch) => void classifySelection(patch)}
                />
                <div className="selection-actions">
                  <button className="ghost-btn" onClick={() => addSelectionToSheet(1)}>
                    {t("selection.addSheet", { n: selection.length })}
                  </button>
                  <button className="ghost-btn" onClick={() => void removeSelection(selection)}>
                    {t("selection.delete")}
                  </button>
                  <button className="link-btn" onClick={() => setSelection([])}>
                    {t("selection.clear")}
                  </button>
                </div>
              </div>
            )}

            {!isTauri && <div className="notice">{t("browser.warning")}</div>}

            {loading ? (
              <div className="placeholder">
                <span className="spinner" />
              </div>
            ) : stickers.length === 0 ? (
              <div className="placeholder">
                <div className="empty">
                  <div className="empty-art" aria-hidden="true">
                    <svg viewBox="0 0 120 90" width="120" height="90">
                      <rect x="12" y="14" width="42" height="42" rx="8" fill="none" stroke="currentColor" strokeWidth="2.5" strokeDasharray="6 6" opacity="0.5" />
                      <rect x="66" y="34" width="42" height="42" rx="8" fill="none" stroke="currentColor" strokeWidth="2.5" opacity="0.8" />
                      <path d="M78 55h18M87 46v18" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" opacity="0.8" />
                    </svg>
                  </div>
                  <h2>
                    {filtering ? t("library.emptyFiltered.title") : t("library.empty.title")}
                  </h2>
                  <p>
                    {filtering ? t("library.emptyFiltered.body") : t("library.empty.body")}
                  </p>
                  {!filtering && (
                    <>
                      <button className="primary-btn" onClick={handleImportClick} disabled={!isTauri}>
                        {t("import.button")}
                      </button>
                      <span className="muted small">{t("import.formats")}</span>
                    </>
                  )}
                </div>
              </div>
            ) : (
              <StickerGrid
                groups={groups}
                showHeaders={groupBy !== "none"}
                selected={selectedSet}
                query={parsed.active ? parsed : undefined}
                onSelect={handleSelect}
                onAdd={(sticker) => addStickerCopies(sticker, 1)}
                onToggleGroup={toggleGroup}
                onMenu={(sticker, x, y) => openStickerMenu(sticker, x, y)}
              />
            )}
          </>
        )}

        {dropping && (
          <div className="drop-overlay">
            <div className="drop-card">{t("import.drop")}</div>
          </div>
        )}
      </main>

      {detailSticker && view === "library" && (
        <DetailPanel
          sticker={detailSticker}
          selectionCount={selection.length}
          onClose={() => setSelection([])}
          onPatch={patchSticker}
          onTags={updateTags}
          series={series}
          onClassification={patchClassification}
          onDelete={(id) => void removeSelection(selection.length ? selection : [id])}
          onAi={(id) => void describeOne(id)}
          aiBusy={aiBusyId === detailSticker.id}
          onMenu={(x, y) => openStickerMenu(detailSticker, x, y)}
        />
      )}

      {menu && (
        <ContextMenu
          x={menu.x}
          y={menu.y}
          onCopy={() => void copyOriginalArtwork(menu.file)}
          onSave={() => void saveOriginalArtwork(menu.file)}
          onReveal={() => void revealOriginalArtwork(menu.file)}
          onClose={() => setMenu(null)}
        />
      )}

      {sheetsPanel && (
        <SavedSheetsPanel
          mode={sheetsPanel}
          sheets={savedSheets}
          defaultName={sheetName || t("sheet.sheetNamePlaceholder")}
          busy={sheetsBusy}
          onClose={() => setSheetsPanel(null)}
          onSave={(name) => void saveLocalSheet(name)}
          onOpen={(sheet) => void openLocalSheet(sheet)}
          onDelete={(sheet) => void removeLocalSheet(sheet)}
          onRename={(sheet, name) => void renameLocalSheet(sheet, name)}
          onNew={() => void newLocalSheet()}
        />
      )}

      {archivePeek && (
        <LibraryArchivePanel
          total={archivePeek.total}
          conflicts={archivePeek.conflicts}
          busy={archiveBusy}
          onClose={() => setArchivePeek(null)}
          onImport={(decisions) => void runArchiveImport(archivePeek.path, decisions)}
        />
      )}

      {seriesOpen && (
        <SeriesPanel
          series={series}
          busy={merging}
          onClose={() => setSeriesOpen(false)}
          onMerge={mergeInto}
        />
      )}

      {failuresView && (
        <FailurePanel
          title={failuresView.title}
          failures={failuresView.failures}
          onClose={() => setFailuresView(null)}
        />
      )}

      <AiPanel
        open={aiOpen}
        pending={aiPending}
        total={info?.count ?? 0}
        onClose={() => setAiOpen(false)}
        unclassified={all.filter((s) => !s.classifiedAt).length}
        onClassify={classifyStickers}
        onUpdated={async () => {
          await reload();
          await refreshPending();
        }}
        onOpenConfig={() => {
          setAiOpen(false);
          setView("config");
        }}
      />

      {ask && <ConfirmDialog message={ask.message} onAnswer={answerConfirm} />}

      {toast && (
        <div
          className={`toast ${toast.kind}${toast.onClick ? " action" : ""}`}
          onClick={toast.onClick}
        >
          {toast.text}
        </div>
      )}
    </div>
  );
}
