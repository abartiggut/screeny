// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! Background jobs: taking the first screen picture, the automatic and the
//! manual scrolling capture. Each job reports back through a channel.

use crate::capture;
use crate::image::{Img, RectI};
use crate::stitch::{self, SAME_THRESHOLD};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

const PAUSE_AFTER_TOP_MS: u64 = 600;
const TOP_ATTEMPTS: usize = 30;
const RETRY_PAUSE_MS: u64 = 100;
const RETRIES: usize = 5;
const MANUAL_INTERVAL_MS: u64 = 160;
const MAX_FRAMES: usize = 100;
const CAPTURE_BYTES: usize = 240_000_000;
const HIDE_PAUSE_MS: u64 = 280;

pub enum Msg {
    Status(String),
    Shot { img: Img, monitor: RectI, windows: Vec<RectI>, saved: RectI },
    Done { img: Img, label: &'static str, note: String },
    Failed(String),
    Frames(usize),
    Hotkey,
    DesktopStatus { hotkey: bool, tray: bool },
    DesktopOpen,
    DesktopQuit,
}

#[derive(Clone)]
pub struct Link {
    pub tx: Sender<Msg>,
    pub ctx: eframe::egui::Context,
}

impl Link {
    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
    }
}

/// Hide our window, wait, take the picture of the monitor under the pointer.
pub fn grab_screen(link: Link, hwnd: isize, delay_s: u32, cursor: bool, full_screen: bool) {
    std::thread::spawn(move || {
        let saved = capture::window_rect(hwnd);
        capture::hide_window(hwnd);
        sleep(Duration::from_millis(HIDE_PAUSE_MS + delay_s as u64 * 1000));
        let mon = capture::monitor_at_cursor();
        let img = capture::grab(mon, cursor);
        let Some(img) = img else {
            capture::show_window(hwnd);
            link.send(Msg::Failed("Der Bildschirm konnte nicht aufgenommen werden.".into()));
            return;
        };
        if full_screen {
            capture::show_window(hwnd);
            link.send(Msg::Done { img, label: "Vollbild", note: String::new() });
            return;
        }
        let windows: Vec<RectI> = capture::visible_windows(hwnd)
            .into_iter()
            .filter_map(|r| r.intersect(&mon))
            .map(|r| RectI::new(r.x - mon.x, r.y - mon.y, r.w, r.h))
            .collect();
        // put our window on the monitor that was captured, so the overlay covers it
        let cx = saved.x + saved.w / 2;
        let cy = saved.y + saved.h / 2;
        if !mon.contains(cx, cy) {
            capture::place_window(hwnd, RectI::new(mon.x + 40, mon.y + 40, saved.w.min(mon.w - 80), saved.h.min(mon.h - 80)));
        }
        capture::show_window(hwnd);
        link.send(Msg::Shot { img, monitor: mon, windows, saved });
    });
}

/// Put the window back where it was once the overlay has closed.
pub fn restore_window(hwnd: isize, saved: RectI) {
    std::thread::spawn(move || {
        sleep(Duration::from_millis(300));
        capture::place_window(hwnd, saved);
        capture::show_window(hwnd);
    });
}

fn same(a: &Img, b: &Img) -> bool {
    stitch::similarity(a, b) >= SAME_THRESHOLD
}

fn finish(link: &Link, frames: Vec<Img>, label: &'static str, aborted: bool) {
    link.send(Msg::Status(format!("{} Bilder werden zusammengesetzt …", frames.len())));
    let l2 = link.clone();
    let result = stitch::stitch(&frames, &move |i, n| {
        if i % 5 == 0 {
            l2.send(Msg::Status(format!("Zusammensetzen: Bild {i} von {n}")));
        }
    });
    match result {
        Ok((img, rep)) => {
            let mut note = format!("{} Bilder zusammengesetzt", rep.frames_used);
            if rep.frames_skipped > 0 {
                note.push_str(&format!(", {} übersprungen", rep.frames_skipped));
            }
            if aborted {
                note.push_str(" (abgebrochen)");
            }
            link.send(Msg::Done { img, label, note });
        }
        Err(e) => link.send(Msg::Failed(e)),
    }
}

pub struct AutoScroll {
    pub region: RectI,
    pub saved: RectI,
    pub from_top: bool,
    pub notches: i32,
    pub pause_ms: u64,
}

