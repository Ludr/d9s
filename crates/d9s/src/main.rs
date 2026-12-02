mod cli;
mod config;
mod docker;

use clap::Parser;

fn main() {
    let _args = cli::Args::parse();
}
