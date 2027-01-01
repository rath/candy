use crate::launcher::launch;
use anyhow::{Context, Result, ensure};
use candy_core::{Operation, PixelRect, Rotation, SaveOptions, WebpMode};
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::{
    io::{IsTerminal, Read},
    path::PathBuf,
};

#[derive(Parser)]
#[command(
    name = "candy",
    version,
    about = "A little image tool for your Mac",
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    /// Image to display, directory to browse, or - for stdin. Omit to read piped input or open the editor.
    pub path: Option<PathBuf>,
    /// Detect terminal support, force Kitty graphics, or open the editor.
    #[arg(long, value_enum, default_value = "auto")]
    pub display: Display,
    #[command(subcommand)]
    pub command: Option<Action>,
}
#[derive(Clone, Copy, ValueEnum)]
pub enum Display {
    Auto,
    Kitty,
    Gui,
}
#[derive(Subcommand)]
pub enum Action {
    /// Browse images in a directory, starting at PATH if it names an image.
    #[cfg_attr(
        feature = "media",
        command(
            about = "Browse images, videos and audio in a directory. A video or audio file starts playing immediately."
        )
    )]
    Browse {
        /// Folder to browse or file to select.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Detect terminal support or force Kitty graphics.
        #[arg(
            long,
            value_enum,
            default_value = "auto",
            value_name = "auto|kitty",
            hide_possible_values = true
        )]
        display: Display,
    },
    /// Open an image in the GUI editor and return to the shell.
    Edit { path: PathBuf },
    /// Show an image's format, dimensions, color and pixel statistics.
    Inspect {
        path: PathBuf,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Resize an image. Set one dimension to preserve the aspect ratio.
    Resize {
        #[command(flatten)]
        files: Files,
        /// Output width in pixels.
        #[arg(long, required_unless_present = "height", value_parser = clap::value_parser!(u32).range(1..))]
        width: Option<u32>,
        /// Output height in pixels.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        height: Option<u32>,
    },
    /// Rotate by 90 degrees.
    Rotate {
        #[command(flatten)]
        files: Files,
        /// Turn clockwise (to the right).
        #[arg(long, required_unless_present = "ccw", conflicts_with = "ccw")]
        cw: bool,
        /// Turn counterclockwise (to the left).
        #[arg(long)]
        ccw: bool,
    },
    /// Extract a pixel rectangle into a new image.
    Crop {
        #[command(flatten)]
        files: Files,
        /// Rectangle in pixels from the top left after EXIF rotation.
        #[arg(long, value_name = "X,Y,WIDTH,HEIGHT")]
        rect: PixelRect,
    },
    /// Pixelate a rectangle or all detected text.
    Mosaic {
        #[command(flatten)]
        files: Files,
        /// Rectangle in pixels from the top left after EXIF rotation.
        #[arg(
            long,
            value_name = "X,Y,WIDTH,HEIGHT",
            required_unless_present = "text",
            conflicts_with = "text"
        )]
        rect: Option<PixelRect>,
        /// Detect text locally with Apple Vision. Check for missed text before sharing.
        #[arg(long)]
        text: bool,
        /// Side length of each mosaic block in pixels (at least 2).
        #[arg(long, default_value_t = 12, value_parser = clap::value_parser!(u32).range(2..))]
        block_size: u32,
    },
    /// Composite transparency onto a solid background.
    Flatten {
        #[command(flatten)]
        files: Files,
        /// Background color as six hexadecimal digits, optionally prefixed with #.
        #[arg(long, default_value = "#ffffff", value_parser = candy_core::parse_background)]
        background: [u8; 3],
    },
}
#[derive(Args)]
pub struct Files {
    /// Image to edit.
    pub path: PathBuf,
    /// Write the result here and leave the input untouched.
    #[arg(
        short,
        long,
        required_unless_present = "in_place",
        conflicts_with = "in_place"
    )]
    pub output: Option<PathBuf>,
    /// Replace a single-image input in its own format. Use -o for animations or conversions.
    #[arg(short, long)]
    pub in_place: bool,
    /// Replace an existing output file (never the input).
    #[arg(long, conflicts_with = "in_place")]
    pub force: bool,
    /// Output quality from 1 to 100 for JPEG, lossy WebP, HEIC, AVIF or JPEG 2000.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
    pub quality: Option<u8>,
    /// WebP compression. Defaults to lossless. Use lossy to set --quality.
    #[arg(long, value_enum)]
    pub webp_mode: Option<WebpCompression>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum WebpCompression {
    Lossless,
    Lossy,
}

