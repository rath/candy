//! Full-resolution edits use a separable Lanczos3 filter. Keep one row of
//! intermediate pixels and write straight RGBA directly into the result.
//! Negative filter weights can push alpha above 100%. Keep that headroom
//! until the final division so a transparent edge retains its color.
use super::ResizeSource;
use image::{GenericImageView, Rgba, RgbaImage};
use std::f32::consts::PI;

// Limit the number of independently allocated column filters, even for a
// single scanline that uses the entire image pixel budget.
pub(super) const MAX_CACHED_COLUMNS: u32 = 65_536;
// Accumulate long filters in double precision, including their normalization.
const MAX_F32_TAPS: usize = 1024;

#[derive(Default)]
struct Kernel {
    first: u32,
    weights: Vec<f32>,
}

fn sinc(t: f32) -> f32 {
    if t == 0.0 {
        return 1.0;
    }
    let angle = PI * t;
    angle.sin() / angle
}

impl Kernel {
    fn set(&mut self, index: u32, src: u32, dst: u32) {
        // Match imageops pixel centers at normal sizes. Beyond 2^23,
        // f32 cannot represent adjacent pixel centers half a pixel in.
        let (center, scale) = if src.max(dst) < 1 << 23 {
            let ratio = src as f32 / dst as f32;
            (f64::from((index as f32 + 0.5) * ratio), ratio.max(1.0))
        } else {
            let ratio = f64::from(src) / f64::from(dst);
            ((f64::from(index) + 0.5) * ratio, ratio.max(1.0) as f32)
        };
        let radius = 3.0 * f64::from(scale);
        self.first = (center - radius).floor() as u32;
        let end = src.min((center + radius).ceil() as u32);
        self.weights.clear();
        self.weights.extend((self.first..end).map(|i| {
            let x = (f64::from(i) + 0.5 - center) as f32 / scale;
            if x.abs() < 3.0 {
                sinc(x) * sinc(x / 3.0)
            } else {
                0.0
            }
        }));
        let sum = if self.weights.len() > MAX_F32_TAPS {
            self.weights.iter().copied().map(f64::from).sum::<f64>() as f32
        } else {
            self.weights.iter().sum::<f32>()
        };
        for weight in &mut self.weights {
            *weight /= sum;
        }
    }

    fn sample(&self, read: impl Fn(u32) -> [f32; 4]) -> [f32; 4] {
        // Large reductions can combine millions of pixels. At that scale
        // f32 summation alone can visibly change even a solid color.
        let taps = (self.first..).zip(&self.weights);
        if self.weights.len() > MAX_F32_TAPS {
            let mut sum = [0.0_f64; 4];
            for (index, &weight) in taps {
                let pixel = read(index);
                for i in 0..4 {
                    sum[i] += f64::from(pixel[i]) * f64::from(weight);
                }
            }
            sum.map(|c| c as f32)
        } else {
            let mut sum = [0.0; 4];
            for (index, &weight) in taps {
                let pixel = read(index);
                for i in 0..4 {
                    sum[i] += pixel[i] * weight;
                }
            }
            sum
        }
    }
}

fn straight([r, g, b, a]: [f32; 4]) -> Rgba<u8> {
    let alpha = (a * 255.0).round() as u8;
    if alpha == 0 {
        return Rgba([0; 4]);
    }
    let channel = |c: f32| (c * 255.0 / a).round() as u8;
    Rgba([channel(r), channel(g), channel(b), alpha])
}

