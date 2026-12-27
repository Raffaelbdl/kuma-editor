// Driving an overlay document from the editor.

type Timeline = { pause?: () => void; time?: (t: number) => void; seek?: (t: number) => void };

/** Seek `iframe`'s overlay document to `t` seconds. */
export function seekOverlay(iframe: HTMLIFrameElement, t: number): void {
  const win = iframe.contentWindow as (Window & { __player?: { renderSeek?: (t: number) => void }; __timelines?: Record<string, Timeline> }) | null;
  if (!win) return;
  try {
    if (win.__player?.renderSeek) { win.__player.renderSeek(t); return; }
    for (const tl of Object.values(win.__timelines ?? {})) { tl.pause?.(); if (tl.time) tl.time(t); else tl.seek?.(t); }
    for (const a of win.document.getAnimations()) { a.pause(); a.currentTime = t * 1000; }
  } catch { /* cross-origin or not ready */ }
}
