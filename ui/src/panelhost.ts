// The dock: which panel is where.
//
// A panel is one module that draws into an element of its own and never knows where that
// element is. This puts each in the dock round the frame (a tree of splits and tab groups,
// `dock.ts`) and remembers the arrangement: this browser's, never the project's. The frame
// is the dock's one leaf that is not a panel. It is never re-parented except by a drop that
// moves it, because moving an iframe reloads the overlay in it.

import { Cmd, command } from "./commands";
import { button, dragPointer, el, loadLocal, loadLocalJSON, reconcile, saveLocal } from "./dom";
import { defaultTree, fillOf, find, groupOf, hasViewer, insert, panelsIn, remove, sanitize, type Group, type Homes, type Node, type Split, type Target } from "./dock";
import { showMenu, type MenuItem } from "./menu";
import { toast } from "./store";

export interface PanelSpec {
  id: string;
  /** Its letter: the rail's, its tab's, and the key that brings it forward. */
  letter: string;
  /** What its key does, for the shortcut list; without one the letter is only drawn. */
  key?: string;
  title: string;
  body: HTMLElement;
  /** Buttons for the head, drawn while its tab is in front. */
  tools?: HTMLElement;
  note?: HTMLElement;
  /** Where it lives in the dock at first. */
  dock: "side" | "right" | "bottom";
  /** The size it asks for when it is given a place of its own. */
  size?: { w: number; h: number };
}

interface GroupEls { root: HTMLElement; tabs: HTMLElement; note: HTMLElement; tools: HTMLElement; body: HTMLElement }

/** How close to the dock's own edge a drop splits the whole dock rather than a group. */
const ROOT_EDGE = 26;
const DOCK_KEY = "kuma.dock";
const HOME_KEY = "kuma.panels.home";
const MOVABLE_KEY = "kuma.dock.movable";

class PanelHost {
  private specs = new Map<string, PanelSpec>();
  private panelEls = new Map<string, HTMLElement>();
  /** The stored dock, read once the panels are registered (`layoutDock`). */
  private tree: Node = defaultTree({ side: [], right: [], bottom: [] });
  /** Whether panels can be moved: dragged to another group or place, or closed. Off, the
   *  dock holds still — tabs still switch, seams still resize — so a drag that started on a
   *  tab by accident never rearranges anything. Off by default. */
  private movable = loadLocal(MOVABLE_KEY) === "1";
  /** The group each panel was last closed out of: where its letter puts it back. */
  private home: Record<string, string> = loadLocalJSON<Record<string, string>>(HOME_KEY, {});
  private nodeEls = new Map<string, HTMLElement>();
  private groupEls = new Map<string, GroupEls>();
  private tabEls = new Map<string, HTMLElement>();
  private grips = new Map<string, HTMLElement>();
  private dockEl = () => document.getElementById("dock")!;

  get canMove(): boolean {
    return this.movable;
  }

  setMovable(on: boolean): void {
    this.movable = on;
    saveLocal(MOVABLE_KEY, on ? "1" : "0");
    this.apply();
  }

  register(spec: PanelSpec): void {
    this.specs.set(spec.id, spec);
  }

  get all(): PanelSpec[] {
    return [...this.specs.values()];
  }

  /** On screen: its group's tab in front. */
  isVisible(id: string): boolean {
    return groupOf(this.tree, id)?.active === id;
  }

  /**
   * `draw`, run only while panel `id` is on screen: called while it is behind another tab
   * or closed, it waits and runs once the panel is shown. For a redraw that costs something
   * — a whole timeline, five hundred history rows — and shows nothing unseen. `stop` lets
   * it go, for one made per render.
   */
  lazily(id: string, draw: () => void): { run: () => void; stop: () => void } {
    let stale = false;
    const run = () => {
      stale = !this.isVisible(id);
      if (!stale) draw();
    };
    const shown = () => { if (stale) run(); };
    document.addEventListener("kuma:panels", shown);
    return { run, stop: () => document.removeEventListener("kuma:panels", shown) };
  }

