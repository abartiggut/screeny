// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! The window: tool bar on top, editor canvas in the middle, properties and
//! capture settings on the right, recent captures at the bottom, plus the
//! full-screen selection overlay used while capturing.

use crate::capture;
use crate::doc::Tool;
use crate::editor::{self, draw_tool_icon, Editor, Shot, Tiles, ACCENT};
use crate::image::{Img, RectI};
use crate::desktop::{Desktop, Preferences};
use crate::worker::{self, AutoScroll, Link, Msg};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

const SELECT: Color32 = Color32::from_rgb(255, 160, 40);
const PANEL: Color32 = Color32::from_rgb(32, 34, 38);
const BAR: Color32 = Color32::from_rgb(38, 40, 45);
const BG: Color32 = Color32::from_rgb(22, 23, 26);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Area,
    FullScreen,
    ScrollAuto,
    ScrollManual,
}

impl Mode {
    fn title(self) -> &'static str {
        match self {
            Mode::Area => "Bereich / Fenster",
            Mode::FullScreen => "Vollbild",
            Mode::ScrollAuto => "Scrollend (automatisch)",
            Mode::ScrollManual => "Panorama (selbst scrollen)",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Mode::Area => "Rahmen ziehen oder Fenster anklicken",
            Mode::FullScreen => "Ganzer Bildschirm unter der Maus",
            Mode::ScrollAuto => "Scrollt selbst bis zum Ende",
            Mode::ScrollManual => "Du scrollst, Screeny setzt zusammen",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Props,
    Capture,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Png,
    Jpeg,
}

impl ExportFormat {
    fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Png => &["png"],
            Self::Jpeg => &["jpg", "jpeg"],
        }
    }

    fn filter_name(self) -> &'static str {
        match self {
            Self::Png => "PNG-Bild",
            Self::Jpeg => "JPEG-Bild",
        }
    }
}

struct Selecting {
    img: Arc<Img>,
    tiles: Tiles,
    monitor: RectI,
    windows: Vec<RectI>,
    saved: RectI,
    mode: Mode,
    drag_from: Option<Pos2>,
}

enum Phase {
    Idle,
    Busy(String),
    Select(Box<Selecting>),
    Recording { stop: Arc<AtomicBool>, frames: usize },
}

pub struct ScreenyApp {
    mode: Mode,
    delay_s: u32,
    cursor: bool,
    clipboard: bool,
    autosave: bool,
    folder: PathBuf,
    history: Option<crate::recent::History>,
    from_top: bool,
    notches: i32,
    pause_ms: u64,

    phase: Phase,
    shots: Vec<Shot>,
    current: Option<usize>,
    status: String,
    hotkey_ok: Option<bool>,
    hotkey_offer: bool,
    tray_ok: bool,
    desktop: Option<Desktop>,
    prefs: Preferences,
    desktop_dialog: Option<Preferences>,
    desktop_autostart: Option<bool>,
    pending_tray_start: Option<(Option<isize>, bool, std::time::Instant)>,
    hidden_to_tray: Arc<AtomicBool>,
    exiting: bool,
    editor: Editor,
    tab: RightTab,
    export_open: bool,
    about_open: bool,
    export_format: ExportFormat,
    jpeg_quality: u8,

    hwnd: Option<isize>,
    link: Link,
    rx: Receiver<Msg>,

    screenshot: Option<PathBuf>,
    frame_no: u32,
}

