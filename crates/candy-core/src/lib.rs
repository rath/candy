//! Shared, deterministic image operations. Coordinates are always image pixels.
use anyhow::{Context, Result, bail, ensure};
use image::{ImageFormat, Rgb, Rgba, RgbaImage, imageops};
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

mod history;
pub mod input;
pub mod svg;
pub use history::History;

pub const MAX_PIXELS: u64 = 64 * 1024 * 1024;

pub fn validate_dimensions(width: u32, height: u32) -> Result<()> {
    ensure!(
        width > 0 && height > 0,
        "Image dimensions must be greater than zero"
    );
    ensure!(
        u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "Image exceeds the 64-megapixel limit"
    );
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
impl PixelRect {
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn validate(self, width: u32, height: u32) -> Result<Self> {
        ensure!(
            self.width > 0 && self.height > 0,
            "Select a non-empty rectangle"
        );
        ensure!(
            u64::from(self.x) + u64::from(self.width) <= u64::from(width)
                && u64::from(self.y) + u64::from(self.height) <= u64::from(height),
            "Rectangle extends beyond the image"
        );
        Ok(self)
    }
    pub fn from_points(a: [f32; 2], b: [f32; 2], width: u32, height: u32) -> Option<Self> {
        if a.iter().chain(b.iter()).any(|v| !v.is_finite()) {
            return None;
        }
        let x = a[0].min(b[0]).floor().clamp(0.0, width as f32) as u32;
        let y = a[1].min(b[1]).floor().clamp(0.0, height as f32) as u32;
        let right = a[0].max(b[0]).ceil().clamp(0.0, width as f32) as u32;
        let bottom = a[1].max(b[1]).ceil().clamp(0.0, height as f32) as u32;
        (right > x && bottom > y).then(|| Self::new(x, y, right - x, bottom - y))
    }
}
impl std::str::FromStr for PixelRect {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let n: Vec<u32> = s
            .split(',')
            .map(str::parse)
            .collect::<std::result::Result<_, _>>()
            .context("Use x,y,width,height with non-negative integer pixels")?;
        ensure!(n.len() == 4, "Use x,y,width,height");
        ensure!(
            n[2] > 0 && n[3] > 0,
            "Rectangle dimensions must be positive"
        );
        Ok(Self::new(n[0], n[1], n[2], n[3]))
    }
}

#[derive(Clone, Debug)]
pub enum Operation {
    Crop(PixelRect),
    Mosaic {
        regions: Vec<PixelRect>,
        block: u32,
    },
    Highlight {
        points: Vec<[f32; 2]>,
        width: f32,
        color: [u8; 4],
    },
    Resize {
        width: u32,
        height: u32,
    },
    Rotate(Rotation),
    Flatten([u8; 3]),
}
/// A quarter turn; the output swaps width and height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Clockwise,
    CounterClockwise,
}

/// Convert straight RGBA to the premultiplied layout used by AppKit.
pub fn premultiply(image: &mut RgbaImage) {
    for p in image.pixels_mut() {
        for c in 0..3 {
            p[c] = ((u16::from(p[c]) * u16::from(p[3]) + 127) / 255) as u8;
        }
    }
}

/// Premultiply on demand so even very low alpha retains all eight color bits
/// without allocating a 16-bit copy of the entire source. All four channels
/// use the same scale (0 through 255²).
struct ResizeSource<'a> {
    image: &'a RgbaImage,
    transpose: bool,
}

impl<'a> ResizeSource<'a> {
    fn new(image: &'a RgbaImage, width: u32, height: u32) -> Self {
        // imageops resizes vertically first, allocating image.width × height
        // RGBA floats. Shrink first when the other axis grows so the
        // intermediate stays within the validated pixel limit.
        Self {
            image,
            transpose: width < image.width() && height > image.height(),
        }
    }

    fn axes(&self, x: u32, y: u32) -> (u32, u32) {
        if self.transpose { (y, x) } else { (x, y) }
    }
}

impl image::GenericImageView for ResizeSource<'_> {
    type Pixel = Rgba<u16>;

    fn dimensions(&self) -> (u32, u32) {
        self.axes(self.image.width(), self.image.height())
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let Rgba([r, g, b, a]) = self.image[self.axes(x, y)];
        Rgba([r, g, b, 255].map(|c| u16::from(c) * u16::from(a)))
    }
}

// Lanczos has negative weights, so a filtered edge can exceed full opacity.
// imageops clamps the final channels independently. Leave room above 1/2 so
// we can divide by the actual filtered alpha before clamping it to 8 bits.
// Triangle previews have only positive weights and can keep the u16 buffer.
struct LanczosSource<'a>(&'a ResizeSource<'a>);

