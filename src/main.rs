use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::Deserialize;
use starknet_crypto::{poseidon_hash, poseidon_hash_many, Felt};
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
    /// Verify that an event belongs to a given block (Merkle root vs event_commitment)
    VerifyEvent {
        #[arg(long)]
        config: Option<String>,
        #[arg(long)]
        block_hash: Option<String>,
        #[arg(long)]
        event: Option<String>,
        #[arg(long)]
        block_header: Option<String>,
        #[arg(long)]
        block_with_receipts: Option<String>,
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
    #[serde(default)]
    block_with_receipts: Option<String>,
}

fn load_config(path: &str) -> Result<Config> {
    let s = fs::read_to_string(path).with_context(|| format!("read config: {path}"))?;
    toml::from_str(&s).with_context(|| format!("parse config: {path}"))
}

fn resolve<T: Clone>(cli: Option<T>, cfg: Option<T>, name: &str) -> Result<T> {
    cli.or(cfg).ok_or_else(|| anyhow::anyhow!("missing: {name}"))
}

fn felt_from_hex(s: &str) -> Result<Felt> {
    let s = s.trim_start_matches("0x");
    Felt::from_hex(s).map_err(|e| anyhow::anyhow!("invalid felt hex {}: {}", s, e))
}

/// Event hash per sequencer: Poseidon(from_address, tx_hash, num_keys, key0, key1, ..., num_data, data0, data1, ...).
/// Docs say h(emitter, tx_hash, h(keys), h(data)) but actual impl uses size-and-elements (see starknet_api event_commitment.rs).
fn event_hash(ev: &serde_json::Value, tx_hash: &str) -> Result<Felt> {
    let from_addr = ev.get("from_address").and_then(|v| v.as_str()).context("event missing from_address")?;
    let keys: Vec<Felt> = ev
        .get("keys")
        .and_then(|v| v.as_array())
        .context("event missing keys")?
        .iter()
        .map(|v| v.as_str().context("key not string").and_then(felt_from_hex))
        .collect::<Result<_>>()?;
    let data: Vec<Felt> = ev
        .get("data")
        .and_then(|v| v.as_array())
        .context("event missing data")?
        .iter()
        .map(|v| v.as_str().context("data elem not string").and_then(felt_from_hex))
        .collect::<Result<_>>()?;
    let from_f = felt_from_hex(from_addr)?;
    let tx_f = felt_from_hex(tx_hash)?;
    let mut elements: Vec<Felt> = vec![from_f, tx_f];
    elements.push(Felt::from(keys.len() as u64));
    elements.extend(keys.iter().copied());
    elements.push(Felt::from(data.len() as u64));
    elements.extend(data.iter().copied());
    Ok(poseidon_hash_many(&elements))
}

/// Events commitment = root of height-64 Merkle–Patricia tree (sequencer uses this, not plain binary).
/// Leaf at index i = event hash of the i'th event. Empty tree → ZERO.
/// Node hash: binary = H(left, right); edge (single child) = H(child, 0) + n_zeros.
enum SubTreeSplitting {
    PartitionPoint(usize),
    CommonZerosPrefix(u8),
}

