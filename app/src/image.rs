// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! Simple RGBA image buffer with PNG and JPEG support.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.right() && py < self.bottom()
    }
    pub fn intersect(&self, o: &RectI) -> Option<RectI> {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        if x1 > x0 && y1 > y0 {
            Some(RectI::new(x0, y0, x1 - x0, y1 - y0))
        } else {
            None
        }
    }
}

/// RGBA, 8 bit per channel, rows top to bottom.
#[derive(Clone)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Img {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![0; w * h * 4] }
    }

    pub fn crop(&self, r: RectI) -> Img {
        let r = r
            .intersect(&RectI::new(0, 0, self.w as i32, self.h as i32))
            .unwrap_or(RectI::new(0, 0, 1, 1));
        let mut out = Img::new(r.w as usize, r.h as usize);
        for row in 0..r.h as usize {
            let src = ((r.y as usize + row) * self.w + r.x as usize) * 4;
            let dst = row * out.w * 4;
            out.px[dst..dst + out.w * 4].copy_from_slice(&self.px[src..src + out.w * 4]);
        }
        out
    }

    /// Copy `src_rect` of `src` to (dx, dy) in self, clipped.
    pub fn blit(&mut self, src: &Img, src_rect: RectI, dx: i32, dy: i32) {
        for row in 0..src_rect.h {
            let ty = dy + row;
            let sy = src_rect.y + row;
            if ty < 0 || ty >= self.h as i32 || sy < 0 || sy >= src.h as i32 {
                continue;
            }
            let x0 = src_rect.x.max(src_rect.x - dx).max(0);
            let x1 = src_rect.right().min(src.w as i32).min(src_rect.x + (self.w as i32 - dx));
            if x1 <= x0 {
                continue;
            }
            let tx0 = dx + (x0 - src_rect.x);
            let s = (sy as usize * src.w + x0 as usize) * 4;
            let d = (ty as usize * self.w + tx0 as usize) * 4;
            let n = (x1 - x0) as usize * 4;
            self.px[d..d + n].copy_from_slice(&src.px[s..s + n]);
        }
    }

    pub fn rotate90(&self, clockwise: bool) -> Img {
        let mut out = Img::new(self.h, self.w);
        for y in 0..self.h {
            for x in 0..self.w {
                let (nx, ny) = if clockwise { (self.h - 1 - y, x) } else { (y, self.w - 1 - x) };
                let s = (y * self.w + x) * 4;
                let d = (ny * out.w + nx) * 4;
                out.px[d..d + 4].copy_from_slice(&self.px[s..s + 4]);
            }
        }
        out
    }

    pub fn load_png(path: &Path) -> Result<Img, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut dec = png::Decoder::new(std::io::BufReader::new(file));
        dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = dec.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        let (w, h) = (info.width as usize, info.height as usize);
        let mut img = Img::new(w, h);
        let data = &buf[..info.buffer_size()];
        match info.color_type {
            png::ColorType::Rgba => img.px.copy_from_slice(&data[..w * h * 4]),
            png::ColorType::Rgb => {
                for (d, s) in img.px.chunks_exact_mut(4).zip(data.chunks_exact(3)) {
                    d[..3].copy_from_slice(s);
                    d[3] = 255;
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for (d, s) in img.px.chunks_exact_mut(4).zip(data.chunks_exact(2)) {
                    d[..3].fill(s[0]);
                    d[3] = s[1];
                }
            }
            png::ColorType::Grayscale => {
                for (d, s) in img.px.chunks_exact_mut(4).zip(data.iter()) {
                    d[..3].fill(*s);
                    d[3] = 255;
                }
            }
            png::ColorType::Indexed => return Err("Palettenbild wird nicht unterstützt".into()),
        }
        Ok(img)
    }

    pub fn load_jpeg(path: &Path) -> Result<Img, String> {
        let reader = image::ImageReader::open(path).map_err(|e| e.to_string())?;
        let rgba = reader.decode().map_err(|e| e.to_string())?.into_rgba8();
        Ok(Img { w: rgba.width() as usize, h: rgba.height() as usize, px: rgba.into_raw() })
    }

    pub fn save_jpeg(&self, path: &Path, quality: u8) -> Result<(), String> {
        // JPEG has no alpha channel, so composite the image over white.
        let mut rgb = Vec::with_capacity(self.w * self.h * 3);
        for pixel in self.px.chunks_exact(4) {
            let alpha = u16::from(pixel[3]);
            for &channel in &pixel[..3] {
                rgb.push(((u16::from(channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8);
            }
        }
        let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
        let mut writer = BufWriter::new(file);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, quality)
            .encode(&rgb, self.w as u32, self.h as u32, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())
    }

    pub fn save_png(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        self.write_png(File::create(path).map_err(|e| e.to_string())?)
    }

    /// Reserve each automatic filename exclusively, also across processes.
    pub fn save_new_png(&self, directory: &Path, stem: &str) -> Result<PathBuf, String> {
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        for suffix in 1..=u32::MAX {
            let name = if suffix == 1 {
                format!("{stem}.png")
            } else {
                format!("{stem}_{suffix}.png")
            };
            let path = directory.join(name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => match self.write_png(file) {
                    Ok(()) => return Ok(path),
                    Err(err) => {
                        // The writer closed. Remove only our incomplete new file.
                        let _ = fs::remove_file(&path);
                        return Err(err);
                    }
                },
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err.to_string()),
            }
        }
        Err("Keine freie Dateinummer verfügbar.".into())
    }

    fn write_png(&self, file: File) -> Result<(), String> {
        let mut w = BufWriter::new(file);
        let mut enc = png::Encoder::new(&mut w, self.w as u32, self.h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&self.px).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())
    }
}
