//! Small macOS boundary. Image and Vision objects stay on the calling worker
//! thread. Shared by the CLI and the Swift app through candy-ffi. SVG, which
//! Image I/O does not decode, is rasterized by `candy_core::svg`.
use anyhow::{Context, Result, bail, ensure};
use candy_core::{PixelRect, validate_dimensions};
use image::{DynamicImage, RgbaImage};
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFData, CFDictionary, CFMutableData, CFNumber, CFRetained, CFString,
    CFType, CGPoint, CGRect, CGSize, ConcreteType,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGContext,
    CGDataProvider, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSDictionary, NSString};
use objc2_image_io::{
    CGImageDestination, CGImageSource, CGImageSourceStatus,
    kCGImageDestinationLossyCompressionQuality, kCGImagePropertyColorModel,
    kCGImagePropertyDPIHeight, kCGImagePropertyDPIWidth, kCGImagePropertyDepth,
    kCGImagePropertyHasAlpha, kCGImagePropertyIsFloat, kCGImagePropertyIsIndexed,
    kCGImagePropertyOrientation, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
    kCGImagePropertyProfileName, kCGImageSourceCreateThumbnailFromImageAlways,
    kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceThumbnailMaxPixelSize,
    kCGImageSourceTypeIdentifierHint,
};
use objc2_uniform_type_identifiers::UTType;
use objc2_vision::{VNDetectTextRectanglesRequest, VNImageRequestHandler, VNRequest};
use std::{io::Cursor, path::Path};

/// Display names for common type identifiers. Candy opens anything Image I/O
/// decodes plus SVG; this list only names the formats people meet most.
const FORMATS: [(&str, &str); 20] = [
    ("public.png", "PNG"),
    ("public.jpeg", "JPEG"),
    ("org.webmproject.webp", "WebP"),
    ("public.heic", "HEIC"),
    ("public.heif", "HEIF"),
    ("public.avif", "AVIF"),
    ("com.compuserve.gif", "GIF"),
    ("public.tiff", "TIFF"),
    ("com.microsoft.bmp", "BMP"),
    ("public.jpeg-2000", "JPEG 2000"),
    ("public.jpeg-xl", "JPEG XL"),
    ("com.adobe.photoshop-image", "PSD"),
    ("com.truevision.tga-image", "TGA"),
    ("com.microsoft.ico", "ICO"),
    ("com.apple.icns", "ICNS"),
    ("com.ilm.openexr-image", "OpenEXR"),
    ("public.radiance", "Radiance HDR"),
    ("public.pbm", "PBM"),
    ("com.adobe.raw-image", "DNG"),
    (candy_core::svg::UTI, "SVG"),
];

/// Filename extensions of the document types offered by the macOS editor.
/// Directory listings use these tags without opening every file.
pub fn is_image_extension(extension: &str) -> bool {
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "jpe"
            | "webp"
            | "heic"
            | "heif"
            | "hif"
            | "avif"
            | "gif"
            | "tif"
            | "tiff"
            | "bmp"
            | "dib"
            | "jp2"
            | "jpf"
            | "jpx"
            | "j2k"
            | "j2c"
            | "jxl"
            | "psd"
            | "tga"
            | "ico"
            | "icns"
            | "exr"
            | "hdr"
            | "pbm"
            | "pgm"
            | "ppm"
            | "pfm"
            | "dng"
            | "3fr"
            | "arw"
            | "axr"
            | "cr2"
            | "cr3"
            | "crw"
            | "dcr"
            | "dxo"
            | "erf"
            | "fff"
            | "iiq"
            | "mos"
            | "mrw"
            | "nef"
            | "nefx"
            | "nrw"
            | "orf"
            | "pef"
            | "raf"
            | "raw"
            | "rw2"
            | "rwl"
            | "sr2"
            | "srf"
            | "srw"
            | "svg"
            | "svgz"
    )
}

fn format_name(uti: &str) -> Option<&'static str> {
    FORMATS
        .iter()
        .find(|(kind, _)| *kind == uti)
        .map(|(_, name)| *name)
        // Vendors name RAW types both ways: com.canon.cr2-raw-image and
        // com.nikon.raw-image.
        .or_else(|| uti.ends_with("raw-image").then_some("RAW"))
}

/// Native output type identifiers and display names, keyed by lowercase
/// extension. TIFF uses a straight-alpha encoder; other types use Image I/O.
/// Remaining formats go through `candy_core::export_format`.
fn image_io_format(extension: &str) -> Option<(&'static str, &'static str)> {
    Some(match extension {
        "heic" | "heif" => ("public.heic", "HEIC"),
        "avif" => ("public.avif", "AVIF"),
        "tif" | "tiff" => ("public.tiff", "TIFF"),
        // Image I/O cannot read the alpha-capable BMP header the image crate
        // writes, so BMP is encoded here too.
        "bmp" => ("com.microsoft.bmp", "BMP"),
        "jp2" | "j2k" | "jpf" | "jpx" => ("public.jpeg-2000", "JPEG 2000"),
        _ => return None,
    })
}

/// Image I/O quality for HEIC, AVIF and JPEG 2000 exports, on its 0–1 scale.
pub const LOSSY_QUALITY: f64 = 0.85;

