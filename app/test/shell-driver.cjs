// Loaded into the shell's main process ahead of it (`electron -r`): runs what a test sends, and
// answers every message box with its first button.

const electron = require("electron");
const net = require("node:net");

/** The message boxes shown so far. */
global.asked = [];
electron.dialog.showMessageBox = async (...args) => {
  global.asked.push(args.at(-1));
  return { response: 0 };
};

/** The last menu popped. */
global.menu = null;
const popup = electron.Menu.prototype.popup;
electron.Menu.prototype.popup = function (...args) {
  global.menu = this;
  return popup.apply(this, args);
};

// 7455 always reads as taken, so a test never holds the port a real `kuma serve` wants.
const listen = net.Server.prototype.listen;
net.Server.prototype.listen = function (port, ...rest) {
  if (port !== 7455) return listen.call(this, port, ...rest);
  process.nextTick(() => this.emit("error", new Error("taken")));
  return this;
};

/** The windows on screen, by title. */
global.visible = () => electron.BrowserWindow.getAllWindows().filter((w) => w.isVisible()).map((w) => w.getTitle());
/** Run `code` in the page of the window with this title. */
global.page = (title, code) => electron.BrowserWindow.getAllWindows().find((w) => w.getTitle() === title).webContents.executeJavaScript(code);

process.on("message", async ({ id, code }) => {
  try {
    process.send({ id, value: await new Function("electron", `return (async () => (${code}))()`)(electron) });
  } catch (e) {
    process.send({ id, error: String(e) });
  }
});