impl ScreenyApp {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>) -> Self {
        let ctx = cc.egui_ctx.clone();
        style(&ctx);
        let (tx, rx) = channel();
        let link = Link { tx, ctx: ctx.clone() };
        let stored = screenshot.is_none().then(Preferences::load).flatten();
        let prefs = stored.unwrap_or_default();
        let desktop_dialog = if screenshot.is_none() && stored.is_none() {
            Some(Preferences { hotkey: true, tray: true })
        } else {
            None
        };
        let folder = std::env::var("USERPROFILE")
            .map(|p| PathBuf::from(p).join("Pictures").join("Screeny"))
            .unwrap_or_else(|_| PathBuf::from("Screeny"));
        let history = screenshot.is_none().then(|| crate::recent::History::open(&folder)).flatten();
        let autosave = history.as_ref().map_or(true, |h| h.autosave);
        let folder = history.as_ref().map_or(folder.clone(), |h| h.folder.clone());
        let mut app = Self {
            mode: Mode::Area,
            delay_s: 0,
            cursor: false,
            clipboard: true,
            autosave,
            folder,
            history,
            from_top: true,
            notches: 3,
            pause_ms: 250,
            phase: Phase::Idle,
            shots: vec![],
            current: None,
            status: "Bereit. «Aufnehmen» startet eine Aufnahme.".into(),
            hotkey_ok: None,
            hotkey_offer: false,
            tray_ok: false,
            desktop: None,
            prefs,
            desktop_dialog,
            desktop_autostart: None,
            pending_tray_start: None,
            hidden_to_tray: Arc::new(AtomicBool::new(false)),
            exiting: false,
            editor: Editor::default(),
            tab: RightTab::Props,
            export_open: false,
            about_open: false,
            export_format: ExportFormat::Png,
            jpeg_quality: 90,
            hwnd: None,
            link,
            rx,
            screenshot: screenshot.clone(),
            frame_no: 0,
        };
        if screenshot.is_some() {
            let shot = editor::demo_shot(&ctx);
            let sel = shot.doc.objs.get(1).map(|o| o.id);
            app.shots.push(shot);
            app.current = Some(0);
            app.editor.tool = Tool::Arrow;
            app.editor.selected = sel;
            app.status = "Beispielbild mit fiktiven Daten, Rahmen, Nummer und Sprechblase.".into();
        } else if let Some(history) = &app.history {
            for (path, image) in history.images().into_iter().rev() {
                let label = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Bild".into());
                let mut shot = Shot::new(&ctx, Arc::new(image), label, String::new());
                shot.saved_to = Some(path);
                app.shots.push(shot);
            }
            app.current = app.shots.len().checked_sub(1);
        }
        app
    }

    pub fn begin_autostart(&mut self, cc: &eframe::CreationContext<'_>) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let style = cc.window_handle().ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => crate::desktop::suppress_initial_window(w.hwnd.get()),
            _ => None,
        });
        self.pending_tray_start = Some((style, false, std::time::Instant::now()));
    }

    fn finish_tray_start(&mut self, hide: bool) {
        if let Some((style, _, _)) = self.pending_tray_start.take() {
            if let Some(h) = self.hwnd {
                if hide {
                    self.hidden_to_tray.store(true, Ordering::Relaxed);
                    capture::hide_window(h);
                }
                if let Some(style) = style { crate::desktop::restore_initial_window(h, style); }
            }
        }
    }

    fn start_capture(&mut self) {
        if !matches!(self.phase, Phase::Idle) {
            return;
        }
        let Some(h) = self.hwnd else {
            self.status = "Fenster noch nicht bereit.".into();
            return;
        };
        capture::restore_if_minimized(h);
        self.phase = Phase::Busy(if self.delay_s > 0 { format!("Aufnahme in {} s …", self.delay_s) } else { "Aufnahme …".into() });
        let cursor = self.cursor && matches!(self.mode, Mode::Area | Mode::FullScreen);
        worker::grab_screen(self.link.clone(), h, self.delay_s, cursor, self.mode == Mode::FullScreen);
    }

    fn handle_messages(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Hotkey => {
                    self.finish_tray_start(false);
                    self.start_capture();
                }
                Msg::DesktopStatus { hotkey, tray } => {
                    if hotkey || !self.prefs.hotkey {
                        self.hotkey_offer = false;
                    } else if self.hotkey_ok != Some(false) {
                        self.hotkey_offer = true;
                    }
                    self.hotkey_ok = Some(hotkey);
                    self.tray_ok = tray;
                    if self.prefs.hotkey && !hotkey {
                        self.status = "Druck-Taste nicht übernommen. Prüfe die Belegung im Dialog «Druck-Taste und Infobereich».".into();
                    } else if self.prefs.tray && !tray {
                        self.status = "Screeny konnte das Symbol im Infobereich nicht anzeigen.".into();
                    } else if self.prefs.hotkey && hotkey {
                        self.status = "Bereit. Druck startet eine Aufnahme.".into();
                    }
                }
                Msg::DesktopOpen => {
                    self.finish_tray_start(false);
                    if matches!(self.phase, Phase::Idle) {
                        if let Some(h) = self.hwnd { capture::show_window(h); }
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                }
                Msg::DesktopQuit => {
                    self.exiting = true;
                    if let Phase::Recording { stop, .. } = &self.phase {
                        stop.store(true, Ordering::Relaxed);
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Msg::Status(s) => {
                    if let Phase::Busy(_) = self.phase {
                        self.phase = Phase::Busy(s);
                    }
                }
                Msg::Frames(n) => {
                    if let Phase::Recording { frames, .. } = &mut self.phase {
                        *frames = n;
                    }
                }
                Msg::Failed(e) => {
                    self.phase = Phase::Idle;
                    self.status = e;
                }
                Msg::Shot { img, monitor, windows, saved } => {
                    let tiles = Tiles::new(ctx, &img, "overlay", egui::TextureOptions::NEAREST);
                    self.phase = Phase::Select(Box::new(Selecting {
                        img: Arc::new(img),
                        tiles,
                        monitor,
                        windows,
                        saved,
                        mode: self.mode,
                        drag_from: None,
                    }));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Msg::Done { img, label, note } => {
                    self.phase = Phase::Idle;
                    self.add_shot(ctx, img, label, note, true);
                }
            }
        }
    }

    fn add_shot(&mut self, ctx: &egui::Context, img: Img, label: &str, note: String, captured: bool) {
        let mut msgs = vec![format!("{}: {} × {} Pixel", label, img.w, img.h)];
        let mut saved_to = None;
        if captured && self.clipboard {
            msgs.push(match copy_to_clipboard(&img) {
                Ok(()) => "in Zwischenablage".into(),
                Err(e) => format!("Zwischenablage: {e}"),
            });
        }
        if captured && self.autosave {
            let path = self.folder.join(format!("{}_{}.png", capture::stamp(), label.replace(' ', "_")));
            match img.save_png(&path) {
                Ok(()) => {
                    msgs.push(format!("gespeichert als {}", path.file_name().unwrap().to_string_lossy()));
                    saved_to = Some(path);
                }
                Err(e) => msgs.push(format!("Speichern fehlgeschlagen: {e}")),
            }
        }
        let mut shot = Shot::new(ctx, Arc::new(img), label, note);
        shot.saved_to = saved_to.clone();
        self.status = msgs.join(" · ");
        if let Some(path) = saved_to.as_deref() {
            self.remember_recent(path, None);
        }
        self.shots.push(shot);
        if self.shots.len() > crate::recent::COUNT {
            self.shots.remove(0);
        }
        self.current = Some(self.shots.len() - 1);
        self.editor.reset_for_new_shot();
        self.tab = RightTab::Props;
    }

    fn recent_error(&mut self, e: std::io::Error) {
        self.status = format!("{} · Verlauf konnte nicht gespeichert werden: {e}", self.status);
    }

    fn remember_recent(&mut self, p: &std::path::Path, previous: Option<&std::path::Path>) {
        if let Some(Err(e)) = self.history.as_mut().map(|h| h.remember(p, previous)) {
            self.recent_error(e);
        }
    }

    fn save_recent_settings(&mut self) {
        if let Some(Err(e)) = self.history.as_mut().map(|h| h.settings(&self.folder, self.autosave)) {
            self.recent_error(e);
        }
    }

    fn finish_selection(&mut self, ctx: &egui::Context, sel: Box<Selecting>, r: RectI) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        let h = self.hwnd.unwrap_or(0);
        match sel.mode {
            Mode::Area | Mode::FullScreen => {
                worker::restore_window(h, sel.saved);
                self.phase = Phase::Idle;
                let img = sel.img.crop(r);
                self.add_shot(ctx, img, "Bildschirmfoto", String::new(), true);
            }
            Mode::ScrollAuto => {
                let region = RectI::new(r.x + sel.monitor.x, r.y + sel.monitor.y, r.w, r.h);
                self.phase = Phase::Busy("Scrollaufnahme startet … (Esc bricht ab)".into());
                worker::scroll_auto(
                    self.link.clone(),
                    h,
                    AutoScroll { region, saved: sel.saved, from_top: self.from_top, notches: self.notches, pause_ms: self.pause_ms },
                );
            }
            Mode::ScrollManual => {
                let region = RectI::new(r.x + sel.monitor.x, r.y + sel.monitor.y, r.w, r.h);
                let stop = Arc::new(AtomicBool::new(false));
                self.phase = Phase::Recording { stop: stop.clone(), frames: 0 };
                worker::scroll_manual(self.link.clone(), h, region, sel.saved, sel.monitor, stop);
            }
        }
    }

    fn current_shot(&mut self) -> Option<&mut Shot> {
        let i = self.current.filter(|i| *i < self.shots.len())?;
        self.shots.get_mut(i)
    }

    fn copy_current(&mut self) {
        if let Some(i) = self.current {
            self.copy_shot(i);
        }
    }

    fn copy_shot(&mut self, i: usize) {
        let Some(s) = self.shots.get(i) else { return };
        let flat = s.doc.flatten();
        self.status = match copy_to_clipboard(&flat) {
            Ok(()) => "Bild mit allen Markierungen in die Zwischenablage kopiert.".into(),
            Err(e) => format!("Zwischenablage: {e}"),
        };
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        let modal = egui::Modal::new(egui::Id::new("export_options")).show(ctx, |ui| {
            ui.set_min_width(290.0);
            ui.heading("Bild exportieren");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("Format");
                ui.selectable_value(&mut self.export_format, ExportFormat::Png, "PNG");
                ui.selectable_value(&mut self.export_format, ExportFormat::Jpeg, "JPEG");
            });
            match self.export_format {
                ExportFormat::Png => {
                    ui.label("Verlustfrei, mit Transparenz");
                }
                ExportFormat::Jpeg => {
                    ui.add(egui::Slider::new(&mut self.jpeg_quality, 1..=100).suffix(" %").text("Qualität"))
                        .on_hover_text("Niedrigere Qualität ergibt meist eine kleinere Datei.");
                    ui.label("Transparente Bereiche werden weiss.");
                }
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let cancel = ui.button("Abbrechen").clicked();
                let save = ui.button("Speichern …").clicked();
                (cancel, save)
            }).inner
        });
        let (cancel, save) = modal.inner;
        if cancel || save || modal.should_close() {
            self.export_open = false;
        }
        if save {
            self.save_current();
        }
    }

    fn save_current(&mut self) {
        let folder = self.folder.clone();
        let format = self.export_format;
        let quality = self.jpeg_quality;
        let extensions = format.extensions();
        let Some(s) = self.current_shot() else { return };
        let name = format!("{}_{}.{}", capture::stamp(), s.label.replace(' ', "_"), extensions[0]);
        let Some(p) = rfd::FileDialog::new()
            .add_filter(format.filter_name(), extensions)
            .set_directory(&folder)
            .set_file_name(name)
            .save_file() else { return };
        let extension = p.extension().and_then(|ext| ext.to_str()).unwrap_or_default();
        if !extensions.iter().any(|ext| ext.eq_ignore_ascii_case(extension)) {
            self.status = format!("Dateiendung passt nicht zum Format. Verwende .{}.", extensions[0]);
            return;
        }
        let flat = s.doc.flatten();
        let res = match format {
            ExportFormat::Png => flat.save_png(&p),
            ExportFormat::Jpeg => flat.save_jpeg(&p, quality),
        };
        let previous = if res.is_ok() {
            s.dirty = false;
            s.saved_to.replace(p.clone())
        } else {
            None
        };
        match res {
            Ok(()) => {
                self.status = format!("Gespeichert: {}", p.display());
                self.remember_recent(&p, previous.as_deref());
            }
            Err(e) => self.status = format!("Speichern fehlgeschlagen: {e}"),
        }
    }

    fn open_file(&mut self, ctx: &egui::Context) {
        let Some(p) = rfd::FileDialog::new().add_filter("Bilder", &["png", "jpg", "jpeg"]).set_directory(&self.folder).pick_file() else { return };
        let extension = p.extension().and_then(|ext| ext.to_str()).unwrap_or_default();
        let image = if ExportFormat::Jpeg.extensions().iter().any(|ext| ext.eq_ignore_ascii_case(extension)) {
            Img::load_jpeg(&p)
        } else {
            Img::load_png(&p)
        };
        match image {
            Ok(img) => {
                let name = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Bild".into());
                self.add_shot(ctx, img, &name, String::new(), false);
                if let Some(s) = self.current_shot() {
                    s.saved_to = Some(p.clone());
                }
                self.remember_recent(&p, None);
            }
            Err(e) => self.status = format!("Öffnen fehlgeschlagen: {e}"),
        }
    }

    fn paste(&mut self, ctx: &egui::Context) {
        let got = arboard::Clipboard::new().and_then(|mut c| c.get_image());
        match got {
            Ok(im) => {
                let mut img = Img::new(im.width, im.height);
                let n = img.px.len().min(im.bytes.len());
                img.px[..n].copy_from_slice(&im.bytes[..n]);
                self.add_shot(ctx, img, "Eingefügt", String::new(), false);
            }
            Err(_) => self.status = "In der Zwischenablage ist kein Bild.".into(),
        }
    }

    // ------------------------------------------------------------ overlay

    fn overlay(&mut self, ctx: &egui::Context) {
        let Phase::Select(sel) = &mut self.phase else { return };
        let screen = ctx.screen_rect();
        let scale = Vec2::new(sel.tiles.w as f32 / screen.width(), sel.tiles.h as f32 / screen.height());
        let to_img = |p: Pos2| Pos2::new((p.x - screen.min.x) * scale.x, (p.y - screen.min.y) * scale.y);
        let to_scr = |r: Rect| {
            Rect::from_min_max(
                Pos2::new(screen.min.x + r.min.x / scale.x, screen.min.y + r.min.y / scale.y),
                Pos2::new(screen.min.x + r.max.x / scale.x, screen.min.y + r.max.y / scale.y),
            )
        };
        let mut result: Option<Option<RectI>> = None;

        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
            let resp = ui.interact(screen, ui.id().with("overlay"), Sense::click_and_drag());
            let painter = ui.painter();
            sel.tiles.paint_all(painter, screen);
            let hover = ctx.input(|i| i.pointer.hover_pos());
            let hover_img = hover.map(to_img);

            if resp.drag_started() {
                sel.drag_from = ctx.input(|i| i.pointer.press_origin()).map(to_img);
            }
            let img_bounds = RectI::new(0, 0, sel.tiles.w as i32, sel.tiles.h as i32);
            let highlight: RectI = match (sel.drag_from, hover_img) {
                (Some(a), Some(b)) => {
                    let r = Rect::from_two_pos(a, b);
                    RectI::new(r.min.x as i32, r.min.y as i32, (r.width() as i32).max(1), (r.height() as i32).max(1))
                }
                (_, Some(p)) => sel.windows.iter().find(|w| w.contains(p.x as i32, p.y as i32)).copied().unwrap_or(img_bounds),
                _ => img_bounds,
            };
            let hl = to_scr(Rect::from_min_size(Pos2::new(highlight.x as f32, highlight.y as f32), Vec2::new(highlight.w as f32, highlight.h as f32)));

            let dim = Color32::from_black_alpha(110);
            painter.rect_filled(Rect::from_min_max(screen.min, Pos2::new(screen.max.x, hl.min.y)), 0.0, dim);
            painter.rect_filled(Rect::from_min_max(Pos2::new(screen.min.x, hl.max.y), screen.max), 0.0, dim);
            painter.rect_filled(Rect::from_min_max(Pos2::new(screen.min.x, hl.min.y), Pos2::new(hl.min.x, hl.max.y)), 0.0, dim);
            painter.rect_filled(Rect::from_min_max(Pos2::new(hl.max.x, hl.min.y), Pos2::new(screen.max.x, hl.max.y)), 0.0, dim);
            painter.rect_stroke(hl, 0.0, Stroke::new(2.0_f32, SELECT), StrokeKind::Outside);
            let label = format!("{} × {}", highlight.w, highlight.h);
            let lp = Pos2::new(hl.min.x, (hl.min.y - 26.0).max(screen.min.y + 2.0));
            let galley = painter.layout_no_wrap(label, egui::FontId::proportional(14.0), Color32::WHITE);
            painter.rect_filled(Rect::from_min_size(lp, galley.size() + Vec2::new(12.0, 6.0)), 4.0, SELECT.gamma_multiply(0.9));
            painter.galley(lp + Vec2::new(6.0, 3.0), galley, Color32::WHITE);

            if let (Some(p), Some(pi)) = (hover, hover_img) {
                let line = Stroke::new(1.0_f32, Color32::from_white_alpha(120));
                painter.line_segment([Pos2::new(screen.min.x, p.y), Pos2::new(screen.max.x, p.y)], line);
                painter.line_segment([Pos2::new(p.x, screen.min.y), Pos2::new(p.x, screen.max.y)], line);
                let n = 15.0;
                let src = Rect::from_center_size(Pos2::new(pi.x.floor() + 0.5, pi.y.floor() + 0.5), Vec2::splat(n));
                let mut mpos = p + Vec2::new(24.0, 24.0);
                let msize = Vec2::new(135.0, 135.0);
                if mpos.x + msize.x > screen.max.x {
                    mpos.x = p.x - 24.0 - msize.x;
                }
                if mpos.y + msize.y + 22.0 > screen.max.y {
                    mpos.y = p.y - 24.0 - msize.y - 22.0;
                }
                let mrect = Rect::from_min_size(mpos, msize);
                painter.rect_filled(mrect, 0.0, Color32::BLACK);
                sel.tiles.paint(painter, src, mrect);
                let cell = msize.x / n;
                let c = Rect::from_center_size(mrect.center(), Vec2::splat(cell));
                painter.rect_stroke(c, 0.0, Stroke::new(1.0_f32, ACCENT), StrokeKind::Outside);
                painter.rect_stroke(mrect, 0.0, Stroke::new(2.0_f32, Color32::WHITE), StrokeKind::Outside);
                let info = format!("{}, {}", pi.x as i32, pi.y as i32);
                let ir = Rect::from_min_size(Pos2::new(mrect.min.x, mrect.max.y + 2.0), Vec2::new(msize.x, 20.0));
                painter.rect_filled(ir, 0.0, Color32::from_black_alpha(200));
                painter.text(ir.center(), egui::Align2::CENTER_CENTER, info, egui::FontId::monospace(12.0), Color32::WHITE);
            }

            let text = format!("{}  ·  Ziehen = Bereich  ·  Klicken = Fenster  ·  Esc = Abbrechen", sel.mode.title());
            let g = painter.layout_no_wrap(text, egui::FontId::proportional(15.0), Color32::WHITE);
            let br = Rect::from_center_size(Pos2::new(screen.center().x, screen.min.y + 30.0), g.size() + Vec2::new(28.0, 14.0));
            painter.rect_filled(br, 8.0, Color32::from_black_alpha(200));
            painter.galley(br.min + Vec2::new(14.0, 7.0), g, Color32::WHITE);

            if resp.drag_stopped() || resp.clicked() {
                let r = if resp.drag_stopped() && highlight.w > 3 && highlight.h > 3 {
                    highlight
                } else if resp.drag_stopped() {
                    img_bounds
                } else {
                    highlight
                };
                result = Some(r.intersect(&img_bounds));
            }
        });

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            result = Some(None);
        }
        if let Some(choice) = result {
            let Phase::Select(sel) = std::mem::replace(&mut self.phase, Phase::Idle) else { return };
            match choice {
                Some(r) => self.finish_selection(ctx, sel, r),
                None => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                    worker::restore_window(self.hwnd.unwrap_or(0), sel.saved);
                    self.status = "Aufnahme abgebrochen.".into();
                }
            }
        }
        ctx.request_repaint();
    }

    fn recording_ui(&mut self, ctx: &egui::Context) {
        let Phase::Recording { stop, frames } = &self.phase else { return };
        let (stop, frames) = (stop.clone(), *frames);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(PANEL).inner_margin(16.0)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                let t = ui.input(|i| i.time);
                let a = (0.5 + 0.5 * (t * 4.0).sin()) as f32;
                ui.painter().circle_filled(r.center(), 6.0, ACCENT.gamma_multiply(0.4 + 0.6 * a));
                ui.label(egui::RichText::new("Panorama-Aufnahme läuft").strong().size(17.0));
            });
            ui.add_space(4.0);
            ui.label("Jetzt im gewählten Bereich langsam scrollen.");
            ui.label(format!("{frames} Bilder aufgenommen"));
            ui.add_space(8.0);
            let b = egui::Button::new(egui::RichText::new("Fertig").size(16.0).color(Color32::WHITE)).fill(ACCENT).min_size(Vec2::new(120.0, 34.0));
            ui.horizontal(|ui| {
                if ui.add(b).clicked() {
                    stop.store(true, Ordering::Relaxed);
                }
                ui.label(egui::RichText::new("oder Enter / Esc").weak());
            });
        });
        ctx.request_repaint();
    }

    // ------------------------------------------------------------ main UI

    fn toolbar(&mut self, ctx: &egui::Context) {
        // Leave room for the capture controls, all tool tiles and the fixed actions.
        // On narrower windows, move the tools to their own row rather than letting
        // them consume the space reserved for save/copy and history controls.
        let compact = ctx.screen_rect().width() < 1400.0;
        egui::TopBottomPanel::top("toolbar")
            .exact_height(if compact { 160.0 } else { 78.0 })
            .frame(egui::Frame::new().fill(BAR).inner_margin(egui::Margin::symmetric(10, 6)))
            .show(ctx, |ui| {
                ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 64.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    self.capture_controls(ui);
                    if !compact {
                        ui.separator();
                        self.tool_tiles(ui);
                        ui.separator();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.toolbar_actions(ui, ctx));
                });
                if compact {
                    ui.separator();
                    egui::ScrollArea::horizontal()
                        .id_salt("compact_tools")
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                self.tool_tiles(ui);
                            });
                        });
                }
            });
    }

    fn capture_controls(&mut self, ui: &mut egui::Ui) {
        if capture_button(ui, matches!(self.phase, Phase::Idle)).clicked() {
            self.start_capture();
        }
        ui.vertical(|ui| {
            ui.add_space(6.0);
            ui.label(egui::RichText::new("Art").small().weak());
            egui::ComboBox::from_id_salt("mode")
                .width(150.0)
                .selected_text(self.mode.title())
                .show_ui(ui, |ui| {
                    for m in [Mode::Area, Mode::FullScreen, Mode::ScrollAuto, Mode::ScrollManual] {
                        ui.selectable_value(&mut self.mode, m, m.title());
                    }
                });
        });
    }

    fn tool_tiles(&mut self, ui: &mut egui::Ui) {
        for t in Tool::ALL {
            let st = self.editor.style(t);
            if tool_tile(ui, t, self.editor.tool == t, &st).clicked() {
                self.editor.set_tool(t);
                self.tab = RightTab::Props;
            }
        }
    }

    fn toolbar_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.button("Info").on_hover_text("Über Screeny").clicked() {
            self.about_open = true;
        }
        let has = self.current.is_some();
        if ui.add_enabled(has, egui::Button::new("Speichern …")).on_hover_text("Strg+S").clicked() {
            self.export_open = true;
        }
        if ui.add_enabled(has, egui::Button::new("Kopieren")).on_hover_text("Bild mit Markierungen kopieren (Strg+C)").clicked() {
            self.copy_current();
        }
        ui.separator();
        let (can_undo, can_redo) = self.current_shot().map(|s| (s.can_undo(), s.can_redo())).unwrap_or((false, false));
        let redo = ui.add_enabled(can_redo, egui::Button::new("⟳")).on_hover_text("Wiederholen (Strg+Y)").clicked();
        let undo = ui.add_enabled(can_undo, egui::Button::new("⟲")).on_hover_text("Rückgängig (Strg+Z)").clicked();
        if let Some(i) = self.current.filter(|_| undo || redo) {
            if undo {
                self.shots[i].undo();
            } else {
                self.shots[i].redo();
            }
            self.editor.after_history(ctx, &mut self.shots[i]);
        }
    }

    fn right_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("props")
            .exact_width(280.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(12.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.tab, RightTab::Props, egui::RichText::new("Eigenschaften").strong());
                    ui.selectable_value(&mut self.tab, RightTab::Capture, egui::RichText::new("Aufnahme").strong());
                });
                ui.separator();
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.tab {
                    RightTab::Props => {
                        let i = self.current.filter(|i| *i < self.shots.len());
                        let shot = match i {
                            Some(i) => Some(&mut self.shots[i]),
                            None => None,
                        };
                        self.editor.properties(ui, shot);
                    }
                    RightTab::Capture => self.capture_settings(ui),
                });
            });
    }

    fn capture_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("AUSWAHL").small().strong().weak());
        ui.add_space(4.0);
        for m in [Mode::Area, Mode::FullScreen, Mode::ScrollAuto, Mode::ScrollManual] {
            if mode_card(ui, m, self.mode == m).clicked() {
                self.mode = m;
            }
            ui.add_space(4.0);
        }
        ui.add_space(10.0);
        ui.label(egui::RichText::new("OPTIONEN").small().strong().weak());
        ui.add_space(2.0);
        match self.mode {
            Mode::ScrollAuto => {
                ui.checkbox(&mut self.from_top, "Zuerst ganz nach oben scrollen");
                ui.horizontal(|ui| {
                    ui.label("Mausrad-Schritte pro Bild");
                    ui.add(egui::DragValue::new(&mut self.notches).range(1..=10));
                });
                ui.horizontal(|ui| {
                    ui.label("Wartezeit nach Scrollen");
                    ui.add(egui::DragValue::new(&mut self.pause_ms).range(100..=3000).suffix(" ms").speed(10));
                });
            }
            Mode::ScrollManual => {
                ui.label(egui::RichText::new("Nach dem Wählen langsam scrollen. Mit «Fertig», Enter oder Esc beenden.").weak());
            }
            _ => {
                ui.checkbox(&mut self.cursor, "Mauszeiger aufnehmen");
                ui.horizontal(|ui| {
                    ui.label("Verzögerung");
                    ui.add(egui::Slider::new(&mut self.delay_s, 0..=10).suffix(" s"));
                });
            }
        }
        ui.checkbox(&mut self.clipboard, "In Zwischenablage kopieren");
        if ui.checkbox(&mut self.autosave, "Automatisch speichern").changed() {
            self.save_recent_settings();
        }
        if self.autosave {
            ui.label(egui::RichText::new(self.folder.to_string_lossy()).small().weak());
            if ui.small_button("Ordner ändern …").clicked() {
                if let Some(f) = rfd::FileDialog::new().set_directory(&self.folder).pick_folder() {
                    self.folder = f;
                    self.save_recent_settings();
                }
            }
        }
        ui.add_space(10.0);
        if ui.button("Druck-Taste und Infobereich …").clicked() {
            self.desktop_autostart = None;
            self.desktop_dialog = Some(self.prefs);
        }
        let hk = match (self.prefs.hotkey, self.hotkey_ok) {
            (false, _) => "Druck-Taste ausgeschaltet.",
            (true, Some(true)) => "Druck-Taste startet die Aufnahme.",
            (true, Some(false)) => "Druck-Taste derzeit nicht verfügbar.",
            (true, None) => "Druck-Taste wird eingerichtet …",
        };
        ui.label(egui::RichText::new(hk).small().weak());
    }

    fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about_open { return; }
        let mut open = true;
        let mut close = false;
        egui::Window::new("Über Screeny")
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false).resizable(false).default_width(320.0)
            .show(ctx, |ui| {
                ui.heading("Screeny");
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.label("Bildschirmaufnahmen und Bildbearbeitung für Windows");
                ui.add_space(8.0);
                ui.label(egui::RichText::new("abartiggut GmbH").strong());
                ui.label("Screeny wurde ursprünglich von abartiggut GmbH entwickelt.");
                ui.label("GPLv3 (nur Version 3). Ohne Gewährleistung, soweit gesetzlich zulässig.");
                ui.hyperlink_to("Lizenz und Weitergabe", "https://www.gnu.org/licenses/gpl-3.0.html");
                ui.hyperlink_to("abartiggut.ch", "https://abartiggut.ch/");
                ui.add_space(8.0);
                close = ui.button("Schliessen").clicked();
            });
        self.about_open = open && !close && !ctx.input(|i| i.key_pressed(egui::Key::Escape));
    }

    fn desktop_settings_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.desktop_dialog else { return };
        if self.desktop_autostart.is_none() {
            self.desktop_autostart = Some(crate::desktop::autostart_enabled().unwrap_or(false));
        }
        let autostart_before = self.desktop_autostart.unwrap_or(false);
        let mut autostart = autostart_before;
        let mut apply = false;
        let mut cancel = false;
        let mut windows_settings = false;
        egui::Window::new("Druck-Taste und Infobereich")
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false).resizable(false).default_width(360.0)
            .show(ctx, |ui| {
                ui.label("Lege fest, wie Screeny unter Windows bereitbleibt.");
                ui.add_space(6.0);
                ui.checkbox(&mut draft.hotkey, "Druck-Taste für Screeny verwenden");
                ui.checkbox(&mut draft.tray, "Beim Schliessen im Infobereich bleiben");
                ui.checkbox(&mut autostart, "Mit Windows starten")
                    .on_hover_text("Startet Screeny nach deiner Windows-Anmeldung direkt im Infobereich.");
                ui.label(egui::RichText::new("Über das Screeny-Symbol kannst du das Fenster öffnen oder Screeny ganz beenden.").weak());
                if self.prefs.hotkey && self.hotkey_ok == Some(false) {
                    ui.label(egui::RichText::new("Druck-Taste nicht übernommen. «Übernehmen» prüft die Belegung erneut.").weak());
                }
                windows_settings = ui.link("Windows-Tastatureinstellungen öffnen").clicked();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    apply = ui.button("Übernehmen").clicked();
                    cancel = ui.button("Abbrechen").clicked();
                });
            });
        if windows_settings {
            self.open_windows_keyboard_settings();
        }
        if apply {
            match crate::desktop::autostart_enabled() {
                Ok(current) if current != autostart => {
                    if let Err(e) = crate::desktop::set_autostart(autostart) {
                        self.status = format!("Windows-Autostart konnte nicht geändert werden: {e}");
                        self.desktop_dialog = None;
                        return;
                    }
                }
                Err(e) if autostart != autostart_before => {
                    self.status = format!("Windows-Autostart konnte nicht gelesen werden: {e}");
                    self.desktop_dialog = None;
                    return;
                }
                _ => {}
            }
            self.prefs = draft;
            self.hotkey_ok = None;
            let configured = self.desktop.as_ref().is_some_and(|d| d.configure(draft));
            if let Err(e) = draft.save() {
                self.status = format!("Einstellungen konnten nicht gespeichert werden: {e}");
            } else if !configured {
                self.hotkey_ok = Some(false);
                self.status = "Windows-Integration für Screeny ist nicht verfügbar.".into();
            }
            self.desktop_dialog = None;
        } else if cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.desktop_dialog = None;
        } else {
            self.desktop_autostart = Some(autostart);
            self.desktop_dialog = Some(draft);
        }
    }

    fn open_windows_keyboard_settings(&mut self) {
        if let Err(e) = crate::desktop::open_windows_keyboard_settings() {
            self.status = format!("Windows-Tastatureinstellungen konnten nicht geöffnet werden: {e}");
        }
    }

    fn print_screen_conflict_dialog(&mut self, ctx: &egui::Context) {
        let windows_claim = !crate::desktop::print_screen_available_to_apps();
        let (mut take, mut retry, mut keep, mut settings) = (false, false, false, false);
        egui::Modal::new(egui::Id::new("print_screen_conflict")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(if windows_claim { "Druck-Taste übernehmen?" } else { "Druck-Taste ist belegt" });
            ui.add_space(6.0);
            if windows_claim {
                ui.label("Windows hat die Druck-Taste nicht für Screeny freigegeben. Soll Screeny die Druck-Taste fürs Snipping Tool in deinem Windows-Konto ausschalten und sie selbst verwenden?");
                ui.label("Das Snipping Tool bleibt über Windows + Umschalt + S erreichbar. Den Schalter kannst du in Windows jederzeit wieder einschalten.");
            } else {
                ui.label("Windows gibt die Taste nicht frei. Schalte die Druck-Taste in der anderen Screenshot-App aus oder beende die App. Screeny beendet keine anderen Programme.");
            }
            settings = ui.link("Windows-Tastatureinstellungen öffnen").clicked();
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if windows_claim {
                    take = ui.button("Ja, Druck-Taste übernehmen").clicked();
                } else {
                    retry = ui.button("Erneut prüfen").clicked();
                }
                keep = ui.button("Nicht übernehmen").clicked();
            });
        });
        if settings {
            self.open_windows_keyboard_settings();
        }
        if take {
            match crate::desktop::disable_windows_snipping_shortcut() {
                Ok(()) => {
                    if !self.desktop.as_ref().is_some_and(|d| d.configure(self.prefs)) {
                        self.status = "Windows-Schalter ausgeschaltet, Screeny konnte die Taste nicht anfragen.".into();
                    } else {
                        self.status = "Windows-Schalter ausgeschaltet. Screeny prüft jetzt die Druck-Taste.".into();
                    }
                    // If another app still owns the key, show the separate retry dialog.
                    self.hotkey_ok = None;
                    self.hotkey_offer = false;
                }
                Err(e) => {
                    self.status = format!("Der Windows-Schalter konnte nicht geändert werden: {e}");
                    self.open_windows_keyboard_settings();
                    self.hotkey_offer = false;
                }
            }
        } else if retry {
            if self.desktop.as_ref().is_some_and(|d| d.configure(self.prefs)) {
                self.status = "Screeny prüft die Druck-Taste erneut.".into();
            }
        } else if keep || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.hotkey_offer = false;
            self.prefs.hotkey = false;
            self.hotkey_ok = Some(false);
            if let Some(d) = &self.desktop { d.configure(self.prefs); }
            self.status = match self.prefs.save() {
                Ok(()) => "Druck-Taste nicht übernommen.".into(),
                Err(e) => format!("Einstellungen konnten nicht gespeichert werden: {e}"),
            };
        }
    }

    fn tray(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(12, 5)))
            .show(ctx, |ui| {
                let text = match &self.phase {
                    Phase::Busy(s) => s.clone(),
                    _ => self.status.clone(),
                };
                ui.horizontal(|ui| {
                    if matches!(self.phase, Phase::Busy(_)) {
                        ui.spinner();
                    }
                    ui.label(text);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(i) = self.current.filter(|i| *i < self.shots.len()) {
                            let pct = (self.editor.fit_k(Vec2::splat(1.0), Vec2::splat(1.0), 1.0) * 100.0).round();
                            if ui.small_button("+").clicked() {
                                self.editor.zoom = Some((self.editor.zoom.unwrap_or(1.0) * 1.25).min(8.0));
                            }
                            if ui.small_button("−").clicked() {
                                self.editor.zoom = Some((self.editor.zoom.unwrap_or(1.0) / 1.25).max(0.05));
                            }
                            if ui.selectable_label(self.editor.zoom == Some(1.0), "100 %").clicked() {
                                self.editor.zoom = Some(1.0);
                            }
                            if ui.selectable_label(self.editor.zoom.is_none(), "Einpassen").clicked() {
                                self.editor.zoom = None;
                            }
                            if self.editor.zoom.is_some() {
                                ui.label(egui::RichText::new(format!("{pct} %")).weak());
                            }
                            let s = &self.shots[i];
                            ui.label(egui::RichText::new(format!("{} × {}", s.doc.base.w, s.doc.base.h)).weak());
                        }
                    });
                });
            });

        egui::TopBottomPanel::bottom("tray")
            .exact_height(112.0)
            .frame(egui::Frame::new().fill(Color32::from_rgb(27, 28, 32)).inner_margin(8.0))
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(TRAY_ACTION_SIZE.x);
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.label(egui::RichText::new("Letzte Aufnahmen").small().weak());
                        if tray_button(ui, "Öffnen …", true).clicked() {
                            self.open_file(ctx);
                        }
                        if tray_button(ui, "Einfügen", true).on_hover_text("Bild aus der Zwischenablage (Strg+V)").clicked() {
                            self.paste(ctx);
                        }
                        if tray_button(ui, "Entfernen", self.current.is_some()).clicked() {
                            if let Some(i) = self.current.take() {
                                let removed = self.shots.remove(i);
                                if let Some(path) = removed.saved_to {
                                    if let Some(Err(e)) = self.history.as_mut().map(|h| h.forget(&path)) {
                                        self.recent_error(e);
                                    }
                                }
                                self.current = if self.shots.is_empty() { None } else { Some(i.min(self.shots.len() - 1)) };
                                self.editor.reset_for_new_shot();
                            }
                        }
                    });
                    egui::ScrollArea::horizontal()
                        .id_salt("recent_shots")
                        .max_height(92.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            let mut pick = None;
                            let mut copy = None;
                            let gen = self.editor.generation;
                            let dragging = ctx.input(|i| i.pointer.primary_down());
                            let cur = self.current;
                            for i in (0..self.shots.len()).rev() {
                                let s = &mut self.shots[i];
                                let g = if cur == Some(i) && !dragging { gen } else { s.thumb.as_ref().map(|t| t.1).unwrap_or(gen) };
                                let tex = s.thumb(ctx, g).clone();
                                let (r, resp) = ui.allocate_exact_size(Vec2::new(128.0, 88.0), Sense::click());
                                let sel = cur == Some(i);
                                ui.painter().rect_filled(r, 4.0, Color32::from_rgb(40, 42, 48));
                                let fit = fit_rect(tex.size_vec2(), r.shrink(5.0));
                                ui.painter().image(tex.id(), fit, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                                let st = if sel { Stroke::new(2.0_f32, ACCENT) } else { Stroke::new(1.0_f32, Color32::from_gray(70)) };
                                ui.painter().rect_stroke(r, 4.0, st, StrokeKind::Inside);
                                resp.context_menu(|ui| {
                                    if ui.button("Bild kopieren").clicked() {
                                        copy = Some(i);
                                        ui.close_menu();
                                    }
                                });
                                if resp.on_hover_text(format!("{} – {} × {} {}", s.label, s.doc.base.w, s.doc.base.h, s.note)).clicked() {
                                    pick = Some(i);
                                }
                            }
                            if let Some(i) = copy { self.copy_shot(i); }
                            if self.shots.is_empty() {
                                ui.label(egui::RichText::new("Noch leer").weak());
                            }
                            if pick.is_some() && pick != self.current {
                                self.current = pick;
                                self.editor.reset_for_new_shot();
                            }
                        });
                    });
                });
            });
    }

    fn central(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(0.0)).show(ctx, |ui| {
            match self.current.filter(|i| *i < self.shots.len()) {
                Some(i) => {
                    if self.editor.canvas(ui, &mut self.shots[i]) {
                        self.copy_shot(i);
                    }
                }
                None => empty_state(ui),
            }
        });
    }

    fn global_keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let (copy, save, paste) = ctx.input(|i| {
            (
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.modifiers.command && i.key_pressed(egui::Key::S),
                i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))) || (i.modifiers.command && i.key_pressed(egui::Key::V)),
            )
        });
        if copy {
            self.copy_current();
        }
        if save && self.current.is_some() {
            self.export_open = true;
            return;
        }
        if paste {
            self.paste(ctx);
        }
        if let Some(i) = self.current.filter(|i| *i < self.shots.len()) {
            self.editor.keys(ctx, &mut self.shots[i]);
        }
    }
}

