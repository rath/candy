//! Synchronous C boundary for the native app. See candy.h for ownership and
//! threading contracts. No AppKit calls, callbacks, or UI-thread work lives here.
// All exported functions share the safety contract documented in candy.h.
#![allow(clippy::missing_safety_doc)]

use anyhow::{Context, Result, ensure};
use candy_core::{
    FileVersion, History, Operation, OriginalFile, OutputState, PixelRect, Rotation, SaveOptions,
    WebpMode,
};
use image::RgbaImage;
use std::{
    ffi::{CStr, CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    ptr,
    sync::Arc,
};

pub struct CandyDocument {
    history: History,
    source: Option<OriginalFile>,
    saved: Option<u64>,
    output: Option<SavedOutput>,
    revision: u64,
}
struct SavedOutput {
    requested: PathBuf,
    version: FileVersion,
}
pub struct CandyImage(Arc<RgbaImage>);

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CandyRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
impl From<CandyRect> for PixelRect {
    fn from(r: CandyRect) -> Self {
        Self::new(r.x, r.y, r.width, r.height)
    }
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CandyPoint {
    pub x: f32,
    pub y: f32,
}
/// Zero selects the format default; webp_mode 1 = lossless, 2 = lossy.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CandySaveOptions {
    pub quality: u8,
    pub webp_mode: u8,
}

impl CandySaveOptions {
    fn options(self) -> Result<SaveOptions> {
        ensure!(
            self.quality <= 100,
            "Quality must be between 1 and 100 (0 selects the default)"
        );
        let webp_mode = match self.webp_mode {
            0 => None,
            1 => Some(WebpMode::Lossless),
            2 => Some(WebpMode::Lossy),
            _ => anyhow::bail!("Invalid WebP compression mode"),
        };
        Ok(SaveOptions {
            quality: (self.quality != 0).then_some(self.quality),
            webp_mode,
        })
    }
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CandyState {
    pub width: u32,
    pub height: u32,
    pub state_id: u64,
    pub revision: u64,
    pub dirty: u8,
    pub can_undo: u8,
    pub can_redo: u8,
}
#[repr(C)]
pub struct CandyPreview {
    pub width: u32,
    pub height: u32,
    pub length: usize,
    pub data: *mut u8,
}
#[repr(C)]
pub struct CandyRegions {
    pub count: usize,
    pub data: *mut CandyRect,
}

// Errors are owned, per-call values; no global or thread-local error state.
fn guarded<T: Default>(error: *mut *mut c_char, f: impl FnOnce() -> Result<T>) -> T {
    if !error.is_null() {
        unsafe {
            *error = ptr::null_mut();
        }
    }
    let result = catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        Err(anyhow::anyhow!(
            "The image engine encountered an unexpected error"
        ))
    });
    match result {
        Ok(value) => value,
        Err(e) => {
            if !error.is_null() {
                let message = CString::new(format!("{e:#}").replace('\0', " ")).unwrap_or_default();
                unsafe {
                    *error = message.into_raw();
                }
            }
            T::default()
        }
    }
}
unsafe fn path(value: *const c_char) -> Result<PathBuf> {
    ensure!(!value.is_null(), "Missing file path");
    use std::os::unix::ffi::OsStrExt;
    Ok(std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(value) }.to_bytes()).into())
}
unsafe fn doc<'a>(value: *mut CandyDocument) -> Result<&'a mut CandyDocument> {
    unsafe { value.as_mut() }.context("Missing document")
}
unsafe fn items<'a, T>(value: *const T, count: usize) -> Result<&'a [T]> {
    ensure!(
        count <= isize::MAX as usize / std::mem::size_of::<T>(),
        "Invalid buffer length"
    );
    if count == 0 {
        return Ok(&[]);
    }
    ensure!(!value.is_null(), "Missing buffer");
    Ok(unsafe { std::slice::from_raw_parts(value, count) })
}
impl CandyDocument {
    fn new(image: RgbaImage, source: Option<OriginalFile>, dirty: bool) -> Self {
        let history = History::new(image);
        Self {
            history,
            source,
            saved: if dirty { None } else { Some(0) },
            output: None,
            revision: 0,
        }
    }
    fn image(&self) -> &Arc<RgbaImage> {
        self.history.image()
    }
    fn apply(&mut self, operation: Operation) -> Result<u8> {
        self.history.apply(operation)?;
        self.revision += 1;
        Ok(1)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_error_free(error: *mut c_char) {
    if !error.is_null() {
        drop(unsafe { CString::from_raw(error) });
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_open(
    file: *const c_char,
    error: *mut *mut c_char,
) -> *mut CandyDocument {
    guarded(error, || {
        let file = unsafe { path(file)? };
        let source = OriginalFile::open(&file)?;
        let hint = candy_macos::type_hint(&file).or_else(|| candy_macos::type_hint(source.path()));
        let image = candy_macos::load_snapshot_with_hint(
            &source.read_bytes()?,
            source.path(),
            hint.as_deref(),
        )?;
        Ok(Box::into_raw(Box::new(CandyDocument::new(
            image,
            Some(source),
            false,
        ))))
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_import(
    file: *const c_char,
    error: *mut *mut c_char,
) -> *mut CandyDocument {
    guarded(error, || {
        let image = candy_macos::load(&unsafe { path(file)? })?;
        // A stdin import starts as a clean viewing document, but has no source
        // to protect: its transport file can be deleted as soon as this returns.
        Ok(Box::into_raw(Box::new(CandyDocument::new(
            image, None, false,
        ))))
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_free(document: *mut CandyDocument) {
    if !document.is_null() {
        drop(unsafe { Box::from_raw(document) });
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_state(
    document: *mut CandyDocument,
    error: *mut *mut c_char,
) -> CandyState {
    guarded(error, || {
        let d = unsafe { doc(document)? };
        Ok(CandyState {
            width: d.image().width(),
            height: d.image().height(),
            state_id: d.history.state_id(),
            revision: d.revision,
            dirty: u8::from(d.saved != Some(d.history.state_id())),
            can_undo: u8::from(d.history.can_undo()),
            can_redo: u8::from(d.history.can_redo()),
        })
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_history(
    document: *mut CandyDocument,
    redo: u8,
    error: *mut *mut c_char,
) -> u8 {
    guarded(error, || {
        let d = unsafe { doc(document)? };
        if redo != 0 {
            d.history.redo()?;
        } else {
            d.history.undo()?;
        }
        d.revision += 1;
        Ok(1)
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_resize(
    document: *mut CandyDocument,
    width: u32,
    height: u32,
    error: *mut *mut c_char,
) -> u8 {
    guarded(error, || {
        unsafe { doc(document)? }.apply(Operation::Resize { width, height })
    })
}
/// Rotates by a quarter turn: clockwise when `clockwise` is non-zero.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_rotate(
    document: *mut CandyDocument,
    clockwise: u8,
    error: *mut *mut c_char,
) -> u8 {
    guarded(error, || {
        unsafe { doc(document)? }.apply(Operation::Rotate(if clockwise != 0 {
            Rotation::Clockwise
        } else {
            Rotation::CounterClockwise
        }))
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_flatten(
    document: *mut CandyDocument,
    r: u8,
    g: u8,
    b: u8,
    error: *mut *mut c_char,
) -> u8 {
    guarded(error, || {
        unsafe { doc(document)? }.apply(Operation::Flatten([r, g, b]))
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_mosaic(
    document: *mut CandyDocument,
    rects: *const CandyRect,
    count: usize,
    block: u32,
    error: *mut *mut c_char,
) -> u8 {
    guarded(error, || {
        let regions = unsafe { items(rects, count)? }
            .iter()
            .copied()
            .map(Into::into)
            .collect();
        unsafe { doc(document)? }.apply(Operation::Mosaic { regions, block })
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_highlight(
    document: *mut CandyDocument,
    points: *const CandyPoint,
    count: usize,
    width: f32,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
    error: *mut *mut c_char,
) -> u8 {
    guarded(error, || {
        let points = unsafe { items(points, count)? }
            .iter()
            .map(|p| [p.x, p.y])
            .collect();
        unsafe { doc(document)? }.apply(Operation::Highlight {
            points,
            width,
            color: [r, g, b, a],
        })
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_extract(
    document: *mut CandyDocument,
    rect: CandyRect,
    error: *mut *mut c_char,
) -> *mut CandyDocument {
    guarded(error, || {
        let d = unsafe { doc(document)? };
        let image = candy_core::apply(d.image(), &Operation::Crop(rect.into()))?;
        // Derived images retain protection of the input they came from.
        Ok(Box::into_raw(Box::new(CandyDocument::new(
            image,
            d.source.clone(),
            true,
        ))))
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_save(
    document: *mut CandyDocument,
    file: *const c_char,
    error: *mut *mut c_char,
) -> u8 {
    unsafe { candy_document_save_with_options(document, file, CandySaveOptions::default(), error) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_save_with_options(
    document: *mut CandyDocument,
    file: *const c_char,
    options: CandySaveOptions,
    error: *mut *mut c_char,
) -> u8 {
    guarded(error, || {
        let options = options.options()?;
        let d = unsafe { doc(document)? };
        let file = unsafe { path(file)? };
        if let Some(source) = &d.source {
            source.protect(&file)?;
        }
        let requested = std::path::absolute(&file)?;
        let output = match &d.output {
            Some(saved) if saved.requested == requested || saved.version.matches_path(&file)? => {
                OutputState::Existing(saved.version.clone())
            }
            _ => OutputState::capture(&file)?,
        };
        output.verify_at(&file)?;
        let version =
            candy_macos::save_with_options_checked(d.image(), &file, true, options, |path| {
                if let Some(source) = &d.source {
                    source.protect(path)?;
                }
                output.verify_at(path)
            })?;
        d.output = Some(SavedOutput { requested, version });
        d.saved = Some(d.history.state_id());
        Ok(1)
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_preview(
    document: *mut CandyDocument,
    error: *mut *mut c_char,
) -> *mut CandyPreview {
    guarded(error, || {
        let d = unsafe { doc(document)? };
        let mut preview = candy_core::preview(d.image(), 4096, 4096)?;
        let (width, height) = preview.dimensions();
        candy_core::premultiply(&mut preview);
        let bytes = preview.into_raw().into_boxed_slice();
        let length = bytes.len();
        let data = Box::into_raw(bytes).cast::<u8>();
        Ok(Box::into_raw(Box::new(CandyPreview {
            width,
            height,
            length,
            data,
        })))
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_preview_free(preview: *mut CandyPreview) {
    if !preview.is_null() {
        let p = unsafe { Box::from_raw(preview) };
        drop(unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(p.data, p.length)) });
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_document_snapshot(
    document: *mut CandyDocument,
    error: *mut *mut c_char,
) -> *mut CandyImage {
    guarded(error, || {
        Ok(Box::into_raw(Box::new(CandyImage(
            unsafe { doc(document)? }.image().clone(),
        ))))
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_image_free(image: *mut CandyImage) {
    if !image.is_null() {
        drop(unsafe { Box::from_raw(image) });
    }
}
/// The image rectangle, `{0, 0, width, height}`; all zero for a missing image.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_image_bounds(image: *const CandyImage) -> CandyRect {
    unsafe { image.as_ref() }.map_or_else(CandyRect::default, |image| CandyRect {
        x: 0,
        y: 0,
        width: image.0.width(),
        height: image.0.height(),
    })
}
/// Copies the straight-alpha RGBA8 rows of `rect` into `out`, which must hold exactly
/// `rect.width * rect.height * 4` bytes. Nothing is written unless the call succeeds.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_image_pixels(
    image: *const CandyImage,
    rect: CandyRect,
    out: *mut u8,
    length: usize,
    error: *mut *mut c_char,
) -> u8 {
    guarded(error, || {
        let image = &unsafe { image.as_ref() }.context("Missing image")?.0;
        let rect = PixelRect::from(rect).validate(image.width(), image.height())?;
        let row = rect.width as usize * 4;
        ensure!(
            row.checked_mul(rect.height as usize) == Some(length),
            "Pixel buffer does not match the rectangle"
        );
        ensure!(!out.is_null(), "Missing buffer");
        let out = unsafe { std::slice::from_raw_parts_mut(out, length) };
        let stride = image.width() as usize * 4;
        let source = image.as_raw();
        for (y, target) in out.chunks_exact_mut(row).enumerate() {
            let start = (rect.y as usize + y) * stride + rect.x as usize * 4;
            target.copy_from_slice(&source[start..start + row]);
        }
        Ok(1)
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_image_detect(
    image: *const CandyImage,
    error: *mut *mut c_char,
) -> *mut CandyRegions {
    guarded(error, || {
        let image = unsafe { image.as_ref() }.context("Missing image")?;
        let regions: Box<[_]> = candy_macos::detect_text(&image.0)?
            .into_iter()
            .map(|r| CandyRect {
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
            })
            .collect();
        let count = regions.len();
        let data = Box::into_raw(regions).cast::<CandyRect>();
        Ok(Box::into_raw(Box::new(CandyRegions { count, data })))
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn candy_regions_free(regions: *mut CandyRegions) {
    if !regions.is_null() {
        let r = unsafe { Box::from_raw(regions) };
        drop(unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(r.data, r.count)) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn document() -> CandyDocument {
        CandyDocument::new(
            RgbaImage::from_pixel(8, 6, image::Rgba([100, 200, 50, 128])),
            None,
            false,
        )
    }
    #[test]
    fn failed_edit_does_not_commit_history_or_pixels() {
        let mut d = document();
        let before = d.image().clone();
        assert!(
            d.apply(Operation::Resize {
                width: 0,
                height: 1
            })
            .is_err()
        );
        assert_eq!(**d.image(), *before);
        assert!(!d.history.can_undo());
        assert_eq!(d.revision, 0);
    }
    #[test]
    fn ffi_errors_and_preview_ownership_are_explicit() {
        let mut error = ptr::null_mut();
        unsafe {
            assert_eq!(candy_document_resize(ptr::null_mut(), 1, 1, &mut error), 0);
            assert!(!error.is_null());
            candy_error_free(error);
            let mut d = document();
            assert_eq!(candy_document_rotate(&mut d, 1, &mut error), 1);
            assert!(error.is_null());
            assert_eq!((d.image().width(), d.image().height()), (6, 8));
            assert_eq!(candy_document_rotate(&mut d, 0, &mut error), 1);
            assert_eq!((d.image().width(), d.image().height()), (8, 6));
            let preview = candy_document_preview(&mut d, &mut error);
            assert!(error.is_null());
            assert_eq!((*preview).length, 8 * 6 * 4);
            assert_eq!(
                std::slice::from_raw_parts((*preview).data, 4),
                &[50, 100, 25, 128]
            );
            candy_preview_free(preview);
            assert_eq!(
                candy_document_mosaic(&mut d, ptr::null(), 1, 12, &mut error),
                0
            );
            assert!(!error.is_null());
            candy_error_free(error);
            candy_preview_free(ptr::null_mut());
        }
    }
    #[test]
    fn reduced_previews_keep_premultiplied_edge_colors() {
        let mut d = CandyDocument::new(
            RgbaImage::from_fn(8192, 2, |x, _| {
                if x % 2 == 0 {
                    image::Rgba([255, 0, 0, 255])
                } else {
                    image::Rgba([0; 4])
                }
            }),
            None,
            false,
        );
        let mut error = ptr::null_mut();
        unsafe {
            let p = candy_document_preview(&mut d, &mut error);
            assert!(!p.is_null() && error.is_null());
            assert_eq!(((*p).width, (*p).height), (4096, 1));
            for pixel in std::slice::from_raw_parts((*p).data, (*p).length)
                .as_chunks::<4>()
                .0
            {
                assert_eq!(pixel[0], pixel[3]);
                assert!(pixel[3] > 0 && pixel[3] < 255);
            }
            candy_preview_free(p);
        }
        assert_eq!(d.image().dimensions(), (8192, 2));
    }

    #[test]
    fn snapshots_survive_edits_and_document_destruction() {
        let mut d = document();
        let mut error = ptr::null_mut();
        unsafe {
            let snapshot = candy_document_snapshot(&mut d, &mut error);
            d.apply(Operation::Resize {
                width: 2,
                height: 2,
            })
            .unwrap();
            drop(d);
            assert_eq!((*snapshot).0.dimensions(), (8, 6));
            candy_image_free(snapshot);
        }
    }
    #[test]
    fn image_pixels_copy_straight_alpha_rows_inside_the_image() {
        let mut d = CandyDocument::new(
            RgbaImage::from_fn(4, 3, |x, y| {
                image::Rgba([x as u8 * 10, y as u8 * 10, 200, 128])
            }),
            None,
            false,
        );
        let mut error = ptr::null_mut();
        let rect = |x, y, width, height| CandyRect {
            x,
            y,
            width,
            height,
        };
        unsafe {
            let bounds = candy_image_bounds(ptr::null());
            assert_eq!((bounds.width, bounds.height), (0, 0));
            let image = candy_document_snapshot(&mut d, &mut error);
            let bounds = candy_image_bounds(image);
            assert_eq!(
                (bounds.x, bounds.y, bounds.width, bounds.height),
                (0, 0, 4, 3)
            );
            let mut out = [0u8; 16];
            assert_eq!(
                candy_image_pixels(image, rect(2, 1, 2, 2), out.as_mut_ptr(), 16, &mut error),
                1
            );
            assert!(error.is_null());
            // Unlike the preview, colors are not multiplied by alpha.
            assert_eq!(
                out,
                [
                    20, 10, 200, 128, 30, 10, 200, 128, 20, 20, 200, 128, 30, 20, 200, 128
                ]
            );
            let mut untouched = [7u8; 16];
            let buffer = untouched.as_mut_ptr();
            for (area, length, out) in [
                (rect(3, 1, 2, 2), 16, buffer),
                (rect(0, 2, 2, 2), 16, buffer),
                (rect(0, 0, 0, 1), 0, buffer),
                (rect(u32::MAX, 0, 2, 2), 16, buffer),
                (rect(0, 0, 2, 2), 12, buffer),
                (rect(0, 0, 2, 2), 16, ptr::null_mut()),
            ] {
                assert_eq!(candy_image_pixels(image, area, out, length, &mut error), 0);
                assert!(!error.is_null());
                candy_error_free(error);
            }
            assert_eq!(untouched, [7u8; 16]);
            candy_image_free(image);
        }
    }
    #[test]
    fn saves_track_history_branches_and_protect_derived_originals() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("original.png");
        let copy = temp.path().join("copy.png");
        let mut d = document();
        candy_core::save_atomic(d.image(), &source, false).unwrap();
        d.source = Some(OriginalFile::open(&source).unwrap());
        let source_c = CString::new(source.to_str().unwrap()).unwrap();
        let copy_c = CString::new(copy.to_str().unwrap()).unwrap();
        let mut error = ptr::null_mut();
        unsafe {
            d.apply(Operation::Flatten([255; 3])).unwrap();
            assert_eq!(candy_document_save(&mut d, copy_c.as_ptr(), &mut error), 1);
            assert_eq!(candy_document_state(&mut d, &mut error).dirty, 0);
            candy_document_history(&mut d, 0, &mut error);
            d.apply(Operation::Flatten([0; 3])).unwrap();
            assert_eq!(candy_document_state(&mut d, &mut error).dirty, 1);
            let crop = candy_document_extract(
                &mut d,
                CandyRect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
                &mut error,
            );
            assert_eq!(candy_document_save(crop, source_c.as_ptr(), &mut error), 0);
            candy_error_free(error);
            candy_document_free(crop);
            let alias = temp.path().join("alias.png");
            std::fs::hard_link(&source, &alias).unwrap();
            let alias_c = CString::new(alias.to_str().unwrap()).unwrap();
            assert_eq!(candy_document_save(&mut d, alias_c.as_ptr(), &mut error), 0);
            candy_error_free(error);
        }
    }

    #[test]
    fn repeated_saves_reject_a_retargeted_parent_and_keep_the_document_dirty() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        let alias = temp.path().join("alias");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        std::os::unix::fs::symlink(&first, &alias).unwrap();
        let path = CString::new(alias.join("output.png").to_str().unwrap()).unwrap();
        let mut d = document();
        let mut error = ptr::null_mut();
        unsafe {
            assert_eq!(candy_document_save(&mut d, path.as_ptr(), &mut error), 1);
            let saved = std::fs::read(first.join("output.png")).unwrap();
            std::fs::write(second.join("output.png"), b"external").unwrap();
            std::fs::remove_file(&alias).unwrap();
            std::os::unix::fs::symlink(&second, &alias).unwrap();
            d.apply(Operation::Rotate(Rotation::Clockwise)).unwrap();
            assert_eq!(candy_document_save(&mut d, path.as_ptr(), &mut error), 0);
            assert!(!error.is_null());
            candy_error_free(error);
            assert_eq!(candy_document_state(&mut d, &mut error).dirty, 1);
            assert_eq!(std::fs::read(first.join("output.png")).unwrap(), saved);
            assert_eq!(
                std::fs::read(second.join("output.png")).unwrap(),
                b"external"
            );
            let recovery = CString::new(second.join("recovery.png").to_str().unwrap()).unwrap();
            assert_eq!(
                candy_document_save(&mut d, recovery.as_ptr(), &mut error),
                1
            );
            assert_eq!(candy_document_state(&mut d, &mut error).dirty, 0);
        }
    }

    #[test]
    fn moved_or_deleted_originals_allow_copies_but_remain_protected() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("original.png");
        let moved = temp.path().join("moved.png");
        let copy = temp.path().join("copy.png");
        let hard = temp.path().join("hard.png");
        let symbolic = temp.path().join("symbolic.png");
        candy_core::save_atomic(document().image(), &source, false).unwrap();
        let original = std::fs::read(&source).unwrap();
        let cpath = |p: &std::path::Path| CString::new(p.to_str().unwrap()).unwrap();
        let mut error = ptr::null_mut();
        unsafe {
            let d = candy_document_open(cpath(&source).as_ptr(), &mut error);
            assert!(!d.is_null() && error.is_null());
            assert_eq!(candy_document_rotate(d, 1, &mut error), 1);
            let crop = candy_document_extract(
                d,
                CandyRect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
                &mut error,
            );
            assert!(!crop.is_null() && error.is_null());
            std::fs::rename(&source, &moved).unwrap();
            assert_eq!(candy_document_save(d, cpath(&copy).as_ptr(), &mut error), 1);
            assert!(error.is_null());
            std::fs::write(&source, b"replacement at old path").unwrap();
            std::fs::hard_link(&moved, &hard).unwrap();
            std::os::unix::fs::symlink(&moved, &symbolic).unwrap();
            for target in [&source, &moved, &hard, &symbolic] {
                for doc in [d, crop] {
                    assert_eq!(
                        candy_document_save(doc, cpath(target).as_ptr(), &mut error),
                        0
                    );
                    assert!(!error.is_null());
                    candy_error_free(error);
                }
            }
            assert_eq!(std::fs::read(&moved).unwrap(), original);
            assert_eq!(std::fs::read(&source).unwrap(), b"replacement at old path");
            for p in [&source, &moved, &hard, &symbolic] {
                std::fs::remove_file(p).unwrap();
            }
            assert_eq!(
                candy_document_save(crop, cpath(&copy).as_ptr(), &mut error),
                1
            );
            assert!(error.is_null());
            assert_eq!(
                candy_document_save(d, cpath(&source).as_ptr(), &mut error),
                0
            );
            candy_error_free(error);
            candy_document_free(crop);
            candy_document_free(d);
        }
        assert_eq!(candy_macos::load(&copy).unwrap().dimensions(), (2, 2));
    }

    #[test]
    fn save_options_validate_at_the_c_boundary_without_committing_failed_saves() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("output.webp");
        let path_c = CString::new(path.to_str().unwrap()).unwrap();
        std::fs::write(&path, b"existing output").unwrap();
        let mut d = document();
        d.apply(Operation::Rotate(Rotation::Clockwise)).unwrap();
        let saved = d.saved;
        let mut error = ptr::null_mut();
        for options in [
            CandySaveOptions {
                quality: 101,
                webp_mode: 2,
            },
            CandySaveOptions {
                quality: 80,
                webp_mode: 3,
            },
            CandySaveOptions {
                quality: 80,
                webp_mode: 1,
            },
        ] {
            unsafe {
                assert_eq!(
                    candy_document_save_with_options(&mut d, path_c.as_ptr(), options, &mut error),
                    0
                );
                assert!(!error.is_null());
                candy_error_free(error);
            }
            assert_eq!(d.saved, saved);
            assert_eq!(std::fs::read(&path).unwrap(), b"existing output");
        }
        unsafe {
            assert_eq!(
                candy_document_save_with_options(
                    &mut d,
                    path_c.as_ptr(),
                    CandySaveOptions {
                        quality: 80,
                        webp_mode: 2,
                    },
                    &mut error
                ),
                1
            );
            assert!(error.is_null());
        }
        assert_eq!(d.saved, Some(d.history.state_id()));
        assert_eq!(
            candy_macos::load(&path).unwrap().dimensions(),
            d.image().dimensions()
        );
    }
}
