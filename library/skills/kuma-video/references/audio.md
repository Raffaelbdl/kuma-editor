# Audio

## Measure, then render

1. `measure_media` each source. Gain to a target: `10 ** ((target − L) / 20)`.
2. `measure_audio` the mix; `solo` and `mute` hear one part. Never mute tracks by an edit to measure.
3. Targets: -14 to -16 LUFS, true peak ≤ -1.5 dBTP, parts within ±1 LU.
4. On the master's `effects`, a `volume` from the measured figure, then a `limiter`. A ceiling of -2.5
   gave -1.7 dBTP; -2.0 gave -1.3. Measure again.
5. Measure the rendered file: `ffmpeg -i out.mp4 -vn -af ebur128=peak=true -f null -`. Do not use
   `loudnorm`: it rides the level and undoes the balance.

## A mic recorded apart

1. Place each camera take whole, then `sync_audio` all pairs. Read `confidence` and `error_ms`.
2. On the mic's entry: `high_pass` 80 Hz, `eq`, `compressor`, `volume`, `limiter` -2 dB (the
   `voice-finish` preset is the first and last).
3. `normalize_audio {bin, target}`. If the chain "holds it there", lower the target or raise the ceiling.
4. Transcribe the mic, not the camera.

## Music

- Voice first, then the bed about **15 LU under it**, 18 for a busy track.
- Duck with `volume` keys: down over 0.3–0.5 s before speech, up over 0.8 s after, `ease: "hold"`
  between. Under someone on camera, 5 dB deeper; under a warning, 16. Lift +8 dB where nobody speaks.
- A track that drifts: `auto_level`, or keys from `measure_media`'s curve (`step: 10`) to keep its build.
- Cues sit on the master and overlap by 0.6–1.6 s, fading in over 0.6–1.2 s and out over 1.6 s. Skip a
  sparse intro with `in`.
- Let a clip with its own music play alone.
- Long talking stretches want a soft pulse, about 90 bpm.

## Effects

- Align the **onset** with the picture: `measure_media` with `silence_db` -50 finds it.
- Keep effects under about -5 dBTP. Trim the few in `hottest`, not the music.
- Repeats closer than 0.45 s stack: sound one in two or three.
- A 20 ms `audio_fade` at both ends of a voice clip stops clicks.
