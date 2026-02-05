use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use starknet::core::types::Felt;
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
    Felt::from_hex(contract_address).context("invalid contract_address (expected hex)")?;

    const CHUNK_SIZE: u64 = 100;
    let mut continuation: Option<String> = None;
    let mut total = 0usize;
    let client = reqwest::Client::new();

    loop {
        let params = serde_json::json!({
            "filter": {
                "from_block": { "block_number": from_block },
                "to_block": { "block_number": to_block },
                "address": contract_address
            },
            "continuation_token": continuation,
            "chunk_size": CHUNK_SIZE
        });
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "starknet_getEvents",
            "params": params,
            "id": 1
        });

        let resp = client
            .post(rpc_url)
            .header("Content-Type", "application/json")
            .body(serde_json::to_string(&body).context("serialize request body")?)
            .send()
            .await
            .context("HTTP request failed")?;
        let status = resp.status();
        let response_text = resp.text().await.context("read response body")?;
        println!("response_text: {}", response_text);

        eprintln!("--- RPC response (status {}) ---", status);
        const MAX_PRINT: usize = 4000;
        if response_text.len() <= MAX_PRINT {
            eprintln!("{}", response_text);
        } else {
            eprintln!("{}...", &response_text[..MAX_PRINT]);
        }
        eprintln!("--- end RPC response ---");

        let json: serde_json::Value = serde_json::from_str(&response_text)
            .context("RPC response is not valid JSON")?;
        let result = json
            .get("result")
            .or_else(|| json.get("error"))
            .ok_or_else(|| anyhow::anyhow!("RPC response has no 'result' or 'error'"))?;
        if let Some(err) = json.get("error") {
            bail!("RPC error: {}", err);
        }
        let events_arr = result
            .get("events")
            .and_then(|v| v.as_array())
            .context("result.events missing or not array")?;
        let continuation_token = result.get("continuation_token").and_then(|v| v.as_str()).map(String::from);

        for (i, ev_val) in events_arr.iter().enumerate() {
            total += 1;
            println!("--- event {} ---", total);
            println!("  raw: {}", ev_val);
        }
        continuation = continuation_token;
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