impl eframe::App for ScreenyApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.hwnd.is_none() {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = frame.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    let h = w.hwnd.get();
                    self.hwnd = Some(h);
                    if self.screenshot.is_none() {
                        self.desktop = Desktop::start(h, self.link.clone(), self.hidden_to_tray.clone());
                        if let Some(d) = &self.desktop {
                            if !d.configure(Preferences {
                                tray: self.prefs.tray || self.pending_tray_start.is_some(),
                                ..self.prefs
                            }) {
                                self.hotkey_ok = Some(false);
                            }
                        } else {
                            self.hotkey_ok = Some(false);
                        }
                    }
                }
            }
        }
        self.handle_messages(ctx);
        if let Some((style, painted, started)) = self.pending_tray_start {
            // Ignore repeat layout passes of the same first frame: eframe
            // still has to show that frame before we can safely hide it.
            if !painted || ctx.output(|o| o.num_completed_passes != 0)
                || (self.hotkey_ok.is_none() && started.elapsed() < std::time::Duration::from_secs(3))
            {
                self.pending_tray_start = Some((style, true, started));
                ctx.request_repaint_after(std::time::Duration::from_millis(40));
                return;
            }
            self.finish_tray_start(self.tray_ok);
            if self.tray_ok {
                return;
            }
            self.status = "Autostart im Infobereich war nicht möglich. Screeny wurde als Fenster geöffnet.".into();
        }
        if !self.exiting && self.prefs.tray && self.tray_ok && matches!(self.phase, Phase::Idle)
            && ctx.input(|i| i.viewport().close_requested())
        {
            if let Some(h) = self.hwnd {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hidden_to_tray.store(true, Ordering::Relaxed);
                capture::hide_window(h);
                return;
            }
        }
        match self.phase {
            Phase::Select(_) => self.overlay(ctx),
            Phase::Recording { .. } => self.recording_ui(ctx),
            _ => {
                if !self.export_open && !self.about_open && self.desktop_dialog.is_none() && !self.hotkey_offer {
                    self.global_keys(ctx);
                }
                self.toolbar(ctx);
                self.right_panel(ctx);
                self.tray(ctx);
                self.central(ctx);
                if self.export_open {
                    self.export_dialog(ctx);
                } else if self.about_open {
                    self.about_dialog(ctx);
                } else if matches!(self.phase, Phase::Idle) {
                    if self.hotkey_offer && self.desktop_dialog.is_none() {
                        self.print_screen_conflict_dialog(ctx);
                    } else {
                        self.desktop_settings_dialog(ctx);
                    }
                }
            }
        }
        if matches!(self.phase, Phase::Busy(_)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.screenshot_step(ctx);
    }
}