impl image::GenericImageView for LanczosSource<'_> {
    type Pixel = Rgba<f32>;

    fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let pixel = self.0.get_pixel(x, y);
        Rgba(pixel.0.map(|c| f32::from(c) / (2.0 * 255.0 * 255.0)))
    }
}

fn resize_rgba(
    input: &RgbaImage,
    width: u32,
    height: u32,
    filter: imageops::FilterType,
) -> Result<RgbaImage> {
    validate_dimensions(input.width(), input.height())?;
    validate_dimensions(width, height)?;
    if input.dimensions() == (width, height) {
        return Ok(input.clone());
    }
    let source = ResizeSource::new(input, width, height);
    let first_alpha = input[(0, 0)][3];
    if !source.transpose && input.pixels().all(|p| p[3] == first_alpha) {
        return Ok(if first_alpha == 0 {
            RgbaImage::new(width, height)
        } else {
            imageops::resize(input, width, height, filter)
        });
    }
    let (w, h) = source.axes(width, height);
    if matches!(filter, imageops::FilterType::Lanczos3) {
        let resized = imageops::resize(&LanczosSource(&source), w, h, filter);
        return Ok(RgbaImage::from_fn(width, height, |x, y| {
            let Rgba([r, g, b, a]) = resized[source.axes(x, y)];
            let alpha = (a * 2.0 * 255.0).round() as u8;
            if alpha == 0 {
                return Rgba([0; 4]);
            }
            let straight = |c: f32| (c * 255.0 / a).round() as u8;
            Rgba([straight(r), straight(g), straight(b), alpha])
        }));
    }
    let resized = imageops::resize(&source, w, h, filter);
    Ok(RgbaImage::from_fn(width, height, |x, y| {
        let Rgba([r, g, b, a]) = resized[source.axes(x, y)];
        let a = u32::from(a);
        let alpha = ((a + 127) / 255).min(255) as u8;
        if alpha == 0 {
            return Rgba([0; 4]);
        }
        let straight = |c| ((u32::from(c) * 255 + a / 2) / a).min(255) as u8;
        Rgba([straight(r), straight(g), straight(b), alpha])
    }))
}

/// Fit a straight-alpha preview within both bounds without enlarging the image.
pub fn preview(input: &RgbaImage, max_width: u32, max_height: u32) -> Result<RgbaImage> {
    validate_dimensions(input.width(), input.height())?;
    ensure!(
        max_width > 0 && max_height > 0,
        "Preview bounds must be positive"
    );
    let (width, height) = preview_dimensions(input.width(), input.height(), max_width, max_height);
    resize_preview(input, width, height)
}

/// The size `preview` gives an image of `width` × `height`. Callers that start
/// from a reduced decode use it to land on the same pixels per side.
pub fn preview_dimensions(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    let scale = (f64::from(max_width) / f64::from(width))
        .min(f64::from(max_height) / f64::from(height))
        .min(1.0);
    (
        (f64::from(width) * scale).round().max(1.0) as u32,
        (f64::from(height) * scale).round().max(1.0) as u32,
    )
}

/// Resize straight-alpha pixels to exact dimensions with the preview filter.
pub fn resize_preview(input: &RgbaImage, width: u32, height: u32) -> Result<RgbaImage> {
    resize_rgba(input, width, height, imageops::FilterType::Triangle)
}

fn flatten_pixel(pixel: Rgba<u8>, background: [u8; 3]) -> Rgb<u8> {
    let alpha = u32::from(pixel[3]);
    Rgb(std::array::from_fn(|c| {
        ((u32::from(pixel[c]) * alpha + u32::from(background[c]) * (255 - alpha) + 127) / 255) as u8
    }))
}

