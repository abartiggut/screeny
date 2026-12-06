// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

use crate::{capture, image::RectI};
use base64::{engine::general_purpose::STANDARD, Engine};
use eframe::egui;
use serde_json::{json, Value};
use std::{fs::{self, File}, io::{self, BufRead, Cursor, Read, Write},
    path::{Path, PathBuf}, process::{Command, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, Arc}, time::{Duration, Instant}};

pub fn run(dir: &Path) -> Result<(), String> {
    let root = dir.canonicalize().map_err(message)?;
    if !root.is_dir() { return Err("MCP workspace must be an existing folder".into()); }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut state = 0;
    loop {
        let mut line = Vec::new();
        if (&mut input).take(262_145).read_until(b'\n', &mut line).map_err(message)? == 0 { return Ok(()); }
        if line.len() > 262_144 { return Err("MCP request too large".into()); }
        let reply = match serde_json::from_slice(&line) {
            Ok(req) => dispatch(&root, &req, &mut state),
            Err(_) => Some(error(Value::Null, -32700, "Parse error")),
        };
        if let Some(reply) = reply {
            serde_json::to_writer(&mut output, &reply).map_err(message)?;
            output.write_all(b"\n").and_then(|_| output.flush()).map_err(message)?;
        }
    }
}

fn tool_list() -> Value {
    json!([
      {"name":"screeny_capture","description":"Take a user-requested live screenshot. A visible notice appears first; no additional confirmation is required. Set a region to avoid capturing unrelated information.",
       "inputSchema":{"type":"object","required":["output"],"additionalProperties":false,"properties":{
         "output":{"type":"string","description":"New PNG filename in the MCP folder"},
         "region":{"type":"object","description":"Physical screen pixels on the monitor under the mouse; omit for that monitor.",
           "required":["x","y","width","height"],"additionalProperties":false,
           "properties":{"x":{"type":"integer"},"y":{"type":"integer"},"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}}}}}},
      {"name":"screeny_preview","description":"Return a reduced preview of a named PNG or JPEG to the MCP client.",
       "inputSchema":{"type":"object","required":["image"],"additionalProperties":false,"properties":{"image":{"type":"string"}}},
       "annotations":{"readOnlyHint":true}},
      {"name":"screeny_document","description":"Create a local illustrated Markdown guide from ordered text steps and existing screenshot files.",
       "inputSchema":{"type":"object","required":["output","title","steps"],"additionalProperties":false,"properties":{
         "output":{"type":"string"},"title":{"type":"string"},"steps":{"type":"array","minItems":1,"maxItems":40,
           "items":{"type":"object","required":["text"],"additionalProperties":false,
             "properties":{"text":{"type":"string"},"image":{"type":"string"}}}}}}}
    ])
}

fn dispatch(root: &Path, req: &Value, state: &mut u8) -> Option<Value> {
    let id = req.get("id").cloned();
    if req["jsonrpc"] != "2.0" || !req["method"].is_string() {
        return Some(error(Value::Null, -32600, "Invalid request"));
    }
    let method = req["method"].as_str()?;
    let Some(id) = id else {
        if method == "notifications/initialized" && *state == 1 { *state = 2; }
        return None;
    };
    if !(id.is_i64() || id.is_u64() || id.is_string()) { return Some(error(Value::Null, -32600, "Invalid ID")); }
    let p = &req["params"];
    let result = match method {
        "ping" => json!({}),
        "initialize" if *state == 0 => {
            let Some(ver) = p["protocolVersion"].as_str() else { return Some(error(id, -32602, "Missing protocol version")); };
            *state = 1;
            let ver = match ver { "2024-11-05" | "2025-06-18" | "2025-11-25" => ver, _ => "2025-06-18" };
            json!({"protocolVersion":ver,"capabilities":{"tools":{}},
                "serverInfo":{"name":"screeny","version":env!("CARGO_PKG_VERSION")},
                "instructions":"Only capture on the user's request. Use the relevant region; do not watch a desktop continuously. Screenshots stay local unless preview is requested."})
        }
        _ if *state != 2 => return Some(error(id, -32002, "Not initialized")),
        "tools/list" => json!({"tools":tool_list()}),
        "tools/call" => {
            let args = &p["arguments"];
            let result = match p["name"].as_str() {
                Some("screeny_capture") => capture_image(root, args).map(info),
                Some("screeny_preview") => preview(root, args),
                Some("screeny_document") => document(root, args).map(info),
                _ => return Some(error(id, -32602, "Unknown tool")),
            };
            match result { Ok(c) => json!({"content":c}), Err(e) => json!({"content":info(e),"isError":true}) }
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

fn error(id: Value, code: i32, msg: &str) -> Value { json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}) }
fn info(msg: String) -> Value { json!([{"type":"text","text":msg}]) }
fn message(e: impl std::fmt::Display) -> String { e.to_string() }

fn name<'a>(v: &'a Value, types: &[&str]) -> Result<&'a str, String> {
    let s = v.as_str().ok_or("Expected a filename")?;
    if s.is_empty() || s.len() > 100 || !s.as_bytes()[0].is_ascii_alphanumeric() || s.contains("..")
        || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    { return Err("Use a simple filename within the MCP folder".into()); }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    if matches!(stem.as_str(), "CON"|"PRN"|"AUX"|"NUL") ||
        (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit())
    { return Err("Reserved Windows filename".into()); }
    if s.rsplit_once('.').is_none_or(|(_, ext)| !types.iter().any(|t| ext.eq_ignore_ascii_case(t))) {
        return Err(format!("Expected one of these extensions: {}", types.join(", ")));
    }
    Ok(s)
}
fn existing(root: &Path, v: &Value) -> Result<PathBuf, String> {
    let p = root.join(name(v, &["png","jpg","jpeg"])?).canonicalize().map_err(message)?;
    if p.parent() != Some(root) || !p.is_file() { return Err("Image is outside the configured folder".into()); }
    Ok(p)
}
fn write_new(root: &Path, file: &str, data: &[u8]) -> Result<(), String> {
    File::options().write(true).create_new(true).open(root.join(file)).and_then(|mut f| f.write_all(data)).map_err(message)
}

fn region(m: RectI, v: &Value) -> Result<RectI, String> {
    let r = if v.is_null() { m } else {
        let get = |k: &str| v[k].as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(|| format!("Invalid {k}"));
        RectI::new(get("x")?,get("y")?,get("width")?,get("height")?)
    };
    if r.w < 1 || r.h < 1 || i64::from(r.w)*i64::from(r.h) > 40_000_000 || r.x < m.x || r.y < m.y
        || i64::from(r.x)+i64::from(r.w) > i64::from(m.x)+i64::from(m.w)
        || i64::from(r.y)+i64::from(r.h) > i64::from(m.y)+i64::from(m.h)
    { return Err("Capture region must fit within the selected monitor (max. 40 megapixels)".into()); }
    Ok(r)
}

fn capture_image(root: &Path, args: &Value) -> Result<String, String> {
    let f = name(&args["output"], &["png"])?;
    if root.join(f).symlink_metadata().is_ok() { return Err("Output already exists".into()); }
    let r = region(capture::monitor_at_cursor(), &args["region"])?;
    show_notice(&format!("Screeny nimmt gleich {} × {} Pixel auf.", r.w, r.h))?;
    let img = capture::grab(r, false).ok_or("Desktop capture unavailable")?;
    write_new(root,f,&png_bytes(&img.px,img.w as u32,img.h as u32)?)?;
    Ok(format!("{f} ({} × {} Pixel)",img.w,img.h))
}

fn preview(root: &Path, args: &Value) -> Result<Value, String> {
    let path = existing(root, &args["image"])?;
    if fs::metadata(&path).map_err(message)?.len() > 64*1024*1024 { return Err("Image preview exceeds 64 MiB".into()); }
    let reader = || -> Result<image::ImageReader<std::io::BufReader<File>>,String> {
        let r = image::ImageReader::open(&path).and_then(|r| r.with_guessed_format()).map_err(message)?;
        if !matches!(r.format(),Some(image::ImageFormat::Png|image::ImageFormat::Jpeg)) { return Err("Expected PNG or JPEG".into()); }
        Ok(r)
    };
    let (w,h) = reader()?.into_dimensions().map_err(message)?;
    if w == 0 || h == 0 || u64::from(w)*u64::from(h) > 40_000_000 { return Err("Image exceeds 40 megapixels".into()); }
    let mut limits = image::Limits::default();
    limits.max_image_width=Some(w);
    limits.max_image_height=Some(h);
    limits.max_alloc=Some(256*1024*1024);
    let mut r = reader()?;
    r.limits(limits);
    let img = r.decode().map_err(message)?;
    let img = if w > 1280 || h > 1280 { img.thumbnail(1280,1280) } else { img }.to_rgba8();
    Ok(json!([{"type":"text","text":format!("Original: {w} × {h} Pixel")},
        {"type":"image","mimeType":"image/png","data":STANDARD.encode(png_bytes(img.as_raw(),img.width(),img.height())?)}]))
}

fn png_bytes(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>,String> {
    let mut bytes = Cursor::new(Vec::new());
    let mut enc = png::Encoder::new(&mut bytes,w,h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(message)?;
    writer.write_image_data(rgba).map_err(message)?;
    writer.finish().map_err(message)?;
    Ok(bytes.into_inner())
}
fn plain(v: &Value, max: usize) -> Result<String,String> {
    let s = v.as_str().filter(|s| !s.trim().is_empty() && s.chars().count() <= max).ok_or("Invalid title or step text")?;
    let mut escaped = String::new();
    for c in s.chars() {
        if c.is_control() { escaped.push(' '); continue; }
        if c.is_ascii_punctuation() { escaped.push('\\'); }
        escaped.push(c);
    }
    Ok(escaped)
}
fn document(root: &Path, args: &Value) -> Result<String,String> {
    let f = name(&args["output"], &["md"])?;
    let title = plain(&args["title"], 180)?;
    let steps = args["steps"].as_array().filter(|s| (1..=40).contains(&s.len())).ok_or("Expected 1–40 steps")?;
    let mut doc = format!("# {title}\n\n");
    for (i,s) in steps.iter().enumerate() {
        let n = i+1;
        let text = plain(&s["text"],3000)?;
        doc.push_str(&format!("## {n}. Schritt\n\n{text}\n\n"));
        if let Some(img) = s.get("image") {
            let file = name(img,&["png","jpg","jpeg"])?;
            existing(root,img)?;
            doc.push_str(&format!("![Schritt {n}]({file})\n\n"));
        }
    }
    write_new(root,f,doc.as_bytes())?;
    Ok(format!("{f} ({} Schritte)",steps.len()))
}

fn show_notice(text: &str) -> Result<(),String> {
    let mut child = Command::new(std::env::current_exe().map_err(message)?)
        .args(["--capture-notice",text]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(message)?;
    let start = Instant::now();
    loop {
        if let Some(s) = child.try_wait().map_err(message)? {
            return if s.success() { Ok(()) } else { Err("Capture notice did not finish; no image was taken".into()) };
        }
        if start.elapsed() > Duration::from_secs(8) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Capture notice timed out; no image was taken".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
pub fn notice(text: String) -> Result<(),String> {
    struct Notice { text: String, start: Option<Instant>, finished: Arc<AtomicBool> }
    impl eframe::App for Notice {
        fn update(&mut self,ctx: &egui::Context,_: &mut eframe::Frame) {
            egui::CentralPanel::default().show(ctx,|ui| {
                ui.add_space(8.0);
                ui.label(egui::RichText::new("●  Bildschirmaufnahme").strong().size(18.0).color(egui::Color32::LIGHT_RED));
                ui.label(&self.text);
            });
            if self.start.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(1600) {
                self.finished.store(true,Ordering::Relaxed);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else { ctx.request_repaint_after(Duration::from_millis(60)); }
        }
    }
    let done = Arc::new(AtomicBool::new(false));
    let finished = done.clone();
    let viewport = egui::ViewportBuilder::default().with_inner_size([350.0,84.0])
        .with_resizable(false).with_decorations(false).with_active(false)
        .with_window_level(egui::WindowLevel::AlwaysOnTop).with_title("Screeny Aufnahme");
    eframe::run_native("Screeny Aufnahme",eframe::NativeOptions {viewport,..Default::default()},
        Box::new(move |_| Ok(Box::new(Notice {text,start:None,finished})))).map_err(message)?;
    if done.load(Ordering::Relaxed) {Ok(())} else {Err("Capture notice closed early".into())}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_paths_and_capture_region_are_bounded() {
        for forbidden in ["../secret.png","C:/secret.png","p.png:ads","COM1.png","x..png","folder/x.png"] {
            assert!(name(&json!(forbidden), &["png"]).is_err(), "{forbidden}");
        }
        assert!(name(&json!("step-01.png"), &["png"]).is_ok());
        let monitor = RectI::new(-1920,0,1920,1080);
        assert!(region(monitor,&json!({"x":-1910,"y":10,"width":500,"height":200})).is_ok());
        assert!(region(monitor,&json!({"x":-5,"y":10,"width":500,"height":200})).is_err());
    }

    #[test]
    fn protocol_lists_tools_and_builds_document_and_preview() {
        let dir = std::env::temp_dir().join(format!("screeny-mcp-test-{}",std::process::id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let img = png_bytes(&[255,0,0,255],1,1).unwrap();
        write_new(&root,"step.png",&img).unwrap();
        let mut state = 0;
        let call = |id: u32, method: &str, params: Value| json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let res = dispatch(&root,&call(1,"initialize",json!({"protocolVersion":"2025-06-18"})),&mut state).unwrap();
        assert_eq!(res["result"]["protocolVersion"],"2025-06-18");
        assert!(dispatch(&root,&json!({"jsonrpc":"2.0","method":"notifications/initialized"}),&mut state).is_none());
        let res = dispatch(&root,&call(2,"tools/list",json!({})),&mut state).unwrap();
        assert_eq!(res["result"]["tools"].as_array().unwrap().len(),3);
        let req = call(3,"tools/call",json!({"name":"screeny_document","arguments":{
            "output":"guide.md","title":"Screeny guide","steps":[{"text":"Click here","image":"step.png"}]}}));
        let res=dispatch(&root,&req,&mut state).unwrap();
        assert_eq!(res["result"]["content"][0]["text"],"guide.md (1 Schritte)");
        assert!(fs::read_to_string(root.join("guide.md")).unwrap().contains("![Schritt 1](step.png)"));
        assert_eq!(dispatch(&root,&req,&mut state).unwrap()["result"]["isError"],true);
        let img_res=preview(&root,&json!({"image":"step.png"})).unwrap();
        assert_eq!(img_res[1]["mimeType"],"image/png");
        fs::remove_file(root.join("guide.md")).unwrap();
        fs::remove_file(root.join("step.png")).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
