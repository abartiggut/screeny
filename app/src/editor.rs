// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! Screeny's annotation canvas and image history.
use crate::doc::{Doc, Kind, Style, Tool};
use crate::image::{Img, RectI};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, Vec2,
};
use std::sync::Arc;

pub const ACCENT: Color32 = Color32::from_rgb(224, 52, 87);
pub struct Tiles {
    pub w: usize,
    pub h: usize,
    sheets: Vec<(Rect, TextureHandle)>,
}
impl Tiles {
    pub fn new(
        ctx: &egui::Context,
        image: &Img,
        label: &str,
        options: egui::TextureOptions,
    ) -> Self {
        let mut sheets = Vec::new();
        for y in (0..image.h).step_by(1024) {
            for x in (0..image.w).step_by(1024) {
                let (w, h) = ((image.w - x).min(1024), (image.h - y).min(1024));
                let crop = image.crop(RectI::new(x as i32, y as i32, w as i32, h as i32));
                let rect = Rect::from_min_size(pos2(x as f32, y as f32), vec2(w as f32, h as f32));
                let texture = ctx.load_texture(
                    format!("{label}-{x}-{y}"),
                    egui::ColorImage::from_rgba_unmultiplied([w, h], &crop.px),
                    options,
                );
                sheets.push((rect, texture));
            }
        }
        Self {
            w: image.w,
            h: image.h,
            sheets,
        }
    }
    pub fn paint_all(&self, p: &Painter, dest: Rect) {
        self.paint(
            p,
            Rect::from_min_size(Pos2::ZERO, vec2(self.w as f32, self.h as f32)),
            dest,
        )
    }
    pub fn paint(&self, p: &Painter, src: Rect, dest: Rect) {
        if !src.is_positive() {
            return;
        }
        let to_canvas = |q: Pos2| dest.min + (q - src.min) / src.size() * dest.size();
        for (tile, texture) in &self.sheets {
            let overlap = tile.intersect(src);
            if !overlap.is_positive() {
                continue;
            }
            let uv = Rect::from_min_max(
                ((overlap.min - tile.min) / tile.size()).to_pos2(),
                ((overlap.max - tile.min) / tile.size()).to_pos2(),
            );
            let rect = Rect::from_min_max(to_canvas(overlap.min), to_canvas(overlap.max));
            if p.clip_rect().intersects(rect) {
                p.image(texture.id(), rect, uv, Color32::WHITE);
            }
        }
    }
}

pub struct Shot {
    pub doc: Doc,
    pub label: String,
    pub note: String,
    pub thumb: Option<(TextureHandle, usize)>,
    pub dirty: bool,
    pub saved_to: Option<std::path::PathBuf>,
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    revision: usize,
    view: Option<(usize, Tiles)>,
}
impl Shot {
    pub fn new(
        _ctx: &egui::Context,
        image: Arc<Img>,
        label: impl Into<String>,
        note: String,
    ) -> Self {
        Self {
            doc: Doc::new(image),
            label: label.into(),
            note,
            thumb: None,
            dirty: false,
            saved_to: None,
            undo: vec![],
            redo: vec![],
            revision: 0,
            view: None,
        }
    }
    pub fn push_undo(&mut self) {
        if self.undo.len() >= 36 {
            self.undo.remove(0);
        }
        self.undo.push(self.doc.clone());
        self.redo.clear();
        self.touch();
    }
    fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.thumb = None;
        self.dirty = true;
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) {
        if let Some(d) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.doc, d));
            self.touch();
        }
    }
    pub fn redo(&mut self) {
        if let Some(d) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.doc, d));
            self.touch();
        }
    }
    pub fn thumb(&mut self, ctx: &egui::Context, generation: usize) -> &TextureHandle {
        if self.thumb.is_none() {
            let image = self.doc.flatten();
            let (w, h) = (image.w.max(1), image.h.max(1));
            let scale = (128.0 / w as f32).min(88.0 / h as f32).min(1.0);
            let tw = ((w as f32 * scale) as usize).max(1);
            let th = ((h as f32 * scale) as usize).max(1);
            let mut out = Vec::with_capacity(tw * th * 4);
            for y in 0..th {
                for x in 0..tw {
                    let i = ((y * image.h / th) * image.w + x * image.w / tw) * 4;
                    out.extend_from_slice(&image.px[i..i + 4]);
                }
            }
            self.thumb = Some((
                ctx.load_texture(
                    "screeny-thumbnail",
                    egui::ColorImage::from_rgba_unmultiplied([tw, th], &out),
                    egui::TextureOptions::LINEAR,
                ),
                generation,
            ));
        }
        &self.thumb.as_ref().unwrap().0
    }
    fn view(&mut self, ctx: &egui::Context) -> &Tiles {
        if self.view.as_ref().map(|v| v.0) != Some(self.revision) {
            let image = self.doc.flatten();
            self.view = Some((
                self.revision,
                Tiles::new(ctx, &image, "screeny-canvas", egui::TextureOptions::LINEAR),
            ));
        }
        &self.view.as_ref().unwrap().1
    }
}

