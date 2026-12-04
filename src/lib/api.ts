import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AiKeyCheck,
  AiReport,
  AiStatus,
  FacetCount,
  ImportProgress,
  ImportReport,
  LibraryInfo,
  SortKey,
  MergeGroup,
  Sticker,
  TagCount,
} from "../types";
import type { SheetCopy, SheetSettings } from "./sheet";
import { sheetFileName } from "./sheet";
import { hydrateProject, projectCopies, type LoadedProject, type LoadedProjectPayload } from "./project";

export const isTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

export function assetUrl(path: string): string {
  if (!path) return "";
  if (!isTauri) return "";
  return convertFileSrc(path);
}

export function importPaths(paths: string[], allowDuplicates = false): Promise<ImportReport> {
  return invoke<ImportReport>("import_paths", { paths, allowDuplicates });
}

/** Stops the running import after the file it is working on. */
export function cancelImport(): Promise<void> {
  return invoke<void>("cancel_import");
}

/** Progress of the import: one event per file, off the UI thread. */
export function onImportProgress(
  handler: (progress: ImportProgress) => void,
): Promise<() => void> {
  return listen<ImportProgress>("import:progress", (event) => handler(event.payload));
}

export function listStickers(query: string, tags: string[], sort: SortKey): Promise<Sticker[]> {
  return invoke<Sticker[]>("list_stickers", { query, tags, sort });
}

export function listTags(): Promise<TagCount[]> {
  return invoke<TagCount[]>("list_tags");
}

export function listSeries(): Promise<FacetCount[]> {
  return invoke<FacetCount[]>("list_series");
}

export function listTipos(): Promise<FacetCount[]> {
  return invoke<FacetCount[]>("list_tipos");
}

/** Manual edit from the detail panel: "" clears the field. */
export function setStickerClassification(
  id: string,
  serie: string,
  tipo: string,
): Promise<void> {
  return invoke("set_sticker_classification", { id, serie, tipo });
}

/** Bulk edit from the selection bar: only the fields given are written. */
export function setStickersClassification(
  ids: string[],
  patch: { serie?: string; tipo?: string },
): Promise<number> {
  return invoke<number>("set_stickers_classification", {
    ids,
    serie: patch.serie ?? null,
    tipo: patch.tipo ?? null,
  });
}

/** Every sticker of `from` ends up under `into`; returns how many moved. */
export function mergeSeries(from: string[], into: string): Promise<number> {
  return invoke<number>("merge_series", { from, into });
}

/** Text-only pass: which tags in the library mean the same. Writes nothing. */
export function aiTagSuggestions(): Promise<MergeGroup[]> {
  return invoke<MergeGroup[]>("ai_normalize_tags");
}

/** Text-only pass: which series names are the same work. Writes nothing. */
export function aiSeriesSuggestions(): Promise<MergeGroup[]> {
  return invoke<MergeGroup[]>("ai_series_suggestions");
}

/** Folds every sticker tagged with `from` into `into`; returns how many changed. */
export function mergeTags(from: string[], into: string): Promise<number> {
  return invoke<number>("merge_tags", { from, into });
}

/** One sticker of the archive that already exists here. */
export interface ArchiveConflict {
  id: string;
  name: string;
  existingName: string;
}

export interface ArchivePeek {
  total: number;
  conflicts: ArchiveConflict[];
}

export interface ArchiveReport {
  imported: number;
  replaced: number;
  duplicated: number;
  skipped: number;
  failures: { name: string; message: string }[];
}

/** What to do with a colliding id: «keep» this one, «replace» it, or keep both. */
export type ArchiveAction = "keep" | "replace" | "both";

/** Writes every sticker and its artwork into one `.zip`. */
export function exportLibraryArchive(destination: string): Promise<string> {
  return invoke<string>("export_library", { destination });
}