pub fn apply(input: &RgbaImage, op: &Operation) -> Result<RgbaImage> {
    match op {
        Operation::Crop(rect) => {
            rect.validate(input.width(), input.height())?;
            Ok(imageops::crop_imm(input, rect.x, rect.y, rect.width, rect.height).to_image())
        }
        Operation::Resize { width, height } => {
            resize_rgba(input, *width, *height, imageops::FilterType::Lanczos3)
        }
        Operation::Rotate(Rotation::Clockwise) => Ok(imageops::rotate90(input)),
        Operation::Rotate(Rotation::CounterClockwise) => Ok(imageops::rotate270(input)),
        Operation::Flatten(background) => {
            Ok(RgbaImage::from_fn(input.width(), input.height(), |x, y| {
                let Rgb([r, g, b]) = flatten_pixel(input[(x, y)], *background);
                Rgba([r, g, b, 255])
            }))
        }
        Operation::Mosaic { regions, block } => {
            ensure!(*block >= 2, "Mosaic blocks must be at least 2 pixels");
            let mut out = input.clone();
            for rect in regions {
                rect.validate(input.width(), input.height())?;
                for y in (rect.y..rect.y + rect.height).step_by(*block as usize) {
                    for x in (rect.x..rect.x + rect.width).step_by(*block as usize) {
                        let right = x.saturating_add(*block).min(rect.x + rect.width);
                        let bottom = y.saturating_add(*block).min(rect.y + rect.height);
                        let mut sum = [0_u64; 4];
                        for py in y..bottom {
                            for px in x..right {
                                let p = input.get_pixel(px, py);
                                for c in 0..3 {
                                    sum[c] += u64::from(p[c]) * u64::from(p[3]);
                                }
                                sum[3] += u64::from(p[3]);
                            }
                        }
                        let count = u64::from(right - x) * u64::from(bottom - y);
                        let mut color = [0; 4];
                        for c in 0..3 {
                            color[c] = sum[c].checked_div(sum[3]).unwrap_or(0) as u8;
                        }
                        color[3] = (sum[3] / count) as u8;
                        for py in y..bottom {
                            for px in x..right {
                                out.put_pixel(px, py, Rgba(color));
                            }
                        }
                    }
                }
            }
            Ok(out)
        }
        Operation::Highlight {
            points,
            width,
            color,
        } => {
            ensure!(
                width.is_finite() && *width > 0.0,
                "Brush width must be positive"
            );
            ensure!(
                points.iter().flatten().all(|v| v.is_finite()),
                "Invalid brush coordinates"
            );
            let mut out = input.clone();
            if points.is_empty() {
                return Ok(out);
            }
            // Coverage is accumulated once per stroke, so joins never become darker.
            let radius = *width / 2.0;
            let min_x = points.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min) - radius - 1.0;
            let min_y = points.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min) - radius - 1.0;
            let max_x = points
                .iter()
                .map(|p| p[0])
                .fold(f32::NEG_INFINITY, f32::max)
                + radius
                + 1.0;
            let max_y = points
                .iter()
                .map(|p| p[1])
                .fold(f32::NEG_INFINITY, f32::max)
                + radius
                + 1.0;
            let x0 = min_x.clamp(0.0, input.width() as f32) as u32;
            let y0 = min_y.clamp(0.0, input.height() as f32) as u32;
            let x1 = max_x.ceil().clamp(0.0, input.width() as f32) as u32;
            let y1 = max_y.ceil().clamp(0.0, input.height() as f32) as u32;
            let mask_width = (x1 - x0) as usize;
            let mut coverage = vec![0.0_f32; mask_width * (y1 - y0) as usize];
            for i in 0..points.len() {
                let a = points[i.saturating_sub(1)];
                let b = points[i];
                let sx0 = (a[0].min(b[0]) - radius - 1.0).clamp(x0 as f32, x1 as f32) as u32;
                let sy0 = (a[1].min(b[1]) - radius - 1.0).clamp(y0 as f32, y1 as f32) as u32;
                let sx1 = (a[0].max(b[0]) + radius + 1.0)
                    .ceil()
                    .clamp(x0 as f32, x1 as f32) as u32;
                let sy1 = (a[1].max(b[1]) + radius + 1.0)
                    .ceil()
                    .clamp(y0 as f32, y1 as f32) as u32;
                for y in sy0..sy1 {
                    for x in sx0..sx1 {
                        let distance = segment_distance([x as f32 + 0.5, y as f32 + 0.5], a, b);
                        let index = (y - y0) as usize * mask_width + (x - x0) as usize;
                        coverage[index] =
                            coverage[index].max((radius + 0.5 - distance).clamp(0.0, 1.0));
                    }
                }
            }
            for y in y0..y1 {
                for x in x0..x1 {
                    let alpha = coverage[(y - y0) as usize * mask_width + (x - x0) as usize]
                        * f32::from(color[3])
                        / 255.0;
                    if alpha <= 0.0 {
                        continue;
                    }
                    let p = out.get_pixel_mut(x, y);
                    let old_alpha = f32::from(p[3]) / 255.0;
                    let new_alpha = alpha + old_alpha * (1.0 - alpha);
                    for c in 0..3 {
                        p[c] = ((f32::from(color[c]) * alpha
                            + f32::from(p[c]) * old_alpha * (1.0 - alpha))
                            / new_alpha)
                            .round() as u8;
                    }
                    p[3] = (new_alpha * 255.0).round() as u8;
                }
            }
            Ok(out)
        }
    }
}

fn segment_distance(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len = d[0] * d[0] + d[1] * d[1];
    let t = if len == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len).clamp(0.0, 1.0)
    };
    ((p[0] - a[0] - t * d[0]).powi(2) + (p[1] - a[1] - t * d[1]).powi(2)).sqrt()
}

