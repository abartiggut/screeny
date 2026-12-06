// SPDX-License-Identifier: GPL-3.0-only
// For the origin notice required under GPLv3 section 7(b), see NOTICE.md in the project root.

use crate::doc::{Kind, Style, Tool};
use crate::editor::Shot;
use crate::image::{Img, RectI};
use eframe::egui::{pos2, Context, Rect};
use std::sync::Arc;

#[test]
fn crop_capture_frame_annotate_and_round_trip_png_and_jpeg() {
    let mut frame = Img::new(160, 128);
    for p in frame.px.chunks_exact_mut(4) {
        p.copy_from_slice(&[245, 245, 245, 255]);
    }
    let selected = frame.crop(RectI::new(16, 16, 128, 96));
    let ctx = Context::default();
    let mut shot = Shot::new(&ctx, Arc::new(selected), "Test capture", String::new());

    shot.push_undo();
    shot.doc.add(
        Tool::Rect,
        Kind::Rect { r: Rect::from_min_max(pos2(24.0, 22.0), pos2(100.0, 72.0)) },
        Style::default_for(Tool::Rect),
    );
    let edited = shot.doc.flatten();
    assert_ne!(edited.px, shot.doc.base.px, "annotation must change pixels");
    shot.undo();
    assert_eq!(shot.doc.flatten().px, shot.doc.base.px);
    shot.redo();
    assert_eq!(shot.doc.flatten().px, edited.px);

    let out = std::env::temp_dir().join(format!("screeny-export-test-{}", std::process::id()));
    std::fs::create_dir(&out).expect("create isolated export folder");
    let png = out.join("annotated.png");
    let jpeg = out.join("annotated.jpg");
    edited.save_png(&png).expect("export PNG");
    edited.save_jpeg(&jpeg, 95).expect("export JPEG");
    let png_image = Img::load_png(&png).expect("decode exported PNG");
    let jpeg_image = Img::load_jpeg(&jpeg).expect("decode exported JPEG");
    assert_eq!((png_image.w, png_image.h), (128, 96));
    assert_eq!((jpeg_image.w, jpeg_image.h), (128, 96));
    assert_eq!(png_image.px, edited.px);
    assert!(jpeg_image.px.chunks_exact(4).any(|p| p[0].abs_diff(p[1]) > 30 || p[1].abs_diff(p[2]) > 30),
        "JPEG must retain the colored annotation on the gray test frame");
    std::fs::remove_file(png).expect("remove generated PNG");
    std::fs::remove_file(jpeg).expect("remove generated JPEG");
    std::fs::remove_dir(out).expect("remove empty test folder");
}


#[test]
fn transparent_speech_bubble_keeps_background_and_outline() {
    let mut background = Img::new(160, 128);
    for p in background.px.chunks_exact_mut(4) {
        p.copy_from_slice(&[60, 80, 120, 255]);
    }
    let ctx = Context::default();
    let mut shot = Shot::new(&ctx, Arc::new(background), "Test", String::new());
    let area = Rect::from_min_max(pos2(20.0, 20.0), pos2(120.0, 80.0));
    let id = shot.doc.add(
        Tool::Callout,
        Kind::Callout { r: area, tail: pos2(40.0, 105.0), text: String::new() },
        Style::default_for(Tool::Callout),
    );
    let opaque = shot.doc.flatten();
    let center = (50 * opaque.w + 70) * 4;
    assert_ne!(&opaque.px[center..center + 4], &shot.doc.base.px[center..center + 4]);

    shot.doc.get_mut(id).unwrap().style.fill_on = false;
    let transparent = shot.doc.flatten();
    assert_eq!(&transparent.px[center..center + 4], &shot.doc.base.px[center..center + 4]);
    assert_ne!(transparent.px, shot.doc.base.px, "the outline must still render");
}

#[test]
fn simultaneous_autosaves_keep_both_original_images() {
    use std::sync::Barrier;
    let dir = std::env::temp_dir().join(format!("screeny-autosave-{}", std::process::id()));
    std::fs::create_dir(&dir).expect("isolated autosave test directory");
    let label = "261206_160218_Bildschirmfoto";
    let mut original = Img::new(1, 1);
    original.px.copy_from_slice(&[99, 40, 80, 255]);
    let path = original.save_new_png(&dir, label).unwrap();
    assert_eq!(path.file_name().unwrap(), format!("{label}.png").as_str());
    let start = Barrier::new(2);
    let outputs = std::thread::scope(|scope| {
        let run = |rgba: [u8; 4]| {
            let mut img = Img::new(1, 1);
            img.px.copy_from_slice(&rgba);
            start.wait();
            (img.save_new_png(&dir, label).unwrap(), img.px)
        };
        let a = scope.spawn(move || run([252, 19, 3, 255]));
        let b = scope.spawn(move || run([3, 19, 252, 255]));
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_ne!(outputs[0].0, outputs[1].0);
    let mut names = outputs.iter().map(|(f, _)| f.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
    names.sort();
    assert_eq!(names, [format!("{label}_2.png"), format!("{label}_3.png")]);
    assert_eq!(Img::load_png(&path).unwrap().px, original.px);
    for (file, pixels) in outputs {
        assert_eq!(Img::load_png(&file).unwrap().px, pixels);
        std::fs::remove_file(file).unwrap();
    }
    assert!(Img::new(0, 0).save_new_png(&dir, label).is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "do not leave a partial PNG");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
