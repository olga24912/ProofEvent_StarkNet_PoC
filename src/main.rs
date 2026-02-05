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
    /// Fetch one event via starknet_getEvents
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
    /// Verify that an event belongs to a given block (block hash + block header)
    VerifyEvent {
        #[arg(long)]
        config: Option<String>,
        #[arg(long)]
        block_hash: Option<String>,
        #[arg(long)]
        event: Option<String>,
        #[arg(long)]
        block_header: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
struct Config {
    get_events: GetEventsConfig,
    #[serde(default)]
    verify_event: Option<VerifyEventConfig>,
}

#[derive(Debug, Deserialize)]
struct GetEventsConfig {
    rpc_url: String,
    contract_address: String,
    from_block: u64,
    to_block: u64,
}

#[derive(Debug, Deserialize)]
struct VerifyEventConfig {
    block_hash: String,
    event: String,
    block_header: String,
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
    let filter = serde_json::json!({
        "from_block": { "block_number": from_block },
        "to_block": { "block_number": to_block },
        "address": contract_address,
        "chunk_size": 1,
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

    if let Some(ev) = events.first() {
        let path = "event.json";
        fs::write(path, serde_json::to_string_pretty(ev)?).with_context(|| format!("write {path}"))?;
        eprintln!("Saved event to {}", path);

        let block_number = ev.get("block_number").and_then(|v| v.as_u64()).context("event has no block_number")?;
        let block_body = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "starknet_getBlockWithTxHashes",
            "params": { "block_id": {"block_number": block_number} },
            "id": 1
        });
        eprintln!("--- curl ---\ncurl -X POST {} -H 'Content-Type: application/json' -d '{}'\n", rpc_url, serde_json::to_string(&block_body.clone())?);
        let block_resp = client
            .post(rpc_url)
            .header("Content-Type", "application/json")
            .body(serde_json::to_string(&block_body)?)
            .send()
            .await?;
        let block_text = block_resp.text().await?;
        let block_json: serde_json::Value = serde_json::from_str(&block_text).context("block response is not JSON")?;
        if let Some(err) = block_json.get("error") {
            bail!("RPC getBlockWithTxHashes error: {}", err);
        }
        let block_result = block_json.get("result").context("block response has no result")?;
        let header_path = "block_header.json";
        fs::write(header_path, serde_json::to_string_pretty(block_result)?).with_context(|| format!("write {header_path}"))?;
        eprintln!("Saved block to {}", header_path);

        let receipts_body = serde_json::json!({
            "jsonrpc": "2.0",
            "method": "starknet_getBlockWithReceipts",
            "params": { "block_id": { "block_number": block_number } },
            "id": 1
        });
        let receipts_resp = client
            .post(rpc_url)
            .header("Content-Type", "application/json")
            .body(serde_json::to_string(&receipts_body)?)
            .send()
            .await?;
        let receipts_text = receipts_resp.text().await?;
        let receipts_json: serde_json::Value = serde_json::from_str(&receipts_text).context("block-with-receipts response is not JSON")?;
        if let Some(err) = receipts_json.get("error") {
            eprintln!("starknet_getBlockWithReceipts error (merkle proof will be unavailable): {}", err);
        } else if let Some(receipts_result) = receipts_json.get("result") {
            let receipts_path = "block_with_receipts.json";
            fs::write(receipts_path, serde_json::to_string_pretty(receipts_result)?).with_context(|| format!("write {receipts_path}"))?;
            eprintln!("Saved block with receipts to {}", receipts_path);
        }

        println!("{}", ev);
    } else {
        println!("No events");
    }
    Ok(())
}

fn verify_event(block_hash: &str, event_path: &str, block_header_path: &str) -> Result<()> {
    let event_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(event_path).with_context(|| format!("read event: {event_path}"))?)
            .with_context(|| format!("parse event JSON: {event_path}"))?;
    let header_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(block_header_path).with_context(|| format!("read block header: {block_header_path}"))?)
            .with_context(|| format!("parse block header JSON: {block_header_path}"))?;

    eprintln!("Block hash (arg):  {}", block_hash);
    eprintln!("Event (from file): {}", serde_json::to_string_pretty(&event_json)?);
    eprintln!("Block header keys: {:?}", header_json.as_object().map(|o| o.keys().collect::<Vec<_>>()));

    // TODO: verify event is in block (match block_hash, compute/check commitment)
    println!("verify-event: stub (not yet implemented)");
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
        Commands::VerifyEvent {
            config,
            block_hash,
            event,
            block_header,
        } => {
            let cfg = config.as_deref().map(load_config).transpose()?;
            let cfg_verify = cfg.as_ref().and_then(|c| c.verify_event.as_ref());
            let block_hash = resolve(block_hash, cfg_verify.map(|c| c.block_hash.clone()), "block_hash")?;
            let event = resolve(event, cfg_verify.map(|c| c.event.clone()), "event")?;
            let block_header = resolve(block_header, cfg_verify.map(|c| c.block_header.clone()), "block_header")?;
            verify_event(&block_hash, &event, &block_header)?;
        }
    }
    Ok(())
}
