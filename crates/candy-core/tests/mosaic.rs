use candy_core::{Operation, PixelRect, apply};
use image::{Rgba, RgbaImage};

#[test]
fn overlapping_regions_match_separate_edits_without_restoring_source_detail() {
    for alpha in [1, 128, 255] {
        let mut input = RgbaImage::from_pixel(30, 30, Rgba([0, 0, 0, alpha]));
        input.put_pixel(18, 18, Rgba([255, 255, 255, alpha]));
        let a = PixelRect::new(0, 0, 24, 24);
        let b = PixelRect::new(6, 6, 13, 13);
        for regions in [vec![a, b], vec![b, a]] {
            let mut sequential = input.clone();
            for rect in &regions {
                sequential = apply(
                    &sequential,
                    &Operation::Mosaic {
                        regions: vec![*rect],
                        block: 12,
                    },
                )
                .unwrap();
            }
            let result = apply(
                &input,
                &Operation::Mosaic {
                    regions: regions.clone(),
                    block: 12,
                },
            )
            .unwrap();
            assert_eq!(result, sequential);
            assert!(result[(18, 18)][0] < 2);
            assert_eq!(result[(18, 18)][3], alpha);
            for (x, y, pixel) in input.enumerate_pixels() {
                if !regions
                    .iter()
                    .any(|r| x >= r.x && y >= r.y && x < r.x + r.width && y < r.y + r.height)
                {
                    assert_eq!(result[(x, y)], *pixel);
                }
            }
        }
    }
}

#[test]
fn transparent_colors_do_not_tint_overlapping_blocks() {
    let input = RgbaImage::from_fn(8, 8, |x, y| {
        if (x + y) % 2 == 0 {
            Rgba([180, 60, 30, 128])
        } else {
            Rgba([0, 255, 255, 0])
        }
    });
    let result = apply(
        &input,
        &Operation::Mosaic {
            regions: vec![PixelRect::new(0, 0, 6, 6), PixelRect::new(2, 2, 6, 6)],
            block: 3,
        },
    )
    .unwrap();
    for pixel in result.pixels().filter(|p| p[3] != 0) {
        assert_eq!(&pixel.0[..3], &[180, 60, 30]);
    }
}
