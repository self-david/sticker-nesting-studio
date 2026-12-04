import { useEffect, useState } from "react";

/**
 * How each sticker reads best, as turns chosen in the detail panel. Kept in the
 * app only: it never rewrites the artwork, and a new copy on the sheet starts
 * at that angle.
 */
const KEY = "sns.sticker-orientation";

/** Views showing the stored angle redraw when it changes, from any panel. */
const listeners = new Set<() => void>();

export function subscribeRotation(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** A view that draws the remembered angles re-renders after every turn. */
export function useRotationTick(): void {
  const [, bump] = useState(0);
  useEffect(
    () =>
      subscribeRotation(() => {
        bump((n) => n + 1);
      }),
    [],
  );
}

type Book = Record<string, number>;

function read(): Book {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return {};
    const book: Book = {};
    for (const [id, value] of Object.entries(parsed as Record<string, unknown>)) {
      const deg = Number(value);
      if (Number.isFinite(deg)) book[id] = ((deg % 360) + 360) % 360;
    }
    return book;
  } catch {
    // Disabled storage: every sticker simply reads as it was imported.
    return {};
  }
}

function write(book: Book): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(book));
  } catch {
    // A full or disabled storage only loses the orientation.
  }
}

export function stickerRotation(id: string): number {
  if (!id) return 0;
  return read()[id] ?? 0;
}

export function rememberStickerRotation(id: string, deg: number): void {
  if (!id || !Number.isFinite(deg)) return;
  const book = read();
  const next = ((Math.round(deg) % 360) + 360) % 360;
  // Back at zero is the import's own angle: nothing has to be remembered.
  if (next === 0) delete book[id];
  else book[id] = next;
  write(book);
  for (const listener of listeners) listener();
}
