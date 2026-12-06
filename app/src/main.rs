// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod capture;
mod desktop;
mod doc;
mod editor;
mod image;
mod mcp;
mod recent;
mod stitch;
mod worker;

use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|arg| arg == "--capture-notice") {
        if let Err(err) = mcp::notice(args.get(2).cloned().unwrap_or_default()) {
            eprintln!("Screeny notice: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.get(1).is_some_and(|arg| arg == "--mcp") {
        let result = match args.as_slice() {
            [_, _, flag, dir] if flag == "--workspace" => mcp::run(std::path::Path::new(dir)),
            _ => Err("Usage: screeny --mcp --workspace <image-folder>".into()),
        };
        if let Err(err) = result {
            eprintln!("Screeny MCP: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // Self-test: burn the sample annotations into the sample picture and save it.
    if let Some(out) = args.iter().position(|a| a == "--export-demo").and_then(|i| args.get(i + 1)) {
        let ctx = egui::Context::default();
        let shot = editor::demo_shot(&ctx);
        let flat = shot.doc.flatten();
        match flat.save_png(std::path::Path::new(out)) {
            Ok(()) => return Ok(()),
            Err(e) => {
                eprintln!("export: {e}");
                std::process::exit(1);
            }
        }
    }
    let screenshot = args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(PathBuf::from);

    let initial_size = if screenshot.is_some() && args.iter().any(|a| a == "--compact") {
        [1180.0, 700.0]
    } else {
        [1480.0, 900.0]
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_icon(std::sync::Arc::new(window_icon()))
        .with_title("Screeny – Aufnehmen und Bearbeiten")
        .with_inner_size(initial_size)
        .with_min_inner_size([1180.0, 660.0]);
    if screenshot.is_some() {
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let autostart = screenshot.is_none() && args.get(1).is_some_and(|arg| arg == "--autostart");
    if autostart {
        viewport = viewport.with_active(false);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native("Screeny", options, Box::new(move |cc| {
        let mut app = app::ScreenyApp::new(cc, screenshot);
        if autostart { app.begin_autostart(cc); }
        Ok(Box::new(app))
    }))
}

#[cfg(test)]
mod pipeline_tests;

fn window_icon() -> egui::IconData {
    let rgba = ::image::load_from_memory_with_format(
        include_bytes!("../assets/screeny.png"),
        ::image::ImageFormat::Png,
    )
    .expect("the bundled Screeny icon must be a valid PNG")
    .into_rgba8();
    let (width, height) = rgba.dimensions();
    egui::IconData { rgba: rgba.into_raw(), width, height }
}
