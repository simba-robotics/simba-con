use clap::{Parser, Subcommand};
use std::{io, time::Duration};

#[derive(Parser)]
#[command(version, about = "Inspect Simba network discovery and physical links")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Report interfaces, USB controllers and recognized physical links.
    Doctor,
    /// Browse robots on all active network interfaces.
    Discover {
        #[arg(long, default_value_t = 3)]
        seconds: u64,
    },
}
fn main() -> io::Result<()> {
    match Cli::parse().command {
        Command::Doctor => {
            for line in simba_link::diagnostics()? {
                println!("{line}");
            }
        }
        Command::Discover { seconds } => {
            for peer in simba_link::discover(Duration::from_secs(seconds))? {
                println!(
                    "{}\t{}\t{}\t{}",
                    if peer.direct { "USB" } else { "LAN" },
                    peer.addr,
                    peer.name,
                    peer.id
                );
            }
        }
    }
    Ok(())
}
