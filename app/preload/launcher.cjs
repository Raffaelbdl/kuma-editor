// Preload for the launcher page.

const { contextBridge, ipcRenderer, webUtils } = require("electron");

contextBridge.exposeInMainWorld("launcher", {
  info: () => ipcRenderer.invoke("app:info"),
  recents: () => ipcRenderer.invoke("recents:list"),
  /** Daemons already serving a project on this machine (`kuma servers`). */
  running: () => ipcRenderer.invoke("running:list"),
  forget: (file) => ipcRenderer.invoke("recents:remove", String(file)),
  clearRecents: () => ipcRenderer.invoke("recents:clear"),
  pickProject: () => ipcRenderer.invoke("project:pick"),
  pickParent: () => ipcRenderer.invoke("project:pick-parent"),
  previewPath: (parentDir, name) => ipcRenderer.invoke("project:preview-path", String(parentDir), String(name)),
  create: (spec) => ipcRenderer.invoke("project:create", spec),
  open: (file) => ipcRenderer.invoke("project:open", String(file)),
  /** Where a dropped file is on disk, or "" (`File.path` went in Electron 32). */
  pathForFile: (file) => webUtils.getPathForFile(file),
  /** Menu-driven actions that the launcher page has to react to ("New Project…"). */
  onCommand: (fn) => void ipcRenderer.on("kuma:command", (_e, name) => fn(name)),
  onRecentsChanged: (fn) => void ipcRenderer.on("recents:changed", () => fn()),
});
