// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! Vertical stitching by matching overlapping scanlines.
use crate::image::{Img, RectI};

pub const SAME_THRESHOLD: f64 = 0.999;
pub const MAX_HEIGHT: usize = 24_000;
const MAX_PIXELS: usize = 48_000_000;

pub struct StitchReport {
    pub frames_used: usize,
    pub frames_skipped: usize,
}

fn row_delta(a: &Img, ay: usize, b: &Img, by: usize, columns: &[usize]) -> f32 {
    let total: u32 = columns
        .iter()
        .map(|&x| {
            let ia = (ay * a.w + x) * 4;
            let ib = (by * b.w + x) * 4;
            (0..3)
                .map(|c| a.px[ia + c].abs_diff(b.px[ib + c]) as u32)
                .sum::<u32>()
        })
        .sum();
    total as f32 / (columns.len() * 3).max(1) as f32
}

fn columns(w: usize) -> Vec<usize> {
    let margin = w / 14;
    (margin..w.saturating_sub(margin))
        .step_by((w / 23).max(1))
        .collect()
}

pub fn similarity(a: &Img, b: &Img) -> f64 {
    if a.w != b.w || a.h != b.h || a.w == 0 || a.h == 0 {
        return 0.0;
    }
    let xs = columns(a.w);
    let stride = (a.h / 95).max(1);
    let sum: f64 = (0..a.h)
        .step_by(stride)
        .map(|y| f64::from(row_delta(a, y, b, y, &xs)))
        .sum();
    1.0 - sum / (255.0 * a.h.div_ceil(stride) as f64)
}

fn scan_overlap(a: &Img, b: &Img) -> Option<usize> {
    let xs = columns(a.w);
    let h = a.h;
    let stationary = |y| row_delta(a, y, b, y, &xs) < 1.5;
    // Do not let a sticky toolbar or footer determine the offset. Ignore
    // unchanged border rows, bounded to keep enough content for validation.
    let start = (0..h / 4).take_while(|&y| stationary(y)).count();
    let tail = (h - h / 4..h).rev().take_while(|&y| stationary(y)).count();
    let end = h - tail;
    let available = end.saturating_sub(start);
    let minimum = (available / 4).max(10);
    if available <= minimum {
        return None;
    }
    let mut scores: Vec<(f32, usize)> = (0..=available.saturating_sub(minimum))
        .map(|shift| {
            let overlap = available - shift;
            let stride = (overlap / 55).max(1);
            let mean: f32 = (start..end - shift)
                .step_by(stride)
                .map(|y| row_delta(a, y + shift, b, y, &xs))
                .sum();
            (mean / overlap.div_ceil(stride) as f32, shift)
        })
        .collect();
    scores.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let &(score, shift) = scores.first()?;
    if score > 4.5 {
        return None;
    }
    if shift != 0
        && scores
            .iter()
            .skip(1)
            .any(|&(other, s)| s.abs_diff(shift) > 3 && other <= score + 0.2)
    {
        return None;
    }
    Some(shift)
}

pub fn stitch(
    frames: &[Img],
    progress: &dyn Fn(usize, usize),
) -> Result<(Img, StitchReport), String> {
    let first = frames.first().ok_or("Keine Bilder aufgenommen.")?;
    let (w, h) = (first.w, first.h);
    if w == 0
        || h == 0
        || w.saturating_mul(h) > MAX_PIXELS
        || h > MAX_HEIGHT
        || frames.iter().any(|f| (f.w, f.h) != (w, h))
    {
        return Err("Die Bilder sind zu gross oder unterschiedlich gross.".into());
    }
    let mut accepted = vec![(0usize, first)];
    let mut height = h;
    for (index, curr) in frames.iter().enumerate().skip(1) {
        progress(index + 1, frames.len());
        let prev = accepted.last().unwrap().1;
        if similarity(prev, curr) >= SAME_THRESHOLD {
            continue;
        }
        let Some(shift) = scan_overlap(prev, curr) else {
            return Err(
                "Keine eindeutige Überlappung. Wähle den scrollenden Inhalt und scrolle langsamer."
                    .into(),
            );
        };
        if shift == 0 {
            continue;
        }
        if height + shift > MAX_HEIGHT || w.saturating_mul(height + shift) > MAX_PIXELS {
            return Err("Die Scrollaufnahme ist zu lang. Teile sie in mehrere Abschnitte.".into());
        }
        height += shift;
        accepted.push((height - h, curr));
    }
    let mut result = Img::new(w, height);
    result.blit(first, RectI::new(0, 0, w as i32, h as i32), 0, 0);
    // Keep the first header and the final footer, never inserting either
    // fixed bar between successive viewports.
    for (i, &(row, frame)) in accepted.iter().enumerate().skip(1) {
        let (prior_row, prior) = accepted[i - 1];
        let offset = row - prior_row;
        let xs = columns(w);
        let header = (0..h / 4)
            .take_while(|&y| row_delta(prior, y, frame, y, &xs) < 1.5)
            .count();
        let y = ((h + offset) / 2).max(header).min(h);
        let src_y = y - offset;
        result.blit(
            frame,
            RectI::new(0, src_y as i32, w as i32, (h - src_y) as i32),
            0,
            (prior_row + y) as i32,
        );
    }
    let used = accepted.len();
    Ok((
        result,
        StitchReport {
            frames_used: used,
            frames_skipped: frames.len() - used,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn content(x: usize, y: usize) -> u8 {
        let hash = (y as u32).wrapping_mul(0x9e37_79b1) ^ (x as u32).wrapping_mul(0x85eb_ca6b);
        (hash ^ hash.rotate_right(11) ^ hash.rotate_left(7)) as u8
    }
    fn viewport(offset: usize) -> Img {
        let mut image = Img::new(150, 130);
        for y in 0..image.h {
            for x in 0..image.w {
                let g = if y < 11 {
                    12
                } else if y >= 121 {
                    240
                } else {
                    content(x, y + offset)
                };
                let i = (y * image.w + x) * 4;
                image.px[i..i + 4].copy_from_slice(&[g, g, g, 255]);
            }
        }
        image
    }
    #[test]
    fn scroll_offsets_preserve_bars_only_at_ends() {
        let (image, report) = stitch(
            &[viewport(0), viewport(31), viewport(31), viewport(61)],
            &|_, _| {},
        )
        .unwrap();
        assert_eq!(
            (image.w, image.h, report.frames_used, report.frames_skipped),
            (150, 191, 3, 1)
        );
        for y in 11..182 {
            assert_eq!(image.px[(y * image.w + 45) * 4], content(45, y), "row {y}");
        }
        assert_eq!(image.px[(190 * image.w + 45) * 4], 240);
    }
    #[test]
    fn no_overlap_is_an_error() {
        assert!(stitch(&[viewport(0), viewport(137)], &|_, _| {}).is_err());
    }
}
