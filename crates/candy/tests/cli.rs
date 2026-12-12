use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};
fn source() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../candy-macos/tests/fixtures/sample.png")
}
fn run(args: &[&str], input: &Path, output: &Path) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_candy"));
    cmd.arg(args[0])
        .arg(input)
        .arg("-o")
        .arg(output)
        .args(&args[1..]);
    cmd.output().unwrap()
}

#[test]
fn parse_errors_keep_control_characters_out_of_diagnostics() {
    for args in [
        ["inspect", "first.png", "나폴리\r\n\x1b[92mCapri.png"],
        ["resize", "--width", "나폴리\r\n\x1b[92mCapri.png"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_candy"))
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2));
        assert!(result.stdout.is_empty());
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(
            error.contains("나폴리\u{fffd}\u{fffd}\u{fffd}[92mCapri.png"),
            "{error:?}"
        );
        assert!(!error.contains(['\r', '\x1b']));
        assert!(error.contains("For more information"));
    }
}

#[test]
fn control_characters_are_only_replaced_in_human_readable_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("한글\n画像\x1b.png");
    let inspect = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_candy"));
        cmd.arg("inspect").arg(&path);
        cmd
    };
    let missing = inspect().output().unwrap();
    assert!(!missing.status.success());
    let saved = run(&["resize", "--width", "12"], &source(), &path);
    assert!(saved.status.success());
    let json = inspect().arg("--json").output().unwrap();
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(report["path"], path.to_str().unwrap());
    let text = inspect().output().unwrap();
    assert!(text.status.success());
    for output in [missing.stderr, saved.stderr, text.stdout] {
        assert!(!output.contains(&0x1b));
        assert!(String::from_utf8_lossy(&output).contains("한글\u{fffd}画像\u{fffd}.png"));
    }
}

#[test]
fn inspect_reports_oriented_pixels_and_handles_a_closed_pipe() {
    let path = source().with_file_name("orientation6.jpg");
    let mut command = Command::new(env!("CARGO_BIN_EXE_candy"));
    command.args(["inspect", "--json"]).arg(&path);
    let result = command.output().unwrap();
    assert!(result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["size_bytes"],
        std::fs::metadata(&path).unwrap().len()
    );
    assert_eq!(report["width"], 1000);
    assert_eq!(report["display_width"], 660);
    assert_eq!(report["pixels"]["opaque"], 660_000);
    assert!(report["pixels_error"].is_null());

    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let result = command.stdout(writer).output().unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn commands_produce_expected_images_and_protect_originals() {
    let temp = tempfile::tempdir().unwrap();
    let src = temp.path().join("한글 original.png");
    std::fs::copy(source(), &src).unwrap();
    let original = std::fs::read(&src).unwrap();
    let cases = [
        (vec!["resize", "--width", "500"], (500, 330)),
        (vec!["rotate", "--cw"], (660, 1000)),
        (vec!["rotate", "--ccw"], (660, 1000)),
        (vec!["crop", "--rect", "40,50,200,100"], (200, 100)),
        (vec!["mosaic", "--rect", "40,50,200,100"], (1000, 660)),
        (vec!["flatten", "--background", "#223344"], (1000, 660)),
    ];
    for (i, (args, dimensions)) in cases.iter().enumerate() {
        let output = temp.path().join(format!("result-{i}.png"));
        let result = run(args, &src, &output);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let image = candy_macos::load(&output).unwrap();
        assert_eq!(image.dimensions(), *dimensions);
        let first = std::fs::read(&output).unwrap();
        assert!(!run(args, &src, &output).status.success());
        assert_eq!(std::fs::read(&output).unwrap(), first);
        assert!(!run(args, &src, &src).status.success());
        assert_eq!(std::fs::read(&src).unwrap(), original);
    }
}
#[test]
fn oversized_inputs_fail_before_replacing_output() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("copy.png");
    std::fs::write(&output, b"keep existing output").unwrap();
    for (extension, limit) in [
        ("png", candy_core::input::MAX_INPUT_BYTES),
        ("svg", candy_core::svg::MAX_SVG_BYTES),
    ] {
        let input = dir.path().join(format!("large.{extension}"));
        std::fs::File::create(&input)
            .unwrap()
            .set_len(limit as u64 + 1)
            .unwrap();
        let result = run(&["rotate", "--cw", "--force"], &input, &output);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("byte limit"));
        assert_eq!(std::fs::read(&output).unwrap(), b"keep existing output");
    }
}

