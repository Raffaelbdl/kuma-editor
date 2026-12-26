//! Watching a rendered file: what each frame looks like, reduced to a few numbers, and the
//! sheets of chosen frames a reviewer reads. What the frames *should* show is the
//! document's to say (`kuma-daemon`'s `review.rs`); this module knows only the picture.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The size every frame is reduced to before it is looked at, whatever its shape.
const W: usize = 160;
const H: usize = 90;
/// A frame's signature: the mean luma of each cell of a 16 × 9 grid.
const COLS: usize = 16;
const ROWS: usize = 9;
const CELLS: usize = COLS * ROWS;

/// Luma (0..255) at or under which a pixel is black, encoder noise included.
const BLACK: u8 = 20;
/// Mean difference between two signatures, in luma levels, from which they may be two shots.
const CUT: f64 = 12.0;
/// And how many times the busier frames beside it that difference has to be, on the calmer
/// side: a pan, or a drawing held three frames and then moved, is not a run of cuts.
const CUT_RATIO: f64 = 2.0;
/// How many frames are looked at on each side.
const BESIDE: usize = 12;

/// One frame, as the checks read it.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    signature: [u8; CELLS],
    /// Mean difference of the pixels from the frame before, in luma levels; 0 for the first.
    pub moved: f64,
    /// Nothing but black.
    pub black: bool,
    /// Black at the left, right, top and bottom edges, as fractions of the frame; all zero
    /// for a black frame.
    pub bars: [f64; 4],
}

impl Look {
    fn of(px: &[u8], before: Option<&[u8]>) -> Look {
        let mut sums = [0u32; CELLS];
        for (i, &v) in px.iter().enumerate() {
            sums[(i / W) * ROWS / H * COLS + (i % W) * COLS / W] += u32::from(v);
        }
        let each = (W * H / CELLS) as u32;
        let black = |x: usize, y: usize| px[y * W + x] <= BLACK;
        let column = |x: &usize| (0..H).all(|y| black(*x, y));
        let row = |y: &usize| (0..W).all(|x| black(x, *y));
        let left = (0..W).take_while(column).count();
        let bars = if left == W {
            [0.0; 4]
        } else {
            [left as f64 / W as f64, (0..W).rev().take_while(column).count() as f64 / W as f64, (0..H).take_while(row).count() as f64 / H as f64, (0..H).rev().take_while(row).count() as f64 / H as f64]
        };
        Look {
            signature: sums.map(|s| (s / each) as u8),
            moved: before.map_or(0.0, |b| px.iter().zip(b).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / px.len() as f64),
            black: left == W,
            bars,
        }
    }

    /// How different two frames are laid out, in luma levels.
    pub fn differs(&self, other: &Look) -> f64 {
        self.signature.iter().zip(&other.signature).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / CELLS as f64
    }
}

