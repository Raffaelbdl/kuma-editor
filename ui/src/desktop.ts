// Desktop shell integration.

import { api } from "./api";
import { run } from "./commands";
import { store, toast } from "./store";

export interface DesktopBridge {
  pickMedia(): Promise<string[]>;
  /** Font files to add, absolute paths. */
  pickFonts(): Promise<string[]>;
  /** One folder, absolute, or null when cancelled. Absent in an older shell. */
  pickFolder?(title: string): Promise<string | null>;
  /** Where a dropped file is on disk, or "". */
  pathForFile(file: File): string;
  reveal(relativePath?: string): Promise<string>;
  /** The application menu names a command by its `Cmd` id. */
  onCommand(fn: (id: string) => void): void;
  /** Top-level application-menu names, for the window's own title bar. */
  menuLabels(): Promise<string[]>;
  /** Drop the real submenu under `label`, at viewport coordinates. Resolves when it closes. */
  popupMenu(label: string, x: number, y: number): Promise<void>;
  windowControl(action: "minimize" | "maximize" | "close"): Promise<void>;
  windowState(): Promise<{ maximized: boolean }>;
  onWindowState(fn: (s: { maximized: boolean }) => void): void;
}

/** The bridge, or null when this is an ordinary browser tab. */
export function desktop(): DesktopBridge | null {
  return (globalThis as { kumaApp?: DesktopBridge }).kumaApp ?? null;
}

export function initDesktop(): void {
  desktop()?.onCommand((id) => run(id));
}

/** Add media through the desktop file picker. */
export async function pickAndAddMedia(): Promise<void> {
  const app = desktop();
  if (!app) return;
  let paths: string[];
  try {
    paths = await app.pickMedia();
  } catch (e) {
    toast(`Cannot open the file picker: ${(e as Error).message}`, "err");
    return;
  }
  await addMediaPaths(paths, null);
}

/** Add files dropped from the desktop, under `parent` if dropped on a folder. */
export async function dropMedia(files: FileList, parent: string | null): Promise<void> {
  const app = desktop();
  if (!files.length) {
    toast("The drop arrived without its files. Drag it again, or use the bin's Import button", "err", 8000);
    return;
  }
  if (!app) {
    toast("A browser cannot add dropped files. Type the path below, or use the desktop app.", "err", 8000);
    return;
  }
  await addMediaPaths([...files].map((f) => app.pathForFile(f)).filter(Boolean), parent);
}

/** Add the files to the bin as one edit, saying what was passed over (a folder). */
async function addMediaPaths(paths: string[], parent: string | null): Promise<void> {
  const project = store.state.project;
  if (!paths.length || !project) return;
  try {
    const r = await api.addMedia(paths, project.revision, parent);
    if (r.skipped.length) toast(`Skipped ${r.skipped.map((s) => `${s.path} (${s.reason})`).join(", ")}`, "", 8000);
    await store.refresh();
    toast(`Added ${r.ids.join(", ")} to the bin`, "ok");
  } catch (e) {
    toast((e as Error).message, "err", 8000);
  }
}
