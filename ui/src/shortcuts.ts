// Keyboard shortcuts, as a table of key to command.

import { Cmd, command, run } from "./commands";
import { el, row } from "./dom";
import { showInfo } from "./modal";
import { panels } from "./panelhost";
import { isMediaEntry, SEQUENCE_TAB, store } from "./store";

/** Which part of the shortcut list a binding belongs to, in the order they are shown. */
const SECTIONS = ["Panels", "Transport", "Editing", "Workbench and viewer"] as const;
type Section = (typeof SECTIONS)[number];

/** Matched top to bottom; the first whose `when` passes wins. */
interface Binding {
  when(e: KeyboardEvent): boolean;
  /** A command id, or a function for the ones that carry a value (seeking). */
  action: string | ((e: KeyboardEvent) => void);
  /** Stop the browser doing its own thing (scrolling on Space, undo in a field). */
  preventDefault?: boolean;
  /** Its line in the shortcut list: where it goes, how the key is written and what it does. */
  list?: { where: Section; keys: string; what: string };
}

const mod = (e: KeyboardEvent) => e.ctrlKey || e.metaKey;
/** A bare letter: no Ctrl, Cmd or Alt (Shift is its own binding). */
const bare = (e: KeyboardEvent, k: string) => e.key.toLowerCase() === k && !mod(e) && !e.altKey && !e.shiftKey;
/** The panel letters, read off the panels that have one (`PanelSpec.key`). */
const panelBindings = (): Binding[] => panels.all.filter((s) => s.key).map((s) => ({
  when: (e: KeyboardEvent) => bare(e, s.letter), action: `panel.${s.id}`, list: { where: "Panels" as const, keys: s.letter.toUpperCase(), what: s.key! },
}));
const PANELS: Binding = { when: () => false, action: "" };
const bindings = (): Binding[] => BINDINGS.flatMap((b) => (b === PANELS ? panelBindings() : [b]));
const frame = () => 1 / store.fps;
/** An entry's own tab is on screen — the workbench or the viewer — so there is no timeline for
 *  a timeline key to act on. */
const onEntry = () => store.state.tab !== SEQUENCE_TAB;
/** The viewer is on screen (else the workbench is, on an entry's tab). */
const onMedia = () => isMediaEntry(store.state.project, store.state.tab);
/** A frame, or with Shift a second, of the entry on screen, in its own time. */
const entryStep = (e: KeyboardEvent, sign: number) => run(onMedia() ? Cmd.viewerStep : Cmd.overlayStep, e.shiftKey ? { seconds: sign } : { frames: sign });