/** Lists the archive's stickers that this library already has. Writes nothing. */
export function inspectLibraryArchive(path: string): Promise<ArchivePeek> {
  return invoke<ArchivePeek>("inspect_library_archive", { path });
}

export function importLibraryArchive(
  path: string,
  decisions: { id: string; action: ArchiveAction }[],
): Promise<ArchiveReport> {
  return invoke<ArchiveReport>("import_library_archive", { path, decisions });
}

export async function pickLibraryExport(
  title: string,
  defaultName: string,
): Promise<string | null> {
  const picked = await save({
    title,
    defaultPath: defaultName,
    filters: [{ name: "Biblioteca (.zip)", extensions: ["zip"] }],
  });
  if (typeof picked !== "string" || !picked) return null;
  return /\.zip$/i.test(picked) ? picked : `${picked}.zip`;
}

export async function pickLibraryArchive(title: string): Promise<string | null> {
  const picked = await open({
    multiple: false,
    title,
    filters: [{ name: "Biblioteca (.zip)", extensions: ["zip"] }],
  });
  return typeof picked === "string" && picked ? picked : null;
}

export function updateSticker(
  id: string,
  patch: { name?: string; widthMm?: number; heightMm?: number },
): Promise<void> {
  return invoke("update_sticker", {
    id,
    name: patch.name ?? null,
    widthMm: patch.widthMm ?? null,
    heightMm: patch.heightMm ?? null,
  });
}

export function setStickerTags(id: string, tags: string[]): Promise<string[]> {
  return invoke<string[]>("set_sticker_tags", { id, tags });
}

/** The Groq keys live in Rust: the webview only learns their names and tails. */
export function aiStatus(): Promise<AiStatus> {
  return invoke<AiStatus>("ai_status");
}

export function aiAddKey(name: string, key: string): Promise<AiStatus> {
  return invoke<AiStatus>("ai_add_key", { name, key });
}

export function aiUpdateKey(
  id: string,
  patch: { name?: string; key?: string },
): Promise<AiStatus> {
  return invoke<AiStatus>("ai_update_key", {
    id,
    name: patch.name ?? null,
    key: patch.key ?? null,
  });
}

export function aiRemoveKey(id: string): Promise<AiStatus> {
  return invoke<AiStatus>("ai_remove_key", { id });
}

/** The first id is used first when the AI runs. */
export function aiReorderKeys(ids: string[]): Promise<AiStatus> {
  return invoke<AiStatus>("ai_reorder_keys", { ids });
}

/** Saves the models in ai.json; an empty name restores its built-in default. */
export function aiSetModels(patch: { model?: string; textModel?: string }): Promise<AiStatus> {
  return invoke<AiStatus>("ai_set_models", {
    model: patch.model ?? null,
    textModel: patch.textModel ?? null,
  });
}

/** A single cheap request, so one key can be checked on its own. */
export function aiTestKey(id: string): Promise<AiKeyCheck> {
  return invoke<AiKeyCheck>("ai_test_key", { id });
}

/** Fills serie and tipo from names and tags only: no image, no rewrite of names. */
export function aiClassify(): Promise<AiReport> {
  return invoke<AiReport>("ai_classify");
}

/** `fresh` ignores the answer cache: one sticker redone on purpose asks again. */
export function aiDescribe(ids: string[], fresh = false): Promise<AiReport> {
  return invoke<AiReport>("ai_describe", { ids, fresh });
}

export function deleteStickers(ids: string[]): Promise<number> {
  return invoke<number>("delete_stickers", { ids });
}

export function libraryInfo(): Promise<LibraryInfo> {
  return invoke<LibraryInfo>("library_info");
}

export function revealLibrary(): Promise<void> {
  return invoke("reveal_library");
}