pub fn resize_dimensions(
    width: u32,
    height: u32,
    new_width: Option<u32>,
    new_height: Option<u32>,
) -> Result<(u32, u32)> {
    validate_dimensions(width, height)?;
    let (w, h) = match (new_width, new_height) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (
            w,
            ((u64::from(height) * u64::from(w) + u64::from(width) / 2) / u64::from(width))
                .max(1)
                .try_into()?,
        ),
        (None, Some(h)) => (
            ((u64::from(width) * u64::from(h) + u64::from(height) / 2) / u64::from(height))
                .max(1)
                .try_into()?,
            h,
        ),
        _ => bail!("Specify --width or --height"),
    };
    validate_dimensions(w, h)?;
    Ok((w, h))
}

/// Statistics of Candy's working pixels: 8-bit sRGB after EXIF orientation.
#[derive(Clone, Debug, PartialEq)]
pub struct PixelStats {
    pub opaque: u64,
    pub translucent: u64,
    pub transparent: u64,
    /// Alpha-weighted mean of the non-transparent pixels; `None` when every
    /// pixel is transparent.
    pub average: Option<[u8; 3]>,
    pub mean_alpha: f64,
    /// Distinct RGB values among the non-transparent pixels.
    pub colors: u64,
}

impl PixelStats {
    pub fn total(&self) -> u64 {
        self.opaque + self.translucent + self.transparent
    }
}

pub fn pixel_stats(image: &RgbaImage) -> PixelStats {
    let mut stats = PixelStats {
        opaque: 0,
        translucent: 0,
        transparent: 0,
        average: None,
        mean_alpha: 0.0,
        colors: 0,
    };
    // One bit per 24-bit colour: 2 MiB regardless of image size, where a set
    // of a 64-megapixel image's colours could need gigabytes.
    let mut seen = vec![0_u64; 1 << 18];
    let mut sum = [0_u64; 3];
    let mut weight = 0_u64;
    let mut alpha = 0_u64;
    for &Rgba([r, g, b, a]) in image.pixels() {
        alpha += u64::from(a);
        match a {
            0 => {
                stats.transparent += 1;
                continue;
            }
            255 => stats.opaque += 1,
            _ => stats.translucent += 1,
        }
        for (total, channel) in sum.iter_mut().zip([r, g, b]) {
            *total += u64::from(channel) * u64::from(a);
        }
        weight += u64::from(a);
        let key = usize::from(r) << 16 | usize::from(g) << 8 | usize::from(b);
        let bit = 1 << (key % 64);
        if seen[key / 64] & bit == 0 {
            seen[key / 64] |= bit;
            stats.colors += 1;
        }
    }
    if weight > 0 {
        stats.average = Some(sum.map(|total| ((total + weight / 2) / weight) as u8));
    }
    if stats.total() > 0 {
        stats.mean_alpha = alpha as f64 / stats.total() as f64;
    }
    stats
}

pub fn parse_background(s: &str) -> Result<[u8; 3]> {
    let hex = s.strip_prefix('#').unwrap_or(s);
    ensure!(
        hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "Use a six-digit color, such as #ffffff"
    );
    Ok([
        u8::from_str_radix(&hex[0..2], 16)?,
        u8::from_str_radix(&hex[2..4], 16)?,
        u8::from_str_radix(&hex[4..6], 16)?,
    ])
}

/// Protect the original path and file identity for the lifetime of a document.
/// Keeping the file open prevents inode reuse after it is moved or unlinked.
#[derive(Clone)]
pub struct OriginalFile {
    path: PathBuf,
    file: Arc<fs::File>,
}

impl OriginalFile {
    pub fn open(source: &Path) -> Result<Self> {
        let path = source
            .canonicalize()
            .context("Cannot resolve original image")?;
        let file = Arc::new(fs::File::open(&path).context("Cannot open original image")?);
        Ok(Self { path, file })
    }

    pub fn protect(&self, destination: &Path) -> Result<()> {
        let resolved = match destination.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let parent = destination
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                parent
                    .canonicalize()?
                    .join(destination.file_name().context("Missing output filename")?)
            }
            Err(error) => return Err(error).context("Cannot resolve output image"),
        };
        ensure!(
            self.path != resolved,
            "Choose a different output file to preserve the original"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            match fs::metadata(&resolved) {
                Ok(b) => {
                    let a = self.file.metadata()?;
                    ensure!(
                        a.dev() != b.dev() || a.ino() != b.ino(),
                        "Output refers to the original image"
                    );
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("Cannot inspect output image"),
            }
        }
        Ok(())
    }
}

/// Reject aliases too: a symlink or hard link must not bypass original protection.
pub fn protect_original(source: &Path, destination: &Path) -> Result<()> {
    OriginalFile::open(source)?.protect(destination)
}

