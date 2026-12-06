// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! Data model and self-contained raster drawing for a screenshot annotation.
use crate::image::{Img, RectI};
use eframe::egui::{pos2, Color32, Pos2, Rect, Vec2};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Arrow,
    Line,
    Pen,
    Rect,
    Ellipse,
    Text,
    Callout,
    Step,
    Highlight,
    Blur,
    Magnify,
    Crop,
}
impl Tool {
    pub const ALL: [Self; 13] = [
        Self::Select,
        Self::Arrow,
        Self::Line,
        Self::Pen,
        Self::Rect,
        Self::Ellipse,
        Self::Text,
        Self::Callout,
        Self::Step,
        Self::Highlight,
        Self::Blur,
        Self::Magnify,
        Self::Crop,
    ];
    pub fn name(self) -> &'static str {
        [
            "Auswahl",
            "Pfeil",
            "Linie",
            "Stift",
            "Rechteck",
            "Ellipse",
            "Text",
            "Sprechblase",
            "Nummer",
            "Markieren",
            "Unschärfe",
            "Lupe",
            "Zuschneiden",
        ][self as usize]
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::Select => "Markierung anklicken oder verschieben",
            Self::Text => "Ins Bild klicken, dann rechts den Text eingeben",
            Self::Step => "Ins Bild klicken, um zu nummerieren",
            Self::Crop => "Bereich ziehen; Rückgängig stellt das Original wieder her",
            _ => self.name(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Style {
    pub color: Color32,
    pub width: f32,
    pub fill: Color32,
    pub fill_on: bool,
    pub text_size: f32,
}
impl Style {
    pub fn default_for(tool: Tool) -> Self {
        let color = if tool == Tool::Highlight {
            Color32::from_rgb(255, 189, 52)
        } else {
            Color32::from_rgb(224, 52, 87)
        };
        Self {
            color,
            width: 3.5,
            fill: Color32::from_rgb(250, 251, 255),
            fill_on: tool == Tool::Callout,
            text_size: 19.0,
        }
    }
}

#[derive(Clone)]
pub enum Kind {
    Line { a: Pos2, b: Pos2, arrow: bool },
    Pen(Vec<Pos2>),
    Rect { r: Rect },
    Ellipse(Rect),
    Text { at: Pos2, text: String },
    Callout { r: Rect, tail: Pos2, text: String },
    Step { at: Pos2, n: usize },
    Highlight(Rect),
    Blur(Rect),
    Magnify(Rect),
}

fn bounds_of(points: &[Pos2]) -> Rect {
    points
        .iter()
        .fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(*p, *p)))
}

