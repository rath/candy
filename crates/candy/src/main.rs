mod browse;
mod cli;
mod inspect;
mod launcher;
#[cfg(feature = "media")]
mod media;
mod terminal;
use clap::Parser;
fn main() {
    if let Err(error) = cli::run(cli::Cli::parse()) {
        eprintln!("candy: {}", terminal::display_text(&format!("{error:#}")));
        std::process::exit(1);
    }
}