/// File extension of `path`, lowercased and without the dot.
pub fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Output formats this crate encodes itself, keyed by lowercase extension.
/// HEIC, AVIF, TIFF, BMP and JPEG 2000 are encoded by Image I/O in `candy-macos`.
pub fn export_format(extension: &str) -> Option<ImageFormat> {
    Some(match extension {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::WebP,
        "gif" => ImageFormat::Gif,
        "tga" => ImageFormat::Tga,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebpMode {
    Lossless,
    Lossy,
}

/// Unspecified settings preserve the format's existing defaults. Quality is
/// an integer on a 1–100 scale and applies only to lossy encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SaveOptions {
    pub quality: Option<u8>,
    pub webp_mode: Option<WebpMode>,
}

impl SaveOptions {
    /// Validate explicit options against the output, before touching any file.
    pub fn validate(self, extension: &str) -> Result<()> {
        ensure!(
            self.webp_mode.is_none() || extension == "webp",
            "--webp-mode applies only to WebP output"
        );
        if let Some(quality) = self.quality {
            ensure!(
                (1..=100).contains(&quality),
                "Quality must be between 1 and 100"
            );
            ensure!(
                matches!(
                    extension,
                    "jpg"
                        | "jpeg"
                        | "webp"
                        | "heic"
                        | "heif"
                        | "avif"
                        | "jp2"
                        | "j2k"
                        | "jpf"
                        | "jpx"
                ),
                "Quality applies only to JPEG, lossy WebP, HEIC, AVIF or JPEG 2000"
            );
            ensure!(
                extension != "webp" || self.webp_mode == Some(WebpMode::Lossy),
                "WebP quality requires --webp-mode lossy"
            );
        }
        Ok(())
    }

    pub fn quality_for(self, extension: &str) -> u8 {
        self.quality.unwrap_or(match extension {
            "jpg" | "jpeg" => 92,
            "webp" => 80,
            _ => 85,
        })
    }
}

pub fn save_atomic(image: &RgbaImage, path: &Path, overwrite: bool) -> Result<()> {
    save_atomic_with_options(image, path, overwrite, SaveOptions::default())
}

pub fn save_atomic_with_options(
    image: &RgbaImage,
    path: &Path,
    overwrite: bool,
    options: SaveOptions,
) -> Result<()> {
    let extension = extension(path);
    let format = export_format(&extension).context("Save as PNG, JPEG, WebP, GIF or TGA")?;
    options.validate(&extension)?;
    validate_dimensions(image.width(), image.height())?;
    let side_limit = match format {
        ImageFormat::Jpeg => Some(("JPEG", 65_535)),
        ImageFormat::Gif => Some(("GIF", 65_535)),
        ImageFormat::Tga => Some(("TGA", 65_535)),
        ImageFormat::WebP if options.webp_mode == Some(WebpMode::Lossy) => {
            Some(("Lossy WebP", 16_383))
        }
        ImageFormat::WebP => Some(("Lossless WebP", 16_384)),
        _ => None,
    };
    if let Some((name, limit)) = side_limit {
        ensure!(
            image.width().max(image.height()) <= limit,
            "{name} dimensions must not exceed {limit} pixels per side"
        );
    }
    write_atomic(path, overwrite, |file| encode(image, format, file, options))
}

/// Writes `path` through a temporary file in the same directory, so a failed
/// or interrupted encode never leaves a partial image behind. Replacing an
/// existing file keeps its permissions.
pub fn write_atomic(
    path: &Path,
    overwrite: bool,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    ensure!(
        overwrite || !path.exists(),
        "Output already exists; choose another path or use --force"
    );
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).context("Cannot create a temporary output file")?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    if overwrite {
        if let Ok(existing) = fs::metadata(path) {
            fs::set_permissions(temp.path(), existing.permissions())
                .context("Cannot keep the file's permissions")?;
        }
        temp.persist(path).map_err(|e| e.error)?;
    } else {
        temp.persist_noclobber(path).map_err(|e| e.error)?;
    }
    Ok(())
}

/// JPEG reads one block at a time. Composite those pixels on demand instead
/// of allocating full-resolution flattened RGBA and RGB images.
struct JpegSource<'a>(&'a RgbaImage);

impl image::GenericImageView for JpegSource<'_> {
    type Pixel = Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        flatten_pixel(self.0[(x, y)], [255; 3])
    }
}

