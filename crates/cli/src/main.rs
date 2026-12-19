use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "aether-cli",
    about = "Headless CLI for AetherMaps validation and inspection"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print workspace configuration defaults.
    Info,
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Info => {
            println!(
                "aether-engine defaults: sim={}x{}, edit={}x{}",
                aether_engine::DEFAULT_SIM_WIDTH,
                aether_engine::DEFAULT_SIM_HEIGHT,
                aether_engine::DEFAULT_EDIT_WIDTH,
                aether_engine::DEFAULT_EDIT_HEIGHT,
            );
        }
    }
}