impl Files {
    fn save_options(&self) -> SaveOptions {
        SaveOptions {
            quality: self.quality,
            webp_mode: self.webp_mode.map(|mode| match mode {
                WebpCompression::Lossless => WebpMode::Lossless,
                WebpCompression::Lossy => WebpMode::Lossy,
            }),
        }
    }
}

pub fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Some(Action::Browse { path, display }) => crate::browse::run(&path, display),
        Some(Action::Edit { path }) => launch(Some(path)),
        Some(Action::Inspect { path, json }) => crate::inspect::run(&path, json),
        Some(Action::Resize {
            files,
            width,
            height,
        }) => edit(files, |image| {
            let (width, height) =
                candy_core::resize_dimensions(image.width(), image.height(), width, height)?;
            Ok(Operation::Resize { width, height })
        }),
        Some(Action::Rotate { files, cw, .. }) => edit(files, |_| {
            Ok(Operation::Rotate(if cw {
                Rotation::Clockwise
            } else {
                Rotation::CounterClockwise
            }))
        }),
        Some(Action::Crop { files, rect }) => edit(files, |_| Ok(Operation::Crop(rect))),
        Some(Action::Mosaic {
            files,
            rect,
            text,
            block_size,
        }) => edit(files, |image| {
            let regions = if text {
                let regions = candy_macos::detect_text(image)?;
                eprintln!("Detected {} text regions", regions.len());
                ensure!(
                    !regions.is_empty(),
                    "No text regions detected; no file was written"
                );
                regions
            } else {
                vec![rect.context("Specify --rect or --text")?]
            };
            Ok(Operation::Mosaic {
                regions,
                block: block_size,
            })
        }),
        Some(Action::Flatten { files, background }) => {
            edit(files, |_| Ok(Operation::Flatten(background)))
        }
        None => view(cli.path, cli.display),
    }
}

#[derive(Debug, PartialEq)]
enum Input {
    Editor,
    File(PathBuf),
    Stdin,
}

impl Input {
    fn select(path: Option<PathBuf>, stdin_is_terminal: bool) -> Self {
        match path {
            Some(path) if path.as_os_str() == "-" => Self::Stdin,
            Some(path) => Self::File(path),
            None if stdin_is_terminal => Self::Editor,
            None => Self::Stdin,
        }
    }
}

fn view(path: Option<PathBuf>, display: Display) -> Result<()> {
    let input = Input::select(path, std::io::stdin().is_terminal());
    if input == Input::Editor {
        return launch(None);
    }
    if let Input::File(path) = &input
        && path.is_dir()
    {
        return crate::browse::run(path, display);
    }
    if matches!(display, Display::Gui) {
        if let Input::File(path) = input {
            return launch(Some(path));
        }
    } else {
        ensure!(
            std::io::stdout().is_terminal(),
            "Image display needs a terminal; use --display gui to open the editor"
        );
    }
    let kitty = matches!(display, Display::Kitty)
        || (matches!(display, Display::Auto) && crate::terminal::supported());
    match input {
        Input::File(path) if kitty => crate::terminal::display_path(&path),
        Input::File(path) => {
            // Preserve synchronous decode errors without allocating a full
            // image that the editor would immediately decode again.
            candy_macos::load_preview(&path, 1, 1)?;
            launch(Some(path))
        }
        Input::Stdin => {
            // The GUI transfer must retain the full resolution of stdin.
            let image = read_stdin(std::io::stdin().lock())?;
            if kitty {
                crate::terminal::display(&image)
            } else {
                crate::launcher::launch_image(&image)
            }
        }
        Input::Editor => unreachable!(),
    }
}

fn read_stdin(input: impl Read) -> Result<image::RgbaImage> {
    let bytes = candy_core::input::read_limited(input, candy_core::input::MAX_INPUT_BYTES)
        .context("Cannot read image from stdin")?;
    ensure!(!bytes.is_empty(), "No image data received on stdin");
    candy_macos::load_bytes(&bytes).context("Cannot decode image from stdin")
}

