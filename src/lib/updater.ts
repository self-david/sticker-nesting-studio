import { getVersion } from "@tauri-apps/api/app";
import { relaunch } from "@tauri-apps/plugin-process";
import { check, type Update } from "@tauri-apps/plugin-updater";

export type { Update };
export { getVersion };

// One check per launch: the startup notice and the settings card share the
// answer instead of asking GitHub twice.
let pending: Promise<Update | null> | null = null;
let settled = true;

export function checkForUpdate(): Promise<Update | null> {
  if (!pending) {
    settled = false;
    pending = check()
      .then((update) => {
        settled = true;
        return update;
      })
      .catch((err) => {
        settled = true;
        // A failed check is asked again next time instead of being cached.
        pending = null;
        throw err;
      });
  }
  return pending;
}

/** A manual "look again" ignores the answer already in hand. */
export function forgetUpdateCheck(): void {
  // Dropping a running check would fire a second request and leave the first
  // Update resource unclosed; the answer is only discarded once it lands.
  if (!settled) return;
  pending = null;
}

export async function installUpdate(
  update: Update,
  onPercent?: (percent: number) => void,
): Promise<void> {
  let total = 0;
  let received = 0;
  await update.downloadAndInstall((event) => {
    if (event.event === "Started") {
      total = event.data.contentLength ?? 0;
    } else if (event.event === "Progress") {
      received += event.data.chunkLength;
      if (total > 0) onPercent?.(Math.min(100, Math.floor((received / total) * 100)));
    }
  });
  // Windows closes the app when the installer starts; elsewhere this is what
  // brings the new version up.
  await relaunch();
}