/** What the lossless storage pass found across the library. */
export interface OptimizeReport {
  checked: number;
  /** SVGs baked into PNGs. */
  converted: number;
  /** PNGs whose stream got smaller. */
  compressed: number;
  /** Large PNGs re-encoded with loss as WebP or JPEG. */
  lossy: number;
  /** Files an earlier pass already handled: they are not compressed again. */
  skipped: number;
  bytesBefore: number;
  bytesAfter: number;
  failures: { name: string; message: string }[];
}

/** Recompresses every stored PNG and turns old SVGs into PNGs. */
export function optimizeLibraryImages(): Promise<OptimizeReport> {
  return invoke<OptimizeReport>("optimize_library");
}

/** Progress of the storage pass: one event per chunk of files. */
export function onOptimizeProgress(
  handler: (progress: ImportProgress) => void,
): Promise<() => void> {
  return listen<ImportProgress>("optimize:progress", (event) => handler(event.payload));
}

/** Progress of the series and type pass: one event per batch of stickers. */
export function onClassifyProgress(
  handler: (progress: ImportProgress) => void,
): Promise<() => void> {
  return listen<ImportProgress>("ai:classify-progress", (event) =>
    handler(event.payload),
  );
}

/** What a density pass found across the library. */
export interface DpiReport {
  checked: number;
  /** Size recomputed from the pixels and the newly read density. */
  updated: number;
  /** Hand-sized stickers: only their density changed. */
  keptSize: number;
  unchanged: number;
  /** The file declares no density at all (WebP, PNG/JPG without metadata). */
  withoutDensity: number;
  failures: { name: string; message: string }[];
}

/** Reads the DPI of the already imported artwork again. */
export function recalcDpi(): Promise<DpiReport> {
  return invoke<DpiReport>("recalc_dpi");
}

export interface PdfExportItem {
  path: string;
  /** The sticker's name, so a missing file is reported by name. */
  name: string;
  /** Background under this copy; `""` means none. */
  bg: string;
  /** Top-left of the footprint on the page, the cut line included. */
  xMm: number;
  yMm: number;
  /** Degrees clockwise: a multiple of 45. */
  rotation: number;
  /** Artwork box inside that footprint, before rotating. */
  artXMm: number;
  artYMm: number;
  artWMm: number;
  artHMm: number;
}

export interface PdfExportPage {
  widthMm: number;
  heightMm: number;
  items: PdfExportItem[];
}

/** A sheet export: the PDF it always produced, or the editable SVG. */
export async function pickSheetExport(
  title: string,
  defaultName: string,
): Promise<string | null> {
  const picked = await save({
    title,
    defaultPath: defaultName,
    filters: [
      { name: "PDF", extensions: ["pdf"] },
      { name: "SVG editable", extensions: ["svg"] },
    ],
  });
  if (typeof picked !== "string" || !picked) return null;
  // The extension names the format, and a name typed without one keeps making
  // the PDF the export button has always produced.
  if (/\.svg$/i.test(picked)) return picked;
  if (/\.pdf$/i.test(picked)) return picked;
  return `${picked}.pdf`;
}

/** The artwork files of a sheet that are no longer on disk. Writes nothing. */
export function checkSheetArtwork(paths: string[]): Promise<string[]> {
  return invoke<string[]>("check_sheet_artwork", { paths });
}

/** Picks where a sticker's original file is saved, with its own extension. */
export async function pickArtworkPath(name: string, ext: string): Promise<string | null> {
  const extension = (ext || "png").replace(/^\./, "").toLowerCase();
  const picked = await save({
    title: "Guardar sticker",
    // A sticker name can carry characters Windows rejects in a file name.
    defaultPath: sheetFileName(name, "sticker", extension),
    filters: [{ name: extension.toUpperCase(), extensions: [extension] }],
  });
  if (typeof picked !== "string" || !picked) return null;
  return new RegExp(`\\.${extension}$`, "i").test(picked)
    ? picked
    : `${picked}.${extension}`;
}

/**
 * Copies the sticker's own file, never its preview: a right click must hand
 * over the artwork that gets printed.
 */