/// Every frame of `file`, in order. `progress` hears how many are done.
pub fn watch(file: &Path, cancel: &AtomicBool, progress: &dyn Fn(usize)) -> Result<Vec<Look>, String> {
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(file)
        .args(["-an", "-vf", &format!("scale={W}:{H}:flags=area,format=gray"), "-f", "rawvideo", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    let mut stdout = child.stdout.take().expect("piped");
    let (mut px, mut before) = (vec![0u8; W * H], None::<Vec<u8>>);
    let mut looks = Vec::new();
    // A short read is the end of the file: every frame is whole.
    while stdout.read_exact(&mut px).is_ok() {
        if cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        looks.push(Look::of(&px, before.as_deref()));
        match &mut before {
            Some(b) => b.copy_from_slice(&px),
            None => before = Some(px.clone()),
        }
        if looks.len() % 100 == 0 {
            progress(looks.len());
        }
    }
    drop(stdout);
    let done = child.wait_with_output().map_err(|e| e.to_string())?;
    if !done.status.success() || looks.is_empty() {
        return Err(format!("ffmpeg could not read the picture of {}: {}", file.display(), String::from_utf8_lossy(&done.stderr).trim()));
    }
    Ok(looks)
}

/// The frames a new shot starts on, the first frame included: where the layout of the
/// picture jumps by more than it does on one side at least.
pub fn shots(looks: &[Look]) -> Vec<usize> {
    let jump: Vec<f64> = (0..looks.len()).map(|i| if i == 0 { 0.0 } else { looks[i].differs(&looks[i - 1]) }).collect();
    // The second largest, since the largest may be another cut.
    let busy = |near: &[f64]| {
        let mut near = near.to_vec();
        near.sort_by(|a, b| b.total_cmp(a));
        near.get(1).copied().unwrap_or(0.0)
    };
    let beside = |i: usize| busy(&jump[i.saturating_sub(BESIDE).max(1)..i]).min(busy(&jump[i + 1..(i + 1 + BESIDE).min(jump.len())]));
    (0..looks.len()).filter(|&i| i == 0 || (jump[i] >= CUT && jump[i] >= CUT_RATIO * beside(i))).collect()
}

/// How contact sheets are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    /// Pixels across one frame.
    pub width: u32,
}

impl Grid {
    /// Sheets about 1900 px wide and no taller, for frames of this shape.
    pub fn fitting(width: u32, height: u32) -> Grid {
        if height > width {
            Grid { cols: 8, rows: 3, width: 236 }
        } else {
            Grid { cols: 5, rows: 5, width: 380 }
        }
    }

    pub fn holds(&self) -> usize {
        self.cols * self.rows
    }
}

/// The frames of `file` numbered in `picks` (ascending), tiled into `dir/sheet-01.jpg` and
/// on, each captioned with its time: its place in the file plus `offset` seconds.
pub fn sheets(file: &Path, fps: f64, picks: &[usize], offset: f64, grid: Grid, dir: &Path, cancel: &AtomicBool) -> Result<Vec<PathBuf>, String> {
    let parts: Vec<&[usize]> = picks.chunks(grid.holds()).collect();
    let out: Vec<PathBuf> = (0..parts.len()).map(|i| dir.join(format!("sheet-{:02}.jpg", i + 1))).collect();
    let next = AtomicUsize::new(0);
    // Each sheet is an ffmpeg that seeks to its own stretch, so a few side by side.
    std::thread::scope(|s| {
        let workers: Vec<_> = (0..4.min(parts.len()))
            .map(|_| {
                s.spawn(|| -> Result<(), String> {
                    loop {
                        let i = next.fetch_add(1, Ordering::SeqCst);
                        let Some(part) = parts.get(i) else { return Ok(()) };
                        if cancel.load(Ordering::SeqCst) {
                            return Err("cancelled".into());
                        }
                        sheet(file, fps, part, offset, grid, &out[i])?;
                    }
                })
            })
            .collect();
        workers.into_iter().try_for_each(|w| w.join().expect("a sheet's thread"))
    })?;
    Ok(out)
}

fn sheet(file: &Path, fps: f64, picks: &[usize], offset: f64, grid: Grid, out: &Path) -> Result<(), String> {
    let first = picks[0];
    // A quarter frame early, so the seek lands on the frame and not after it.
    let seek = ((first as f64 - 0.25) / fps).max(0.0);
    let chosen: Vec<String> = picks.iter().map(|p| format!("eq(n,{})", p - first)).collect();
    // After the seek `t` starts near 0; the caption is `m:ss.t` of the whole.
    let t = format!("(round(t*{fps})/{fps}+{:.6})", first as f64 / fps + offset);
    let caption = format!("%{{eif\\:floor({t}/60)\\:d}}\\:%{{eif\\:floor(mod({t},60))\\:d\\:2}}.%{{eif\\:floor(mod({t}*10+0.001,10))\\:d}}");
    let run = |captions: bool| {
        let mut chain = vec![format!("select='{}'", chosen.join("+")), format!("scale={}:-2", grid.width)];
        if captions {
            chain.push(format!("drawtext=text='{caption}':x=5:y=5:fontsize={}:fontcolor=white:box=1:boxcolor=black@0.65:boxborderw=4", (grid.width / 18).max(12)));
        }
        chain.push(format!("tile={}x{}:padding=4:margin=2:color=0x202020", grid.cols, picks.len().div_ceil(grid.cols)));
        let args = ["-nostdin", "-ss", &format!("{seek:.6}"), "-i", &file.to_string_lossy(), "-an", "-vf", &chain.join(","), "-fps_mode", "passthrough", "-frames:v", "1", "-update", "1", "-q:v", "4", &out.to_string_lossy()].map(String::from);
        crate::media::ffmpeg(&args)
    };
    // Captions need a font ffmpeg can find; a sheet without them is still a sheet.
    run(true).or_else(|_| run(false))
}

/// Where a baked overlay draws, `[left, top, right, bottom]` as fractions of the frame, on
/// one of its frames; `None` where it draws nothing.
pub fn drawn(frame: &Path) -> Result<Option<[f64; 4]>, String> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(frame)
        .args(["-frames:v", "1", "-vf", &format!("format=rgba,alphaextract,scale={W}:{H}:flags=area,format=gray"), "-f", "rawvideo", "-"])
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if out.stdout.len() < W * H {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    // A faint shadow or glow is not the thing drawn.
    let solid = |i: &usize| out.stdout[*i] > 60;
    let at: Vec<usize> = (0..W * H).filter(solid).collect();
    let (x, y) = (|i: &usize| i % W, |i: &usize| i / W);
    let Some(top) = at.first().map(y) else { return Ok(None) };
    let (left, right) = (at.iter().map(x).min().unwrap_or(0), at.iter().map(x).max().unwrap_or(0));
    let bottom = at.last().map_or(top, y);
    Ok(Some([left as f64 / W as f64, top as f64 / H as f64, (right + 1) as f64 / W as f64, (bottom + 1) as f64 / H as f64]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(v: u8) -> Vec<u8> {
        vec![v; W * H]
    }

    /// Frames of flat pictures, one luma each.
    fn film(lumas: &[u8]) -> Vec<Look> {
        lumas.iter().enumerate().map(|(i, &v)| Look::of(&flat(v), (i > 0).then(|| flat(lumas[i - 1])).as_deref())).collect()
    }

    #[test]
    fn a_jump_is_a_shot_and_a_drift_is_not() {
        assert_eq!(shots(&film(&[40, 40, 40, 40, 40, 200, 200, 200, 200, 200])), [0, 5]);
        // The same distance, in even steps, and as drawings held for three frames each.
        let steps = |held: usize| (0..12).flat_map(|i| vec![20 + 18 * i as u8; held]).collect::<Vec<u8>>();
        assert!(shots(&film(&steps(1)))[1..].iter().all(|i| !(3..9).contains(i)));
        assert!(shots(&film(&steps(3)))[1..].iter().all(|i| !(9..27).contains(i)));
        // One stray frame is two cuts.
        assert_eq!(shots(&film(&[40, 40, 40, 40, 40, 200, 40, 40, 40, 40])), [0, 5, 6]);
    }

    #[test]
    fn bars_are_black_edges_of_a_picture_that_is_not_black() {
        let mut px = flat(120);
        for y in 0..H {
            for x in 0..16 {
                px[y * W + x] = 16;
            }
        }
        let look = Look::of(&px, None);
        assert_eq!((look.bars, look.black), ([0.1, 0.0, 0.0, 0.0], false));
        let night = Look::of(&flat(16), None);
        assert_eq!((night.bars, night.black), ([0.0; 4], true));
    }

    #[test]
    fn a_grid_follows_the_frame() {
        assert_eq!(Grid::fitting(1920, 1080).holds(), 25);
        assert!(Grid::fitting(1080, 1920).cols > Grid::fitting(1080, 1920).rows);
    }
}
