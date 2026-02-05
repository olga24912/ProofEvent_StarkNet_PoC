use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use std::fs;

#[derive(Parser)]
#[command(name = "event-proofs")]
#[command(about = "StarkNet event utilities")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Fetch events via starknet_getEvents
    GetEvents {
        #[arg(long)]
        config: Option<String>,
        #[arg(long)]
        rpc_url: Option<String>,
        #[arg(long)]
        contract_address: Option<String>,
        #[arg(long)]
        from_block: Option<u64>,
        #[arg(long)]
        to_block: Option<u64>,
    },
}

#[derive(Debug, Deserialize)]
struct Config {
    get_events: GetEventsConfig,
}

#[derive(Debug, Deserialize)]
struct GetEventsConfig {
    rpc_url: String,
    contract_address: String,
    from_block: u64,
    to_block: u64,
}

fn load_config(path: &str) -> Result<Config> {
    let s = fs::read_to_string(path).with_context(|| format!("read config: {path}"))?;
    toml::from_str(&s).with_context(|| format!("parse config: {path}"))
}

fn resolve<T: Clone>(cli: Option<T>, cfg: Option<T>, name: &str) -> Result<T> {
    cli.or(cfg).ok_or_else(|| anyhow::anyhow!("missing: {name}"))
}

async fn get_events(
    rpc_url: &str,
    contract_address: &str,
    from_block: u64,
    to_block: u64,
) -> Result<()> {
    let client = reqwest::Client::new();
    let mut continuation: Option<String> = None;
    const CHUNK: u64 = 100;
    let mut total = 0usize;

    loop {
        let filter = serde_json::json!({
            "from_block": { "block_number": from_block },
            "to_block": { "block_number": to_block },
            "address": contract_address,
            "chunk_size": CHUNK,
            "continuation_token": continuation
        });
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "starknet_getEvents",
            "params": { "filter": filter },
            "id": 1
        });
        let body_bytes = serde_json::to_string(&body)?;
        eprintln!("--- Request ---\nPOST {}\n\n{}", rpc_url, serde_json::to_string_pretty(&body)?);
        eprintln!("--- curl ---\ncurl -X POST {} -H 'Content-Type: application/json' -d '{}'\n", rpc_url, body_bytes);

        let resp = client
            .post(rpc_url)
            .header("Content-Type", "application/json")
            .body(body_bytes)
            .send()
            .await?;
        let text = resp.text().await?;
        eprintln!("--- Response ---\n{}\n", text);
        let json: serde_json::Value = serde_json::from_str(&text).context("response is not JSON")?;

        if let Some(err) = json.get("error") {
            bail!("RPC error: {}", err);
        }
        let result = json.get("result").context("no result")?;
        let events = result.get("events").and_then(|v| v.as_array()).context("no events")?;

        for ev in events {
            total += 1;
            println!("--- event {} ---\n{}", total, ev);
        }
        continuation = result.get("continuation_token").and_then(|v| v.as_str()).map(String::from);
        if continuation.is_none() {
            break;
        }
    }
    println!("Total: {}", total);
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
            let cfg = config.as_deref().map(load_config).transpose()?;
            let cfg_get = cfg.as_ref().map(|c| &c.get_events);
            let rpc_url = resolve(rpc_url, cfg_get.map(|c| c.rpc_url.clone()), "rpc_url")?;
            let contract_address =
                resolve(contract_address, cfg_get.map(|c| c.contract_address.clone()), "contract_address")?;
            let from_block = resolve(from_block, cfg_get.map(|c| c.from_block), "from_block")?;
            let to_block = resolve(to_block, cfg_get.map(|c| c.to_block), "to_block")?;

            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(get_events(&rpc_url, &contract_address, from_block, to_block))?;
        }
    }
    Ok(())
}