export function saveStickerOriginal(source: string, destination: string): Promise<string> {
  return invoke<string>("save_artwork", { source, destination });
}

/** Shows that sticker's file in the file manager, with it already picked. */
export function revealArtwork(path: string): Promise<void> {
  return invoke<void>("reveal_artwork", { path });
}

/** Puts that sticker's original artwork on the clipboard, not the preview. */
export function copyArtwork(path: string): Promise<void> {
  return invoke<void>("copy_artwork", { path });
}

export function exportSheetPdf(
  path: string,
  pages: PdfExportPage[],
  cutLines: boolean,
  outlineWidthMm: number,
  outlinePaddingMm: number,
  outlineColor: string,
  stickerBg: string,
): Promise<string> {
  return invoke<string>("export_sheet_pdf", {
    path,
    pages,
    cutLines,
    outlineWidthMm,
    outlinePaddingMm,
    outlineColor,
    stickerBg,
  });
}

/**
 * The same sheet as an editable SVG, one file per page. The PDF layout, cut
 * lines and sticker background are kept, but every copy stays in its own group
 * so it can be moved, resized or recoloured in a vector editor.
 */
export function exportSheetSvg(
  path: string,
  pages: PdfExportPage[],
  cutLines: boolean,
  outlineWidthMm: number,
  outlinePaddingMm: number,
  outlineColor: string,
  stickerBg: string,
): Promise<string> {
  return invoke<string>("export_sheet_svg", {
    path,
    pages,
    cutLines,
    outlineWidthMm,
    outlinePaddingMm,
    outlineColor,
    stickerBg,
  });
}

/** The app's own sheet format: a single file, not a PDF. */
export const PROJECT_EXTENSION = "sns";

const PROJECT_FILTER = [
  { name: "Hoja de stickers", extensions: [PROJECT_EXTENSION] },
  { name: "Todos los archivos", extensions: ["*"] },
];

export async function pickProjectFile(title: string, defaultName: string): Promise<string | null> {
  const picked = await save({ title, defaultPath: defaultName, filters: PROJECT_FILTER });
  if (typeof picked !== "string" || !picked) return null;
  return new RegExp(`\\.${PROJECT_EXTENSION}$`, "i").test(picked)
    ? picked
    : `${picked}.${PROJECT_EXTENSION}`;
}

export async function pickProjectToOpen(title: string): Promise<string | null> {
  const picked = await open({ multiple: false, title, filters: PROJECT_FILTER });
  return typeof picked === "string" && picked ? picked : null;
}

/** Sheets saved with the previous format were folders, not single files. */
export async function pickProjectFolder(title: string): Promise<string | null> {
  const picked = await open({ directory: true, multiple: false, title });
  return typeof picked === "string" && picked ? picked : null;
}

/**
 * Saves the sheet as one `.sns` file: the artwork it uses plus `hoja.json` with
 * the layout inside a ZIP container, so it can be reopened and printed later
 * instead of keeping a flattened PDF.
 */
export function saveSheetProject(
  destination: string,
  settings: SheetSettings,
  copies: SheetCopy[],
): Promise<string> {
  return invoke<string>("save_sheet_project", {
    destination,
    settings,
    copies: projectCopies(copies),
  });
}

export async function openSheetProject(path: string): Promise<LoadedProject> {
  const payload = await invoke<LoadedProjectPayload>("open_sheet_project", { path });
  return hydrateProject(payload);
}

/** A sheet kept in the library database, so no file has to be managed. */
export interface SavedSheet {
  id: string;
  name: string;
  updatedAt: number;
  copies: number;
}

export function listSavedSheets(): Promise<SavedSheet[]> {
  return invoke<SavedSheet[]>("list_saved_sheets");
}

