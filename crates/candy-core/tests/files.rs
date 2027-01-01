use candy_core::{FileVersion, OriginalFile, OutputState, write_atomic_checked};
use std::{
    fs,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    sync::Barrier,
};

#[test]
fn changes_during_encoding_preserve_external_data_and_remove_temporary_output() {
    for change in ["replace", "write", "delete"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        fs::write(&path, b"original").unwrap();
        let version = FileVersion::open(&path).unwrap();
        let result = write_atomic_checked(
            &path,
            true,
            |_| version.verify(),
            |file| {
                file.write_all(b"our edit")?;
                match change {
                    "replace" => {
                        let replacement = dir.path().join("external.png");
                        fs::write(&replacement, b"external")?;
                        fs::rename(replacement, &path)?;
                    }
                    "write" => fs::write(&path, b"external")?,
                    _ => fs::remove_file(&path)?,
                }
                Ok(())
            },
        );
        assert!(result.is_err(), "{change}");
        if change == "delete" {
            assert!(!path.exists());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        } else {
            assert_eq!(fs::read(&path).unwrap(), b"external");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }
}

#[test]
fn concurrent_candy_saves_allow_only_one_writer_of_the_observed_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image.png");
    fs::write(&path, b"original").unwrap();
    let version = FileVersion::open(&path).unwrap();
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let save = |bytes: &'static [u8]| {
            write_atomic_checked(
                &path,
                true,
                |_| version.verify(),
                |file| {
                    file.write_all(bytes)?;
                    barrier.wait();
                    Ok(())
                },
            )
            .is_ok()
        };
        let first = scope.spawn(move || save(b"first"));
        let second = scope.spawn(move || save(b"second"));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_ne!(results.0, results.1);
    assert_eq!(
        fs::read(&path).unwrap(),
        if results.0 {
            b"first".as_slice()
        } else {
            b"second".as_slice()
        }
    );
}

#[test]
fn publication_preserves_permissions_and_returns_the_written_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image.png");
    fs::write(&path, b"original").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let old = FileVersion::open(&path).unwrap();
    let inode = fs::metadata(&path).unwrap().ino();
    let version = write_atomic_checked(
        &path,
        true,
        |_| old.verify(),
        |file| {
            file.write_all(b"saved")?;
            Ok(())
        },
    )
    .unwrap();
    assert_ne!(fs::metadata(&path).unwrap().ino(), inode);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    version.verify().unwrap();
    assert!(old.verify().is_err());
}

#[test]
fn reads_reject_changed_sources_and_first_saves_reject_new_destinations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image.png");
    let missing = OutputState::capture(&path).unwrap();
    fs::write(&path, b"original").unwrap();
    assert!(missing.verify().is_err());
    let source = OriginalFile::open(&path).unwrap();
    assert_eq!(source.read_bytes().unwrap(), b"original");
    fs::write(&path, b"external").unwrap();
    assert!(source.read_bytes().is_err());
}

#[test]
fn changed_parent_symlinks_cannot_redirect_a_checked_save() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    let alias = dir.path().join("alias");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    fs::write(first.join("output.png"), b"first").unwrap();
    fs::write(second.join("output.png"), b"second").unwrap();
    std::os::unix::fs::symlink(&first, &alias).unwrap();
    let path = alias.join("output.png");
    let state = OutputState::capture(&path).unwrap();
    fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(&second, &alias).unwrap();
    let result = write_atomic_checked(
        &path,
        true,
        |path| state.verify_at(path),
        |file| {
            file.write_all(b"edit")?;
            Ok(())
        },
    );
    assert!(result.is_err());
    assert_eq!(fs::read(first.join("output.png")).unwrap(), b"first");
    assert_eq!(fs::read(second.join("output.png")).unwrap(), b"second");
}

#[test]
fn original_snapshots_apply_the_svg_limit_before_reading() {
    let dir = tempfile::tempdir().unwrap();
    for extension in ["svg", "svgz"] {
        let path = dir.path().join(format!("large.{extension}"));
        fs::File::create(&path)
            .unwrap()
            .set_len(candy_core::svg::MAX_SVG_BYTES as u64 + 1)
            .unwrap();
        let source = OriginalFile::open(&path).unwrap();
        let error = source.read_bytes().unwrap_err();
        assert_eq!(
            error
                .downcast_ref::<candy_core::input::InputTooLarge>()
                .unwrap()
                .limit,
            candy_core::svg::MAX_SVG_BYTES
        );
    }
    let target = dir.path().join("extensionless");
    fs::File::create(&target)
        .unwrap()
        .set_len(candy_core::svg::MAX_SVG_BYTES as u64 + 1)
        .unwrap();
    let alias = dir.path().join("alias.svg");
    std::os::unix::fs::symlink(&target, &alias).unwrap();
    let error = OriginalFile::open(&alias)
        .unwrap()
        .read_bytes()
        .unwrap_err();
    assert_eq!(
        error
            .downcast_ref::<candy_core::input::InputTooLarge>()
            .unwrap()
            .limit,
        candy_core::svg::MAX_SVG_BYTES
    );
}