/// Automatic scrolling capture: scroll with the mouse wheel inside the region,
/// grab after each step, stop when the picture no longer changes.
pub fn scroll_auto(link: Link, hwnd: isize, job: AutoScroll) {
    std::thread::spawn(move || {
        sleep(Duration::from_millis(200));
        capture::hide_window(hwnd);
        capture::place_window(hwnd, job.saved);
        sleep(Duration::from_millis(HIDE_PAUSE_MS + 150));
        let r = job.region;
        let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
        let old_cursor = capture::cursor_pos();
        let grab = || capture::grab(r, false);
        let mut aborted = false;

        let Some(mut last) = grab() else {
            capture::show_window(hwnd);
            link.send(Msg::Failed("Der Bereich konnte nicht aufgenommen werden.".into()));
            return;
        };
        if job.from_top {
            link.send(Msg::Status("Nach oben scrollen …".into()));
            for _ in 0..TOP_ATTEMPTS {
                if capture::key_down(capture::KEY_ESC) {
                    aborted = true;
                    break;
                }
                capture::wheel_at(cx, cy, -15);
                sleep(Duration::from_millis(job.pause_ms));
                let Some(now) = grab() else { break };
                let done = same(&last, &now);
                last = now;
                if done {
                    break;
                }
            }
            sleep(Duration::from_millis(PAUSE_AFTER_TOP_MS));
            if let Some(now) = grab() {
                last = now;
            }
        }
        let mut frames = vec![last.clone()];
        while !aborted {
            if capture::key_down(capture::KEY_ESC) {
                aborted = true;
                break;
            }
            capture::wheel_at(cx, cy, job.notches);
            sleep(Duration::from_millis(job.pause_ms));
            let Some(mut now) = grab() else { break };
            let mut tries = 0;
            while same(&last, &now) && tries < RETRIES {
                sleep(Duration::from_millis(RETRY_PAUSE_MS));
                match grab() {
                    Some(n) => now = n,
                    None => break,
                }
                tries += 1;
            }
            if same(&last, &now) {
                break; // end of the page
            }
            frames.push(now.clone());
            last = now;
            link.send(Msg::Status(format!("Scrollaufnahme: {} Bilder (Esc beendet)", frames.len())));
            if frames.len() >= MAX_FRAMES || frames.len().saturating_mul(last.px.len()) >= CAPTURE_BYTES {
                break;
            }
        }
        capture::set_cursor(old_cursor.0, old_cursor.1);
        capture::show_window(hwnd);
        finish(&link, frames, "Scrollaufnahme", aborted);
    });
}

/// Manual (panorama) capture: the person scrolls, we keep every changed picture
/// until "Fertig", Enter or Esc.
pub fn scroll_manual(link: Link, hwnd: isize, region: RectI, saved: RectI, monitor: RectI, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        sleep(Duration::from_millis(350));
        // a small bar in the top right corner, invisible to the screen grabs
        let bar = RectI::new(monitor.x + monitor.w - 420, monitor.y + 24, 400, 190);
        capture::exclude_from_capture(hwnd, true);
        capture::place_window(hwnd, bar);
        capture::set_topmost(hwnd, true);
        sleep(Duration::from_millis(300));
        let grab = || capture::grab(region, false);
        let Some(mut last) = grab() else {
            capture::exclude_from_capture(hwnd, false);
            capture::set_topmost(hwnd, false);
            capture::place_window(hwnd, saved);
            link.send(Msg::Failed("Der Bereich konnte nicht aufgenommen werden.".into()));
            return;
        };
        let mut frames = vec![last.clone()];
        link.send(Msg::Frames(1));
        loop {
            if stop.load(Ordering::Relaxed) || capture::key_down(capture::KEY_ESC) || capture::key_down(capture::KEY_ENTER) {
                break;
            }
            sleep(Duration::from_millis(MANUAL_INTERVAL_MS));
            let Some(now) = grab() else { break };
            if !same(&last, &now) {
                frames.push(now.clone());
                last = now;
                link.send(Msg::Frames(frames.len()));
                if frames.len() >= MAX_FRAMES || frames.len().saturating_mul(last.px.len()) >= CAPTURE_BYTES {
                    break;
                }
            }
        }
        capture::exclude_from_capture(hwnd, false);
        capture::set_topmost(hwnd, false);
        capture::place_window(hwnd, saved);
        capture::show_window(hwnd);
        finish(&link, frames, "Panorama", false);
    });
}