  /** What a panel's letter does: its tab comes to the front, or it comes back into the dock
   *  where it was, if it was closed. */
  summon(id: string): void {
    if (!this.specs.has(id)) return;
    this.show(id);
    const g = groupOf(this.tree, id);
    const box = g && this.groupEls.get(g.id)?.root;
    box?.classList.add("flash");
    setTimeout(() => box?.classList.remove("flash"), 400);
  }

  /** Make sure `id` is up. */
  show(id: string): void {
    if (!this.specs.has(id)) return;
    const g = groupOf(this.tree, id);
    if (!g) this.dockHome(id);
    else if (g.active !== id) { g.active = id; this.commit(); }
  }

  /** Back into the dock: the group it was closed out of, or the place its kind lives. */
  private dockHome(id: string) {
    const spec = this.specs.get(id)!;
    const back = this.home[id] ? find(this.tree, this.home[id]) : undefined;
    // Else beside a panel of its kind: one that lives in the same place.
    const near = this.all.filter((s) => s.dock === spec.dock).map((s) => groupOf(this.tree, s.id)).find((g) => g);
    const group = back?.kind === "group" ? back : near;
    if (group) {
      group.tabs.push(id);
      group.active = id;
    } else {
      const target: Target = spec.dock === "bottom" ? { root: "bottom" } : { node: "viewer", zone: spec.dock === "side" ? "left" : "right" };
      this.tree = insert(this.tree, id, target, this.rect(spec.dock === "bottom" ? this.dockEl() : document.getElementById("center")!), spec.size);
    }
    this.commit();
  }

  /** Close a docked panel: out of the dock, remembered by the group it left. */
  close(id: string): void {
    const g = groupOf(this.tree, id);
    if (g) this.home[id] = g.id;
    this.tree = remove(this.tree, id);
    this.commit();
  }

  /** The dock as it starts: each panel in the place it lives, in the order they were
   *  registered. */
  private firstTree(): Node {
    const homes: Homes = { side: [], right: [], bottom: [] };
    for (const s of this.all) homes[s.dock].push(s.id);
    return defaultTree(homes);
  }

  /** The dock as it first was. */
  resetDock(): void {
    this.tree = this.firstTree();
    this.commit();
  }

  private save() {
    saveLocal(DOCK_KEY, JSON.stringify(this.tree));
    saveLocal(HOME_KEY, JSON.stringify(this.home));
  }
  /** Keep the layout as it now is, and put it on screen. */
  private commit() {
    this.save();
    this.apply();
  }

  private rect(e: HTMLElement): { w: number; h: number } {
    const r = e.getBoundingClientRect();
    return { w: r.width || innerWidth / 2, h: r.height || innerHeight / 2 };
  }

  /**
   * Read the stored dock and draw it. Done once the panels are registered and before the
   * preview mounts, so the frame is in its place before it has an overlay iframe to lose by
   * moving.
   */
  layoutDock(): void {
    this.tree = sanitize(loadLocalJSON(DOCK_KEY, {}), new Set(this.specs.keys()), this.firstTree());
    this.apply();
  }

  /** Put every panel where the tree says. Cheap: nothing is rebuilt, elements only move, and
   *  an element already in its place is not touched. */
  private apply(): void {
    document.getElementById("app")!.classList.toggle("dock-locked", !this.movable);
    const root = this.nodeEl(this.tree);
    // The root fills the dock, whatever it was before it was root.
    root.style.flex = "";
    reconcile(this.dockEl(), [root]);
    document.dispatchEvent(new CustomEvent("kuma:panels"));
  }

  // ---- the dock, drawn ---------------------------------------------------------------