#[test]
fn in_place_replaces_the_file_behind_a_symlink_atomically() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("original.png");
    let link = temp.path().join("link.png");
    std::fs::copy(source(), &real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let edit = |args: &[&str], path: &Path| {
        Command::new(env!("CARGO_BIN_EXE_candy"))
            .args(args)
            .arg(path)
            .arg("--in-place")
            .output()
            .unwrap()
    };
    let result = edit(&["rotate", "--cw"], &link);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(candy_macos::load(&real).unwrap().dimensions(), (660, 1000));
    assert_eq!(
        std::fs::metadata(&real).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert!(edit(&["rotate", "--ccw"], &real).status.success());
    assert_eq!(
        candy_macos::load(&link).unwrap().dimensions(),
        (1000, 660),
        "a second in-place edit does not need --force"
    );
    let result = edit(
        &["crop", "--rect", "0,0,10,10"],
        &temp.path().join("missing.png"),
    );
    assert!(!result.status.success());
    assert!(
        std::fs::read_dir(temp.path()).unwrap().count() == 2,
        "no stray temp files"
    );
}

#[test]
fn in_place_preserves_animations_and_mislabeled_sources_but_allows_export() {
    let dir = tempfile::tempdir().unwrap();
    let animation = dir.path().join("two.gif");
    {
        let mut encoder =
            image::codecs::gif::GifEncoder::new(std::fs::File::create(&animation).unwrap());
        for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    4,
                    3,
                    image::Rgba(color),
                )))
                .unwrap();
        }
    }
    assert_eq!(candy_macos::inspect(&animation).unwrap().images, 2);
    let mislabeled = dir.path().join("actually-png.jpg");
    std::fs::copy(source(), &mislabeled).unwrap();
    for (input, reason, dimensions) in [
        (&animation, "frames", (3, 4)),
        (&mislabeled, "format", (660, 1000)),
    ] {
        let original = std::fs::read(input).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_candy"))
            .args(["rotate", "--cw", "-i"])
            .arg(input)
            .output()
            .unwrap();
        assert!(!result.status.success(), "{result:?}");
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(
            message.contains(reason) && message.contains("-o"),
            "{message}"
        );
        let copy = input.with_extension("png");
        assert!(run(&["rotate", "--cw"], input, &copy).status.success());
        assert_eq!(candy_macos::load(&copy).unwrap().dimensions(), dimensions);
        assert_eq!(std::fs::read(input).unwrap(), original);
    }
}

#[test]
fn redirected_display_has_no_graphics_escape_codes() {
    let result = Command::new(env!("CARGO_BIN_EXE_candy"))
        .arg(source())
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("--display gui"));
}
#[test]
fn text_mosaic_changes_pixels_without_changing_dimensions() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("redacted.png");
    let result = run(&["mosaic", "--text"], &source(), &output);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let original = candy_macos::load(&source()).unwrap();
    let edited = candy_macos::load(&output).unwrap();
    assert_eq!(original.dimensions(), edited.dimensions());
    assert_ne!(original, edited);
}

#[test]
fn quality_options_encode_and_invalid_combinations_never_replace_output() {
    let temp = tempfile::tempdir().unwrap();
    for (ext, mode) in [("jpg", vec![]), ("webp", vec!["--webp-mode", "lossy"])] {
        let mut sizes = Vec::new();
        for quality in ["1", "100"] {
            let path = temp.path().join(format!("quality-{quality}.{ext}"));
            let mut args = vec!["resize", "--width", "128", "--quality", quality];
            args.extend_from_slice(&mode);
            let result = run(&args, &source(), &path);
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert_eq!(candy_macos::load(&path).unwrap().width(), 128);
            sizes.push(std::fs::metadata(&path).unwrap().len());
        }
        assert!(sizes[0] < sizes[1]);
    }
    for (ext, flags) in [
        ("png", vec!["--quality", "80"]),
        ("jpg", vec!["--quality", "0"]),
        ("jpg", vec!["--quality", "101"]),
        ("jpg", vec!["--quality", "80.5"]),
        ("jpg", vec!["--webp-mode", "lossy"]),
        ("webp", vec!["--quality", "80"]),
        ("webp", vec!["--quality", "80", "--webp-mode", "lossless"]),
        ("webp", vec!["--webp-mode", "invalid"]),
    ] {
        let path = temp.path().join(format!("existing.{ext}"));
        std::fs::write(&path, b"keep me").unwrap();
        let mut args = vec!["resize", "--width", "128", "--force"];
        args.extend(flags);
        assert!(!run(&args, &source(), &path).status.success());
        assert_eq!(std::fs::read(&path).unwrap(), b"keep me");
    }
    let path = temp.path().join("in-place.jpg");
    assert!(
        run(&["resize", "--width", "128"], &source(), &path)
            .status
            .success()
    );
    let before = std::fs::read(&path).unwrap();
    // --force cannot permit writing the input, including with new options.
    assert!(
        !run(
            &["rotate", "--cw", "--force", "--quality", "20"],
            &path,
            &path
        )
        .status
        .success()
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let result = Command::new(env!("CARGO_BIN_EXE_candy"))
        .args(["rotate", "--cw", "--in-place", "--quality", "20"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(candy_macos::load(&path).unwrap().height(), 128);
}