fn edit(
    files: Files,
    operation: impl FnOnce(&image::RgbaImage) -> Result<Operation>,
) -> Result<()> {
    let source = candy_core::OriginalFile::open(&files.path)?;
    let (output, overwrite) = match files.output.clone() {
        Some(output) => {
            source.protect(&output)?;
            ensure!(
                files.force || !output.exists(),
                "Output already exists; use --force to replace it"
            );
            (output, files.force)
        }
        // Resolve aliases so a symlink keeps pointing at the edited file
        // instead of being replaced by a regular file.
        None => (source.path().to_path_buf(), true),
    };
    let options = files.save_options();
    let extension = candy_core::extension(&output);
    options.validate(&extension)?;
    let bytes = source.read_bytes()?;
    let hint =
        candy_macos::type_hint(&files.path).or_else(|| candy_macos::type_hint(source.path()));
    let image = if files.in_place {
        // Check and edit the same bytes from the resolved symlink target.
        let inspection =
            candy_macos::inspect_snapshot_with_hint(&bytes, source.path(), hint.as_deref())?;
        ensure!(
            inspection.metadata.images == 1,
            "This file contains {} images or frames. Use -o to edit the first one in a separate file",
            inspection.metadata.images
        );
        ensure!(
            inspection.metadata.matches_export_format(&extension),
            "Cannot preserve the original {} format at this path. Use -o to save a separate file",
            inspection
                .metadata
                .format
                .unwrap_or(&inspection.metadata.uti)
        );
        inspection.pixels?
    } else {
        candy_macos::load_snapshot_with_hint(&bytes, source.path(), hint.as_deref())?
    };
    drop(bytes);
    let result = candy_core::apply(&image, &operation(&image)?)?;
    candy_macos::save_with_options_checked(&result, &output, overwrite, options, |path| {
        if files.in_place {
            source.version().verify()
        } else {
            source.protect(path)
        }
    })?;
    eprintln!(
        "Saved {} ({} × {})",
        crate::terminal::display_text(
            &files
                .output
                .as_deref()
                .unwrap_or(&files.path)
                .to_string_lossy()
        ),
        result.width(),
        result.height()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_place_rejects_a_source_replaced_during_an_operation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("input.png");
        let original = image::RgbaImage::from_pixel(8, 6, image::Rgba([90, 10, 20, 255]));
        let external = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 90, 20, 255]));
        candy_core::save_atomic(&original, &path, false).unwrap();
        let files = Files {
            path: path.clone(),
            output: None,
            in_place: true,
            force: false,
            quality: None,
            webp_mode: None,
        };
        let result = edit(files, |_| {
            candy_core::save_atomic(&external, &path, true)?;
            Ok(Operation::Rotate(Rotation::Clockwise))
        });
        assert!(result.unwrap_err().to_string().contains("File changed"));
        assert_eq!(candy_macos::load(&path).unwrap(), external);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn force_rechecks_original_aliases_before_publication() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("input.png");
        let output = directory.path().join("output.png");
        let original = image::RgbaImage::from_pixel(8, 6, image::Rgba([90, 10, 20, 255]));
        candy_core::save_atomic(&original, &path, false).unwrap();
        let files = Files {
            path: path.clone(),
            output: Some(output.clone()),
            in_place: false,
            force: true,
            quality: None,
            webp_mode: None,
        };
        let result = edit(files, |_| {
            std::fs::hard_link(&path, &output)?;
            Ok(Operation::Rotate(Rotation::Clockwise))
        });
        assert!(result.unwrap_err().to_string().contains("original image"));
        assert_eq!(candy_macos::load(&path).unwrap(), original);
        assert_eq!(candy_macos::load(&output).unwrap(), original);
    }

    #[test]
    fn display_arguments_cannot_be_ignored_by_an_edit() {
        for args in [
            &["candy", "a.png", "rotate", "b.png", "--cw", "-i"][..],
            &["candy", "--display", "gui", "inspect", "b.png"],
            &["candy", "a.png", "inspect", "b.png"],
            &["candy", "resize", "a.png", "--width", "0", "-i"],
            &["candy", "resize", "a.png", "--height", "0", "-i"],
        ] {
            assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn browser_has_its_own_display_option() {
        assert!(
            matches!(Cli::try_parse_from(["candy", "browse", "--display", "kitty", "dir"]).unwrap().command,
            Some(Action::Browse { path, display: Display::Kitty }) if path == std::path::Path::new("dir"))
        );
        let short = Cli::try_parse_from(["candy", "--display", "kitty", "dir"]).unwrap();
        assert!(matches!(short.display, Display::Kitty) && short.path == Some("dir".into()));
        assert!(
            matches!(Cli::try_parse_from(["candy", "browse"]).unwrap().command,
            Some(Action::Browse { path, display: Display::Auto }) if path == std::path::Path::new("."))
        );
        assert!(Cli::try_parse_from(["candy", "edit", "--display", "kitty", "a.png"]).is_err());
    }
    #[test]
    fn display_selects_stdin_only_when_requested_or_redirected() {
        assert_eq!(Input::select(None, true), Input::Editor);
        assert_eq!(Input::select(None, false), Input::Stdin);
        for terminal in [false, true] {
            assert_eq!(Input::select(Some("-".into()), terminal), Input::Stdin);
            for path in ["photo.png", "./-"] {
                assert_eq!(
                    Input::select(Some(path.into()), terminal),
                    Input::File(path.into())
                );
            }
        }
        assert_eq!(
            Cli::try_parse_from(["candy", "-"]).unwrap().path,
            Some("-".into())
        );
    }

    #[test]
    fn stdin_errors_identify_empty_invalid_and_failed_reads() {
        assert!(
            read_stdin(&b""[..])
                .unwrap_err()
                .to_string()
                .contains("No image data")
        );
        assert!(
            read_stdin(&b"not an image"[..])
                .unwrap_err()
                .to_string()
                .contains("decode image from stdin")
        );
        struct Failed;
        impl Read for Failed {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("read failed"))
            }
        }
        assert!(
            read_stdin(Failed)
                .unwrap_err()
                .to_string()
                .contains("read image from stdin")
        );
    }

    #[test]
    fn cli_rejects_missing_outputs_and_conflicting_regions() {
        assert!(Cli::try_parse_from(["candy", "resize", "a.png", "--width", "10"]).is_err());
        assert!(
            Cli::try_parse_from([
                "candy",
                "mosaic",
                "a.png",
                "-o",
                "b.png",
                "--text",
                "--rect",
                "0,0,10,10"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from(["candy", "crop", "a.png", "-o", "b.png", "--rect", "0,0,0,2"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from(["candy", "resize", "a.png", "-o", "b.png", "--width", "10"])
                .is_ok()
        );
    }
    #[test]
    fn edits_write_to_exactly_one_destination() {
        let parse =
            |args: &[&str]| Cli::try_parse_from([&["candy", "crop", "a.png"], args].concat());
        assert!(parse(&["--rect", "0,0,1,1"]).is_err());
        assert!(parse(&["--rect", "0,0,1,1", "-o", "b.png", "-i"]).is_err());
        assert!(parse(&["--rect", "0,0,1,1", "-i", "--force"]).is_err());
        assert!(matches!(
            parse(&["--rect", "0,0,1,1", "--in-place"]).unwrap().command,
            Some(Action::Crop {
                files: Files {
                    output: None,
                    in_place: true,
                    force: false,
                    ..
                },
                ..
            })
        ));
        assert!(matches!(
            parse(&["--rect", "0,0,1,1", "-o", "b.png", "--force"])
                .unwrap()
                .command,
            Some(Action::Crop {
                files: Files {
                    output: Some(_),
                    in_place: false,
                    force: true,
                    ..
                },
                ..
            })
        ));
    }
    #[test]
    fn rotate_takes_exactly_one_direction() {
        assert!(Cli::try_parse_from(["candy", "rotate", "a.png", "-o", "b.png"]).is_err());
        assert!(
            Cli::try_parse_from(["candy", "rotate", "a.png", "-o", "b.png", "--cw", "--ccw"])
                .is_err()
        );
        for flag in ["--cw", "--ccw"] {
            assert!(matches!(
                Cli::try_parse_from(["candy", "rotate", "a.png", "-o", "b.png", flag])
                    .unwrap()
                    .command,
                Some(Action::Rotate { cw, ccw, .. }) if cw == (flag == "--cw") && ccw != cw
            ));
        }
    }
    #[test]
    fn inspect_takes_a_path_and_an_optional_json_flag() {
        assert!(Cli::try_parse_from(["candy", "inspect"]).is_err());
        assert!(Cli::try_parse_from(["candy", "inspect", "a.png"]).is_ok());
        assert!(matches!(
            Cli::try_parse_from(["candy", "inspect", "a.png", "--json"])
                .unwrap()
                .command,
            Some(Action::Inspect { json: true, .. })
        ));
    }
}
