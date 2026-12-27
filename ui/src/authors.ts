// Who did what, as the editor says it.

import type { MarkerInfo } from "./types";

/** The name the editor gives each author: the agent is kuma's, the person is you. */
export const who = (author: string): string => (author === "agent" ? "kuma" : author === "user" ? "you" : "other");

/** `14:02`: the clock time of a step, for the history. */
export const clock = (ms: number): string => new Date(ms).toTimeString().slice(0, 5);

/** The markers on `sequence`, in order. */
export const markersOn = (list: MarkerInfo[], sequence: string): MarkerInfo[] => list.filter((m) => m.sequence === sequence);
