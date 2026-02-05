use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use std::fs;

#[derive(Parser)]
#[command(name = "event-proofs")]
#[command(about = "StarkNet event utilities (WIP)", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Fetch events from StarkNet RPC (WIP)
    GetEvents {
        /// Path to config file (TOML)
        #[arg(long)]
        config: Option<String>,
        /// RPC URL, e.g. https://starknet-sepolia.public.blastapi.io
        #[arg(long)]
        rpc_url: Option<String>,
        /// Contract address to filter by
        #[arg(long)]
        contract_address: Option<String>,
        /// From block number (inclusive)
        #[arg(long)]
        from_block: Option<u64>,
        /// To block number (inclusive)
        #[arg(long)]
        to_block: Option<u64>,
    },
}

#[derive(Debug, Deserialize)]
struct GetEventsConfig {
    rpc_url: String,
    contract_address: String,
    from_block: u64,
    to_block: u64,
}

#[derive(Debug, Deserialize)]
struct Config {
    get_events: GetEventsConfig,
}

fn load_config(path: &str) -> Result<Config> {
    let contents = fs::read_to_string(path)
        .with_context(|| format!("failed to read config file: {path}"))?;
    let config: Config = toml::from_str(&contents)
        .with_context(|| format!("failed to parse config file as TOML: {path}"))?;
    Ok(config)
}

fn resolve<T: Clone>(cli: Option<T>, cfg: Option<T>, name: &str) -> Result<T> {
    if let Some(value) = cli {
        return Ok(value);
    }
    if let Some(value) = cfg {
        return Ok(value);
    }
    bail!("missing required value: {name}");
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::GetEvents {
            config,
            rpc_url,
            contract_address,
            from_block,
            to_block,
        } => {
            let cfg = if let Some(path) = config {
                Some(load_config(&path)?)
            } else {
                None
            };

            let cfg_get = cfg.as_ref().map(|c| &c.get_events);
            let rpc_url = resolve(rpc_url, cfg_get.map(|c| c.rpc_url.clone()), "rpc_url")?;
            let contract_address = resolve(
                contract_address,
                cfg_get.map(|c| c.contract_address.clone()),
                "contract_address",
            )?;
            let from_block = resolve(from_block, cfg_get.map(|c| c.from_block), "from_block")?;
            let to_block = resolve(to_block, cfg_get.map(|c| c.to_block), "to_block")?;

            println!("rpc_url: {rpc_url}");
            println!("contract_address: {contract_address}");
            println!("from_block: {from_block}");
            println!("to_block: {to_block}");
        }
    }

    Ok(())
}