impl ScreenyApp {
    fn screenshot_step(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        self.frame_no += 1;
        ctx.request_repaint();
        if self.frame_no == 120 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let images: Vec<Arc<egui::ColorImage>> = ctx.input(|i| {
            i.raw
                .events
                .iter()
                .filter_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None })
                .collect()
        });
        if let Some(ci) = images.first() {
            let mut img = Img::new(ci.size[0], ci.size[1]);
            for (dst, c) in img.px.chunks_exact_mut(4).zip(ci.pixels.iter()) {
                dst.copy_from_slice(&c.to_srgba_unmultiplied());
                dst[3] = 255;
            }
            if let Err(e) = img.save_png(&path) {
                eprintln!("screenshot: {e}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.frame_no > 900 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

// ---------------------------------------------------------------- helpers

fn copy_to_clipboard(img: &Img) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_image(arboard::ImageData { width: img.w, height: img.h, bytes: std::borrow::Cow::Borrowed(&img.px) }).map_err(|e| e.to_string())
}

fn fit_rect(size: Vec2, into: Rect) -> Rect {
    let k = (into.width() / size.x).min(into.height() / size.y);
    Rect::from_center_size(into.center(), size * k)
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.8);
    v.hyperlink_color = ACCENT;
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        s.visuals = v;
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(10.0, 5.0);
    });
}