struct Gesture {
    origin: Pos2,
    last: Pos2,
    points: Vec<Pos2>,
    moved: bool,
}
pub struct Editor {
    pub tool: Tool,
    pub selected: Option<u64>,
    pub zoom: Option<f32>,
    pub generation: usize,
    pub last_k: f32,
    settings: [Style; 13],
    gesture: Option<Gesture>,
    editing_text: Option<u64>,
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            tool: Tool::Select,
            selected: None,
            zoom: None,
            generation: 0,
            last_k: 1.0,
            settings: Tool::ALL.map(Style::default_for),
            gesture: None,
            editing_text: None,
        }
    }
}
impl Editor {
    pub fn style(&self, t: Tool) -> Style {
        self.settings[t as usize]
    }
    pub fn set_tool(&mut self, t: Tool) {
        self.tool = t;
        self.gesture = None;
        if t != Tool::Select {
            self.selected = None;
        }
    }
    pub fn reset_for_new_shot(&mut self) {
        self.selected = None;
        self.gesture = None;
        self.zoom = None;
        self.editing_text = None;
    }
    pub fn after_history(&mut self, _ctx: &egui::Context, shot: &mut Shot) {
        self.selected = self.selected.filter(|id| shot.doc.get(*id).is_some());
        self.generation = self.generation.wrapping_add(1);
    }
    fn changed(&mut self, shot: &mut Shot) {
        self.generation = self.generation.wrapping_add(1);
        shot.touch();
    }
    pub fn keys(&mut self, ctx: &egui::Context, shot: &mut Shot) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let (undo, redo, del) = ctx.input(|i| {
            (
                i.modifiers.command && !i.modifiers.shift && i.key_pressed(egui::Key::Z),
                i.modifiers.command
                    && (i.key_pressed(egui::Key::Y)
                        || (i.modifiers.shift && i.key_pressed(egui::Key::Z))),
                i.key_pressed(egui::Key::Delete),
            )
        });
        if undo {
            shot.undo();
            self.after_history(ctx, shot);
        }
        if redo {
            shot.redo();
            self.after_history(ctx, shot);
        }
        if del {
            if let Some(id) = self.selected.take() {
                shot.push_undo();
                shot.doc.objs.retain(|o| o.id != id);
                self.changed(shot);
            }
        }
    }
    pub fn fit_k(&self, avail: Vec2, size: Vec2, ppp: f32) -> f32 {
        if let Some(scale) = self.zoom {
            return scale / ppp;
        }
        let kx = (avail.x - 22.0) / size.x.max(1.0);
        let ky = (avail.y - 22.0) / size.y.max(1.0);
        let fit = if size.y > size.x * 2.0 {
            kx
        } else {
            kx.min(ky)
        };
        fit.min(1.0 / ppp).max(0.015)
    }
    fn add(&mut self, shot: &mut Shot, g: &Gesture) {
        let r = Rect::from_two_pos(g.origin, g.last);
        let adequate = r.width() >= 2.0 && r.height() >= 2.0;
        let kind = match self.tool {
            Tool::Select => return,
            Tool::Line | Tool::Arrow if g.origin.distance(g.last) > 1.0 => Kind::Line {
                a: g.origin,
                b: g.last,
                arrow: self.tool == Tool::Arrow,
            },
            Tool::Pen if g.points.len() > 1 => Kind::Pen(g.points.clone()),
            Tool::Rect if adequate => Kind::Rect { r },
            Tool::Ellipse if adequate => Kind::Ellipse(r),
            Tool::Text => Kind::Text {
                at: g.origin,
                text: "Text".into(),
            },
            Tool::Callout if adequate => Kind::Callout {
                r,
                tail: r.left_bottom() + vec2(-10.0, 18.0),
                text: "Hinweis".into(),
            },
            Tool::Step => Kind::Step {
                at: g.origin,
                n: 1 + shot
                    .doc
                    .objs
                    .iter()
                    .filter(|o| o.tool == Tool::Step)
                    .count(),
            },
            Tool::Highlight if adequate => Kind::Highlight(r),
            Tool::Blur if adequate => Kind::Blur(r),
            Tool::Magnify if adequate => Kind::Magnify(r),
            Tool::Crop if adequate => {
                shot.push_undo();
                shot.doc.crop(r);
                self.reset_for_new_shot();
                self.changed(shot);
                return;
            }
            _ => return,
        };
        shot.push_undo();
        let id = shot.doc.add(self.tool, kind, self.style(self.tool));
        self.selected = Some(id);
        if matches!(self.tool, Tool::Text | Tool::Callout) {
            self.editing_text = Some(id);
        }
        self.changed(shot);
    }
    pub fn canvas(&mut self, ui: &mut egui::Ui, shot: &mut Shot) -> bool {
        let ctx = ui.ctx().clone();
        let avail = ui.available_size();
        let dims = vec2(shot.doc.base.w as f32, shot.doc.base.h as f32);
        let k = self.fit_k(avail, dims, ctx.pixels_per_point());
        self.last_k = k;
        let (wheel, zoom) = ctx.input(|i| (i.raw_scroll_delta.y, i.modifiers.command));
        if zoom && wheel != 0.0 && ui.rect_contains_pointer(ui.max_rect()) {
            self.zoom = Some(
                (k * ctx.pixels_per_point() * if wheel > 0.0 { 1.15 } else { 0.87 })
                    .clamp(0.04, 6.0),
            );
        }
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .enable_scrolling(!zoom)
            .show(ui, |ui| {
                let size = dims * k;
                let area = (size + vec2(20.0, 20.0)).max(avail - vec2(3.0, 3.0));
                let (r, _) = ui.allocate_exact_size(area, Sense::hover());
                let picture = Rect::from_center_size(r.center(), size);
                let response = ui.interact(
                    picture,
                    ui.id().with("active-screeny-image"),
                    Sense::click_and_drag(),
                );
                let mut copy = false;
                if response
                    .context_menu(|menu| {
                        if menu.button("Bild kopieren").clicked() {
                            copy = true;
                            menu.close_menu();
                        }
                    })
                    .is_some()
                {
                    shot.view(&ctx).paint_all(ui.painter(), picture);
                    return copy;
                }
                if response.hovered() && self.tool != Tool::Select {
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                }
                let point = |p: Pos2| ((p - picture.min) / k).clamp(Vec2::ZERO, dims).to_pos2();
                let (down, up, pointer) = ctx.input(|i| {
                    (
                        i.pointer.primary_pressed(),
                        i.pointer.primary_released(),
                        i.pointer.interact_pos(),
                    )
                });
                if let Some(p) = pointer {
                    let p = point(p);
                    if down && response.hovered() {
                        self.gesture = Some(Gesture {
                            origin: p,
                            last: p,
                            points: vec![p],
                            moved: false,
                        });
                        if self.tool == Tool::Select {
                            self.selected = shot
                                .doc
                                .objs
                                .iter()
                                .rev()
                                .find(|o| o.bounds().expand(7.0 / k).contains(p))
                                .map(|o| o.id);
                        }
                    }
                    if let Some(mut g) = self.gesture.take() {
                        if p.distance(g.last) > 0.3 {
                            if self.tool == Tool::Select {
                                if let Some(id) = self.selected {
                                    if !g.moved {
                                        shot.push_undo();
                                    }
                                    if let Some(o) = shot.doc.get_mut(id) {
                                        o.translate(p - g.last);
                                    }
                                    self.changed(shot);
                                }
                            } else if self.tool == Tool::Pen && g.points.len() < 5000 {
                                g.points.push(p);
                            }
                            g.last = p;
                            g.moved = true;
                        }
                        if up {
                            self.add(shot, &g);
                        } else {
                            self.gesture = Some(g);
                        }
                    }
                }
                ui.painter().rect_filled(
                    picture.translate(vec2(3.0, 4.0)),
                    1.0,
                    Color32::from_black_alpha(130),
                );
                shot.view(&ctx).paint_all(ui.painter(), picture);
                if let Some(g) = self.gesture.as_ref().filter(|_| self.tool != Tool::Select) {
                    let to = |p: Pos2| picture.min + p.to_vec2() * k;
                    let stroke = Stroke::new(1.5_f32, Color32::from_rgb(83, 165, 246));
                    if self.tool == Tool::Pen {
                        ui.painter().add(egui::Shape::line(
                            g.points.iter().copied().map(to).collect(),
                            stroke,
                        ));
                    } else if matches!(self.tool, Tool::Arrow | Tool::Line) {
                        ui.painter()
                            .line_segment([to(g.origin), to(g.last)], stroke);
                    } else {
                        ui.painter().rect_stroke(
                            Rect::from_two_pos(to(g.origin), to(g.last)),
                            2.0,
                            stroke,
                            StrokeKind::Outside,
                        );
                    }
                }
                if let Some(o) = self.selected.and_then(|id| shot.doc.get(id)) {
                    let b = o.bounds();
                    let r = Rect::from_min_max(
                        picture.min + b.min.to_vec2() * k,
                        picture.min + b.max.to_vec2() * k,
                    )
                    .expand(4.0);
                    ui.painter().rect_stroke(
                        r,
                        1.0,
                        Stroke::new(1.0_f32, Color32::from_rgb(83, 165, 246)),
                        StrokeKind::Outside,
                    );
                }
                copy
            })
            .inner
    }
    pub fn properties(&mut self, ui: &mut egui::Ui, shot: Option<&mut Shot>) {
        let Some(shot) = shot else { return };
        let id = self.selected;
        let mut style = id
            .and_then(|id| shot.doc.get(id).map(|o| o.style))
            .unwrap_or(self.style(self.tool));
        let target = id
            .and_then(|id| shot.doc.get(id).map(|o| o.tool))
            .unwrap_or(self.tool);
        ui.label(target.name());
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("Farbe");
            changed |= ui.color_edit_button_srgba(&mut style.color).changed();
        });
        changed |= ui
            .add(egui::Slider::new(&mut style.width, 1.0..=18.0).text("Strichstärke"))
            .changed();
        if matches!(target, Tool::Text | Tool::Callout | Tool::Step) {
            changed |= ui
                .add(egui::Slider::new(&mut style.text_size, 11.0..=60.0).text("Schriftgrösse"))
                .changed();
        }
        if matches!(target, Tool::Callout | Tool::Rect | Tool::Ellipse) {
            changed |= ui
                .checkbox(&mut style.fill_on, "Hintergrund füllen")
                .changed();
            if style.fill_on {
                changed |= ui.color_edit_button_srgba(&mut style.fill).changed();
            }
        }
        if changed {
            if let Some(id) = id {
                shot.push_undo();
                if let Some(o) = shot.doc.get_mut(id) {
                    o.style = style;
                }
                self.changed(shot);
            } else {
                self.settings[self.tool as usize] = style;
            }
        }
        if let Some(id) = id {
            let text = shot.doc.get(id).and_then(|o| {
                let mut owned = o.clone();
                owned.text_mut().cloned()
            });
            if let Some(mut text) = text {
                let response = ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .hint_text("Beschriftung")
                        .desired_rows(2)
                        .char_limit(500),
                );
                if self.editing_text == Some(id) {
                    response.request_focus();
                    self.editing_text = None;
                }
                if response.changed() {
                    shot.push_undo();
                    if let Some(t) = shot.doc.get_mut(id).and_then(|o| o.text_mut()) {
                        *t = text;
                    }
                    self.changed(shot);
                }
            }
            ui.horizontal(|ui| {
                if ui.button("Nach vorne").clicked() {
                    self.reorder(shot, id, true);
                }
                if ui.button("Nach hinten").clicked() {
                    self.reorder(shot, id, false);
                }
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("90° links").clicked() {
                shot.push_undo();
                shot.doc.rotate(false);
                self.reset_for_new_shot();
                self.changed(shot);
            }
            if ui.button("90° rechts").clicked() {
                shot.push_undo();
                shot.doc.rotate(true);
                self.reset_for_new_shot();
                self.changed(shot);
            }
        });
    }
    fn reorder(&mut self, shot: &mut Shot, id: u64, front: bool) {
        if let Some(i) = shot.doc.objs.iter().position(|o| o.id == id) {
            shot.push_undo();
            let item = shot.doc.objs.remove(i);
            if front {
                shot.doc.objs.push(item);
            } else {
                shot.doc.objs.insert(0, item);
            }
            self.changed(shot);
        }
    }
}

