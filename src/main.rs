use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use starknet::core::types::{BlockId, EventFilter, Felt};
use starknet::providers::jsonrpc::HttpTransport;
use starknet::providers::{JsonRpcClient, Provider};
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

async fn run_get_events(
    rpc_url: &str,
    contract_address: &str,
    from_block: u64,
    to_block: u64,
) -> Result<()> {
    let transport = HttpTransport::new(url::Url::parse(rpc_url).context("invalid rpc_url")?);
    let provider = JsonRpcClient::new(transport);

    let address = Felt::from_hex(contract_address).context("invalid contract_address (expected hex)")?;
    let filter = EventFilter {
        from_block: Some(BlockId::Number(from_block)),
        to_block: Some(BlockId::Number(to_block)),
        address: Some(address),
        keys: None,
    };

    const CHUNK_SIZE: u64 = 100;
    let mut continuation: Option<String> = None;
    let mut total = 0usize;

    loop {
        let page = provider
            .get_events(filter.clone(), continuation, CHUNK_SIZE)
            .await
            .context("RPC get_events failed")?;
        total += page.events.len();
        for (i, ev) in page.events.iter().enumerate() {
            println!("--- event {} ---", total - page.events.len() + i + 1);
            println!("  block_hash: {:?}", ev.block_hash);
            println!("  block_number: {:?}", ev.block_number);
            println!("  transaction_hash: {:?}", ev.transaction_hash);
            println!("  from_address: {:?}", ev.from_address);
            println!("  keys: {:?}", ev.keys);
            println!("  data: {:?}", ev.data);
        }
        continuation = page.continuation_token;
        if continuation.is_none() {
            break;
        }
    }
    println!("Total events: {total}");
    Ok(())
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

            let rt = tokio::runtime::Runtime::new().context("tokio runtime")?;
            rt.block_on(run_get_events(
                &rpc_url,
                &contract_address,
                from_block,
                to_block,
            ))?;
        }
    }

    Ok(())
}
