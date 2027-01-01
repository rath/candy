use candy_core::{SaveOptions, save_atomic_with_options};
use image::{Rgba, RgbaImage};
use std::{fs, os::unix::fs::MetadataExt, path::Path, process::Command};

fn check_truncated_image(ext: &str) {
    let directory = tempfile::tempdir().unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../candy-macos/tests/fixtures")
        .join(format!("sample.{ext}"));
    let input = directory.path().join(format!("partial.{ext}"));
    let data = fs::read(source).unwrap();
    let partial = &data[..data.len() / 2];
    fs::write(&input, partial).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_candy"))
        .arg("rotate")
        .arg(&input)
        .args(["--cw", "--in-place"])
        .output()
        .unwrap();
    assert!(
        fs::read(&input).unwrap() == partial,
        "Replaced a partial {ext} input"
    );
    assert!(!result.status.success(), "{result:?}");
}

#[test]
fn in_place_preserves_truncated_jpeg() {
    check_truncated_image("jpg");
}

#[test]
fn in_place_preserves_truncated_png() {
    check_truncated_image("png");
}

#[test]
fn zero_detections_leave_the_input_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("solid.jpg");
    let image = RgbaImage::from_pixel(400, 400, Rgba([255, 0, 0, 255]));
    save_atomic_with_options(
        &image,
        &input,
        false,
        SaveOptions {
            quality: Some(33),
            ..Default::default()
        },
    )
    .unwrap();
    let original = fs::read(&input).unwrap();
    let output = directory.path().join("output.jpg");
    let inode = fs::metadata(&input).unwrap().ino();
    let result = Command::new(env!("CARGO_BIN_EXE_candy"))
        .arg("mosaic")
        .arg(&input)
        .args(["--text", "--in-place"])
        .output()
        .unwrap();
    let diagnostic = String::from_utf8_lossy(&result.stderr);
    assert!(
        diagnostic.contains("Detected 0 text regions"),
        "{diagnostic}"
    );
    assert!(!result.status.success(), "{diagnostic}");
    assert!(diagnostic.contains("no file was written"), "{diagnostic}");
    assert_eq!(fs::metadata(&input).unwrap().ino(), inode, "{diagnostic}");
    assert!(fs::read(&input).unwrap() == original);
    let result = Command::new(env!("CARGO_BIN_EXE_candy"))
        .arg("mosaic")
        .arg(&input)
        .arg("--text")
        .arg("-o")
        .arg(&output)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!output.exists());
    assert_eq!(fs::read(&input).unwrap(), original);
}