pub(super) fn resize(source: &ResizeSource<'_>, width: u32, height: u32) -> RgbaImage {
    let (src_width, src_height) = source.dimensions();
    let (dst_width, dst_height) = source.axes(width, height);
    let mut result = RgbaImage::new(width, height);
    let mut vertical = Kernel::default();
    let mut horizontal = Kernel::default();
    // Reuse the column weights across rows. For panoramic images, reuse
    // just one allocation and compute the weights as needed.
    let mut columns = Vec::new();
    if src_width.max(dst_width) <= MAX_CACHED_COLUMNS {
        columns.resize_with(dst_width as usize, Kernel::default);
        for (x, kernel) in (0..).zip(&mut columns) {
            kernel.set(x, src_width, dst_width);
        }
    }
    let mut row = vec![[0.0; 4]; src_width as usize];
    for y in 0..dst_height {
        vertical.set(y, src_height, dst_height);
        for (src_x, pixel) in (0..).zip(&mut row) {
            *pixel = vertical.sample(|src_y| {
                source
                    .get_pixel(src_x, src_y)
                    .0
                    .map(|c| f32::from(c) / (255.0 * 255.0))
            });
        }
        for x in 0..dst_width {
            let kernel = if let Some(kernel) = columns.get(x as usize) {
                kernel
            } else {
                horizontal.set(x, src_width, dst_width);
                &horizontal
            };
            result[source.axes(x, y)] = straight(kernel.sample(|i| row[i as usize]));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba32FImage, imageops};

    #[test]
    fn row_filter_matches_full_frame_lanczos() {
        let input = RgbaImage::from_fn(23, 11, |x, y| {
            Rgba([x as u8 * 11, y as u8 * 25, 37, ((x * 53) ^ (y * 17)) as u8])
        });
        for (width, height) in [(47, 31), (9, 5), (7, 36), (23, 19), (35, 4), (1, 1)] {
            let source = ResizeSource::new(&input, width, height);
            let (sw, sh) = source.dimensions();
            let (dw, dh) = source.axes(width, height);
            // Reserve headroom for negative filter lobes. imageops clamps
            // each float channel to 0..1 before we can undo premultiplication.
            let premultiplied = Rgba32FImage::from_fn(sw, sh, |x, y| {
                Rgba(
                    source
                        .get_pixel(x, y)
                        .0
                        .map(|c| f32::from(c) / (2.0 * 255.0 * 255.0)),
                )
            });
            let reference =
                imageops::resize(&premultiplied, dw, dh, imageops::FilterType::Lanczos3);
            let actual = resize(&source, width, height);
            for (x, y, pixel) in reference.enumerate_pixels() {
                assert_eq!(
                    actual[source.axes(x, y)],
                    straight(pixel.0.map(|c| 2.0 * c)),
                    "at {x},{y} in {width}×{height}"
                );
            }
        }
    }

    #[test]
    fn panoramic_images_reuse_a_kernel_and_keep_both_edges() {
        let input = RgbaImage::from_fn(3, 2, |x, _| Rgba([x as u8 * 120, 40, 75, 255]));
        let width = MAX_CACHED_COLUMNS + 1;
        let source = ResizeSource::new(&input, width, 1);
        let output = resize(&source, width, 1);
        assert_eq!(output[(0, 0)][0], 0);
        assert_eq!(output[(width / 2, 0)][0], 120);
        assert_eq!(output[(width - 1, 0)][0], 255);
        assert!(ResizeSource::new(&output, 3, 1).transpose);
    }

    #[test]
    fn reducing_a_long_uniform_scanline_preserves_alpha() {
        let color = Rgba([132, 65, 33, 181]);
        let image = RgbaImage::from_pixel(1, 1 << 20, color);
        let resized = resize(&ResizeSource::new(&image, 1, 1), 1, 1);
        assert_eq!(resized[(0, 0)], color);
    }

    #[test]
    fn last_pixel_of_a_long_scanline_has_a_normalized_filter() {
        let width = crate::MAX_PIXELS as u32;
        let mut kernel = Kernel::default();
        kernel.set(width - 1, width - 1, width);
        assert_eq!(kernel.first + kernel.weights.len() as u32, width - 1);
        assert!((kernel.weights.iter().sum::<f32>() - 1.0).abs() < 1e-6);
    }
}