const TRAY_ACTION_SIZE: Vec2 = Vec2::new(108.0, 22.0);

fn tray_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(enabled, egui::Button::new(egui::RichText::new(label).small()).min_size(TRAY_ACTION_SIZE))
}

fn tool_tile(ui: &mut egui::Ui, t: Tool, active: bool, st: &crate::doc::Style) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(62.0, 62.0), Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(r, 6.0, Color32::from_rgb(64, 44, 44));
        p.rect_stroke(r, 6.0, Stroke::new(1.5_f32, ACCENT), StrokeKind::Inside);
    } else if resp.hovered() {
        p.rect_filled(r, 6.0, Color32::from_rgb(52, 54, 60));
    }
    let icon = Rect::from_center_size(egui::pos2(r.center().x, r.min.y + 22.0), Vec2::splat(26.0));
    let col = if active { ACCENT } else { Color32::from_gray(205) };
    draw_tool_icon(p, t, icon, col, st);
    p.text(
        egui::pos2(r.center().x, r.max.y - 11.0),
        egui::Align2::CENTER_CENTER,
        t.name(),
        egui::FontId::proportional(10.5),
        if active { Color32::WHITE } else { Color32::from_gray(170) },
    );
    resp.on_hover_text(t.hint())
}

fn mode_card(ui: &mut egui::Ui, m: Mode, active: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 52.0), Sense::click());
    let p = ui.painter();
    let fill = if active {
        Color32::from_rgb(58, 40, 40)
    } else if resp.hovered() {
        Color32::from_rgb(44, 46, 52)
    } else {
        Color32::from_rgb(38, 40, 45)
    };
    p.rect_filled(r, 6.0, fill);
    if active {
        p.rect_stroke(r, 6.0, Stroke::new(1.5_f32, ACCENT), StrokeKind::Inside);
    }
    let icon = Rect::from_center_size(Pos2::new(r.min.x + 28.0, r.center().y), Vec2::new(28.0, 28.0));
    draw_icon(p, m, icon, if active { ACCENT } else { Color32::from_gray(190) });
    p.text(Pos2::new(r.min.x + 54.0, r.min.y + 17.0), egui::Align2::LEFT_CENTER, m.title(), egui::FontId::proportional(14.5), Color32::WHITE);
    p.text(Pos2::new(r.min.x + 54.0, r.min.y + 36.0), egui::Align2::LEFT_CENTER, m.hint(), egui::FontId::proportional(11.5), Color32::from_gray(150));
    resp
}