  /** A node's element, made once and kept by its id, with its children reconciled in. */
  private nodeEl(n: Node): HTMLElement {
    if (n.kind === "viewer") return document.getElementById("center")!;
    if (n.kind === "group") return this.groupEl(n);
    let e = this.nodeEls.get(n.id);
    if (!e) { e = el("div"); this.nodeEls.set(n.id, e); }
    e.className = `dock-split ${n.dir}`;
    const fill = fillOf(n);
    const kids: HTMLElement[] = [];
    n.children.forEach((c, i) => {
      if (i > 0) kids.push(this.grip(n, i));
      const ce = this.nodeEl(c);
      // A kept size is what it wants, not what it insists on: when the space runs short
      // (a window made smaller, a column that took one group too many) they all give.
      ce.style.flex = c === fill ? "1 1 0" : `${fill ? 0 : 1} 1 ${c.size ?? 240}px`;
      kids.push(ce);
    });
    reconcile(e, kids);
    return e;
  }

  private groupEl(g: Group): HTMLElement {
    let ge = this.groupEls.get(g.id);
    if (!ge) {
      const root = el("div", "dock-group");
      root.dataset.group = g.id;
      const head = el("div", "dock-head");
      const tabs = el("div", "dock-tabs");
      const note = el("span", "dock-note");
      const tools = el("span", "dock-tools");
      const close = button("×", () => { const a = this.activeOf(g.id); if (a) this.close(a); }, "Close this panel — its letter brings it back here", "pbtn pclose");
      head.append(tabs, note, el("span", "spacer"), tools, close);
      // The head's empty part drags the panel in front, as its tab does.
      head.addEventListener("pointerdown", (e) => {
        if (this.movable && (e.target === head || (e.target as HTMLElement).classList.contains("spacer"))) { const a = this.activeOf(g.id); if (a) this.dragTab(e, a); }
      });
      const body = el("div", "dock-body");
      root.append(head, body);
      ge = { root, tabs, note, tools, body };
      this.groupEls.set(g.id, ge);
    }
    const { active } = g;
    reconcile(ge.tabs, g.tabs.map((t) => this.tabEl(t, t === active)));
    const bodies = g.tabs.map((t) => this.panelEl(t));
    for (const p of bodies) p.hidden = p.dataset.panel !== active;
    reconcile(ge.body, bodies);
    // A panel with no tools (or note) clears the last one's out of the shared head.
    const spec = this.specs.get(active)!;
    ge.tools.replaceChildren(...(spec.tools ? [spec.tools] : []));
    ge.note.replaceChildren(...(spec.note ? [spec.note] : []));
    return ge.root;
  }

  /** The element a panel's body lives in, made once: hidden behind another tab, never
   *  taken out, so a panel keeps its scroll and what it had drawn. */
  private panelEl(id: string): HTMLElement {
    let e = this.panelEls.get(id);
    if (!e) {
      e = el("div", "panel");
      e.dataset.panel = id;
      const body = el("div", "panel-body");
      body.appendChild(this.specs.get(id)!.body);
      e.appendChild(body);
      this.panelEls.set(id, e);
    }
    return e;
  }

  private activeOf(group: string): string | undefined {
    const g = find(this.tree, group);
    return g?.kind === "group" ? g.active : undefined;
  }

  /** A tab: the panel's letter, and its title while it is the one showing. Click shows it,
   *  a drag moves it, a right-click offers the rest. */
  private tabEl(id: string, on: boolean): HTMLElement {
    let t = this.tabEls.get(id);
    const spec = this.specs.get(id)!;
    if (!t) {
      t = el("div", "dock-tab");
      t.dataset.panel = id;
      t.append(el("span", "ptile", spec.letter), el("span", "ptitle", spec.title));
      t.addEventListener("pointerdown", (e) => { if (e.button === 0) this.dragTab(e, id); });
      t.addEventListener("contextmenu", (e) => {
        e.preventDefault();
        const items: MenuItem[] = this.movable ? [
          { label: "Close", run: () => this.close(id), title: "Its letter brings it back here" },
          { label: "Reset the dock", run: () => this.resetDock(), title: "Every panel back where it started" },
          { label: "Lock the panels", run: () => this.setMovable(false), title: "Hold them where they are" },
        ] : [
          { label: "Let the panels move", run: () => this.setMovable(true), title: "Drag a tab to another group or beside one, close it" },
        ];
        showMenu([{ heading: spec.title }, ...items], e.clientX, e.clientY);
      });
    }
    t.classList.toggle("on", on);
    const named = spec.key ? `${spec.title} (${spec.letter.toUpperCase()})` : spec.title;
    t.title = this.movable ? `${named} — drag to move it: onto a group's middle to join it, onto an edge to split` : named;
    return t;
  }

