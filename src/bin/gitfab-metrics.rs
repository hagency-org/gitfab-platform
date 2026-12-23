//! Import only a signed metrics snapshot through the read-only data channel.
use anyhow::Result;
use clap::Parser;
use std::{
    io::{Read, stdin},
    path::PathBuf,
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    home: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let home = args.home.canonicalize()?;
    let mut input = Vec::new();
    stdin().take(512_001).read_to_end(&mut input)?;
    println!("{}", gitfab_platform::observatory::import(&home, &input)?);
    Ok(())
}
