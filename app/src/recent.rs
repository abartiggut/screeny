// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

//! File-backed recent captures. The index stores paths, never image contents.
use crate::image::Img;
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub const COUNT: usize = 12;
const PIXELS: u64 = 40_000_000;

pub struct History {
    index: PathBuf,
    entries: Vec<PathBuf>,
    pub folder: PathBuf,
    pub autosave: bool,
}

impl History {
    pub fn open(default_folder: &Path) -> Option<Self> {
        Self::open_at(
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("Screeny")
                .join("recent.json"),
            default_folder,
        )
        .ok()
    }

    fn open_at(index: PathBuf, default_folder: &Path) -> io::Result<Self> {
        let mut history = Self {
            index,
            entries: vec![],
            folder: default_folder.to_path_buf(),
            autosave: true,
        };
        match fs::File::open(&history.index) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(256 * 1024).read_to_end(&mut bytes)?;
                let data: Value = serde_json::from_slice(&bytes)?;
                history.entries = data["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .take(COUNT)
                    .collect();
                history.folder = data["folder"]
                    .as_str()
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .unwrap_or(history.folder);
                history.autosave = data["autosave"].as_bool().unwrap_or(true);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                history.entries = migrate(default_folder);
                history.save()?;
            }
            Err(e) => return Err(e),
        }
        Ok(history)
    }

    pub fn images(&self) -> Vec<(PathBuf, Img)> {
        let mut remaining = PIXELS;
        self.entries
            .iter()
            .filter_map(|p| {
                let img = load_image(p, remaining).ok()?;
                remaining -= img.w as u64 * img.h as u64;
                Some((p.clone(), img))
            })
            .collect()
    }

    pub fn remember(&mut self, path: &Path, previous: Option<&Path>) -> io::Result<()> {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if !canonical.is_absolute() {
            return Ok(());
        }
        if let Some(prev) = previous {
            let prev = prev.canonicalize().unwrap_or_else(|_| prev.to_path_buf());
            self.entries.retain(|p| *p != prev);
        }
        self.entries.retain(|p| *p != canonical);
        self.entries.insert(0, canonical);
        self.entries.truncate(COUNT);
        self.save()
    }

    pub fn forget(&mut self, path: &Path) -> io::Result<()> {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.entries.retain(|p| *p != canonical && p != path);
        self.save()
    }

    pub fn settings(&mut self, folder: &Path, autosave: bool) -> io::Result<()> {
        self.folder = folder.to_path_buf();
        self.autosave = autosave;
        self.save()
    }

    fn save(&self) -> io::Result<()> {
        fs::create_dir_all(self.index.parent().expect("history directory"))?;
        let tmp = self
            .index
            .with_extension(format!("{}.tmp", std::process::id()));
        {
            let mut f = fs::File::create(&tmp)?;
            serde_json::to_writer(
                &mut f,
                &json!({
                    "files": self.entries, "folder": self.folder, "autosave": self.autosave
                }),
            )?;
            f.flush()?;
        }
        if let Err(e) = fs::rename(&tmp, &self.index) {
            let _ = fs::remove_file(tmp);
            return Err(e);
        }
        Ok(())
    }
}

fn migrate(folder: &Path) -> Vec<PathBuf> {
    let mut items: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name();
            let (stamp, ordinal) = capture_sort_key(name.to_str()?)?;
            Some((stamp.to_owned(), ordinal, name, e.path()))
        })
        .collect();
    items.sort_unstable_by(|a, b| (b.0.as_str(), b.1, &b.2).cmp(&(a.0.as_str(), a.1, &a.2)));
    items
        .into_iter()
        .take(COUNT)
        .filter_map(|(_, _, _, path)| path.canonicalize().ok())
        .collect()
}

fn capture_sort_key(s: &str) -> Option<(&str, u32)> {
    let b = s.as_bytes();
    if b.len() <= 14 || b[6] != b'_' || b[13] != b'_'
        || !b[..6].iter().all(u8::is_ascii_digit)
        || !b[7..13].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let tail = s.get(14..)?.strip_suffix(".png")?;
    let (label, ordinal) = if let Some((label, suffix)) = tail.rsplit_once('_') {
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        (label, suffix.parse::<u32>().ok().filter(|n| *n >= 2)?)
    } else {
        (tail, 1)
    };
    ["Bildschirmfoto", "Vollbild", "Scrollaufnahme", "Scrollbild", "Panorama"]
        .contains(&label)
        .then(|| (&s[..13], ordinal))
}

fn load_image(p: &Path, budget: u64) -> Result<Img, image::ImageError> {
    let reader = || image::ImageReader::open(p)?.with_guessed_format();
    let (w, h) = reader()?.into_dimensions()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > budget {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Image exceeds recent-history memory limit",
        )
        .into());
    }
    let mut r = reader()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(256 * 1024 * 1024);
    r.limits(limits);
    let rgba = r.decode()?.into_rgba8();
    Ok(Img {
        w: rgba.width() as usize,
        h: rgba.height() as usize,
        px: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_numbered_autosaves() {
        assert_eq!(capture_sort_key("261204_214003_Bildschirmfoto.png"), Some(("261204_214003", 1)));
        assert!(capture_sort_key("261204_214003_Vollbild_10.png") > capture_sort_key("261204_214003_Vollbild_9.png"));
        assert_eq!(capture_sort_key("261204_214003_Vollbild_export.png"), None);
        assert_eq!(capture_sort_key("261204_214003_Vollbild_0.png"), None);
    }

    #[test]
    fn migrates_old_captures_reopens_saved_files_and_retains_sources() {
        let base =
            std::env::temp_dir().join(format!("screeny-history-test-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let old = base.join("261204_214003_Bildschirmfoto.png");
        let doc = base.join("document.png");
        let index = base.join("recent.json");
        let mut image = Img::new(2, 2);
        image.px.fill(255);
        image.save_png(&old).unwrap();
        image.save_png(&doc).unwrap();

        let mut hist = History::open_at(index.clone(), &base).unwrap();
        assert_eq!(hist.images().len(), 1, "do not import unrelated images");
        hist.remember(&doc, None).unwrap();
        hist.remember(&doc, None).unwrap();
        hist.settings(&base, false).unwrap();
        drop(hist);

        let mut second = History::open_at(index.clone(), &base).unwrap();
        assert_eq!(second.images().len(), 2);
        assert_eq!(second.images()[0].0.file_name().unwrap(), "document.png");
        assert_eq!(second.images()[0].1.px, image.px);
        assert!(!second.autosave);
        second.forget(&old).unwrap();
        let third = History::open_at(index.clone(), &base).unwrap();
        assert_eq!(
            third.images().len(),
            1,
            "removed image must not be reimported"
        );
        assert!(old.is_file(), "removing history does not delete the source");
        for file in [&old, &doc, &index] {
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(base).unwrap();
    }
}