const BINDINGS: Binding[] = [
  { when: (e) => mod(e) && e.key.toLowerCase() === "k", action: Cmd.palette, preventDefault: true,
    list: { where: "Panels", keys: "Ctrl + K", what: "Every command, by name" } },
  PANELS,
  // A marker is a note on the frame you are looking at.
  { when: (e) => bare(e, "p") && !onEntry(), action: Cmd.addMarker, preventDefault: true,
    list: { where: "Panels", keys: "P", what: "A marker at the playhead: a note on this frame — for the agent, or for you" } },
  // Transport means the surface you are looking at.
  { when: (e) => e.code === "Space" && onEntry(), action: () => run(onMedia() ? Cmd.viewerTogglePlay : Cmd.overlayTogglePlay), preventDefault: true,
    list: { where: "Workbench and viewer", keys: "Space", what: "Play or pause this overlay, video or sound on its own" } },
  { when: (e) => e.key === "ArrowLeft" && onEntry(), action: (e) => entryStep(e, -1), preventDefault: true,
    list: { where: "Workbench and viewer", keys: "← →", what: "Step a frame in its own time (Shift: a second)" } },
  { when: (e) => e.key === "ArrowRight" && onEntry(), action: (e) => entryStep(e, 1), preventDefault: true },
  { when: (e) => e.code === "Space", action: Cmd.togglePlay, preventDefault: true,
    list: { where: "Transport", keys: "Space", what: "Play or pause" } },
  // Alt is the coarse jump: to the next place something starts or ends.
  { when: (e) => e.key === "ArrowLeft" && e.altKey, action: () => run(Cmd.seekEdge, -1), preventDefault: true,
    list: { where: "Transport", keys: "Alt + ← →", what: "To the next cut — any clip's start or end, on any track" } },
  { when: (e) => e.key === "ArrowRight" && e.altKey, action: () => run(Cmd.seekEdge, 1), preventDefault: true },
  // Every seek takes the key away from the browser.
  { when: (e) => e.key === "ArrowLeft", action: (e) => store.seek(store.state.playhead - (e.shiftKey ? 1 : frame())), preventDefault: true,
    list: { where: "Transport", keys: "← →", what: "Step a frame (Shift: a second)" } },
  { when: (e) => e.key === "ArrowRight", action: (e) => store.seek(store.state.playhead + (e.shiftKey ? 1 : frame())), preventDefault: true },
  { when: (e) => e.key === "Home", action: () => store.seek(0), preventDefault: true,
    list: { where: "Transport", keys: "Home / End", what: "To the start, or to the end" } },
  { when: (e) => e.key === "End", action: () => store.seek(store.duration), preventDefault: true },
  { when: (e) => e.key.toLowerCase() === "s" && !mod(e) && !e.altKey, action: Cmd.split,
    list: { where: "Editing", keys: "S", what: "Split the selected clips at the playhead" } },
  { when: (e) => e.key === "Delete" || e.key === "Backspace", action: Cmd.deleteClip,
    list: { where: "Editing", keys: "Del", what: "Delete the selected clips" } },
  // The clipboard is the timeline's, so it is bound off the workbench and the viewer.
  { when: (e) => mod(e) && e.key.toLowerCase() === "c" && !onEntry(), action: Cmd.copyClip, preventDefault: true,
    list: { where: "Editing", keys: "Ctrl + C / X", what: "Copy or cut the selected clips" } },
  { when: (e) => mod(e) && e.key.toLowerCase() === "x" && !onEntry(), action: Cmd.cutClip, preventDefault: true },
  // With Alt, the effects copied off a clip, onto every selected one — Kdenlive's key too.
  { when: (e) => mod(e) && e.altKey && e.key.toLowerCase() === "v" && !onEntry(), action: Cmd.pasteEffects, preventDefault: true,
    list: { where: "Editing", keys: "Ctrl + Alt + V", what: "Paste the copied effects onto the selected clips" } },
  { when: (e) => mod(e) && e.key.toLowerCase() === "v" && !onEntry(), action: Cmd.pasteClip, preventDefault: true,
    list: { where: "Editing", keys: "Ctrl + V", what: "Paste at the playhead, on the track you last clicked" } },
  // Ctrl/Cmd+G groups the selection, and with Shift ungroups it.
  { when: (e) => mod(e) && e.key.toLowerCase() === "g" && !e.shiftKey && !onEntry(), action: Cmd.group, preventDefault: true,
    list: { where: "Editing", keys: "Ctrl + G", what: "Group the selected clips: one click selects them all, a drag moves the block" } },
  { when: (e) => mod(e) && e.key.toLowerCase() === "g" && e.shiftKey && !onEntry(), action: Cmd.ungroup, preventDefault: true,
    list: { where: "Editing", keys: "Ctrl + Shift + G", what: "Ungroup them" } },
  { when: (e) => mod(e) && e.key.toLowerCase() === "z" && !e.shiftKey, action: Cmd.undo, preventDefault: true,
    list: { where: "Editing", keys: "Ctrl + Z", what: "Undo" } },
  { when: (e) => mod(e) && e.key.toLowerCase() === "z" && e.shiftKey, action: Cmd.redo, preventDefault: true,
    list: { where: "Editing", keys: "Ctrl + Shift + Z", what: "Redo" } },
  { when: (e) => e.key === "?", action: Cmd.shortcuts, preventDefault: true,
    list: { where: "Editing", keys: "?", what: "This list" } },
];

