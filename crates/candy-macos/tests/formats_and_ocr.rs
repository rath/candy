use candy_core::{Operation, PixelRect};
use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn bytes_decode_like_files_without_a_format_hint() {
    for name in [
        "sample.png",
        "sample.jpg",
        "orientation6.jpg",
        "sample.heic",
        "sample.avif",
        "sample.svg",
    ] {
        let path = fixture(name);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            candy_macos::load_bytes(&bytes).unwrap(),
            candy_macos::load(&path).unwrap(),
            "{name}"
        );
    }
    let image = image::RgbaImage::from_fn(4, 1, |x, _| image::Rgba([255, 0, 0, (x * 85) as u8]));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alpha.png");
    candy_macos::save(&image, &path, false).unwrap();
    let decoded = candy_macos::load_bytes(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(decoded, candy_macos::load(&path).unwrap());
    assert_eq!(
        decoded.pixels().map(|p| p[3]).collect::<Vec<_>>(),
        [0, 85, 170, 255]
    );
    let compressed = std::process::Command::new("/usr/bin/gzip")
        .args(["-c"])
        .arg(fixture("sample.svg"))
        .output()
        .unwrap();
    assert!(compressed.status.success());
    assert_eq!(
        candy_macos::load_bytes(&compressed.stdout).unwrap(),
        candy_macos::load(&fixture("sample.svg")).unwrap()
    );
    let payload = dir.path().join("svg-payload");
    std::fs::write(&payload, &compressed.stdout).unwrap();
    let alias = dir.path().join("alias.svgz");
    std::os::unix::fs::symlink(&payload, &alias).unwrap();
    let expected = candy_macos::load(&fixture("sample.svg")).unwrap();
    let expected_preview = candy_macos::load_preview(&fixture("sample.svg"), 64, 64)
        .unwrap()
        .pixels;
    for path in [&payload, &alias] {
        assert_eq!(candy_macos::load(path).unwrap(), expected);
        assert_eq!(candy_macos::inspect(path).unwrap().format, Some("SVG"));
        assert_eq!(
            candy_macos::inspect_with_pixels(path)
                .unwrap()
                .pixels
                .unwrap(),
            expected
        );
        assert_eq!(
            candy_macos::load_preview(path, 64, 64).unwrap().pixels,
            expected_preview
        );
    }
    assert_eq!(
        candy_macos::load_snapshot(&compressed.stdout, &payload).unwrap(),
        expected
    );
    assert_eq!(
        candy_macos::inspect_snapshot(&compressed.stdout, &payload)
            .unwrap()
            .pixels
            .unwrap(),
        expected
    );
    let hint = candy_macos::type_hint(&alias);
    assert_eq!(
        candy_macos::load_snapshot_with_hint(&compressed.stdout, &payload, hint.as_deref())
            .unwrap(),
        expected
    );
    assert_eq!(
        candy_macos::inspect_snapshot_with_hint(&compressed.stdout, &payload, hint.as_deref())
            .unwrap()
            .pixels
            .unwrap(),
        expected
    );
    for invalid in [&b""[..], &b"invalid"[..], &b"\x1f\x8bnot gzip"[..]] {
        assert!(candy_macos::load_bytes(invalid).is_err());
    }
}

#[test]
fn incomplete_images_are_rejected_but_inspection_preserves_their_headers() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["sample.png", "sample.jpg"] {
        let bytes = std::fs::read(fixture(name)).unwrap();
        for length in [bytes.len() / 2, bytes.len() - 2] {
            let path = dir.path().join(name);
            std::fs::write(&path, &bytes[..length]).unwrap();
            assert!(candy_macos::load(&path).is_err(), "{name} length {length}");
            assert!(
                candy_macos::load_bytes(&bytes[..length]).is_err(),
                "{name} bytes {length}"
            );
            assert!(
                candy_macos::load_preview(&path, 64, 64).is_err(),
                "{name} preview {length}"
            );
            let inspection = candy_macos::inspect_with_pixels(&path).unwrap();
            assert_eq!(inspection.metadata.display_dimensions(), (1000, 660));
            assert!(inspection.pixels.is_err(), "{name} inspection {length}");
        }
    }
}