export function saveSavedSheet(
  id: string | null,
  name: string,
  settings: SheetSettings,
  copies: SheetCopy[],
): Promise<SavedSheet> {
  return invoke<SavedSheet>("save_saved_sheet", {
    id,
    name,
    payload: JSON.stringify({ version: 1, settings, copies: projectCopies(copies) }),
  });
}

export async function openSavedSheet(id: string): Promise<LoadedProject> {
  const payload = await invoke<string>("open_saved_sheet", { id });
  return hydrateProject(JSON.parse(payload) as LoadedProjectPayload);
}

export function renameSavedSheet(id: string, name: string): Promise<SavedSheet> {
  return invoke<SavedSheet>("rename_saved_sheet", { id, name });
}

export function deleteSavedSheet(id: string): Promise<number> {
  return invoke<number>("delete_saved_sheet", { id });
}

/** A sheet layout kept by name, so it is reused by the next sheet. */
export interface SheetTemplate {
  id: string;
  name: string;
  updatedAt: number;
}

export function listSheetTemplates(): Promise<SheetTemplate[]> {
  return invoke<SheetTemplate[]>("list_sheet_templates");
}

/** Saves the settings under a name; an existing id is overwritten. */
export function saveSheetTemplate(
  id: string | null,
  name: string,
  settings: SheetSettings,
): Promise<SheetTemplate> {
  return invoke<SheetTemplate>("save_sheet_template", {
    id,
    name,
    settings: JSON.stringify(settings),
  });
}

export async function openSheetTemplate(id: string): Promise<SheetSettings> {
  const payload = await invoke<string>("open_sheet_template", { id });
  return JSON.parse(payload) as SheetSettings;
}

export function deleteSheetTemplate(id: string): Promise<number> {
  return invoke<number>("delete_sheet_template", { id });
}

export interface NestCopyInput {
  id: string;
  path: string;
  widthMm: number;
  heightMm: number;
  /** Turned to by hand; the nester tries it first. */
  rotation: number;
}

export interface NestSettingsInput {
  paper: string;
  orientation: string;
  marginMm: number;
  gapMm: number;
  cutLines: boolean;
  outlineWidthMm: number;
  outlinePadMm: number;
  customWidthMm: number;
  customHeightMm: number;
}

export interface NestPlacementPayload {
  copyId: string;
  xMm: number;
  yMm: number;
  widthMm: number;
  heightMm: number;
  rotation: number;
  artXMm: number;
  artYMm: number;
}

export interface NestPayload {
  pageW: number;
  pageH: number;
  areaX: number;
  areaY: number;
  areaW: number;
  areaH: number;
  pages: NestPlacementPayload[][];
  unplaced: string[];
  inkMm2: number;
}

/** Fits every copy by its silhouette; the heavy work happens in Rust. */
export function nestSheet(
  copies: NestCopyInput[],
  settings: NestSettingsInput,
): Promise<NestPayload> {
  return invoke<NestPayload>("nest_sheet", { copies, settings });
}

/** Silhouette outlines in image-normalized coordinates (0..1, y down). */
export function stickerContour(
  path: string,
  widthMm: number,
  heightMm: number,
  paddingMm: number,
): Promise<[number, number][][]> {
  return invoke<[number, number][][]>("sticker_contour", {
    path,
    widthMm,
    heightMm,
    paddingMm,
  });
}

/** Ids of the stickers whose cut line is their own rectangle. */
export function rectangularStickers(): Promise<string[]> {
  return invoke<string[]>("rectangular_stickers");
}

/** Forgets every decision: the next scan decides the whole library again. */
export function resetRectangular(): Promise<number> {
  return invoke<number>("reset_rectangular");
}

export async function pickImages(): Promise<string[]> {
  const picked = await open({
    multiple: true,
    title: "Importar imágenes",
    filters: [
      {
        name: "Imágenes",
        extensions: ["png", "svg", "jpg", "jpeg", "webp"],
      },
    ],
  });
  if (!picked) return [];
  return Array.isArray(picked) ? picked : [picked];
}