pub fn draw_tool_icon(p: &Painter, tool: Tool, r: Rect, color: Color32, _: &Style) {
    let stroke = Stroke::new(1.8_f32, color);
    let r = r.shrink(4.0);
    let c = r.center();
    let at = |x: f32, y: f32| pos2(r.min.x + x * r.width(), r.min.y + y * r.height());
    let path = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            stroke,
        ));
    };
    match tool {
        Tool::Select => path(&[
            (0.15, 0.08),
            (0.81, 0.56),
            (0.52, 0.62),
            (0.69, 0.91),
            (0.56, 0.99),
            (0.39, 0.70),
            (0.17, 0.87),
            (0.15, 0.08),
        ]),
        Tool::Arrow => {
            path(&[(0.12, 0.87), (0.87, 0.13)]);
            path(&[(0.49, 0.14), (0.87, 0.13), (0.86, 0.51)]);
        }
        Tool::Line => path(&[(0.12, 0.87), (0.87, 0.13)]),
        Tool::Pen => {
            path(&[
                (0.13, 0.86),
                (0.25, 0.54),
                (0.72, 0.10),
                (0.91, 0.31),
                (0.43, 0.75),
                (0.13, 0.86),
            ]);
            path(&[(0.25, 0.54), (0.43, 0.75)]);
        }
        Tool::Rect => {
            p.rect_stroke(r, 2.0, stroke, StrokeKind::Inside);
        }
        Tool::Ellipse => {
            p.circle_stroke(c, r.width() * 0.44, stroke);
        }
        Tool::Text => path(&[(0.15, 0.17), (0.86, 0.17), (0.51, 0.17), (0.51, 0.88)]),
        Tool::Callout => path(&[
            (0.14, 0.16),
            (0.87, 0.16),
            (0.87, 0.67),
            (0.47, 0.67),
            (0.25, 0.89),
            (0.27, 0.67),
            (0.14, 0.67),
            (0.14, 0.16),
        ]),
        Tool::Step => {
            p.circle_stroke(c, r.width() * 0.47, stroke);
            p.text(
                c,
                Align2::CENTER_CENTER,
                "1",
                FontId::proportional(12.0),
                color,
            );
        }
        Tool::Highlight => {
            p.rect_filled(
                Rect::from_min_max(at(0.09, 0.58), at(0.91, 0.81)),
                2.0,
                color,
            );
            path(&[(0.29, 0.44), (0.70, 0.12), (0.83, 0.26), (0.61, 0.45)]);
        }
        Tool::Blur => {
            for y in 0..4 {
                for x in 0..4 {
                    let tint = if (x + y) % 2 == 0 {
                        color
                    } else {
                        color.gamma_multiply(0.28)
                    };
                    p.circle_filled(
                        at(0.11 + x as f32 * 0.26, 0.11 + y as f32 * 0.26),
                        1.45,
                        tint,
                    );
                }
            }
        }
        Tool::Magnify => {
            p.circle_stroke(at(0.40, 0.40), r.width() * 0.30, stroke);
            path(&[(0.63, 0.62), (0.93, 0.93)]);
        }
        Tool::Crop => {
            path(&[(0.29, 0.03), (0.29, 0.72), (0.98, 0.72)]);
            path(&[(0.02, 0.29), (0.72, 0.29), (0.72, 0.98)]);
        }
    }
}