fn read(path: &Path, original_path: &Path) -> Result<Vec<u8>> {
    let limit = if [path, original_path]
        .iter()
        .any(|path| matches!(candy_core::extension(path).as_str(), "svg" | "svgz"))
    {
        candy_core::svg::MAX_SVG_BYTES
    } else {
        candy_core::input::MAX_INPUT_BYTES
    };
    candy_core::input::read_file(path, limit)
}

/// The type macOS assigns to a filename extension, as an Image I/O hint.
/// Camera RAW files are TIFF containers: sniffing the bytes alone finds only
/// the small TIFF thumbnail at their start. A hint that disagrees with the
/// contents does not override them.
pub fn type_hint(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?;
    let kind = UTType::typeWithFilenameExtension(&NSString::from_str(extension))?;
    let identifier = kind.identifier().to_string();
    // Unknown extensions get a dynamic placeholder type that names no format.
    (!identifier.starts_with("dyn.")).then_some(identifier)
}

fn source_hint(path: &Path, original_hint: Option<&str>) -> Option<String> {
    original_hint.map(str::to_owned).or_else(|| type_hint(path))
}

/// Opens image file bytes with Image I/O and reads the first image's header
/// properties.
fn open(
    bytes: &[u8],
    hint: Option<&str>,
) -> Result<(CFRetained<CGImageSource>, String, CFRetained<CFDictionary>)> {
    let data = CFData::from_bytes(bytes);
    let hint = hint.map(CFString::from_str);
    let options = hint.as_deref().map(|hint| {
        CFDictionary::<CFString, CFType>::from_slices(
            &[unsafe { kCGImageSourceTypeIdentifierHint }],
            &[hint],
        )
    });
    // SAFETY: The data and options are retained CF objects that outlive each
    // native call.
    let source =
        unsafe { CGImageSource::with_data(&data, options.as_deref().map(|o| o.as_opaque())) }
            .context("Cannot decode this image")?;
    let kind = unsafe { source.r#type() }
        .context("Unknown image format")?
        .to_string();
    let props =
        unsafe { source.properties_at_index(0, None) }.context("Cannot read image properties")?;
    Ok((source, kind, props))
}

/// Decodes the first image of `path` as straight-alpha sRGB pixels with EXIF
/// orientation applied. SVG is rasterized at the size `candy_core::svg` picks.
pub fn load(path: &Path) -> Result<RgbaImage> {
    let resolved = path
        .canonicalize()
        .with_context(|| format!("Cannot resolve {}", path.display()))?;
    let bytes = read(&resolved, path)?;
    load_snapshot_with_hint(&bytes, &resolved, type_hint(path).as_deref())
}

/// Decode a previously read file snapshot. Pass its resolved path so SVG
/// resources and camera RAW hints use the same file identity as the read.
pub fn load_snapshot(bytes: &[u8], path: &Path) -> Result<RgbaImage> {
    load_snapshot_with_hint(bytes, path, None)
}

/// Decode a resolved file snapshot while preserving a caller's filename hint,
/// such as a `.cr3` symlink pointing to an extensionless camera RAW file.
pub fn load_snapshot_with_hint(bytes: &[u8], path: &Path, hint: Option<&str>) -> Result<RgbaImage> {
    candy_core::input::check_size(bytes.len() as u64, candy_core::input::MAX_INPUT_BYTES)?;
    if candy_core::svg::is_svg(path, bytes) {
        return candy_core::svg::render(bytes, path.parent());
    }
    decode(bytes, source_hint(path, hint).as_deref())
}

/// Fitted pixels and the original file properties from the same read.
pub struct ImagePreview {
    pub pixels: RgbaImage,
    pub metadata: Metadata,
    pub file_size: u64,
}

/// Decode a bounded display preview. JPEG marker completeness is checked, but
/// native thumbnail decoding may skip damaged entropy data outside its needs.
/// Editing and saving always use the full decode path, never these pixels.
pub fn load_preview(path: &Path, max_width: u32, max_height: u32) -> Result<ImagePreview> {
    ensure!(
        max_width > 0 && max_height > 0,
        "Preview bounds must be positive"
    );
    let hint = type_hint(path);
    let original_path = path;
    let path = path
        .canonicalize()
        .with_context(|| format!("Cannot resolve {}", path.display()))?;
    let bytes = read(&path, original_path)?;
    let hint = source_hint(&path, hint.as_deref());
    let (pixels, metadata) = if candy_core::svg::is_svg(&path, &bytes) {
        let (pixels, (width, height)) =
            candy_core::svg::render_preview(&bytes, path.parent(), max_width, max_height)?;
        (pixels, svg_metadata(width, height))
    } else {
        autoreleasepool(|_| -> Result<_> {
            let (source, uti, props) = open(&bytes, hint.as_deref())?;
            let metadata = native_metadata(&source, uti, &props)?;
            validate_dimensions(metadata.width, metadata.height)?;
            validate_encoded_pixels(&bytes, &metadata.uti)?;
            // Decode at about the fitted size, then resize to exactly what
            // `candy_core::preview` gives the full image: Image I/O rounds a
            // thumbnail's shorter side differently for different formats.
            let (width, height) = metadata.display_dimensions();
            let (fit_width, fit_height) =
                candy_core::preview_dimensions(width, height, max_width, max_height);
            let limit = CFNumber::new_i64(i64::from(fit_width.max(fit_height)));
            let yes = CFBoolean::new(true);
            let options = CFDictionary::<CFString, CFType>::from_slices(
                &[
                    unsafe { kCGImageSourceThumbnailMaxPixelSize },
                    unsafe { kCGImageSourceCreateThumbnailFromImageAlways },
                    unsafe { kCGImageSourceCreateThumbnailWithTransform },
                ],
                &[&limit, yes, yes],
            );
            // SAFETY: The source and options stay alive throughout decoding.
            // Image I/O has already applied EXIF orientation to this thumbnail.
            let thumb = unsafe { source.thumbnail_at_index(0, Some(options.as_opaque())) }
                .context("Image I/O could not decode the preview")?;
            let mut pixels = straight_rgba(&thumb)?;
            validate_decode_status(&source)?;
            if pixels.dimensions() != (fit_width, fit_height) {
                pixels = candy_core::resize_preview(&pixels, fit_width, fit_height)?;
            }
            Ok((pixels, metadata))
        })?
    };
    Ok(ImagePreview {
        pixels,
        metadata,
        file_size: bytes.len() as u64,
    })
}

/// Decodes an image without a filename, including SVG and gzip-compressed SVGZ.
/// Relative SVG resources resolve against the caller's current directory.
pub fn load_bytes(bytes: &[u8]) -> Result<RgbaImage> {
    candy_core::input::check_size(bytes.len() as u64, candy_core::input::MAX_INPUT_BYTES)?;
    if candy_core::svg::is_svg(Path::new(""), bytes) || bytes.starts_with(&[0x1f, 0x8b]) {
        return candy_core::svg::render(bytes, None);
    }
    decode(bytes, None)
}

fn decode(bytes: &[u8], hint: Option<&str>) -> Result<RgbaImage> {
    autoreleasepool(|_| {
        let (source, uti, props) = open(bytes, hint)?;
        let (width, height) = source_dimensions(&props)?;
        validate_dimensions(width, height)?;
        validate_encoded_pixels(bytes, &uti)?;
        decode_source(&source, width, height, source_orientation(&props))
    })
}

fn source_orientation(props: &CFDictionary) -> u8 {
    property_number(props, unsafe { kCGImagePropertyOrientation })
        .filter(|o| (1..=8).contains(o))
        .map_or(1, |o| o as u8)
}

fn decode_source(
    source: &CGImageSource,
    width: u32,
    height: u32,
    orientation: u8,
) -> Result<RgbaImage> {
    validate_dimensions(width, height)?;
    let cg_image = unsafe { source.image_at_index(0, None) }
        .context("Image I/O could not decode the image")?;
    let mut image = DynamicImage::ImageRgba8(straight_rgba(&cg_image)?);
    validate_decode_status(source)?;
    if let Some(orientation) = image::metadata::Orientation::from_exif(orientation) {
        image.apply_orientation(orientation);
    }
    Ok(image.into_rgba8())
}

fn validate_decode_status(source: &CGImageSource) -> Result<()> {
    // Some codecs provide a partially decoded CGImage even on unexpected EOF.
    // Check after consuming the pixels, since decoding may be deferred.
    let status = unsafe { source.status_at_index(0) };
    ensure!(
        status == CGImageSourceStatus::StatusComplete,
        "Image data is incomplete or damaged (decoder status {})",
        status.0
    );
    Ok(())
}

fn validate_encoded_pixels(bytes: &[u8], uti: &str) -> Result<()> {
    if uti == "public.jpeg" {
        return validate_jpeg_ending(bytes).context("Incomplete or damaged JPEG data");
    }
    if uti != "public.png" {
        return Ok(());
    }
    // Image I/O can report a truncated PNG as complete and fill missing rows
    // with transparent pixels. Validate the compressed stream and chunk CRCs
    // independently, one row at a time, before trusting its color conversion.
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.ignore_checksums(false);
    let mut reader = decoder
        .read_info()
        .context("Incomplete or damaged PNG header")?;
    validate_dimensions(reader.info().width, reader.info().height)?;
    while reader
        .next_row()
        .context("Incomplete or damaged PNG pixels")?
        .is_some()
    {}
    reader
        .finish()
        .context("Incomplete or damaged PNG ending")?;
    Ok(())
}

/// Native thumbnail decoding may finish before it reaches a missing JPEG end
/// marker. Walk segments and entropy-coded scans to locate the actual EOI,
/// excluding marker-looking bytes in EXIF thumbnails or stuffed scan data.
/// Trailing application data after EOI is permitted by existing JPEG readers.
fn validate_jpeg_ending(bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.starts_with(&[0xff, 0xd8]),
        "Missing JPEG start marker"
    );
    let mut offset = 2;
    let mut in_scan = false;
    let mut saw_scan = false;
    loop {
        if in_scan {
            while bytes.get(offset).is_some_and(|byte| *byte != 0xff) {
                offset += 1;
            }
        }
        ensure!(bytes.get(offset) == Some(&0xff), "Missing JPEG marker");
        while bytes.get(offset) == Some(&0xff) {
            offset += 1;
        }
        let marker = *bytes.get(offset).context("Missing JPEG end marker")?;
        offset += 1;
        match marker {
            0x00 => {
                ensure!(in_scan, "Stuffed byte outside JPEG scan");
                continue;
            }
            0x01 | 0xd0..=0xd7 => continue, // TEM and restart markers have no length.
            0xd8 => bail!("Unexpected JPEG start marker"),
            0xd9 => {
                ensure!(saw_scan, "JPEG contains no pixel scan");
                return Ok(());
            }
            _ => {}
        }
        let length_bytes = bytes
            .get(offset..offset + 2)
            .context("Missing JPEG segment length")?;
        let length = usize::from(u16::from_be_bytes([length_bytes[0], length_bytes[1]]));
        ensure!(
            length >= 2 && length <= bytes.len() - offset,
            "Truncated JPEG segment"
        );
        offset += length;
        // DNL can appear inside a scan. Other variable-length markers end the
        // current scan until the next SOS, including in progressive JPEGs.
        in_scan = marker == 0xda || (in_scan && marker == 0xdc);
        saw_scan |= marker == 0xda;
    }
}

