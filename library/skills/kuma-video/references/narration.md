# Narrated videos

The voice is the clock and the loudness reference.

## Shape

- Master → a sequence per chapter → a sequence per paragraph, holding its slice of the voice and its
  shots. What spans scenes sits on the chapter; music on the master.
- Write a scene's times in seconds of its recording, and floor its length to whole frames.

## Timing

- `transcribe` with `language`, and a larger `model` outside English.
- Put boundaries in real pauses: gaps between cues, checked with `measure_media`'s silences. End a scene
  mid-pause; start the next just before its first word.

## On camera

- Of several takes, keep the last complete one unless told otherwise.
- Cut from 0.25 s before the first word to 0.2 s after the last.
- To remove a pause, keep 0.12 s each side and punch the second clip in a few percent.
- Push in slowly: 1.00 → 1.035 wide, 1.10 → 1.13 tight. One change of framing a take at most.

## Levels

- One gain per take, from its own loudness. Then measure the voice alone, a section per scene, and trim
  each within ±3.5 dB. Then the music: `audio.md`.

## A generated voice

- A beat is a sentence or two and one file; a scene is its beats, gaps and a tail. Pictures attach to a
  beat's start.
- Normalise every beat. About 150–165 words a minute.
- Keep a respelling table used only at synthesis, and key the audio cache on text, voice, speed and that
  table.
- Nobody here can hear it: hand over the words you respelled or doubt.
