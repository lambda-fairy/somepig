use std::path::PathBuf;

use clap::Parser;

#[derive(Parser)]
#[command(name = "somepig", about = "Serve a static site")]
pub(crate) struct Args {
    #[arg(long)]
    pub(crate) public: bool,

    pub(crate) directory: PathBuf,
}

pub(crate) fn parse() -> Args {
    Args::parse()
}