/// Image I/O can already supply tightly packed straight-alpha sRGB pixels,
/// including for RGBA PNGs. Drawing these through an 8-bit premultiplied
/// context would reduce an alpha-1 pixel to just two levels per channel.
fn copy_straight_rgba(image: &CGImage, w: usize, h: usize) -> Option<RgbaImage> {
    let image = Some(image);
    let layout = CGImage::bitmap_info(image).bits();
    let rgba = CGImageAlphaInfo::Last.0;
    if ![rgba, rgba | CGImageByteOrderInfo::Order32Big.0].contains(&layout)
        || CGImage::bits_per_component(image) != 8
        || CGImage::bits_per_pixel(image) != 32
        || CGImage::bytes_per_row(image) != w * 4
        || !CGImage::decode(image).is_null()
    {
        return None;
    }
    let space = CGImage::color_space(image)?;
    let name = CGColorSpace::name(Some(&space))?;
    if &*name != unsafe { kCGColorSpaceSRGB } {
        return None;
    }
    let provider = CGImage::data_provider(image)?;
    let data = CGDataProvider::data(Some(&provider))?;
    if data.len() != w * h * 4 {
        return None;
    }
    RgbaImage::from_raw(w as u32, h as u32, data.to_vec())
}

fn straight_rgba(cg_image: &CGImage) -> Result<RgbaImage> {
    let w = CGImage::width(Some(cg_image));
    let h = CGImage::height(Some(cg_image));
    validate_dimensions(w.try_into()?, h.try_into()?)?;
    if let Some(image) = copy_straight_rgba(cg_image, w, h) {
        return Ok(image);
    }
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .context("Cannot create sRGB color space")?;
    let mut pixels = vec![0_u8; w * h * 4];
    // SAFETY: The backing buffer is w*h*4 bytes, remains allocated and is not
    // accessed while the context is alive. Big-endian + premultiplied-last
    // specifies byte order R,G,B,A independently of the host endianness.
    let context = unsafe {
        CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            Some(&space),
            0x4001,
        )
    }
    .context("Cannot create image conversion context")?;
    CGContext::draw_image(
        Some(&context),
        CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64)),
        Some(cg_image),
    );
    drop(context);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha == 255 {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = (u32::from(*channel) * 255 + alpha / 2)
                .checked_div(alpha)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }
    RgbaImage::from_raw(w as u32, h as u32, pixels).context("Invalid decoded pixel buffer")
}

