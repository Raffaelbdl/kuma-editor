# Reviewing a cut before anyone sees it

You edit a video clip by clip; the person watches it run. Most of what they send back is
visible in the frames: a clip that shows the wrong moment, a label nobody can read, a sound
that lands late. Find those first.

## When

After the first full assembly, after each large round of changes, and before saying a cut is
ready. While building, review a part: `range`, or its `sequence`. The opening (`range=[0,
30]`) deserves one of its own, more than once.

## The pass

1. **Render it**: `render` with `preset="draft"` and `output="renders/review.mp4"`, and a
   `range` for one part. Times in the file then count from the start of the range.
2. **Lay it out as frames**, since an agent reads pictures and not video. In `renders/`:
   ```
   T="drawtext=text='%{pts\:hms}':fontsize=h/24:fontcolor=white:box=1:boxcolor=black"
   ffmpeg -i review.mp4 -vf "$T,fps=1/2:round=up,scale=360:-2,tile=6x3" every-%02d.jpg
   ffmpeg -i review.mp4 -vf "select='gt(scene,0.2)',$T,scale=360:-2,tile=6x3" -fps_mode vfr cuts-%02d.jpg
   ```
   The first is a frame every two seconds, which can miss a short shot. The second is the first frame of each new shot,
   where a few stray frames of a source's next shot show up. Use `tile=4x5` for a landscape
   video. `export_subtitles` with `write` gives the words, in the sequence's seconds, if it
   has captions.
3. **Someone else judges it.** You know what each shot was for, so you see that rather than
   what is there. Hand the sheets and the words to a fresh subagent with the brief below, for
   a video of more than a minute or two. With no subagents, do it yourself, sheet by sheet,
   before looking at the project again.
4. **Check each point against the frames** (`sample_frames` at its time, full width) before
   changing anything. Drop what is wrong or was meant.
5. **Fix**, then review again: the whole cut once if much moved, else the ranges you
   touched. Two rounds is usually enough; stop when a round finds nothing that matters.
6. **Tell the person what is left**: what the review raised and you kept, and what neither
   of you could judge. Nobody here can hear: music, the tone of a take, comic timing are
   theirs.

## The brief

Fill in the brackets. Leave out why you made any choice, and how good you think it is.

> You are seeing this video for the first time. It is [who it is for, what it promises, how
> long it should be, the day it goes out]. I want your cold judgement, not approval.
>
> The frames are in `[the sheets]`, each with its time, and the words in `[the .srt]`. Open
> every sheet and read it against the words: what is said, what is shown, what is written.
> Read only those files[, and the notes in `[house rules]`]; change nothing.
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
> A sheet shows moments, not motion, and you cannot hear: say so where it matters rather
> than guess.
>
> Answer with a list, most important first. For each: the time, what is wrong as a viewer
> would put it, what to do instead, and whether you saw it in a frame or infer it from the
> words. Then the three changes that would do most for the video. Leave out praise.

## Past corrections are checks

What a person had to correct once is what they will look for next time. Keep their
corrections as rules in a notes file beside the project (or in the skill or playbook their
other videos share), in their words, and name that file as the house rules in the brief.
Add to it after each round of their markers.
