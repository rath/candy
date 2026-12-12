mod browse;
mod cli;
mod inspect;
mod launcher;
#[cfg(feature = "media")]
mod media;
mod terminal;
use clap::Parser;

fn parse_cli() -> cli::Cli {
    cli::Cli::try_parse().unwrap_or_else(|error| {
        // Clap interpolates arguments in several places, including styled
        // suggestions. Rebuild only the diagnostic with printable arguments.
        // Never execute an invocation parsed from the substituted strings.
        if std::env::args_os().any(|arg| arg.to_string_lossy().contains(char::is_control)) {
            let printable =
                std::env::args_os().map(|arg| terminal::display_text(&arg.to_string_lossy()));
            if let Err(clean) = cli::Cli::try_parse_from(printable)
                && clean.kind() == error.kind()
            {
                clean.exit();
            }
            eprintln!("candy: {}", terminal::display_text(&error.to_string()));
            std::process::exit(error.exit_code());
        }
        error.exit()
    })
}

fn main() {
    if let Err(error) = cli::run(parse_cli()) {
        eprintln!("candy: {}", terminal::display_text(&format!("{error:#}")));
        std::process::exit(1);
    }
}
