# Reviewing a cut before anyone sees it

Do it after the first assembly, after a large round of changes, and before calling a cut ready.

1. `render` with `preset="draft"`, `output="renders/review.mp4"`, and a `range` for one part.
2. Lay it out, in `renders/` (`tile=4x5` for landscape):
   ```
   T="drawtext=text='%{pts\:hms}':fontsize=h/24:fontcolor=white:box=1:boxcolor=black"
   ffmpeg -i review.mp4 -vf "$T,fps=1/2:round=up,scale=360:-2,tile=6x3" every-%02d.jpg
   ffmpeg -i review.mp4 -vf "select='gt(scene,0.2)',$T,scale=360:-2,tile=6x3" -fps_mode vfr cuts-%02d.jpg
   ```
   `export_subtitles` with `write` gives the words.
3. Give the sheets, the words and the brief to a fresh subagent. You see what you meant, not what is there.
4. Check each point with `sample_frames` at full width before changing anything.
5. Fix, and review again what moved. Two rounds is usually enough.
6. Tell the person what you kept, and what needs their ears.

What a person corrected once goes in a notes file, in their words: the house rules of the next brief.

## The brief

Fill in the brackets. Leave out why you made a choice.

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
