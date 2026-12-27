// Preload for an editor window.

const { contextBridge, ipcRenderer, webUtils } = require("electron");

contextBridge.exposeInMainWorld("kumaApp", {
  /** Native file picker; returns paths relative to the project root where possible. */
  pickMedia: () => ipcRenderer.invoke("media:pick"),
  /** Native file picker for .ttf/.otf; absolute paths. */
  pickFonts: () => ipcRenderer.invoke("fonts:pick"),
  /** Native folder picker; an absolute path, or null when cancelled. */
  pickFolder: (title) => ipcRenderer.invoke("folder:pick", String(title ?? "")),
  /** Where a dropped file is on disk (`File.path` went in Electron 32). */
  pathForFile: (file) => webUtils.getPathForFile(file),
  /** Open a folder inside the project in the desktop file manager. */
  reveal: (relativePath) => ipcRenderer.invoke("shell:reveal", String(relativePath ?? ".")),
  onCommand: (fn) => void ipcRenderer.on("kuma:command", (_e, id) => fn(id)),

  // The window draws its own title bar, so the page needs the menu names and a way to drop the real
  // (native) submenu under one.
  menuLabels: () => ipcRenderer.invoke("menu:labels"),
  popupMenu: (label, x, y) => ipcRenderer.invoke("menu:popup", String(label), Number(x), Number(y)),
  windowControl: (action) => ipcRenderer.invoke("window:control", String(action)),
  windowState: () => ipcRenderer.invoke("window:state"),
  onWindowState: (fn) => void ipcRenderer.on("kuma:window-state", (_e, state) => fn(state)),
});