/** The gestures that are not keys. */
const GESTURES: { section: Section; does: string; what: string }[] = [
  { section: "Editing", does: "Ctrl + click a clip", what: "Add it to the selection, or take it out again" },
  { section: "Editing", does: "Drag a clip", what: "Move it — or the whole selection, or its group, when it is part of one" },
  { section: "Editing", does: "Drag onto another track", what: "Moves every clip being dragged by that many tracks" },
  { section: "Editing", does: "Drag a clip's edge", what: "Trim it. One clip's own, never the block's" },
  { section: "Editing", does: "Drag a number", what: "Change it (Shift: fine, Alt: coarse); click to type in it instead" },
  { section: "Editing", does: "Double-click a keyframe strip", what: "Add a keyframe there" },
  { section: "Editing", does: "Drag a marker's flag", what: "Move it; click it to go there" },
  { section: "Editing", does: "Double-click a marker's flag", what: "Edit its comment (right-click: delete it)" },
  { section: "Editing", does: "Right-click a clip", what: "Split it there, add a transition, copy, group, delete" },
  { section: "Editing", does: "Right-click the ruler", what: "A marker there, with a note or none" },
  { section: "Editing", does: "Double-click a track's name", what: "Rename it (or right-click its head)" },
  { section: "Editing", does: "Drag a track's bottom edge", what: "Make it taller or shorter; its caret folds it to a line" },
  { section: "Transport", does: "Ctrl + wheel", what: "Zoom the timeline around the pointer" },
  { section: "Transport", does: "Middle-click a tab", what: "Close it" },
  { section: "Transport", does: "Click a track's head", what: "Aim the next paste at that track" },
];

/** How a command's key is written, for the places that name one beside a button or in a
 *  tooltip. */
export function keysFor(cmd: string): string | undefined {
  return bindings().find((b) => b.action === cmd)?.list?.keys;
}

/** Show the list: the documented bindings, then the gestures, by section. */
function showShortcuts(): void {
  const body = el("div", "shortcuts");
  const line = (how: HTMLElement, what: string) => body.appendChild(row("sc-row", how, el("span", "sc-what", what)));
  for (const section of SECTIONS) {
    body.appendChild(el("h4", "", section));
    // A chord is drawn as keys — `Ctrl + C / X` as three of them with the words between — and a
    // gesture as the sentence it is, because "Drag a clip" is three words, not three keys to press.
    for (const b of bindings()) {
      if (b.list?.where !== section) continue;
      const how = el("span", "sc-keys");
      for (const part of b.list.keys.split(" ")) how.appendChild(part === "+" || part === "/" ? el("span", "muted", part) : el("kbd", "", part));
      line(how, b.list.what);
    }
    for (const g of GESTURES) {
      if (g.section !== section) continue;
      const how = el("span", "sc-keys");
      how.appendChild(el("span", "sc-does", g.does));
      line(how, g.what);
    }
  }
  // Mac writes ⌘ where this says Ctrl, and the bindings take either.
  if (navigator.platform.startsWith("Mac")) body.appendChild(el("p", "muted tiny", "Ctrl means ⌘ on this machine."));
  // Wider than a prompt: two columns of text, and a description that wraps on every line turns a
  // list you scan into a paragraph you read.
  showInfo({ title: "Shortcuts", body, className: "wide" });
}

export function installShortcuts(): void {
  command(Cmd.shortcuts, "Shortcuts", () => showShortcuts());
  window.addEventListener("keydown", (e) => {
    const target = e.target as HTMLElement;
    // Typing in a field is typing, not a shortcut.
    if (target.closest?.("input, textarea, select, [contenteditable]")) return;
    // A button owns only the keys that press it.
    if (target.closest?.("button") && (e.code === "Space" || e.key === "Enter")) return;
    const b = bindings().find((x) => x.when(e));
    if (!b) return;
    if (b.preventDefault) e.preventDefault();
    if (typeof b.action === "string") run(b.action);
    else b.action(e);
  });
}