  /** The seam before child `i` of a split: drag it to share the space differently. */
  private grip(s: Split, i: number): HTMLElement {
    const key = `${s.id}:${s.children[i].id}`;
    let g = this.grips.get(key);
    if (!g) {
      g = el("div");
      this.grips.set(key, g);
      g.addEventListener("pointerdown", (e) => {
        if (e.button !== 0) return;
        const split = find(this.tree, s.id) as Split | undefined;
        const b = split?.children.find((c) => `${s.id}:${c.id}` === key);
        if (!split || !b) return;
        const a = split.children[split.children.indexOf(b) - 1];
        const fill = fillOf(split);
        const grow = fill ? 0 : 1;
        const row = split.dir === "row";
        const size = (n: Node) => { const r = this.elOf(n).getBoundingClientRect(); return row ? r.width : r.height; };
        const [a0, b0] = [size(a), size(b)];
        g!.classList.add("on");
        dragPointer(e, {
          axes: "xy",
          move: (dx, dy) => {
            const d = row ? dx : dy;
            const clamp = (v: number) => Math.max(120, Math.round(v));
            if (a !== fill) a.size = clamp(a0 + d);
            if (b !== fill) b.size = clamp(b0 - d);
            for (const n of [a, b]) if (n !== fill) this.elOf(n).style.flex = `${grow} 1 ${n.size}px`;
          },
          end: (moved) => { g!.classList.remove("on"); if (moved) this.save(); },
        });
      });
    }
    g.className = `dock-grip ${s.dir}`;
    return g;
  }

  private elOf(n: Node): HTMLElement {
    return n.kind === "viewer" ? document.getElementById("center")! : n.kind === "group" ? this.groupEls.get(n.id)!.root : this.nodeEls.get(n.id)!;
  }

  // ---- moving panels by dragging -------------------------------------------------------

  /** The dock as a drag sees it: its box, and each group's and the frame's. Measured once
   *  when a drag starts — nothing in the dock moves under one — so a move only does sums. */
  private dockBoxes(): { dock: DOMRect; boxes: { e: HTMLElement; box: DOMRect }[] } {
    const dock = this.dockEl();
    const boxes = [...dock.querySelectorAll<HTMLElement>(".dock-group:not([hidden]), #center")].map((e) => ({ e, box: e.getBoundingClientRect() }));
    return { dock: dock.getBoundingClientRect(), boxes };
  }

  /** Where a drop at (x, y) would put a panel in the dock: a group's middle or edge, the
   *  frame's edge, or the dock's own edge. Null off the dock. */
  private targetAt(x: number, y: number, at: ReturnType<PanelHost["dockBoxes"]>): { target: Target; box: DOMRect } | null {
    const { dock } = at;
    if (x < dock.left || x > dock.right || y < dock.top || y > dock.bottom) return null;
    const edge = (["left", "right", "top", "bottom"] as const).find((z) =>
      z === "left" ? x - dock.left < ROOT_EDGE : z === "right" ? dock.right - x < ROOT_EDGE : z === "top" ? y - dock.top < ROOT_EDGE : dock.bottom - y < ROOT_EDGE);
    if (edge) return { target: { root: edge }, box: half(dock, edge, 0.25) };
    const found = at.boxes.find(({ box: b }) => x >= b.left && x <= b.right && y >= b.top && y <= b.bottom);
    if (!found) return null;
    const { e: hit, box } = found;
    const rx = (x - box.left) / box.width, ry = (y - box.top) / box.height;
    const viewer = hit.id === "center";
    const near = [["left", rx], ["right", 1 - rx], ["top", ry], ["bottom", 1 - ry]] as const;
    const [zone, dist] = near.reduce((m, z) => (z[1] < m[1] ? z : m));
    // The middle of a group joins it; the frame has no middle to join, so its nearest edge.
    if (!viewer && dist > 0.25) return { target: { node: hit.dataset.group!, zone: "center" }, box };
    return { target: { node: viewer ? "viewer" : hit.dataset.group!, zone }, box: half(box, zone, 0.5) };
  }