fn source_dimensions(props: &CFDictionary) -> Result<(u32, u32)> {
    let width = property_number(props, unsafe { kCGImagePropertyPixelWidth })
        .context("Missing image width")?;
    let height = property_number(props, unsafe { kCGImagePropertyPixelHeight })
        .context("Missing image height")?;
    Ok((
        width.try_into().context("Invalid image width")?,
        height.try_into().context("Invalid image height")?,
    ))
}

fn property<'a, T: ConcreteType>(props: &'a CFDictionary, key: &CFString) -> Option<&'a T> {
    // SAFETY: Image I/O property values are CF objects that the dictionary
    // retains throughout this borrow. Null is checked, and `downcast_ref`
    // verifies the concrete type before the reference is used as `T`.
    let ptr = unsafe { props.value((key as *const CFString).cast()) };
    unsafe { ptr.cast::<CFType>().as_ref() }.and_then(CFType::downcast_ref)
}

fn property_number(props: &CFDictionary, key: &CFString) -> Option<i64> {
    property::<CFNumber>(props, key).and_then(CFNumber::as_i64)
}

fn property_f64(props: &CFDictionary, key: &CFString) -> Option<f64> {
    property::<CFNumber>(props, key).and_then(CFNumber::as_f64)
}

fn property_bool(props: &CFDictionary, key: &CFString) -> bool {
    // Image I/O includes these flags only when they are set, as CFBoolean; a
    // numeric 0/1 is accepted too.
    property::<CFBoolean>(props, key)
        .map(CFBoolean::as_bool)
        .or_else(|| property_number(props, key).map(|n| n != 0))
        .unwrap_or(false)
}

fn property_string(props: &CFDictionary, key: &CFString) -> Option<String> {
    property::<CFString>(props, key).map(ToString::to_string)
}

/// Header properties of an image file, read without decoding its pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Metadata {
    /// Uniform type identifier, such as `public.heic`.
    pub uti: String,
    /// Display name of common formats; `None` for rarer types Image I/O reads,
    /// which Candy still opens.
    pub format: Option<&'static str>,
    /// Stored pixel dimensions, before EXIF orientation. For SVG, the size
    /// `load` rasterizes to.
    pub width: u32,
    pub height: u32,
    /// EXIF orientation 1–8; 1 when absent or invalid.
    pub orientation: u8,
    pub color_model: Option<String>,
    /// Bits per channel.
    pub depth: Option<u32>,
    /// Image I/O reports these flags only when set; absent means false.
    pub has_alpha: bool,
    pub is_float: bool,
    pub is_indexed: bool,
    /// Embedded colour profile name, such as `Display P3`.
    pub profile: Option<String>,
    pub dpi: Option<(f64, f64)>,
    /// Number of images or frames in the file.
    pub images: usize,
}

