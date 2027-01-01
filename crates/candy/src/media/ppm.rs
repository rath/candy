//! FFmpeg emits one PPM header per RGB frame, preserving the actual dimensions
//! after autorotation. Only its bounded, binary P6 output is accepted here.
use super::{Frame, process};
use anyhow::{Context, Result, ensure};

pub(super) const HEADER_LIMIT: usize = 128;

pub(super) fn dimensions(header: &[u8]) -> Result<Option<(u32, u32)>> {
    ensure!(
        header.len() <= HEADER_LIMIT,
        "Decoded video header is too long"
    );
    if header.iter().filter(|&&byte| byte == b'\n').count() < 3 {
        return Ok(None);
    }
    let text = std::str::from_utf8(header).context("Invalid decoded video header")?;
    let fields: Vec<_> = text.split_ascii_whitespace().collect();
    ensure!(
        fields.len() == 4 && fields[0] == "P6" && fields[3] == "255",
        "Invalid decoded video header"
    );
    let width = fields[1].parse().context("Invalid decoded video width")?;
    let height = fields[2].parse().context("Invalid decoded video height")?;
    process::checked_frame_size(width, height)?;
    Ok(Some((width, height)))
}

pub(super) fn decode(encoded: &[u8]) -> Result<Frame> {
    for end in 1..=encoded.len().min(HEADER_LIMIT) {
        if encoded[end - 1] != b'\n' {
            continue;
        }
        if let Some((width, height)) = dimensions(&encoded[..end])? {
            let rgb = &encoded[end..];
            ensure!(
                rgb.len() == process::checked_frame_size(width, height)?,
                "Video contains no complete preview frame"
            );
            return Ok(Frame {
                rgb: rgb.to_vec(),
                width,
                height,
            });
        }
    }
    anyhow::bail!("Video contains no complete preview header")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_dimensions_and_keeps_binary_whitespace_pixels() {
        let frame = decode(b"P6\n1 1\n255\n\n \r").unwrap();
        assert_eq!((frame.width, frame.height), (1, 1));
        assert_eq!(frame.rgb, b"\n \r");
        assert!(decode(b"P6\n1 1\n255\nab").is_err());
        assert!(decode(b"P6\n10000 10000\n255\n").is_err());
        assert!(decode(b"P6\n0 1\n255\n").is_err());
        assert!(decode(b"P3\n1 1\n255\nabc").is_err());
        assert!(decode(&[b'a'; HEADER_LIMIT + 1]).is_err());
    }
}
