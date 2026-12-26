# Reviewing a cut before anyone sees it

You edit a video clip by clip; the person watches it run. Most of what they send back is
visible in the frames: a clip that shows the wrong moment, a label nobody can read, a sound
that lands late. Find those first.

## When

After the first full assembly, after each large round of changes, and before saying a cut is
ready. While building, review a part: `range`, or its `sequence`. The opening (`range=[0,
30]`) deserves one of its own, more than once.

## The pass

1. **`review_cut`** (or `kuma -p <project> review`; run it in the background from the shell
   for a long video). It bakes, renders the cut at half size, watches every frame and
   writes to `.kuma/reviews/<stamp>/`:
   - `report.md`: likely problems, things worth a look, then every shot with its source, the
     text on it and the words said over it;
   - `sheet-01.jpg`…: frames from both ends and the middle of every shot, captioned with
     their time;
   - `findings.json`: every finding, where the report counts the rest of a long list.

   A render of the cut as it is now (`video`) saves rendering it again.
2. **Someone else judges it.** You know what each shot was for, so you see that rather than
   what is there. Hand the folder to a fresh subagent with the brief below, for a video of
   more than a minute or two. With no subagents, do it yourself, sheet by sheet, before
   looking at the project again.
3. **Check each point against the frames** (`sample_frames` at its time, full width) before
   changing anything. Drop what is wrong or was meant.
4. **Fix**, then review again: the whole cut once if much moved, else the ranges you
   touched. Two rounds is usually enough; stop when a round finds nothing that matters.
5. **Tell the person what is left**: what the review raised and you kept, and what neither
   of you could judge. Nobody here can hear: music, the tone of a take, comic timing are
   theirs.

## The brief

Fill in the brackets. Leave out why you made any choice, and how good you think it is.

> You are seeing this video for the first time. It is [who it is for, what it promises, how
> long it should be, the day it goes out]. I want your cold judgement, not approval.
>
> Everything is in `[review folder]`. Read `report.md` whole, then open every sheet and read
> it against the table: what is said, what is shown, what is written. Read only that folder[,
> and the notes in `[house rules]`]; change nothing.
>
> Go through these for every shot:
> - **Is this the right picture for these words?** The thing named, at the moment it is
>   named; its best moment, not the one before or after; recognisable in half a second.
> - **Is it framed on its subject?** In a comparison, is the shared thing in the middle of
>   both halves, from the same angle?
> - **Does each text earn its place?** It says something the voice does not, or lands one
>   word hard as it is said. One at a time, readable, inside its shot, over no face.
> - **What deserves to be big?** A number, a name or a punchline the voice lands while the
>   screen does nothing with it.
> - **Has it been seen already?** The same extract, or the same source again and again.
> - **Where would you leave?** The first 30 seconds above all: is the promise clear, is
>   anything said before the viewer knows why they should care, does anything stall?
> - **Is anything missing?** A stretch with no picture of its own, a claim with no source, a
>   joke told flat, a cut between two parts with nothing to mark it.
> - **Can it be published?** Names and faces that should be hidden, dates that will have
>   passed the day it goes out.
>
> The findings in the report are measurements: each is a moment to look at. Say which are
> real. A sheet shows moments, not motion, and you cannot hear: say so where it matters
> rather than guess.
>
> Answer with a list, most important first. For each: the time, what is wrong as a viewer
> would put it, what to do instead, and whether you saw it in a frame or infer it from the
> table. Then the three changes that would do most for the video. Leave out praise.

## Past corrections are checks

What a person had to correct once is what they will look for next time. Keep their
corrections as rules in a notes file beside the project (or in the skill or playbook their
other videos share), in their words, and name that file as the house rules in the brief.
Add to it after each round of their markers.

## What it measures

| Finding | Means | Often fine when |
|---|---|---|
| `stray_frames` | a few frames of the source's next shot at a clip's edge | the picture jumps by itself: a shake, a flash; from six frames up, a fast cut |
| `cut_word` | the edge of a voice clip falls inside a word that sounds | a deliberate interruption |
| `repeated_shot` | the same stretch of a file shown twice | a callback |
| `text_over_text` | two texts drawn over each other | one frames the other |
| `two_voices` | two recordings speaking at once | a crowd, an echo |
| `overlay_past_cut`, `overlay_before_cut` | a graphic slightly out of its shot | it carries the cut |
| `short_text` | gone before much more than half of it can be read | it is said aloud too |
| `late_sound` | an effect's attack comes well after its clip starts | the clip was placed for it |
| `cut_sound` | a sound stopped while it rings, with no fade | a hard stop |
| `black_edges` | a picture that does not fill the frame | a night shot, a phone video |
| `still`, `silence`, `black` | nothing moves, sounds or shows | a beat |
| `silent_overlays` | which graphics have no sound, when others do | |

Words come from transcripts (`transcribe` the voice first; its entry need not be placed),
else from the captions on the timeline. Without either, cuts inside words are not found.