#[test]
fn png_pixel_stream_checksums_are_validated() {
    let mut bytes = std::fs::read(fixture("sample.png")).unwrap();
    let mut offset = 8;
    while offset + 12 <= bytes.len() {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        if &bytes[offset + 4..offset + 8] == b"IDAT" {
            // Corrupt the checksum, leaving all image bytes intact. Tolerant
            // native decoders otherwise accept these pixels without error.
            bytes[offset + 8 + length] ^= 1;
            assert!(candy_macos::load_bytes(&bytes).is_err());
            return;
        }
        offset += length + 12;
    }
    panic!("fixture must contain an IDAT chunk");
}

#[test]
fn truncated_jpeg_with_an_appended_end_marker_cannot_be_used_for_editing() {
    let mut bytes = std::fs::read(fixture("sample.jpg")).unwrap();
    bytes.truncate(bytes.len() / 2);
    bytes.extend_from_slice(&[0xff, 0xd9]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("incomplete.jpg");
    std::fs::write(&path, &bytes).unwrap();
    assert!(candy_macos::load(&path).is_err());
    assert!(candy_macos::load_bytes(&bytes).is_err());
    let inspected = candy_macos::inspect_with_pixels(&path).unwrap();
    assert_eq!(inspected.metadata.display_dimensions(), (1000, 660));
    assert!(inspected.pixels.is_err());
}

#[test]
fn tiff_preserves_straight_alpha_pixels_including_invisible_rgb() {
    let original = image::RgbaImage::from_fn(256, 256, |alpha, row| {
        image::Rgba([row as u8, (row / 2) as u8, (row / 4) as u8, alpha as u8])
    });
    let bytes = candy_macos::encode(&original, "public.tiff").unwrap();
    assert_eq!(candy_macos::load_bytes(&bytes).unwrap(), original);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alpha.tiff");
    candy_macos::save(&original, &path, false).unwrap();
    assert_eq!(candy_macos::load(&path).unwrap(), original);
    assert_eq!(
        candy_macos::inspect_with_pixels(&path)
            .unwrap()
            .pixels
            .unwrap(),
        original
    );
    let metadata = candy_macos::inspect(&path).unwrap();
    assert!(metadata.has_alpha);
    assert_eq!(metadata.depth, Some(8));
    assert!(metadata.profile.is_some());
}

#[test]
fn svg_stdin_detects_namespaces_and_long_leading_comments() {
    let direct = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="4" height="2" fill="red"/></svg>"#;
    let expected = candy_macos::load_bytes(direct.as_bytes()).unwrap();
    let prefixed = direct
        .replace("<svg ", "<s:svg ")
        .replace("xmlns=", "xmlns:s=")
        .replace("<rect ", "<s:rect ")
        .replace("</svg>", "</s:svg>");
    let commented = format!("<!--{}-->{direct}", "x".repeat(1400));
    for svg in [prefixed, commented] {
        assert_eq!(candy_macos::load_bytes(svg.as_bytes()).unwrap(), expected);
    }
}

#[test]
fn svg_symlinks_use_the_resolved_resource_directory() {
    let dir = tempfile::tempdir().unwrap();
    let drawings = dir.path().join("drawings");
    std::fs::create_dir(&drawings).unwrap();
    std::fs::write(drawings.join("part.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><rect width="4" height="2" fill="red"/></svg>"#).unwrap();
    let source = drawings.join("drawing.svg");
    std::fs::write(&source, r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"><image href="part.svg" width="4" height="2"/></svg>"#).unwrap();
    let alias = dir.path().join("alias.svg");
    std::os::unix::fs::symlink(&source, &alias).unwrap();
    let expected = candy_macos::load(&source).unwrap();
    assert_eq!(expected[(0, 0)], image::Rgba([255, 0, 0, 255]));
    assert_eq!(candy_macos::load(&alias).unwrap(), expected);
    assert_eq!(
        candy_macos::inspect(&alias).unwrap(),
        candy_macos::inspect(&source).unwrap()
    );
    assert_eq!(
        candy_macos::inspect_with_pixels(&alias)
            .unwrap()
            .pixels
            .unwrap(),
        expected
    );
    assert_eq!(
        candy_macos::load_preview(&alias, 64, 64).unwrap().pixels,
        candy_macos::load_preview(&source, 64, 64).unwrap().pixels
    );
    let bytes = std::fs::read(&source).unwrap();
    assert_eq!(
        candy_macos::load_snapshot(&bytes, &source).unwrap(),
        expected
    );
    assert_eq!(
        candy_macos::inspect_snapshot(&bytes, &source)
            .unwrap()
            .pixels
            .unwrap(),
        expected
    );
}

#[test]
fn svg_symlink_byte_limits_apply_to_original_and_resolved_names() {
    let dir = tempfile::tempdir().unwrap();
    for (original, alias) in [("first", "alias.svg"), ("second.svgz", "alias")] {
        let original = dir.path().join(original);
        std::fs::File::create(&original)
            .unwrap()
            .set_len(candy_core::svg::MAX_SVG_BYTES as u64 + 1)
            .unwrap();
        let alias = dir.path().join(alias);
        std::os::unix::fs::symlink(&original, &alias).unwrap();
        let errors = [
            candy_macos::load(&alias).unwrap_err(),
            candy_macos::load_preview(&alias, 64, 64).err().unwrap(),
            candy_macos::inspect(&alias).unwrap_err(),
            candy_macos::inspect_with_pixels(&alias).err().unwrap(),
        ];
        for error in errors {
            assert_eq!(
                error
                    .downcast_ref::<candy_core::input::InputTooLarge>()
                    .unwrap()
                    .limit,
                candy_core::svg::MAX_SVG_BYTES
            );
        }
    }
}

#[test]
fn inspection_returns_matching_headers_and_full_resolution_pixels() {
    for name in [
        "orientation6.jpg",
        "sample.svg",
        "sample.png",
        "sample.heic",
    ] {
        let path = fixture(name);
        let inspection = candy_macos::inspect_with_pixels(&path).unwrap();
        assert_eq!(
            inspection.file_size,
            std::fs::metadata(&path).unwrap().len()
        );
        assert_eq!(inspection.metadata, candy_macos::inspect(&path).unwrap());
        let image = inspection.pixels.unwrap();
        assert_eq!(image.dimensions(), inspection.metadata.display_dimensions());
        assert_eq!(image, candy_macos::load(&path).unwrap(), "{name}");
    }
}

#[test]
fn filename_type_hints_do_not_override_the_contents() {
    // Paths pass their extension's type to Image I/O so camera RAW files are
    // not read as their TIFF thumbnail. A wrong extension must still decode.
    let dir = tempfile::tempdir().unwrap();
    for (source, renamed, uti) in [
        ("sample.png", "png-named.jpg", "public.png"),
        ("sample.jpg", "jpeg-named.nef", "public.jpeg"),
        ("orientation6.jpg", "rotated-named.tiff", "public.jpeg"),
        ("sample.heic", "heic-named.png", "public.heic"),
    ] {
        let path = dir.path().join(renamed);
        std::fs::copy(fixture(source), &path).unwrap();
        let expected = candy_macos::load(&fixture(source)).unwrap();
        assert_eq!(candy_macos::load(&path).unwrap(), expected, "{renamed}");
        let metadata = candy_macos::inspect(&path).unwrap();
        assert_eq!(metadata.uti, uti, "{renamed}");
        assert_eq!(
            metadata.display_dimensions(),
            expected.dimensions(),
            "{renamed}"
        );
        let preview = candy_macos::load_preview(&path, 64, 64).unwrap();
        assert_eq!(
            preview.pixels.dimensions(),
            candy_core::preview(&expected, 64, 64).unwrap().dimensions(),
            "{renamed}"
        );
    }
}

#[test]
fn image_io_exports_accept_quality_and_reopen() {
    let image = image::RgbaImage::from_fn(128, 96, |x, y| {
        image::Rgba([
            (x * 13 + y * 7) as u8,
            (x * 3 + y * 17) as u8,
            (x * 11 + y * 5) as u8,
            255,
        ])
    });
    let dir = tempfile::tempdir().unwrap();
    for (ext, uti) in [
        ("heic", "public.heic"),
        ("avif", "public.avif"),
        ("jp2", "public.jpeg-2000"),
    ] {
        if !candy_macos::can_encode(uti) {
            continue;
        }
        let mut outputs = Vec::new();
        for quality in [1, 85, 100] {
            let path = dir.path().join(format!("quality-{quality}.{ext}"));
            candy_macos::save_with_options(
                &image,
                &path,
                false,
                candy_core::SaveOptions {
                    quality: Some(quality),
                    webp_mode: None,
                },
            )
            .unwrap_or_else(|error| panic!("{ext} quality {quality}: {error:#}"));
            assert_eq!(
                candy_macos::load(&path).unwrap().dimensions(),
                image.dimensions()
            );
            outputs.push(std::fs::read(&path).unwrap());
        }
        assert_ne!(outputs[0], outputs[1], "{ext} ignored quality");
        assert_ne!(outputs[1], outputs[2], "{ext} ignored quality");
        assert!(
            outputs[0].len() < outputs[2].len(),
            "{ext} quality extremes"
        );
    }
}

#[test]
fn fixtures_decode_and_every_export_format_reopens() {
    for ext in ["png", "jpg", "heic", "avif"] {
        let image = candy_macos::load(&fixture(&format!("sample.{ext}"))).unwrap();
        assert_eq!(image.dimensions(), (1000, 660), "{ext}");
    }
    let original = candy_macos::load(&fixture("sample.png")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    // (extension, lossless, type identifier Image I/O reports when reopened)
    let formats = [
        ("png", true, "public.png"),
        ("jpg", false, "public.jpeg"),
        ("webp", true, "org.webmproject.webp"),
        ("heic", false, "public.heic"),
        ("avif", false, "public.avif"),
        ("tif", true, "public.tiff"),
        ("gif", false, "com.compuserve.gif"),
        ("bmp", true, "com.microsoft.bmp"),
        ("jp2", false, "public.jpeg-2000"),
        ("tga", true, "com.truevision.tga-image"),
    ];
    for (ext, lossless, uti) in formats {
        let path = dir.path().join(format!("sample.{ext}"));
        if ext == "avif" && !candy_macos::can_encode(uti) {
            let error = candy_macos::save(&original, &path, false).unwrap_err();
            assert!(error.to_string().contains("cannot encode AVIF"), "{error}");
            continue;
        }
        candy_macos::save(&original, &path, false).unwrap();
        assert!(
            candy_macos::save(&original, &path, false).is_err(),
            "{ext} clobbered"
        );
        let meta = candy_macos::inspect(&path).unwrap_or_else(|e| panic!("{ext}: {e:#}"));
        assert_eq!(meta.uti, uti);
        assert!(meta.matches_export_format(ext), "{ext}");
        assert!(!meta.matches_export_format("xyz"));
        let reopened = candy_macos::load(&path).unwrap_or_else(|e| panic!("{ext}: {e:#}"));
        assert_eq!(reopened.dimensions(), (1000, 660), "{ext}");
        if lossless {
            assert_eq!(reopened, original, "{ext} is lossless");
        } else {
            let difference: u64 = reopened
                .as_raw()
                .iter()
                .zip(original.as_raw())
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            let mean = difference as f64 / original.as_raw().len() as f64;
            assert!(mean < 6.0, "{ext} differs by {mean} per channel");
        }
    }
    let error = candy_macos::save(&original, &dir.path().join("sample.xyz"), false).unwrap_err();
    assert!(error.to_string().starts_with("Save as PNG"), "{error}");
}

#[test]
fn svg_rasterizes_at_its_own_size_with_system_font_text() {
    let path = fixture("sample.svg");
    let meta = candy_macos::inspect(&path).unwrap();
    assert_eq!(meta.uti, "public.svg-image");
    assert_eq!(meta.format, Some("SVG"));
    assert_eq!((meta.width, meta.height, meta.images), (1200, 792, 1));
    assert!(meta.has_alpha && meta.dpi.is_none() && meta.orientation == 1);
    let image = candy_macos::load(&path).unwrap();
    assert_eq!(image.dimensions(), (1200, 792));
    assert_eq!(*image.get_pixel(20, 20), image::Rgba([250, 246, 237, 255]));
    let sea = image.get_pixel(1000, 300);
    assert!(sea[2] > sea[0] + 60 && sea[3] == 255, "sea {sea:?}");
    // The headline is set in a system font; Vision must see rendered glyphs.
    let regions = candy_macos::detect_text(&image).unwrap();
    assert!(!regions.is_empty(), "no text detected in the rendered SVG");
    // Content sniffing covers files without an extension.
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("card");
    std::fs::copy(&path, &bare).unwrap();
    assert_eq!(candy_macos::inspect(&bare).unwrap(), meta);
    assert_eq!(candy_macos::load(&bare).unwrap(), image);
    // Edits save as raster formats only; SVG is never written.
    let error = candy_macos::save(&image, &dir.path().join("card.svg"), false).unwrap_err();
    assert!(error.to_string().starts_with("Save as PNG"), "{error}");
}

#[test]
fn image_io_only_formats_decode_too() {
    let card = candy_macos::load(&fixture("sample.png")).unwrap();
    // ICO and ICNS limit sizes, so every format here uses a small square.
    let small =
        candy_core::apply(&card, &Operation::Crop(PixelRect::new(100, 100, 32, 32))).unwrap();
    let dir = tempfile::tempdir().unwrap();
    for (uti, ext, name) in [
        ("com.adobe.photoshop-image", "psd", "PSD"),
        ("com.microsoft.ico", "ico", "ICO"),
        ("com.apple.icns", "icns", "ICNS"),
        ("com.ilm.openexr-image", "exr", "OpenEXR"),
        ("public.pbm", "pbm", "PBM"),
    ] {
        let path = dir.path().join(format!("small.{ext}"));
        let bytes = candy_macos::encode(&small, uti).unwrap_or_else(|e| panic!("{ext}: {e:#}"));
        std::fs::write(&path, bytes).unwrap();
        let meta = candy_macos::inspect(&path).unwrap_or_else(|e| panic!("{ext}: {e:#}"));
        assert_eq!((meta.uti.as_str(), meta.format), (uti, Some(name)));
        let decoded = candy_macos::load(&path).unwrap();
        assert_eq!(decoded.dimensions(), (32, 32), "{ext}");
        let (a, b) = (decoded.get_pixel(16, 16), small.get_pixel(16, 16));
        assert!(
            (0..3).all(|c| a[c].abs_diff(b[c]) < 24),
            "{ext} centre pixel {a:?} vs {b:?}"
        );
    }
    assert!(candy_macos::encode(&small, "public.nonsense").is_err());
}

#[test]
fn inspect_reads_headers_and_reports_orientation() {
    for (ext, format) in [
        ("png", "PNG"),
        ("jpg", "JPEG"),
        ("heic", "HEIC"),
        ("avif", "AVIF"),
    ] {
        let meta = candy_macos::inspect(&fixture(&format!("sample.{ext}"))).unwrap();
        assert_eq!((meta.width, meta.height), (1000, 660), "{ext}");
        assert_eq!(meta.format, Some(format), "{ext}");
        assert_eq!(meta.orientation, 1, "{ext}");
        assert_eq!(meta.images, 1, "{ext}");
        assert_eq!(meta.color_model.as_deref(), Some("RGB"), "{ext}");
    }
    let rotated = candy_macos::inspect(&fixture("orientation6.jpg")).unwrap();
    assert_eq!(rotated.orientation, 6);
    assert_eq!(rotated.display_dimensions(), (660, 1000));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alpha.png");
    let image = image::RgbaImage::from_pixel(4, 3, image::Rgba([1, 2, 3, 128]));
    candy_core::save_atomic(&image, &path, false).unwrap();
    let alpha = candy_macos::inspect(&path).unwrap();
    assert_eq!(alpha.uti, "public.png");
    assert_eq!(alpha.format, Some("PNG"));
    assert!(alpha.has_alpha);
    assert!(
        !candy_macos::inspect(&fixture("sample.jpg"))
            .unwrap()
            .has_alpha
    );
    assert_eq!(alpha.depth, Some(8));
    let bad = dir.path().join("bad.png");
    std::fs::write(&bad, b"not an image").unwrap();
    assert!(candy_macos::inspect(&bad).is_err());
}

#[test]
fn exif_orientation_is_applied_before_edit_coordinates() {
    let original = candy_macos::load(&fixture("sample.png")).unwrap();
    let rotated = candy_macos::load(&fixture("orientation6.jpg")).unwrap();
    assert_eq!(rotated.dimensions(), (660, 1000));
    let expected = image::imageops::rotate90(&original);
    for (x, y) in [(20, 20), (500, 900), (360, 780)] {
        for channel in 0..3 {
            assert!(
                rotated.get_pixel(x, y)[channel].abs_diff(expected.get_pixel(x, y)[channel]) < 15
            );
        }
    }
}

#[test]
fn preview_fits_oriented_pixels_and_reports_original_dimensions() {
    let path = fixture("orientation6.jpg");
    let original = candy_macos::load(&path).unwrap();
    let expected = candy_core::preview(&original, 140, 200).unwrap();
    let preview = candy_macos::load_preview(&path, 140, 200).unwrap();
    assert_eq!(preview.pixels.dimensions(), expected.dimensions());
    assert_eq!(preview.metadata, candy_macos::inspect(&path).unwrap());
    assert_eq!(preview.file_size, std::fs::metadata(&path).unwrap().len());
    // The rotated card's margins, sea and paper panel land in the same places.
    for (x, y) in [(4, 4), (100, 180), (72, 156)] {
        for channel in 0..3 {
            assert!(preview.pixels[(x, y)][channel].abs_diff(expected[(x, y)][channel]) < 20);
        }
    }
    for name in ["sample.png", "sample.svg"] {
        let path = fixture(name);
        let original = candy_macos::load(&path).unwrap();
        let preview = candy_macos::load_preview(&path, 8192, 8192).unwrap();
        assert_eq!(preview.pixels.dimensions(), original.dimensions());
        assert_eq!(preview.pixels[(20, 20)], original[(20, 20)]);
    }
    // Image I/O rounds a reduced decode's shorter side per format (HEIC rounds
    // up); the preview must still match the full-resolution fit exactly.
    for name in [
        "sample.jpg",
        "orientation6.jpg",
        "sample.heic",
        "sample.avif",
    ] {
        let path = fixture(name);
        let (width, height) = candy_macos::load(&path).unwrap().dimensions();
        for (max_width, max_height) in [(64, 64), (114, 13), (114, 102), (211, 102), (13, 211)] {
            assert_eq!(
                candy_macos::load_preview(&path, max_width, max_height)
                    .unwrap()
                    .pixels
                    .dimensions(),
                candy_core::preview_dimensions(width, height, max_width, max_height),
                "{name} in {max_width} × {max_height}"
            );
        }
    }
}

#[test]
fn svg_preview_fits_the_requested_box_and_keeps_full_dimensions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.svg");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="2000">
      <rect width="2000" height="2000" fill="red"/>
    </svg>"#;
    std::fs::write(&path, svg).unwrap();
    let preview = candy_macos::load_preview(&path, 120, 40).unwrap();
    assert_eq!(preview.metadata.display_dimensions(), (4000, 2000));
    assert_eq!(preview.metadata, candy_macos::inspect(&path).unwrap());
    assert_eq!(preview.file_size, svg.len() as u64);
    assert_eq!(preview.pixels.dimensions(), (80, 40));
    assert_eq!(preview.pixels[(39, 20)], image::Rgba([255, 0, 0, 255]));
    assert_eq!(preview.pixels[(40, 20)], image::Rgba([0; 4]));
}

#[test]
fn preview_preserves_straight_alpha_and_rejects_oversized_sources() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("alpha.png");
    let image = image::RgbaImage::from_pixel(32, 16, image::Rgba([200, 60, 100, 128]));
    candy_core::save_atomic(&image, &path, false).unwrap();
    let preview = candy_macos::load_preview(&path, 8, 8).unwrap();
    assert_eq!(preview.pixels.dimensions(), (8, 4));
    let pixel = preview.pixels[(3, 1)];
    assert_eq!(pixel[3], 128);
    assert!(pixel[0].abs_diff(200) <= 2);
    assert!(preview.metadata.has_alpha);
    // A JPEG SOF header advertises 10000 × 10000. A small requested output
    // must pass the same source limit as editing before native decoding.
    let mut jpeg = std::fs::read(fixture("sample.jpg")).unwrap();
    let sof = jpeg
        .windows(2)
        .position(|w| w == [0xff, 0xc0] || w == [0xff, 0xc2])
        .unwrap();
    jpeg[sof + 5..sof + 9].copy_from_slice(&[0x27, 0x10, 0x27, 0x10]);
    let path = dir.path().join("oversized.jpg");
    std::fs::write(&path, jpeg).unwrap();
    let inspection = candy_macos::inspect_with_pixels(&path).unwrap();
    assert_eq!(inspection.metadata.display_dimensions(), (10000, 10000));
    assert!(
        inspection
            .pixels
            .unwrap_err()
            .to_string()
            .contains("64-megapixel")
    );
    assert!(
        candy_macos::load_preview(&path, 32, 32)
            .err()
            .unwrap()
            .to_string()
            .contains("64-megapixel")
    );
}

#[test]
fn detects_english_and_korean_and_mosaics_reported_regions() {
    let image = candy_macos::load(&fixture("sample.png")).unwrap();
    let regions = candy_macos::detect_text(&image).unwrap();
    assert_text_coverage(&image, &regions);
    let boxes = regions;
    for rect in &boxes {
        rect.validate(image.width(), image.height()).unwrap();
    }
    let result = candy_core::apply(
        &image,
        &Operation::Mosaic {
            regions: boxes.clone(),
            block: 12,
        },
    )
    .unwrap();
    let mut changed = 0;
    for (x, y, pixel) in image.enumerate_pixels() {
        if result.get_pixel(x, y) != pixel {
            changed += 1;
            assert!(
                boxes
                    .iter()
                    .any(|r| x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height)
            );
        }
    }
    assert!(changed > 1000);
}

// The travel card has ten text lines, including Korean in the subtitle and
// traveler label. Keep the scan on its paper panel, clear of the photograph.
// Check actual dark glyph pixels, not recognition strings or exact box counts:
// Vision may split a line, but mosaic candidates must still cover its letters.
fn assert_text_coverage(image: &image::RgbaImage, boxes: &[PixelRect]) {
    let scale = image.width() / 1000;
    for (top, bottom) in [
        (40, 65),
        (90, 170),
        (170, 245),
        (270, 310),
        (315, 345),
        (395, 422),
        (425, 467),
        (473, 508),
        (514, 550),
        (610, 638),
    ] {
        let mut ink = 0;
        let mut covered = 0;
        for y in top * scale..bottom * scale {
            for x in 40 * scale..485 * scale {
                let pixel = image.get_pixel(x, y);
                if pixel[0] < 150 && pixel[1] < 150 && pixel[2] < 150 {
                    ink += 1;
                    if boxes
                        .iter()
                        .any(|r| x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height)
                    {
                        covered += 1;
                    }
                }
            }
        }
        assert!(ink > 100, "Missing fixture text at y={top}");
        assert!(
            covered as f64 / ink as f64 > 0.99,
            "Uncovered text at y={top}: {covered}/{ink}; {boxes:?}"
        );
    }
}

#[test]
fn large_text_regions_cover_original_image_pixels() {
    let source = candy_macos::load(&fixture("sample.png")).unwrap();
    let image = image::imageops::resize(&source, 4000, 2640, image::imageops::FilterType::Nearest);
    let boxes = candy_macos::detect_text(&image).unwrap();
    assert_text_coverage(&image, &boxes);
    for rect in boxes {
        rect.validate(image.width(), image.height()).unwrap();
    }
}

#[test]
fn large_blank_image_has_no_text_regions() {
    let image = image::RgbaImage::from_pixel(4000, 2640, image::Rgba([255; 4]));
    assert!(candy_macos::detect_text(&image).unwrap().is_empty());
}
