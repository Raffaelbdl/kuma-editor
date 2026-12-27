# kuma-preview

Plays the compiled timeline through `libmlt++`. The daemon starts it and talks over a pipe.

```
→ load-video <path.mlt> | load-audio <path.mlt>    swap a graph, keeping position and playback
→ seek <frame> | play | pause | quit
← ok <what> | err <message> | refused <why>
← ok play | ok waiting <why>
← frame <frame> <bytes>\n<JPEG>
```

Sound is the clock: a slow picture drops frames and never slows it. Graphs open on a loader
thread, so a seek or a play right after a load is answered on the graph already held.
`crates/kuma-daemon/tests/engine.rs` drives the protocol.