pub fn demo_shot(ctx: &egui::Context) -> Shot {
    let mut cover = Img::new(900, 520);
    for y in 0..cover.h {
        for x in 0..cover.w {
            let rgb = if y < 82 {
                [28, 65, 76]
            } else if x < 205 {
                [219, 237, 234]
            } else if x > 260 && x < 790 && y > 121 && y < 452 && y % 52 < 13 {
                [169, 186, 207]
            } else {
                [245, 249, 251]
            };
            let i = (y * cover.w + x) * 4;
            cover.px[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    let mut s = Shot::new(
        ctx,
        Arc::new(cover),
        "Beispiel",
        "Fiktive Beispieldaten für Screeny".into(),
    );
    s.doc.add(
        Tool::Rect,
        Kind::Rect {
            r: Rect::from_min_max(pos2(245.0, 154.0), pos2(818.0, 280.0)),
        },
        Style::default_for(Tool::Rect),
    );
    s.doc.add(
        Tool::Callout,
        Kind::Callout {
            r: Rect::from_min_max(pos2(500.0, 295.0), pos2(795.0, 374.0)),
            tail: pos2(369.0, 410.0),
            text: "Diesen Abschnitt markieren".into(),
        },
        Style::default_for(Tool::Callout),
    );
    s.doc.add(
        Tool::Step,
        Kind::Step {
            at: pos2(223.0, 165.0),
            n: 1,
        },
        Style::default_for(Tool::Step),
    );
    s
}

#[cfg(test)]
#[test]
fn image_menu_copies_without_adding_an_annotation() {
    use egui::{Event, Modifiers, PointerButton, RawInput};
    fn copy_label(shape: &egui::Shape) -> Option<Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.job.text == "Bild kopieren" => {
                Some(text.pos + text.galley.rect.center().to_vec2())
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(copy_label),
            _ => None,
        }
    }
    let ctx = egui::Context::default();
    let mut editor = Editor::default();
    let mut shot = Shot::new(&ctx, Arc::new(Img::new(320, 240)), "Test", String::new());
    let button = |pos, button, pressed| Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let mut frame = |events| {
        let mut copy = false;
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| copy |= editor.canvas(ui, &mut shot));
            },
        );
        (copy, out.shapes.iter().find_map(|s| copy_label(&s.shape)))
    };
    frame(vec![]);
    let center = pos2(400.0, 300.0);
    frame(vec![
        Event::PointerMoved(center),
        button(center, PointerButton::Secondary, true),
    ]);
    let first = frame(vec![button(center, PointerButton::Secondary, false)]);
    assert!(!first.0);
    let label = frame(vec![])
        .1
        .or(first.1)
        .expect("copy action not present");
    frame(vec![Event::PointerMoved(label)]);
    frame(vec![button(label, PointerButton::Primary, true)]);
    assert!(frame(vec![button(label, PointerButton::Primary, false)]).0);
    assert!(shot.doc.objs.is_empty());
}