fn draw_icon(p: &egui::Painter, m: Mode, r: Rect, c: Color32) {
    let st = Stroke::new(2.0_f32, c);
    match m {
        Mode::Area => {
            let b = r.shrink(3.0);
            let pts = [b.left_top(), b.right_top(), b.right_bottom(), b.left_bottom(), b.left_top()];
            for w in pts.windows(2) {
                p.add(egui::Shape::dashed_line(&[w[0], w[1]], st, 4.0, 3.0));
            }
            for c2 in [b.left_top(), b.right_top(), b.right_bottom(), b.left_bottom()] {
                p.rect_filled(Rect::from_center_size(c2, Vec2::splat(5.0)), 0.0, c);
            }
        }
        Mode::FullScreen => {
            let s = Rect::from_min_max(r.min + Vec2::new(1.0, 3.0), Pos2::new(r.max.x - 1.0, r.max.y - 8.0));
            p.rect_stroke(s, 2.0, st, StrokeKind::Inside);
            p.line_segment([Pos2::new(r.center().x, s.max.y), Pos2::new(r.center().x, r.max.y - 3.0)], st);
            p.line_segment([Pos2::new(r.center().x - 7.0, r.max.y - 2.0), Pos2::new(r.center().x + 7.0, r.max.y - 2.0)], st);
        }
        Mode::ScrollAuto | Mode::ScrollManual => {
            let page = Rect::from_min_max(r.min + Vec2::new(4.0, 0.0), Pos2::new(r.max.x - 9.0, r.max.y));
            p.rect_stroke(page, 2.0, st, StrokeKind::Inside);
            for i in 0..3 {
                let y = page.min.y + 7.0 + i as f32 * 6.0;
                p.line_segment([Pos2::new(page.min.x + 4.0, y), Pos2::new(page.max.x - 4.0, y)], Stroke::new(1.5_f32, c.gamma_multiply(0.7)));
            }
            let x = r.max.x - 3.0;
            p.line_segment([Pos2::new(x, r.min.y + 4.0), Pos2::new(x, r.max.y - 3.0)], st);
            p.line_segment([Pos2::new(x - 4.0, r.max.y - 8.0), Pos2::new(x, r.max.y - 3.0)], st);
            p.line_segment([Pos2::new(x + 4.0, r.max.y - 8.0), Pos2::new(x, r.max.y - 3.0)], st);
            if m == Mode::ScrollManual {
                p.line_segment([Pos2::new(x - 4.0, r.min.y + 9.0), Pos2::new(x, r.min.y + 4.0)], st);
                p.line_segment([Pos2::new(x + 4.0, r.min.y + 9.0), Pos2::new(x, r.min.y + 4.0)], st);
            }
        }
    }
}