#[derive(Clone)]
pub struct Obj {
    pub id: u64,
    pub tool: Tool,
    pub kind: Kind,
    pub style: Style,
}
impl Obj {
    pub fn bounds(&self) -> Rect {
        match &self.kind {
            Kind::Line { a, b, .. } => Rect::from_two_pos(*a, *b),
            Kind::Pen(p) => bounds_of(p),
            Kind::Rect { r }
            | Kind::Ellipse(r)
            | Kind::Highlight(r)
            | Kind::Blur(r)
            | Kind::Magnify(r) => *r,
            Kind::Callout { r, tail, .. } => r.union(Rect::from_min_max(*tail, *tail)),
            Kind::Text { at, text } => Rect::from_min_size(
                *at,
                Vec2::new(
                    (text.lines().map(|s| s.chars().count()).max().unwrap_or(1) as f32
                        * self.style.text_size
                        * 0.65)
                        .max(10.0),
                    text.lines().count().max(1) as f32 * self.style.text_size * 1.25,
                ),
            ),
            Kind::Step { at, .. } => {
                Rect::from_center_size(*at, Vec2::splat(self.style.text_size * 1.9))
            }
        }
    }
    pub fn translate(&mut self, by: Vec2) {
        match &mut self.kind {
            Kind::Line { a, b, .. } => {
                *a += by;
                *b += by;
            }
            Kind::Pen(p) => p.iter_mut().for_each(|p| *p += by),
            Kind::Rect { r }
            | Kind::Ellipse(r)
            | Kind::Highlight(r)
            | Kind::Blur(r)
            | Kind::Magnify(r) => *r = r.translate(by),
            Kind::Callout { r, tail, .. } => {
                *r = r.translate(by);
                *tail += by;
            }
            Kind::Text { at, .. } | Kind::Step { at, .. } => *at += by,
        }
    }
    pub fn text_mut(&mut self) -> Option<&mut String> {
        match &mut self.kind {
            Kind::Text { text, .. } | Kind::Callout { text, .. } => Some(text),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct Doc {
    pub base: Arc<Img>,
    pub objs: Vec<Obj>,
    next_id: u64,
}
impl Doc {
    pub fn new(base: Arc<Img>) -> Self {
        Self {
            base,
            objs: Vec::new(),
            next_id: 1,
        }
    }
    pub fn add(&mut self, tool: Tool, kind: Kind, style: Style) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.objs.push(Obj {
            id,
            tool,
            kind,
            style,
        });
        id
    }
    pub fn get_mut(&mut self, id: u64) -> Option<&mut Obj> {
        self.objs.iter_mut().find(|o| o.id == id)
    }
    pub fn get(&self, id: u64) -> Option<&Obj> {
        self.objs.iter().find(|o| o.id == id)
    }
    pub fn flatten(&self) -> Img {
        let mut result = (*self.base).clone();
        for o in &self.objs {
            draw(&mut result, o);
        }
        result
    }
    pub fn crop(&mut self, r: Rect) {
        let b = RectI::new(
            r.min.x.floor() as i32,
            r.min.y.floor() as i32,
            r.width().ceil() as i32,
            r.height().ceil() as i32,
        );
        if let Some(b) = b.intersect(&RectI::new(0, 0, self.base.w as i32, self.base.h as i32)) {
            self.base = Arc::new(self.flatten().crop(b));
            self.objs.clear();
        }
    }
    pub fn rotate(&mut self, clockwise: bool) {
        self.base = Arc::new(self.flatten().rotate90(clockwise));
        self.objs.clear();
    }
}

fn mix(img: &mut Img, x: i32, y: i32, c: Color32, alpha: f32) {
    if x < 0 || y < 0 || x as usize >= img.w || y as usize >= img.h {
        return;
    }
    let i = (y as usize * img.w + x as usize) * 4;
    let src = c.to_srgba_unmultiplied();
    let sa = (alpha * f32::from(src[3]) / 255.0).clamp(0.0, 1.0);
    let da = f32::from(img.px[i + 3]) / 255.0;
    let out = sa + da * (1.0 - sa);
    if out > 0.0 {
        for n in 0..3 {
            img.px[i + n] = ((f32::from(src[n]) * sa + f32::from(img.px[i + n]) * da * (1.0 - sa))
                / out)
                .round() as u8;
        }
        img.px[i + 3] = (out * 255.0).round() as u8;
    }
}

fn pixels(img: &mut Img, r: Rect, mut f: impl FnMut(&mut Img, i32, i32, Pos2)) {
    if !r.is_finite() {
        return;
    }
    let [a, b, c, d] = [
        r.min.x.floor().max(0.0) as i32,
        r.min.y.floor().max(0.0) as i32,
        r.max.x.ceil().min(img.w as f32) as i32,
        r.max.y.ceil().min(img.h as f32) as i32,
    ];
    for y in b..d {
        for x in a..c {
            f(img, x, y, pos2(x as f32 + 0.5, y as f32 + 0.5));
        }
    }
}

fn ink(img: &mut Img, pts: &[Pos2], color: Color32, width: f32) {
    for points in pts.windows(2) {
        let (a, b) = (points[0], points[1]);
        let v = b - a;
        let rad = width * 0.5;
        pixels(
            img,
            Rect::from_two_pos(a, b).expand(rad + 1.0),
            |img, x, y, p| {
                let t = ((p - a).dot(v) / v.length_sq().max(0.0001)).clamp(0.0, 1.0);
                let coverage = (rad + 0.5 - p.distance(a + v * t)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    mix(img, x, y, color, coverage);
                }
            },
        );
    }
}

fn print(img: &mut Img, at: Pos2, text: &str, c: Color32, size: f32) {
    use ab_glyph::{point, Font, FontArc, ScaleFont};
    use std::sync::OnceLock;
    static FONT: OnceLock<Option<FontArc>> = OnceLock::new();
    let Some(font) = FONT
        .get_or_init(|| {
            let fonts = std::path::PathBuf::from(std::env::var_os("WINDIR")?).join("Fonts");
            ["segoeui.ttf", "arial.ttf"]
                .iter()
                .find_map(|file| FontArc::try_from_vec(std::fs::read(fonts.join(file)).ok()?).ok())
        })
        .as_ref()
    else {
        return;
    };
    let sf = font.as_scaled(size);
    for (j, line) in text.lines().enumerate() {
        let y = at.y + sf.ascent() + j as f32 * size * 1.28;
        let mut pen = at.x;
        let mut previous = None;
        for ch in line.chars() {
            let id = sf.glyph_id(ch);
            if let Some(old) = previous {
                pen += sf.kern(old, id);
            }
            let glyph = id.with_scale_and_position(size, point(pen, y));
            if let Some(outline) = font.outline_glyph(glyph) {
                let r = outline.px_bounds();
                outline.draw(|x, y, a| {
                    mix(
                        img,
                        r.min.x as i32 + x as i32,
                        r.min.y as i32 + y as i32,
                        c,
                        a,
                    )
                });
            }
            pen += sf.h_advance(id);
            previous = Some(id);
        }
    }
}

fn box_shape(img: &mut Img, r: Rect, s: Style, ellipse: bool) {
    let half = r.size() * 0.5;
    pixels(img, r.expand(s.width * 0.5 + 1.0), |im, x, y, p| {
        let q = (p - r.center()).abs();
        let dist = if ellipse {
            ((q / half.max(Vec2::splat(1.0))).length() - 1.0) * half.x.min(half.y)
        } else {
            (q.x - half.x).max(q.y - half.y)
        };
        let outline = (s.width * 0.5 + 0.5 - dist.abs()).clamp(0.0, 1.0);
        if s.fill_on && dist < 0.0 {
            mix(im, x, y, s.fill, 1.0);
        }
        if outline > 0.0 {
            mix(im, x, y, s.color, outline);
        }
    });
}

fn filter(img: &mut Img, r: Rect, kind: u8) {
    if let Some(region) = RectI::new(
        r.min.x.floor() as i32,
        r.min.y.floor() as i32,
        r.width().ceil() as i32,
        r.height().ceil() as i32,
    )
    .intersect(&RectI::new(0, 0, img.w as i32, img.h as i32))
    {
        let sample = img.crop(region);
        let sample_at = |x: usize, y: usize| -> [u8; 4] {
            let i = (y.min(sample.h - 1) * sample.w + x.min(sample.w - 1)) * 4;
            sample.px[i..i + 4].try_into().unwrap()
        };
        if kind == 0 {
            // Separable box filter using running column sums plus a horizontal window.
            let radius = 5usize;
            let mut sums = vec![[0i32; 4]; sample.w];
            let update_row = |sums: &mut [[i32; 4]], y: usize, sign: i32| {
                for (column, pixel) in sums
                    .iter_mut()
                    .zip(sample.px[y * sample.w * 4..(y + 1) * sample.w * 4].chunks_exact(4))
                {
                    for c in 0..4 {
                        column[c] += sign * i32::from(pixel[c]);
                    }
                }
            };
            for y in 0..=radius.min(sample.h - 1) {
                update_row(&mut sums, y, 1);
            }
            for y in 0..sample.h {
                if y > radius {
                    update_row(&mut sums, y - radius - 1, -1);
                }
                if y > 0 && y + radius < sample.h {
                    update_row(&mut sums, y + radius, 1);
                }
                let height = (y + radius).min(sample.h - 1) + 1 - y.saturating_sub(radius);
                let mut window = [0i32; 4];
                for col in &sums[..=radius.min(sample.w - 1)] {
                    for c in 0..4 {
                        window[c] += col[c];
                    }
                }
                for x in 0..sample.w {
                    if x > radius {
                        for c in 0..4 {
                            window[c] -= sums[x - radius - 1][c];
                        }
                    }
                    if x > 0 && x + radius < sample.w {
                        for c in 0..4 {
                            window[c] += sums[x + radius][c];
                        }
                    }
                    let width = (x + radius).min(sample.w - 1) + 1 - x.saturating_sub(radius);
                    let n = (width * height) as i32;
                    let dst = ((y + region.y as usize) * img.w + x + region.x as usize) * 4;
                    for c in 0..4 {
                        img.px[dst + c] = (window[c] / n) as u8;
                    }
                }
            }
        } else {
            for y in 0..sample.h {
                for x in 0..sample.w {
                    let dst = ((y + region.y as usize) * img.w + x + region.x as usize) * 4;
                    img.px[dst..dst + 4].copy_from_slice(&sample_at(
                        (x + sample.w / 2) / 2,
                        (y + sample.h / 2) / 2,
                    ));
                }
            }
        }
    }
}

fn draw(img: &mut Img, o: &Obj) {
    let s = o.style;
    match &o.kind {
        Kind::Line { a, b, arrow } => {
            ink(img, &[*a, *b], s.color, s.width);
            if *arrow && a.distance(*b) > 0.5 {
                let dir = (*b - *a).normalized();
                let n = Vec2::new(-dir.y, dir.x);
                let scale = (s.width * 4.0).min(a.distance(*b) * 0.6);
                ink(
                    img,
                    &[
                        *b - dir * scale + n * scale * 0.45,
                        *b,
                        *b - dir * scale - n * scale * 0.45,
                    ],
                    s.color,
                    s.width,
                );
            }
        }
        Kind::Pen(p) => ink(img, p, s.color, s.width),
        Kind::Rect { r } => box_shape(img, *r, s, false),
        Kind::Ellipse(r) => box_shape(img, *r, s, true),
        Kind::Text { at, text } => print(img, *at, text, s.color, s.text_size),
        Kind::Callout { r, tail, text } => {
            box_shape(img, *r, s, false);
            let foot = pos2(tail.x.clamp(r.min.x, r.max.x), r.max.y);
            ink(img, &[foot, *tail], s.color, s.width);
            print(img, r.min + Vec2::splat(8.0), text, s.color, s.text_size);
        }
        Kind::Step { at, n } => {
            let r = Rect::from_center_size(*at, Vec2::splat(s.text_size * 1.8));
            box_shape(
                img,
                r,
                Style {
                    fill: s.color,
                    fill_on: true,
                    ..s
                },
                true,
            );
            let label = n.to_string();
            let left = at.x - label.len() as f32 * s.text_size * 0.30;
            print(
                img,
                pos2(left, at.y - s.text_size * 0.62),
                &label,
                Color32::WHITE,
                s.text_size,
            );
        }
        Kind::Highlight(r) => pixels(img, *r, |im, x, y, _| mix(im, x, y, s.color, 0.28)),
        Kind::Blur(r) => filter(img, *r, 0),
        Kind::Magnify(r) => {
            filter(img, *r, 1);
            box_shape(
                img,
                *r,
                Style {
                    fill_on: false,
                    ..s
                },
                false,
            );
        }
    }
}