fn encode_gif(image: &RgbaImage, writer: impl Write) -> Result<()> {
    let width = image.width().try_into()?;
    let height = image.height().try_into()?;
    // GIF has one transparent index. Hidden colors must not influence the
    // quantized palette, even when the source retains straight-alpha RGB.
    let mut pixels = image.clone();
    for pixel in pixels.pixels_mut() {
        if pixel[3] < 128 {
            *pixel = Rgba([0; 4]);
        } else {
            pixel[3] = 255;
        }
    }
    let mut frame = gif::Frame::from_rgba_speed(width, height, &mut pixels, 10);
    drop(pixels);
    frame.dispose = gif::DisposalMethod::Background;
    // With more than 256 colors, the quantizer can map an opaque pixel to
    // the transparent index. Move those pixels to the nearest visible color.
    if let (Some(transparent), Some(palette)) = (frame.transparent, &frame.palette) {
        let colors = palette.as_chunks::<3>().0;
        let clear = usize::from(transparent);
        let nearest = (0..colors.len()).filter(|&i| i != clear).min_by_key(|&i| {
            (0..3)
                .map(|c| u32::from(colors[i][c].abs_diff(colors[clear][c])).pow(2))
                .sum::<u32>()
        });
        if let Some(replacement) = nearest {
            for (index, pixel) in frame.buffer.to_mut().iter_mut().zip(image.pixels()) {
                if pixel[3] >= 128 && *index == transparent {
                    *index = replacement as u8;
                }
            }
        }
    }
    let mut encoder = gif::Encoder::new(writer, width, height, &[])?;
    encoder.write_frame(&frame)?;
    encoder.into_inner()?;
    Ok(())
}

