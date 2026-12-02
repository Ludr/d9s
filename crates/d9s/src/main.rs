mod cli;
mod config;
mod docker;
mod store;

use clap::Parser;

fn main() {
    let _args = cli::Args::parse();
}
