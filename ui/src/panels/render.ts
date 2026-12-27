// The render dialog: what to render, and what it exports for YouTube.

import { api, type RenderOptions, type RenderTarget } from "../api";
import { desktop } from "../desktop";
import { Cmd, run } from "../commands";
import { button, el, options, plural, row } from "../dom";
import { icon } from "../icons";
import { askForm, openDialog } from "../modal";
import { sequenceLabel, store, toast } from "../store";
import { sequenceIds, type Preset } from "../types";

let lastPreset = "";
/** What a render starts from — the dialog's choice, the queue panel's "render master". */
export function defaultPreset<P extends { id: string; unavailable?: unknown }>(ps: P[]): P | undefined {
  const usable = ps.filter((p) => !p.unavailable);
  return usable.find((p) => p.id === lastPreset) ?? usable[0];
}
/** The Advanced section as last left: open or folded, and the values last rendered with. */
let advanced = { open: false, threads: "", quality: "", speed: "" };

const fail = (e: unknown) => toast((e as Error).message, "err");

export function openRenderDialog(): void {
  const project = store.state.project;
  if (!project || document.querySelector("dialog.modal.render")) return;
  const { dlg, close } = openDialog("render");

  // ---- what to render
  const sequence = el("select");
  sequence.title = "Which timeline to render";
  const ids = [project.master, ...sequenceIds(project).filter((id) => id !== project.master)];
  options(sequence, ids.map((id) => ({ value: id, label: sequenceLabel(id) })), project.master);
  const preset = el("select");
  const output = el("input");
  output.type = "text";
  const warning = el("p", "render-warning");
  warning.hidden = true;

  // ---- advanced: what this render changes of its preset. Empty is the preset's own.
  const threads = numberInput("Frames rendered at once. The file is identical however many; fewer keeps the machine responsive while it renders.");
  threads.value = advanced.threads;
  const quality = numberInput("");
  const speed = el("select");
  speed.title = "Encoder speed";
  const fixed = el("p", "muted tiny render-fixed");
  let presets = new Map<string, Preset>();
  const field = (label: string, input: HTMLElement) => row("field", el("label", "", label), input);
  const qualityField = field("Quality", row("row", quality, el("span", "muted tiny", "CRF · lower is better and larger")));
  const speedField = field("Speed", row("row", speed, el("span", "muted tiny", "faster is larger")));
  // Fit the fields to the preset picked: its range and its own values, or nothing to change.
  const fit = () => {
    const p = presets.get(preset.value);
    const q = p?.quality, sp = p?.speed;
    qualityField.hidden = !q;
    speedField.hidden = !sp;
    fixed.hidden = !!(q || sp);
    fixed.textContent = p ? `${p.id} has no quality or speed to change.` : "";
    quality.value = "";
    if (q) {
      quality.min = String(q.min);
      quality.max = String(q.max);
      quality.placeholder = `${q.default} (preset)`;
      quality.title = `Rate factor, ${q.min} to ${q.max}: lower is better and makes a larger file`;
    }
    if (sp) {
      options(speed, sp.options.map((o) => ({ value: o, label: o === sp.default ? `${o} (preset)` : o })), sp.default);
      speed.title = `Encoder speed (${sp.label}), fastest first. At the same quality, faster makes a larger file.`;
    }
    summarize();
  };
  // What the render asks for beyond its preset: nothing when every field is its default.
  const chosen = (): RenderOptions => {
    const p = presets.get(preset.value);
    const int = (i: HTMLInputElement) => (i.value.trim() === "" ? undefined : Number(i.value));
    return {
      threads: int(threads),
      quality: p?.quality ? int(quality) : undefined,
      speed: p?.speed && speed.value !== p.speed.default ? speed.value : undefined,
    };
  };
  // Folded, the head still says what it changes.
  const note = el("span", "muted tiny render-advanced-note");
  const summarize = () => { note.textContent = describe(chosen()); };
  threads.oninput = quality.oninput = speed.onchange = summarize;
  const box = el("div", `render-advanced${advanced.open ? "" : " closed"}`);
  const disclose = button(icon("chevron-right", 11), () => {
    advanced.open = box.classList.contains("closed");
    box.classList.toggle("closed", !advanced.open);
    disclose.setAttribute("aria-expanded", String(advanced.open));
  }, "Show or hide what this render changes of its preset", "disclose");
  disclose.append("Advanced");
  disclose.setAttribute("aria-expanded", String(advanced.open));
  box.append(
    row("head", disclose, note),
    row("render-advanced-body", field("Threads", threads), qualityField, speedField, fixed),
  );

  // The daemon says where a render would write and what it would replace.
  let target: RenderTarget | null = null;
  let asked = 0;
  const check = async () => {
    const n = ++asked;
    const t = await api.renderTarget(preset.value, sequence.value, output.value.trim() || undefined).catch(() => null);
    if (!t || n !== asked) return;
    target = t;
    output.placeholder = t.path;
    threads.placeholder = `${t.threads} (default)`;
    threads.max = String(t.max_threads);
    warning.hidden = !clashes(t);
    warning.textContent = clashes(t) ? overwriteNote(t) : "";
  };
  let typing = 0;
  sequence.onchange = () => void check();
  preset.onchange = () => { fit(); void check(); };
  output.oninput = () => { clearTimeout(typing); typing = window.setTimeout(check, 250); };
  void api.presets().then((ps) => {
    presets = new Map(ps.map((p) => [p.id, p]));
    // One this machine cannot run (NVENC without a GPU) is listed greyed, saying why.
    options(preset, ps.map((p) => (p.unavailable
      ? { value: p.id, label: `${p.id} (unavailable)`, title: `${p.description}. Needs ${p.needs}: ${p.unavailable}` }
      : { value: p.id, title: p.description })), defaultPreset(ps)?.id);
    for (const o of preset.options) o.disabled = !!presets.get(o.value)?.unavailable;
    fit();
    if (preset.value === lastPreset) {
      quality.value = advanced.quality;
      if (advanced.speed) speed.value = advanced.speed;
      summarize();
    }
    void check();
  });

  const start = button("Render", async () => {
    clearTimeout(typing);
    await check(); // fresh: another render may have been queued since
    if (target && clashes(target) && !(await askForm({ title: "Overwrite?", note: overwriteNote(target), rows: [], ok: "Render anyway" }))) return;
    try {
      const tuning = chosen();
      await api.render(preset.value, sequence.value, output.value.trim() || undefined, tuning);
      lastPreset = preset.value;
      advanced = { ...advanced, threads: threads.value, quality: quality.value, speed: tuning.speed ?? "" };
      close();
      run(Cmd.queue);
    } catch (e) { fail(e); }
  }, "", "primary");
  // ---- published beside the video: captions to upload and chapters to paste, of the sequence
  // picked.
  const exported = el("p", "muted tiny render-export-note");
  const exportWarnings = el("ul", "render-export-warnings");
  const chaptersText = el("textarea", "render-chapters mono");
  chaptersText.readOnly = true;
  chaptersText.hidden = true;
  let exportedFile = "";
  const showExportedFile = button("Show file", () => void desktop()?.reveal(exportedFile), "Open the folder it was written to");
  showExportedFile.hidden = true;
  const said = (note: string, warnings: string[]) => {
    exported.textContent = note;
    exportWarnings.replaceChildren(...warnings.map((w) => el("li", "", w)));
  };
  const exportSrt = button("Export subtitles (.srt)", async () => {
    try {
      chaptersText.hidden = showExportedFile.hidden = true;
      // The daemon writes no empty SRT: it says why there is none instead.
      const r = await api.exportSubtitles(sequence.value, { write: true });
      if (!r.cues) return said("No subtitles to export.", r.warnings);
      exportedFile = r.path ?? "";
      showExportedFile.hidden = !desktop();
      said(`${plural(r.cues, "caption")} written to ${r.path}`, r.warnings);
    } catch (e) { fail(e); }
  }, "Write the subtitles this sequence shows as an SRT file beside the renders, timed in its seconds, to upload as captions");
  const copyChapters = button("Copy chapters", async () => {
    try {
      const r = await api.exportChapters(sequence.value);
      const text = r.text ?? "";
      showExportedFile.hidden = true;
      chaptersText.value = text;
      chaptersText.hidden = !text;
      chaptersText.rows = Math.min(8, Math.max(2, r.chapters.length));
      // The clipboard can be refused (an insecure origin, no focus).
      const copied = !!text && await navigator.clipboard?.writeText(text).then(() => true, () => false);
      if (text) chaptersText.select();
      said(!text ? "" : copied ? `${plural(r.chapters.length, "chapter")} copied, for the video's description` : `${plural(r.chapters.length, "chapter")}: copy them from here`, r.warnings);
    } catch (e) { fail(e); }
  }, "Copy this sequence's chapters (the sequences placed on it) as YouTube description timestamps");
  const publish = row("render-export",
    row("row", el("span", "render-export-label", "For YouTube"), exportSrt, copyChapters, showExportedFile),
    exported, exportWarnings, chaptersText,
  );

  dlg.append(el("h3", "", "Render"), row("render-pane",
    field("Sequence", sequence), field("Preset", preset), field("Output", output), warning, box, publish,
    el("p", "muted tiny", "Renders run one at a time; one asked for while another is encoding waits in the queue."),
    row("modal-actions", button("Close", close), start),
  ));
  sequence.focus();
}

function numberInput(title: string): HTMLInputElement {
  const i = el("input");
  i.type = "number";
  i.step = "1";
  i.min = "1";
  i.title = title;
  return i;
}

/** A render's choices beyond its preset, as the dialog and the queue name them. */
export function describe(o: { threads?: number | null; quality?: number | null; speed?: string | null }): string {
  const parts = [o.quality != null && `CRF ${o.quality}`, o.speed, o.threads != null && plural(o.threads, "thread")];
  return parts.filter(Boolean).join(" · ");
}

const clashes = (t: RenderTarget) => t.exists || t.pending.length > 0;

function overwriteNote(t: RenderTarget): string {
  const name = t.path.split(/[\\/]/).pop();
  const jobs = t.pending.map((id) => `#${id}`).join(", ");
  if (!t.exists) return `${jobs} will also write ${name}. The last to finish wins.`;
  return `${name} already exists${jobs ? `, and ${jobs} will also write it` : ""}. Rendering replaces it.`;
}