fn capture_button(ui: &mut egui::Ui, enabled: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(96.0, 64.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let center = Pos2::new(r.center().x, r.min.y + 24.0);
    let c = if !enabled {
        Color32::from_gray(90)
    } else if resp.hovered() {
        Color32::from_rgb(245, 95, 82)
    } else {
        ACCENT
    };
    p.circle_filled(center, 20.0, c);
    p.circle_stroke(center, 20.0, Stroke::new(2.5_f32, Color32::from_white_alpha(40)));
    p.circle_filled(center, 7.0, Color32::from_white_alpha(230));
    p.text(
        Pos2::new(r.center().x, r.max.y - 8.0),
        egui::Align2::CENTER_CENTER,
        if enabled { "Aufnehmen" } else { "läuft …" },
        egui::FontId::proportional(12.5),
        Color32::WHITE,
    );
    resp.on_hover_text("Neue Aufnahme (Druck-Taste)")
}

fn empty_state(ui: &mut egui::Ui) {
    let r = ui.available_rect_before_wrap();
    let p = ui.painter();
    let c = r.center();
    let page = Rect::from_center_size(c - Vec2::new(0.0, 60.0), Vec2::new(120.0, 150.0));
    p.rect_filled(page, 8.0, Color32::from_rgb(34, 36, 41));
    p.rect_stroke(page, 8.0, Stroke::new(1.5_f32, Color32::from_gray(80)), StrokeKind::Inside);
    for i in 0..6 {
        let y = page.min.y + 22.0 + i as f32 * 18.0;
        let w = if i % 3 == 2 { 50.0 } else { 84.0 };
        p.rect_filled(Rect::from_min_size(Pos2::new(page.min.x + 18.0, y), Vec2::new(w, 7.0)), 3.0, Color32::from_gray(70));
    }
    let frame = page.expand2(Vec2::new(16.0, -30.0));
    p.add(egui::Shape::dashed_line(&[frame.left_top(), frame.right_top(), frame.right_bottom(), frame.left_bottom(), frame.left_top()], Stroke::new(2.0_f32, SELECT), 6.0, 4.0));
    p.text(c + Vec2::new(0.0, 40.0), egui::Align2::CENTER_CENTER, "Noch keine Aufnahme", egui::FontId::proportional(20.0), Color32::WHITE);
    p.text(
        c + Vec2::new(0.0, 68.0),
        egui::Align2::CENTER_CENTER,
        "Oben links «Aufnehmen» klicken, ein Bild öffnen oder mit Strg+V einfügen.",
        egui::FontId::proportional(13.0),
        Color32::from_gray(160),
    );
    p.text(
        c + Vec2::new(0.0, 88.0),
        egui::Align2::CENTER_CENTER,
        "Danach mit Pfeil, Text, Nummern, Unschärfe und mehr beschriften.",
        egui::FontId::proportional(13.0),
        Color32::from_gray(160),
    );
}


#[cfg(test)]
mod layout_tests {
    use super::*;

    fn label_rect(shapes: &[egui::epaint::ClippedShape], label: &str) -> Rect {
        fn search(shape: &egui::Shape, label: &str) -> Option<Rect> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| search(s, label)),
                _ => None,
            }
        }
        shapes.iter().find_map(|s| search(&s.shape, label))
            .unwrap_or_else(|| panic!("missing label: {label}"))
    }

    #[test]
    fn toolbar_and_properties_do_not_overlap_at_both_widths() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = ScreenyApp::new(&cc, Some(PathBuf::new()));
        for (width, compact) in [(1480.0, false), (1180.0, true), (1480.0, false)] {
            let out = ctx.run(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 660.0))),
                ..Default::default()
            }, |ctx| {
                app.toolbar(ctx);
                app.right_panel(ctx);
                app.tray(ctx);
                app.central(ctx);
            });
            let save = label_rect(&out.shapes, "Speichern …");
            let crop = label_rect(&out.shapes, Tool::Crop.name());
            let props = label_rect(&out.shapes, "Eigenschaften");
            assert!(save.left() >= 0.0 && save.right() <= width);
            assert!(crop.left() >= 0.0 && crop.right() <= width);
            assert!(props.top() > save.bottom().max(crop.bottom()));
            if compact {
                assert!(save.bottom() < crop.top(), "compact tools need a separate row");
            } else {
                assert!(crop.right() < save.left(), "wide toolbar needs space for actions");
            }
        }
    }

    #[test]
    fn preview_images_fit_vertically_above_the_status_bar() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = ScreenyApp::new(&cc, Some(PathBuf::new()));
        app.shots.push(editor::demo_shot(&ctx));
        for (w, h) in [(1480.0, 900.0), (1180.0, 660.0)] {
            let out = ctx.run(egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                ..Default::default()
            }, |ctx| {
                app.toolbar(ctx);
                app.right_panel(ctx);
                app.tray(ctx);
                app.central(ctx);
            });
            for shot in &app.shots {
                let id = shot.thumb.as_ref().unwrap().0.id();
                let (r, clip) = out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Mesh(m) if m.texture_id == id => Some((m.calc_bounds(), s.clip_rect)),
                    _ => None,
                }).expect("preview texture was not rendered");
                assert!(clip.y_range().contains(r.top()) && clip.y_range().contains(r.bottom()),
                    "preview at {w}×{h} is vertically clipped: {r:?} outside {clip:?}");
                assert!(r.bottom() < h - 28.0, "preview overlaps the status bar");
            }
        }
    }

    #[test]
    fn about_dialog_displays_version_and_publisher() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = ScreenyApp::new(&cc, Some(PathBuf::new()));
        app.about_open = true;
        let render = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1180.0, 700.0))),
            ..Default::default()
        };
        let _ = ctx.run(render(), |ctx| app.about_dialog(ctx));
        let out = ctx.run(render(), |ctx| app.about_dialog(ctx));
        let _ = label_rect(&out.shapes, concat!("Version ", env!("CARGO_PKG_VERSION")));
        let _ = label_rect(&out.shapes, "abartiggut GmbH");
        let _ = label_rect(&out.shapes, "abartiggut.ch");
    }

    #[test]
    fn tray_buttons_share_the_same_dimensions() {
        let ctx = egui::Context::default();
        style(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for (label, enabled) in [("Öffnen …", true), ("Einfügen", true), ("Entfernen", false)] {
                    assert_eq!(tray_button(ui, label, enabled).rect.size(), TRAY_ACTION_SIZE);
                }
            });
        });
    }
}