fn events_merkle_root(event_hashes: &[Felt], n: usize) -> Felt {
    const TREE_HEIGHT: u8 = 64;
    if n == 0 {
        return Felt::ZERO;
    }
    let leaves: Vec<(u64, Felt)> = (0..n as u64).zip(event_hashes.iter().copied()).collect();

    fn bit_at(key: u64, height: u8) -> bool {
        ((key >> (63 - height)) & 1) == 1
    }

    fn get_hash(leaves: &[(u64, Felt)], height: u8) -> Felt {
        if height == TREE_HEIGHT {
            return leaves.first().expect("non-empty").1;
        }
        match get_splitting(leaves, height) {
            SubTreeSplitting::PartitionPoint(pp) => get_binary_hash(leaves, height, pp),
            SubTreeSplitting::CommonZerosPrefix(n_zeros) => get_edge_hash(leaves, height, n_zeros),
        }
    }

    fn get_splitting(leaves: &[(u64, Felt)], height: u8) -> SubTreeSplitting {
        let pp = leaves.partition_point(|e| !bit_at(e.0, height));
        if pp < leaves.len() {
            return SubTreeSplitting::PartitionPoint(pp);
        }
        let mut n_zeros = 1u8;
        let mut h = height + 1;
        while h < TREE_HEIGHT {
            if bit_at(leaves.last().expect("non-empty").0, h) {
                break;
            }
            n_zeros += 1;
            h += 1;
        }
        SubTreeSplitting::CommonZerosPrefix(n_zeros)
    }

    fn get_edge_hash(leaves: &[(u64, Felt)], height: u8, n_zeros: u8) -> Felt {
        let child = get_hash(leaves, height + n_zeros);
        let child_and_path = poseidon_hash(child, Felt::ZERO);
        child_and_path + Felt::from(n_zeros as u64)
    }

    fn get_binary_hash(leaves: &[(u64, Felt)], height: u8, partition_point: usize) -> Felt {
        let zero_hash = get_hash(&leaves[..partition_point], height + 1);
        let one_hash = get_hash(&leaves[partition_point..], height + 1);
        poseidon_hash(zero_hash, one_hash)
    }

    get_hash(&leaves, 0)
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

fn verify_event(
    _block_hash: &str,
    _event_path: &str,
    block_header_path: &str,
    block_with_receipts_path: &str,
) -> Result<()> {
    let header_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(block_header_path).with_context(|| format!("read block header: {block_header_path}"))?)
            .with_context(|| format!("parse block header JSON: {block_header_path}"))?;
    let receipts_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(block_with_receipts_path).with_context(|| format!("read block with receipts: {block_with_receipts_path}"))?)
            .with_context(|| format!("parse block_with_receipts JSON: {block_with_receipts_path}"))?;

    let expected_commitment = header_json
        .get("event_commitment")
        .or_else(|| header_json.get("events_commitment"))
        .and_then(|v| v.as_str())
        .context("block header has no event_commitment / events_commitment")?;

    let transactions = receipts_json
        .get("transactions")
        .and_then(|v| v.as_array())
        .context("block_with_receipts has no transactions")?;

    let mut events_in_order: Vec<serde_json::Value> = Vec::new();
    for tx in transactions {
        let receipt = tx.get("receipt").context("tx missing receipt")?;
        let tx_hash = receipt.get("transaction_hash").and_then(|v| v.as_str()).context("receipt missing transaction_hash")?;
        let events = receipt.get("events").and_then(|v| v.as_array()).context("receipt missing events")?;
        for ev in events {
            let mut e = ev.clone();
            e["_tx_hash"] = serde_json::Value::String(tx_hash.to_string());
            events_in_order.push(e);
        }
    }

    let n = events_in_order.len();
    let mut event_hashes: Vec<Felt> = Vec::with_capacity(n);
    for ev in &events_in_order {
        let tx_hash = ev.get("_tx_hash").and_then(|v| v.as_str()).context("event missing _tx_hash")?;
        event_hashes.push(event_hash(ev, tx_hash)?);
    }

    eprintln!("event_hashes: {:?}", event_hashes);

    let computed_root = events_merkle_root(&event_hashes, n);
    let computed_hex = format!("0x{:x}", computed_root);

    eprintln!("Events in block: {}", n);
    eprintln!("Expected event_commitment: {}", expected_commitment);
    eprintln!("Computed Merkle root:       {}", computed_hex);

    let expected = expected_commitment.trim_start_matches("0x").to_lowercase();
    let computed = computed_hex.trim_start_matches("0x").to_lowercase();
    if expected == computed {
        println!("OK: Merkle root matches event_commitment");
    } else {
        bail!(
            "Merkle root mismatch: computed {} != expected {}",
            computed_hex,
            expected_commitment
        );
    }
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
            block_with_receipts,
        } => {
            let cfg = config.as_deref().map(load_config).transpose()?;
            let cfg_verify = cfg.as_ref().and_then(|c| c.verify_event.as_ref());
            let block_hash = resolve(block_hash, cfg_verify.map(|c| c.block_hash.clone()), "block_hash")?;
            let event = resolve(event, cfg_verify.map(|c| c.event.clone()), "event")?;
            let block_header = resolve(block_header, cfg_verify.map(|c| c.block_header.clone()), "block_header")?;
            let block_with_receipts = block_with_receipts
                .or_else(|| cfg_verify.and_then(|c| c.block_with_receipts.clone()))
                .unwrap_or_else(|| "block_with_receipts.json".to_string());
            verify_event(&block_hash, &event, &block_header, &block_with_receipts)?;
        }
    }
    Ok(())
}