fn encode(
    image: &RgbaImage,
    format: ImageFormat,
    file: &mut fs::File,
    options: SaveOptions,
) -> Result<()> {
    let mut writer = BufWriter::new(file);
    match format {
        ImageFormat::Jpeg => {
            image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut writer,
                options.quality_for("jpg"),
            )
            .encode_image(&JpegSource(image))?;
        }
        ImageFormat::WebP if options.webp_mode == Some(WebpMode::Lossy) => {
            let bytes = webp::Encoder::from_rgba(image.as_raw(), image.width(), image.height())
                .encode_simple(false, f32::from(options.quality_for("webp")))
                .map_err(|error| anyhow::anyhow!("WebP encoding failed: {error:?}"))?;
            writer
                .write_all(&bytes)
                .context("Cannot write WebP output")?;
        }
        ImageFormat::Gif => encode_gif(image, &mut writer).context("GIF encoding failed")?,
        _ => image
            .write_to(&mut writer, format)
            .context("Image encoding failed")?,
    }
    // Report a final write failure before the temporary file is published.
    writer.flush().context("Cannot flush the encoded image")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grid() -> RgbaImage {
        RgbaImage::from_fn(8, 6, |x, y| Rgba([(x * 25) as u8, (y * 35) as u8, 80, 255]))
    }
    #[test]
    fn crop_checks_bounds_and_preserves_pixels() {
        let image = grid();
        let rect = PixelRect::new(2, 1, 3, 2);
        let crop = apply(&image, &Operation::Crop(rect)).unwrap();
        assert_eq!(crop.dimensions(), (3, 2));
        assert_eq!(crop.get_pixel(0, 0), image.get_pixel(2, 1));
        assert!(apply(&image, &Operation::Crop(PixelRect::new(u32::MAX, 0, 2, 2))).is_err());
    }
    #[test]
    fn mosaic_preserves_every_pixel_outside_region() {
        let image = grid();
        let result = apply(
            &image,
            &Operation::Mosaic {
                regions: vec![PixelRect::new(2, 1, 3, 3)],
                block: 2,
            },
        )
        .unwrap();
        for (x, y, p) in image.enumerate_pixels() {
            if !(2..5).contains(&x) || !(1..4).contains(&y) {
                assert_eq!(p, result.get_pixel(x, y));
            }
        }
        assert_eq!(result.get_pixel(2, 1), result.get_pixel(3, 2));
        assert_ne!(result, image);
    }
    #[test]
    fn previews_preserve_transparent_edge_colors_and_respect_bounds() {
        let input = RgbaImage::from_fn(16, 4, |x, _| {
            if x % 2 == 0 {
                Rgba([255, 0, 0, 255])
            } else {
                Rgba([0, 0, 255, 0])
            }
        });
        let out = preview(&input, 8, 8).unwrap();
        assert_eq!(out.dimensions(), (8, 2));
        for p in out.pixels() {
            assert_eq!(&p.0[..3], &[255, 0, 0]);
            assert!(p[3] > 0 && p[3] < 255);
        }
        assert_eq!(preview(&input, 100, 100).unwrap(), input);
        assert_eq!(preview(&input, 16, 1).unwrap().dimensions(), (4, 1));
        assert!(preview(&input, 0, 4).is_err());
        let low_alpha = RgbaImage::from_pixel(2, 1, Rgba([128, 64, 32, 1]));
        assert_eq!(
            apply(
                &low_alpha,
                &Operation::Resize {
                    width: 2,
                    height: 1
                }
            )
            .unwrap(),
            low_alpha
        );
    }

    #[test]
    fn lanczos_keeps_the_foreground_color_at_transparent_edges() {
        for color in [[128, 64, 32, 255], [255, 192, 85, 255], [127, 65, 33, 1]] {
            let image = RgbaImage::from_fn(2, 2, |x, y| {
                if x == 0 && y == 0 {
                    Rgba(color)
                } else {
                    Rgba([210, 90, 170, 0])
                }
            });
            for (width, height) in [(3, 2), (2, 3), (3, 3), (17, 19)] {
                let resized = apply(&image, &Operation::Resize { width, height }).unwrap();
                // The kernel can overshoot even when the source alpha is 1.
                assert!(resized[(0, 0)][3] >= color[3]);
                for p in resized.pixels().filter(|p| p[3] != 0) {
                    assert_eq!(&p.0[..3], &color[..3], "{p:?}");
                }
            }
        }
    }

    #[test]
    fn resampling_preserves_uniform_translucent_colors() {
        for alpha in [1, 2, 43, 128, 254, 255] {
            let color = Rgba([128, 64, 32, alpha]);
            let image = RgbaImage::from_pixel(7, 5, color);
            for resized in [
                preview(&image, 3, 3).unwrap(),
                apply(
                    &image,
                    &Operation::Resize {
                        width: 11,
                        height: 9,
                    },
                )
                .unwrap(),
            ] {
                for p in resized.pixels() {
                    assert_eq!(p, &color);
                }
            }
        }
    }

    #[test]
    fn changing_aspect_ratio_shrinks_first_and_preserves_both_axes() {
        let image = RgbaImage::from_fn(1024, 3, |x, y| {
            Rgba([(x / 4) as u8, (y * 120) as u8, 64, 128])
        });
        let source = ResizeSource::new(&image, 3, 1024);
        assert_eq!(source.width() * source.axes(3, 1024).1, 9);
        let resized = resize_preview(&image, 3, 1024).unwrap();
        assert_eq!(resized.dimensions(), (3, 1024));
        assert!(resized[(0, 0)][0] < 64 && resized[(2, 0)][0] > 192);
        assert_eq!(resized[(0, 0)][1], 0);
        assert_eq!(resized[(0, 1023)][1], 240);
        assert!(resized.pixels().all(|p| p[2] == 64 && p[3] == 128));
    }

    #[test]
    fn backgrounds_accept_only_six_hex_digits_with_optional_hash() {
        for color in ["#fF00aC", "ff00ac"] {
            assert_eq!(parse_background(color).unwrap(), [255, 0, 172]);
        }
        for invalid in ["+f+f+f", "#ff+0ff", "#abc", "11223344", "00é00", "zzzzzz"] {
            assert!(parse_background(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn alpha_is_composited_not_just_discarded() {
        let image = RgbaImage::from_pixel(1, 1, Rgba([255, 0, 0, 128]));
        assert_eq!(
            apply(&image, &Operation::Flatten([255; 3]))
                .unwrap()
                .get_pixel(0, 0)
                .0,
            [255, 127, 127, 255]
        );
    }
    #[test]
    fn brush_joins_do_not_double_blend() {
        let image = RgbaImage::from_pixel(10, 10, Rgba([255; 4]));
        let result = apply(
            &image,
            &Operation::Highlight {
                points: vec![[2.5, 4.5], [4.5, 4.5], [6.5, 4.5]],
                width: 3.0,
                color: [255, 200, 0, 100],
            },
        )
        .unwrap();
        assert_eq!(result.get_pixel(3, 4), result.get_pixel(4, 4));
        assert_eq!(result.get_pixel(0, 0), image.get_pixel(0, 0));
    }
    #[test]
    fn history_branches_have_distinct_save_states() {
        let mut history = History::new(grid());
        history.apply(Operation::Flatten([255; 3])).unwrap();
        let saved = history.state_id();
        history.undo().unwrap();
        assert_eq!(**history.image(), grid());
        history.redo().unwrap();
        assert_eq!(history.state_id(), saved);
        history.undo().unwrap();
        history
            .apply(Operation::Crop(PixelRect::new(0, 0, 2, 2)))
            .unwrap();
        assert_ne!(history.state_id(), saved);
        assert!(!history.can_redo());
    }
    #[test]
    fn resize_preserves_ratio_and_rejects_excessive_allocations() {
        assert_eq!(
            resize_dimensions(400, 200, Some(100), None).unwrap(),
            (100, 50)
        );
        assert!(resize_dimensions(400, 200, Some(0), None).is_err());
        assert!(validate_dimensions(u32::MAX, u32::MAX).is_err());
    }
    #[test]
    fn quarter_turns_swap_dimensions_and_undo_each_other() {
        let image = grid();
        let cw = apply(&image, &Operation::Rotate(Rotation::Clockwise)).unwrap();
        assert_eq!(cw.dimensions(), (6, 8));
        // The top-left pixel moves to the top-right corner.
        assert_eq!(cw.get_pixel(5, 0), image.get_pixel(0, 0));
        assert_eq!(cw.get_pixel(0, 0), image.get_pixel(0, 5));
        let back = apply(&cw, &Operation::Rotate(Rotation::CounterClockwise)).unwrap();
        assert_eq!(back, image);
        let ccw = apply(&image, &Operation::Rotate(Rotation::CounterClockwise)).unwrap();
        assert_eq!(ccw.dimensions(), (6, 8));
        assert_eq!(ccw.get_pixel(0, 0), image.get_pixel(7, 0));
    }
    #[test]
    fn save_roundtrips_and_never_clobbers_by_default() {
        let dir = tempfile::tempdir().unwrap();
        for ext in ["png", "jpg", "webp", "gif", "tga"] {
            let path = dir.path().join(format!("image.{ext}"));
            save_atomic(&grid(), &path, false).unwrap();
            let decoded = image::open(&path).unwrap();
            assert_eq!(decoded.dimensions(), (8, 6), "{ext}");
            if matches!(ext, "png" | "webp" | "tga") {
                assert_eq!(decoded.into_rgba8(), grid(), "{ext} is lossless");
            }
            let bytes = fs::read(&path).unwrap();
            assert!(save_atomic(&grid(), &path, false).is_err());
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert!(protect_original(&path, &path).is_err());
        }
        assert!(export_format("tif").is_none(), "TIFF belongs to Image I/O");
        assert!(export_format("bmp").is_none(), "BMP belongs to Image I/O");
        let error = save_atomic(&grid(), &dir.path().join("image.xyz"), false).unwrap_err();
        assert!(error.to_string().starts_with("Save as PNG"), "{error}");
    }
    #[test]
    fn overwriting_keeps_the_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        save_atomic(&grid(), &path, false).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        save_atomic(&grid(), &path, true).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn gif_keeps_binary_transparency_and_the_pixel_colours() {
        let image = RgbaImage::from_fn(4, 1, |x, _| {
            Rgba([200, 40, 40, [0, 127, 128, 255][x as usize]])
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.gif");
        save_atomic(&image, &path, false).unwrap();
        let decoded = image::open(&path).unwrap().into_rgba8();
        assert_eq!(decoded.get_pixel(0, 0)[3], 0);
        assert_eq!(decoded.get_pixel(1, 0)[3], 0);
        assert_eq!(decoded.get_pixel(2, 0), &Rgba([200, 40, 40, 255]));
        assert_eq!(decoded.get_pixel(3, 0), &Rgba([200, 40, 40, 255]));
    }
    #[test]
    fn pixel_stats_weight_by_alpha_and_count_distinct_colours() {
        let image = RgbaImage::from_raw(
            3,
            2,
            vec![
                255, 0, 0, 255, // opaque red
                255, 0, 0, 255, // the same colour again
                0, 0, 255, 128, // translucent blue
                9, 9, 9, 0, // transparent: excluded from colours and the average
                0, 255, 0, 255, // opaque green
                0, 0, 255, 128, // translucent blue again
            ],
        )
        .unwrap();
        let stats = pixel_stats(&image);
        assert_eq!(
            (stats.opaque, stats.translucent, stats.transparent),
            (3, 2, 1)
        );
        assert_eq!(stats.total(), 6);
        assert_eq!(stats.colors, 3);
        // Weights: 255 × 3 opaque + 128 × 2 translucent = 1021.
        assert_eq!(stats.average, Some([127, 64, 64]));
        assert!((stats.mean_alpha - 1021.0 / 6.0).abs() < 1e-9);
        let clear = pixel_stats(&RgbaImage::from_pixel(2, 2, Rgba([30, 40, 50, 0])));
        assert_eq!((clear.transparent, clear.colors), (4, 0));
        assert_eq!(clear.average, None);
        assert_eq!(clear.mean_alpha, 0.0);
        assert_eq!(pixel_stats(&RgbaImage::new(0, 0)).total(), 0);
    }
    #[test]
    fn reverse_drag_clamps_and_rejects_empty_rectangles() {
        assert_eq!(
            PixelRect::from_points([6.0, 5.0], [-1.0, 2.0], 8, 6),
            Some(PixelRect::new(0, 2, 6, 3))
        );
        assert!(PixelRect::from_points([2.0; 2], [2.0; 2], 8, 6).is_none());
    }
    use image::GenericImageView;
}