impl Metadata {
    /// Whether saving with this extension preserves the source file format.
    /// A filename hint alone is insufficient: Image I/O can open mislabeled files.
    pub fn matches_export_format(&self, extension: &str) -> bool {
        if let Some((uti, _)) = image_io_format(extension) {
            return self.uti == uti || (uti == "public.heic" && self.uti == "public.heif");
        }
        self.uti
            == match candy_core::export_format(extension) {
                Some(image::ImageFormat::Png) => "public.png",
                Some(image::ImageFormat::Jpeg) => "public.jpeg",
                Some(image::ImageFormat::WebP) => "org.webmproject.webp",
                Some(image::ImageFormat::Gif) => "com.compuserve.gif",
                Some(image::ImageFormat::Tga) => "com.truevision.tga-image",
                _ => return false,
            }
    }

    /// Dimensions after orientation, as `load` returns them.
    pub fn display_dimensions(&self) -> (u32, u32) {
        if self.orientation >= 5 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

pub fn inspect(path: &Path) -> Result<Metadata> {
    let hint = type_hint(path);
    let original_path = path;
    let path = path
        .canonicalize()
        .with_context(|| format!("Cannot resolve {}", path.display()))?;
    let bytes = read(&path, original_path)?;
    let hint = source_hint(&path, hint.as_deref());
    if candy_core::svg::is_svg(&path, &bytes) {
        let (width, height) = candy_core::svg::dimensions(&bytes, path.parent())?;
        return Ok(svg_metadata(width, height));
    }
    autoreleasepool(|_| {
        let (source, uti, props) = open(&bytes, hint.as_deref())?;
        native_metadata(&source, uti, &props)
    })
}

/// A single read of the encoded file. Keep usable headers even when Image I/O
/// cannot decode the pixels or the image exceeds the working size limit.
pub struct ImageInspection {
    pub metadata: Metadata,
    pub file_size: u64,
    pub pixels: Result<RgbaImage>,
}

pub fn inspect_with_pixels(path: &Path) -> Result<ImageInspection> {
    let resolved = path
        .canonicalize()
        .with_context(|| format!("Cannot resolve {}", path.display()))?;
    let bytes = read(&resolved, path)?;
    inspect_snapshot_with_hint(&bytes, &resolved, type_hint(path).as_deref())
}

/// Inspect and decode one file snapshot, preserving headers if its pixels are
/// damaged. `path` must identify the resolved source of `bytes`.
pub fn inspect_snapshot(bytes: &[u8], path: &Path) -> Result<ImageInspection> {
    inspect_snapshot_with_hint(bytes, path, None)
}

/// Inspect a resolved snapshot using the original filename's Image I/O hint.
/// When the caller has no hint, the resolved filename remains the fallback.
pub fn inspect_snapshot_with_hint(
    bytes: &[u8],
    path: &Path,
    hint: Option<&str>,
) -> Result<ImageInspection> {
    candy_core::input::check_size(bytes.len() as u64, candy_core::input::MAX_INPUT_BYTES)?;
    let file_size = bytes.len() as u64;
    if candy_core::svg::is_svg(path, bytes) {
        let image = candy_core::svg::render(bytes, path.parent())?;
        return Ok(ImageInspection {
            metadata: svg_metadata(image.width(), image.height()),
            file_size,
            pixels: Ok(image),
        });
    }
    autoreleasepool(|_| {
        let (source, uti, props) = open(bytes, source_hint(path, hint).as_deref())?;
        let metadata = native_metadata(&source, uti, &props)?;
        let pixels = validate_dimensions(metadata.width, metadata.height)
            .and_then(|()| validate_encoded_pixels(bytes, &metadata.uti))
            .and_then(|()| {
                decode_source(
                    &source,
                    metadata.width,
                    metadata.height,
                    metadata.orientation,
                )
            });
        Ok(ImageInspection {
            metadata,
            file_size,
            pixels,
        })
    })
}

fn svg_metadata(width: u32, height: u32) -> Metadata {
    Metadata {
        uti: candy_core::svg::UTI.to_owned(),
        format: Some("SVG"),
        width,
        height,
        orientation: 1,
        color_model: None,
        depth: None,
        has_alpha: true,
        is_float: false,
        is_indexed: false,
        profile: None,
        dpi: None,
        images: 1,
    }
}

fn native_metadata(source: &CGImageSource, uti: String, props: &CFDictionary) -> Result<Metadata> {
    let (width, height) = source_dimensions(props)?;
    let dpi = property_f64(props, unsafe { kCGImagePropertyDPIWidth })
        .zip(property_f64(props, unsafe { kCGImagePropertyDPIHeight }));
    Ok(Metadata {
        format: format_name(&uti),
        uti,
        width,
        height,
        orientation: source_orientation(props),
        color_model: property_string(props, unsafe { kCGImagePropertyColorModel }),
        depth: property_number(props, unsafe { kCGImagePropertyDepth })
            .and_then(|depth| depth.try_into().ok()),
        has_alpha: property_bool(props, unsafe { kCGImagePropertyHasAlpha }),
        is_float: property_bool(props, unsafe { kCGImagePropertyIsFloat }),
        is_indexed: property_bool(props, unsafe { kCGImagePropertyIsIndexed }),
        profile: property_string(props, unsafe { kCGImagePropertyProfileName }),
        dpi,
        // SAFETY: The retained source outlives this call.
        images: unsafe { source.count() },
    })
}

/// Vision uses normalized, bottom-left coordinates; Candy uses top-left pixels.
pub fn vision_rect(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    image_width: u32,
    image_height: u32,
) -> Option<PixelRect> {
    if [x, y, width, height].iter().any(|v| !v.is_finite()) || width <= 0.0 || height <= 0.0 {
        return None;
    }
    let padding = (height * f64::from(image_height) * 0.06).max(2.0);
    PixelRect::from_points(
        [
            (x * f64::from(image_width) - padding) as f32,
            ((1.0 - y - height) * f64::from(image_height) - padding) as f32,
        ],
        [
            ((x + width) * f64::from(image_width) + padding) as f32,
            ((1.0 - y) * f64::from(image_height) + padding) as f32,
        ],
        image_width,
        image_height,
    )
}

/// Saves `image` at `path`; the extension selects the format. HEIC, AVIF, BMP
/// and JPEG 2000 go through Image I/O. TIFF uses straight-alpha LZW encoding;
/// the rest go through `candy_core`.
pub fn save(image: &RgbaImage, path: &Path, overwrite: bool) -> Result<()> {
    save_with_options(image, path, overwrite, candy_core::SaveOptions::default())
}

pub fn save_with_options(
    image: &RgbaImage,
    path: &Path,
    overwrite: bool,
    options: candy_core::SaveOptions,
) -> Result<()> {
    save_with_options_checked(image, path, overwrite, options, |_| Ok(())).map(|_| ())
}

/// Check the destination under Candy's publication lock after encoding and
/// immediately before replacement; return the version actually written.
pub fn save_with_options_checked(
    image: &RgbaImage,
    path: &Path,
    overwrite: bool,
    options: candy_core::SaveOptions,
    check: impl FnOnce(&Path) -> Result<()>,
) -> Result<candy_core::FileVersion> {
    let extension = candy_core::extension(path);
    options.validate(&extension)?;
    if let Some((uti, name)) = image_io_format(&extension) {
        ensure!(
            can_encode(uti),
            "This version of macOS cannot encode {name}; save as PNG, JPEG, WebP or HEIC"
        );
        let bytes = encode_with_quality(
            image,
            uti,
            f64::from(options.quality_for(&extension)) / 100.0,
        )?;
        candy_core::write_atomic_checked(path, overwrite, check, |file| {
            std::io::Write::write_all(file, &bytes).context("Cannot write the output file")
        })
    } else if candy_core::export_format(&extension).is_some() {
        candy_core::save_atomic_with_options_checked(image, path, overwrite, options, check)
    } else {
        bail!("Save as PNG, JPEG, WebP, HEIC, AVIF, TIFF, GIF, BMP, JPEG 2000 or TGA")
    }
}

/// Whether this macOS version's Image I/O can write `uti`. AVIF encoding, for
/// example, arrived after macOS 14.
pub fn can_encode(uti: &str) -> bool {
    // SAFETY: Image I/O returns a retained array of CFStrings.
    let identifiers = unsafe { CGImageDestination::type_identifiers() };
    let identifiers: &CFArray<CFString> = unsafe { identifiers.cast_unchecked() };
    identifiers.iter().any(|kind| kind.to_string() == uti)
}

/// Encodes `image` as `uti` and returns the file bytes. Lossy Image I/O formats
/// use `LOSSY_QUALITY`; TIFF uses straight-alpha LZW compression.
pub fn encode(image: &RgbaImage, uti: &str) -> Result<Vec<u8>> {
    encode_with_quality(image, uti, LOSSY_QUALITY)
}

fn encode_with_quality(image: &RgbaImage, uti: &str, quality: f64) -> Result<Vec<u8>> {
    if uti == "public.tiff" {
        return encode_tiff(image);
    }
    // Image I/O can reject exactly 1.0 for HEIC (including macOS 14 VMs)
    // and AVIF. This endpoint's availability depends on the native encoder.
    // Use the highest lossy setting for quality 100. Keep enough distance
    // from 1.0 to survive the encoder's conversion to single precision.
    let quality = if matches!(uti, "public.heic" | "public.avif") {
        quality.min(0.999)
    } else {
        quality
    };
    autoreleasepool(|_| {
        let cg_image = rgba_image(image)?;
        let data = CFMutableData::new(None, 0).context("Cannot allocate the output buffer")?;
        let kind = CFString::from_str(uti);
        // SAFETY: All options are absent; the retained destination, image and
        // property dictionaries outlive each call.
        let destination = unsafe { CGImageDestination::with_data(&data, &kind, 1, None) }
            .with_context(|| format!("Image I/O cannot encode {uti}"))?;
        let quality = CFNumber::new_f64(quality);
        let properties = CFDictionary::<CFString, CFType>::from_slices(
            &[unsafe { kCGImageDestinationLossyCompressionQuality }],
            &[&quality],
        );
        unsafe { destination.add_image(&cg_image, Some(properties.as_opaque())) };
        ensure!(
            unsafe { destination.finalize() },
            "Image I/O could not encode {uti}"
        );
        Ok(data.to_vec())
    })
}

fn encode_tiff(image: &RgbaImage) -> Result<Vec<u8>> {
    use tiff::{
        encoder::{Compression, TiffEncoder, colortype::RGBA8},
        tags::{ExtraSamples, Tag},
    };
    validate_dimensions(image.width(), image.height())?;
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .context("Cannot create sRGB color space")?;
    let profile = CGColorSpace::icc_data(Some(&space)).context("Cannot read the sRGB profile")?;
    let mut output = Cursor::new(Vec::new());
    {
        let mut encoder = TiffEncoder::new(&mut output)?.with_compression(Compression::Lzw);
        let mut frame = encoder.new_image::<RGBA8>(image.width(), image.height())?;
        // Image I/O's TIFF encoder premultiplies in eight bits, irreversibly
        // quantizing low-alpha RGB. Store explicit unassociated alpha instead.
        frame.encoder().write_tag(
            Tag::ExtraSamples,
            &[ExtraSamples::UnassociatedAlpha.to_u16()][..],
        )?;
        frame
            .encoder()
            .write_tag(Tag::IccProfile, profile.to_vec().as_slice())?;
        frame.write_data(image.as_raw())?;
    }
    Ok(output.into_inner())
}

// Pass owned RGBA pixels directly, avoiding a PNG encode/decode round trip.
fn rgba_image(image: &RgbaImage) -> Result<CFRetained<CGImage>> {
    validate_dimensions(image.width(), image.height())?;
    let data = CFData::from_bytes(image.as_raw());
    let provider = CGDataProvider::with_cf_data(Some(&data))
        .context("Cannot create the pixel data provider")?;
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .context("Cannot create sRGB color space")?;
    // SAFETY: CFData copies the validated w*h*4 bytes. The provider and image
    // retain their backing storage. Candy uses straight (not premultiplied)
    // RGBA; explicit big-endian byte order keeps that layout on either CPU.
    unsafe {
        CGImage::new(
            image.width() as usize,
            image.height() as usize,
            8,
            32,
            image.width() as usize * 4,
            Some(&space),
            CGBitmapInfo::from_bits_retain(
                CGImageAlphaInfo::Last.0 | CGImageByteOrderInfo::Order32Big.0,
            ),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
    .context("Cannot create the image")
}

/// Detect candidate text bounds without transcribing their contents.
/// Recognition is unnecessary for mosaic and can spend tens of seconds compiling
/// Neural Engine language models, even when an image contains no text.
pub fn detect_text(image: &RgbaImage) -> Result<Vec<PixelRect>> {
    autoreleasepool(|_| {
        let started = std::time::Instant::now();
        let cg_image = rgba_image(image)?;
        // SAFETY: The CGImage owns its pixel data and outlives the synchronous request.
        let handler = unsafe {
            VNImageRequestHandler::initWithCGImage_options(
                VNImageRequestHandler::alloc(),
                &cg_image,
                &NSDictionary::new(),
            )
        };
        let prepared = started.elapsed();
        // SAFETY: This request is created and used on this worker thread.
        let request = unsafe { VNDetectTextRectanglesRequest::new() };
        let requests = NSArray::<VNRequest>::from_slice(&[&request]);
        let configured = started.elapsed();
        let timing = std::env::var_os("CANDY_OCR_TIMING").is_some();
        if timing {
            eprintln!(
                "Text detection {}x{}: prepare={prepared:?}, configure={:?}; starting Vision",
                image.width(),
                image.height(),
                configured - prepared
            );
        }
        let result = handler.performRequests_error(&requests);
        if timing {
            eprintln!(
                "Text detection Vision={:?}, success={}",
                started.elapsed() - configured,
                result.is_ok()
            );
        }
        result.map_err(|e| anyhow::anyhow!("Text detection failed: {e}"))?;
        let mut regions = Vec::new();
        // SAFETY: The request has completed; its retained observations stay local.
        if let Some(results) = unsafe { request.results() } {
            for observation in results.iter() {
                // SAFETY: The observation is a retained Vision rectangle observation.
                let bounds = unsafe { observation.boundingBox() };
                if let Some(rect) = vision_rect(
                    bounds.origin.x,
                    bounds.origin.y,
                    bounds.size.width,
                    bounds.size.height,
                    image.width(),
                    image.height(),
                ) {
                    regions.push(rect);
                }
            }
        }
        Ok(regions)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn jpeg_marker_validation_skips_metadata_stuffing_and_restart_markers() {
        let scan = [
            0xff, 0xd8, // SOI
            0xff, 0xef, 0x00, 0x04, 0xff, 0xd9, // Embedded EOI in APP15
            0xff, 0xda, 0x00, 0x02, // SOS header (marker-walk fixture only)
            0x12, 0xff, 0x00, 0x34, 0xff, 0xd0, 0x56, // Stuffing and restart
        ];
        assert!(validate_jpeg_ending(&scan).is_err());
        let mut complete = scan.to_vec();
        complete.extend_from_slice(&[0xff, 0xff, 0xd9]); // Fill byte before EOI
        assert!(validate_jpeg_ending(&complete).is_ok());
        complete.extend_from_slice(b"trailing application data");
        assert!(validate_jpeg_ending(&complete).is_ok());
        for length in 0..scan.len() {
            assert!(validate_jpeg_ending(&scan[..length]).is_err());
        }
        let mut progressive = scan.to_vec();
        progressive.extend_from_slice(&[0xff, 0xc4, 0, 2, 0xff, 0xda, 0, 2, 0x78, 0xff, 0xd9]);
        assert!(validate_jpeg_ending(&progressive).is_ok());
    }

    #[test]
    fn filename_hints_name_camera_raw_types_and_skip_unknown_extensions() {
        for (name, expected) in [
            ("a.NEF", Some("com.nikon.raw-image")),
            ("b.cr3", Some("com.canon.cr3-raw-image")),
            ("c.PNG", Some("public.png")),
            ("d.candy-unknown", None),
            ("no-extension", None),
        ] {
            assert_eq!(type_hint(Path::new(name)).as_deref(), expected, "{name}");
        }
        for (uti, name) in [
            ("com.nikon.raw-image", Some("RAW")),
            ("com.canon.cr2-raw-image", Some("RAW")),
            ("com.adobe.raw-image", Some("DNG")),
            ("com.example.drawing", None),
        ] {
            assert_eq!(format_name(uti), name, "{uti}");
        }
    }

    #[test]
    fn source_hints_keep_alias_extensions_and_fall_back_to_resolved_names() {
        let raw_name = Path::new("photo.cr3");
        let raw_hint = type_hint(raw_name).unwrap();
        let extensionless = Path::new("original");
        assert_eq!(
            source_hint(extensionless, Some(&raw_hint)),
            Some(raw_hint.clone())
        );
        assert_eq!(
            source_hint(raw_name, type_hint(extensionless).as_deref()),
            Some(raw_hint.clone())
        );
        assert_eq!(
            source_hint(Path::new("preview.tiff"), Some(&raw_hint)),
            Some(raw_hint)
        );
        assert_eq!(source_hint(extensionless, None), None);
    }

    #[test]
    fn image_extensions_cover_fixtures_and_ignore_nonimages() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for entry in std::fs::read_dir(fixtures).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().unwrap() != "README.md" {
                assert!(
                    is_image_extension(path.extension().unwrap().to_str().unwrap()),
                    "{}",
                    path.display()
                );
            }
        }
        for ext in ["JpEg", "HEIF", "CR3", "NEFX", "svgZ"] {
            assert!(is_image_extension(ext));
        }
        for ext in ["txt", "pdf", ""] {
            assert!(!is_image_extension(ext));
        }
    }
    #[test]
    fn rgba_image_owns_straight_rgba_pixels() {
        let source = RgbaImage::from_raw(
            2,
            2,
            vec![
                200, 50, 100, 128, 10, 240, 30, 255, 100, 200, 250, 0, 80, 120, 200, 64,
            ],
        )
        .unwrap();
        let image = rgba_image(&source).unwrap();
        drop(source);
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).unwrap();
        let mut pixels = [0_u8; 16];
        // SAFETY: The 2x2 RGBA buffer stays alive and untouched until context release.
        let context = unsafe {
            CGBitmapContextCreate(pixels.as_mut_ptr().cast(), 2, 2, 8, 8, Some(&space), 0x4001)
        }
        .unwrap();
        CGContext::draw_image(
            Some(&context),
            CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(2.0, 2.0)),
            Some(&image),
        );
        drop(context);
        let expected = [
            100_u8, 25, 50, 128, 10, 240, 30, 255, 0, 0, 0, 0, 20, 30, 50, 64,
        ];
        for (actual, expected) in pixels.into_iter().zip(expected) {
            assert!(actual.abs_diff(expected) <= 1, "{pixels:?}");
        }
        assert!(rgba_image(&RgbaImage::new(0, 1)).is_err());
    }

    #[test]
    fn translucent_png_keeps_straight_channels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("translucent.png");
        let image = RgbaImage::from_fn(9, 3, |x, y| {
            Rgba([
                128,
                64,
                (y * 80 + 32) as u8,
                [1, 2, 3, 4, 5, 127, 128, 129, 255][x as usize],
            ])
        });
        candy_core::save_atomic(&image, &path, false).unwrap();
        assert_eq!(straight_rgba(&rgba_image(&image).unwrap()).unwrap(), image);
        assert_eq!(load(&path).unwrap(), image);
        assert_eq!(inspect_with_pixels(&path).unwrap().pixels.unwrap(), image);
    }

    #[test]
    fn native_decode_preserves_orientation_and_channels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("한글 sample.png");
        let image = RgbaImage::from_fn(7, 5, |x, y| {
            Rgba([(x * 30) as u8, (y * 40) as u8, 110, 255])
        });
        candy_core::save_atomic(&image, &path, false).unwrap();
        assert_eq!(load(&path).unwrap(), image);
    }
    #[test]
    fn normalized_regions_flip_y_and_include_padding() {
        let rect = vision_rect(0.1, 0.6, 0.3, 0.2, 100, 100).unwrap();
        assert_eq!(rect, PixelRect::new(8, 18, 34, 24));
        assert_eq!(
            vision_rect(0.0, 0.0, 1.0, 1.0, 100, 100),
            Some(PixelRect::new(0, 0, 100, 100))
        );
    }
    #[test]
    fn corrupt_files_return_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.png");
        std::fs::write(&path, b"not an image").unwrap();
        assert!(load(&path).is_err());
    }
    #[test]
    fn blank_image_has_no_text_regions() {
        let image = RgbaImage::from_pixel(300, 150, Rgba([255; 4]));
        assert!(detect_text(&image).unwrap().is_empty());
    }
}