  /** Show where a drop would land. */
  private dropHint(at: { box: DOMRect } | null) {
    let hint = document.getElementById("dock-drop");
    if (!at) { hint?.remove(); return; }
    if (!hint) { hint = el("div"); hint.id = "dock-drop"; document.body.appendChild(hint); }
    Object.assign(hint.style, { left: `${at.box.left}px`, top: `${at.box.top}px`, width: `${at.box.width}px`, height: `${at.box.height}px` });
  }

  /** Drag a panel by its tab, onto another group or beside one: where it would land is shown
   *  as it moves. A press that does not move shows it; a drop off the dock changes nothing. */
  private dragTab(e: PointerEvent, id: string) {
    // Locked: a press on a tab only shows it.
    if (!this.movable) { this.show(id); return; }
    const spec = this.specs.get(id)!;
    let ghost: HTMLElement | null = null;
    let at: ReturnType<PanelHost["targetAt"]> = null;
    let boxes: ReturnType<PanelHost["dockBoxes"]> | null = null;
    dragPointer(e, {
      axes: "xy",
      move: (_dx, _dy, ev) => {
        // Measured before anything is moved, so the measuring is never forced.
        boxes ??= this.dockBoxes();
        at = this.targetAt(ev.clientX, ev.clientY, boxes);
        if (!ghost) {
          ghost = el("div", "dock-ghost");
          ghost.append(el("span", "ptile", spec.letter), el("span", "", spec.title));
          document.body.appendChild(ghost);
        }
        this.dropHint(at);
        Object.assign(ghost.style, { left: `${ev.clientX + 12}px`, top: `${ev.clientY + 10}px` });
      },
      end: (moved) => {
        ghost?.remove();
        this.dropHint(null);
        if (!moved) this.show(id);
        else if (at) this.dock(id, at.target);
      },
    });
  }

  /** Put `id` at `target` in the dock, wherever it was before. */
  private dock(id: string, target: Target): void {
    const from = groupOf(this.tree, id);
    // Onto its own group, alone in it: nowhere new to go.
    if (from && "node" in target && target.node === from.id && from.tabs.length === 1) return;
    if (from && "node" in target && target.node === from.id && target.zone === "center") { from.active = id; this.commit(); return; }
    const spec = this.specs.get(id)!;
    const node = "node" in target ? find(this.tree, target.node) : this.tree;
    const measured = node ? this.rect(this.elOf(node)) : this.rect(this.dockEl());
    const next = insert(structuredClone(this.tree), id, target, measured, spec.size);
    // A drop that would lose the panel (its target went with it) changes nothing.
    if (!panelsIn(next).includes(id) || !hasViewer(next)) return;
    this.tree = next;
    this.commit();
  }
}

/** The `edge` part of `r`: `share` of it along that edge (the middle, for "center"). */
function half(r: DOMRect, edge: string, share: number): DOMRect {
  const w = r.width * share, h = r.height * share;
  switch (edge) {
    case "left": return new DOMRect(r.left, r.top, w, r.height);
    case "right": return new DOMRect(r.right - w, r.top, w, r.height);
    case "top": return new DOMRect(r.left, r.top, r.width, h);
    case "bottom": return new DOMRect(r.left, r.bottom - h, r.width, h);
    default: return r;
  }
}

export const panels = new PanelHost();

export function panelCommands(): void {
  for (const s of panels.all) command(`panel.${s.id}`, `Panel: ${s.title}`, () => panels.summon(s.id));
  command(Cmd.resetDock, "Reset the dock", () => panels.resetDock());
  command(Cmd.movablePanels, "Movable panels: on / off", () => {
    panels.setMovable(!panels.canMove);
    toast(panels.canMove ? "Panels move: drag a tab to another group or beside one" : "Panels locked where they are", "ok");
  });
}
