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

/// ASCII string as single Felt (big-endian bytes as integer); for short strings only.
fn ascii_as_felt(s: &str) -> Result<Felt> {
    let hex_str: String = s.bytes().map(|b| format!("{:02x}", b)).collect();
    felt_from_hex(&hex_str)
}

/// concatenated_counts: [tx_count (64b) | event_count (64b) | state_diff_length (64b) | l1_da (1b) | 0..0].
fn concat_counts(tx_count: u64, event_count: u64, state_diff_length: u64, l1_da_mode: &str) -> Result<Felt> {
    let l1_da_byte: u8 = if l1_da_mode.eq_ignore_ascii_case("BLOB") {
        0b1000_0000
    } else {
        0
    };
    let mut bytes = [0u8; 32];
    bytes[0..8].copy_from_slice(&tx_count.to_be_bytes());
    bytes[8..16].copy_from_slice(&event_count.to_be_bytes());
    bytes[16..24].copy_from_slice(&state_diff_length.to_be_bytes());
    bytes[24] = l1_da_byte;
    let hex_str: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
    felt_from_hex(&hex_str).map_err(Into::into)
}

/// gas_prices_hash = Poseidon("STARKNET_GAS_PRICES0", l1_wei, l1_fri, l1_data_wei, l1_data_fri, l2_wei, l2_fri).
fn gas_prices_hash(
    l1_wei: &str,
    l1_fri: &str,
    l1_data_wei: &str,
    l1_data_fri: &str,
    l2_wei: &str,
    l2_fri: &str,
) -> Result<Felt> {
    let prefix = ascii_as_felt("STARKNET_GAS_PRICES0")?;
    let elems = [
        prefix,
        felt_from_hex(l1_wei)?,
        felt_from_hex(l1_fri)?,
        felt_from_hex(l1_data_wei)?,
        felt_from_hex(l1_data_fri)?,
        felt_from_hex(l2_wei)?,
        felt_from_hex(l2_fri)?,
    ];
    Ok(poseidon_hash_many(&elems))
}

/// Block hash = Poseidon(block_hash_constant, block_number, state_root, sequencer, timestamp,
/// concatenated_counts, state_diff_commitment, tx_commitment, event_commitment, receipt_commitment,
/// gas_prices_hash, starknet_version_felt, 0, parent_hash). Version 0.13.4+ uses STARKNET_BLOCK_HASH1.
fn compute_block_hash(header: &serde_json::Value) -> Result<Felt> {
    let block_hash_constant = ascii_as_felt("STARKNET_BLOCK_HASH1")?;
    let block_number = header
        .get("block_number")
        .and_then(|v| v.as_u64())
        .context("block_number")?;
    let state_root = header.get("new_root").or_else(|| header.get("global_state_root")).and_then(|v| v.as_str()).context("new_root")?;
    let sequencer = header.get("sequencer_address").and_then(|v| v.as_str()).context("sequencer_address")?;
    let timestamp = header
        .get("timestamp")
        .or_else(|| header.get("block_timestamp"))
        .and_then(|v| v.as_u64())
        .context("timestamp")?;
    let tx_count = header.get("transaction_count").and_then(|v| v.as_u64()).context("transaction_count")?;
    let event_count = header
        .get("event_count")
        .or_else(|| header.get("events_count"))
        .and_then(|v| v.as_u64())
        .context("event_count")?;
    let state_diff_length = header.get("state_diff_length").and_then(|v| v.as_u64()).context("state_diff_length")?;
    let l1_da_mode = header.get("l1_da_mode").and_then(|v| v.as_str()).unwrap_or("CALLDATA");
    let concat = concat_counts(tx_count, event_count, state_diff_length, l1_da_mode)?;
    let state_diff_commitment = header.get("state_diff_commitment").and_then(|v| v.as_str()).context("state_diff_commitment")?;
    let tx_commitment = header.get("transaction_commitment").and_then(|v| v.as_str()).context("transaction_commitment")?;
    let event_commitment = header.get("event_commitment").or_else(|| header.get("events_commitment")).and_then(|v| v.as_str()).context("event_commitment")?;
    let receipt_commitment = header.get("receipt_commitment").and_then(|v| v.as_str()).context("receipt_commitment")?;
    let l1_gas = header.get("l1_gas_price").and_then(|v| v.as_object()).context("l1_gas_price")?;
    let l1_data_gas = header.get("l1_data_gas_price").and_then(|v| v.as_object()).context("l1_data_gas_price")?;
    let l2_gas = header.get("l2_gas_price").and_then(|v| v.as_object()).context("l2_gas_price")?;
    let gas_hash = gas_prices_hash(
        l1_gas.get("price_in_wei").and_then(|v| v.as_str()).unwrap_or("0x0"),
        l1_gas.get("price_in_fri").and_then(|v| v.as_str()).unwrap_or("0x0"),
        l1_data_gas.get("price_in_wei").and_then(|v| v.as_str()).unwrap_or("0x0"),
        l1_data_gas.get("price_in_fri").and_then(|v| v.as_str()).unwrap_or("0x0"),
        l2_gas.get("price_in_wei").and_then(|v| v.as_str()).unwrap_or("0x0"),
        l2_gas.get("price_in_fri").and_then(|v| v.as_str()).unwrap_or("0x0"),
    )?;
    let version_str = header.get("starknet_version").or_else(|| header.get("protocol_version")).and_then(|v| v.as_str()).context("starknet_version")?;
    let version_felt = ascii_as_felt(version_str)?;
    let parent_hash = header.get("parent_hash").or_else(|| header.get("parent_block_hash")).and_then(|v| v.as_str()).context("parent_hash")?;

    let chain = [
        block_hash_constant,
        Felt::from(block_number),
        felt_from_hex(state_root)?,
        felt_from_hex(sequencer)?,
        Felt::from(timestamp),
        concat,
        felt_from_hex(state_diff_commitment)?,
        felt_from_hex(tx_commitment)?,
        felt_from_hex(event_commitment)?,
        felt_from_hex(receipt_commitment)?,
        gas_hash,
        version_felt,
        Felt::ZERO,
        felt_from_hex(parent_hash)?,
    ];
    Ok(poseidon_hash_many(&chain))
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
const EVENTS_TREE_HEIGHT: u8 = 64;

enum SubTreeSplitting {
    PartitionPoint(usize),
    CommonZerosPrefix(u8),
}

fn bit_at(key: u64, height: u8) -> bool {
    ((key >> (63 - height)) & 1) == 1
}

fn events_get_splitting(leaves: &[(u64, Felt)], height: u8) -> SubTreeSplitting {
    let pp = leaves.partition_point(|e| !bit_at(e.0, height));
    if pp < leaves.len() {
        return SubTreeSplitting::PartitionPoint(pp);
    }
    let mut n_zeros = 1u8;
    let mut h = height + 1;
    while h < EVENTS_TREE_HEIGHT {
        if bit_at(leaves.last().expect("non-empty").0, h) {
            break;
        }
        n_zeros += 1;
        h += 1;
    }
    SubTreeSplitting::CommonZerosPrefix(n_zeros)
}

fn events_get_edge_hash(leaves: &[(u64, Felt)], height: u8, n_zeros: u8) -> Felt {
    let child = events_get_hash(leaves, height + n_zeros);
    let child_and_path = poseidon_hash(child, Felt::ZERO);
    child_and_path + Felt::from(n_zeros as u64)
}

fn events_get_binary_hash(leaves: &[(u64, Felt)], height: u8, partition_point: usize) -> Felt {
    let zero_hash = events_get_hash(&leaves[..partition_point], height + 1);
    let one_hash = events_get_hash(&leaves[partition_point..], height + 1);
    poseidon_hash(zero_hash, one_hash)
}

fn events_get_hash(leaves: &[(u64, Felt)], height: u8) -> Felt {
    if height == EVENTS_TREE_HEIGHT {
        return leaves.first().expect("non-empty").1;
    }
    match events_get_splitting(leaves, height) {
        SubTreeSplitting::PartitionPoint(pp) => events_get_binary_hash(leaves, height, pp),
        SubTreeSplitting::CommonZerosPrefix(n_zeros) => events_get_edge_hash(leaves, height, n_zeros),
    }
}

fn events_merkle_root(event_hashes: &[Felt], n: usize) -> Felt {
    if n == 0 {
        return Felt::ZERO;
    }
    let leaves: Vec<(u64, Felt)> = (0..n as u64).zip(event_hashes.iter().copied()).collect();
    events_get_hash(&leaves, 0)
}

#[derive(Debug)]
enum EventsMerkleProofNode {
    /// A binary node where the path goes either to the left (is_left = true) or right (is_left = false) child.
    Binary {
        height: u8,
        sibling: Felt,
        is_left: bool,
    },
    /// A compressed edge consisting of `n_zeros` zero bits in the key.
    Edge {
        height: u8,
        n_zeros: u8,
    },
}

#[derive(Debug, serde::Serialize)]
#[serde(tag = "type")]
enum SerializableProofStep {
    Binary {
        sibling: String,
        is_left: bool,
    },
    Edge {
        n_zeros: u8,
    },
}

fn events_get_hash_and_proof(
    leaves: &[(u64, Felt)],
    height: u8,
    index: u64,
    proof: &mut Vec<EventsMerkleProofNode>,
) -> Felt {
    if height == EVENTS_TREE_HEIGHT {
        let leaf = leaves
            .iter()
            .find(|(k, _)| *k == index)
            .expect("leaf not found for index");
        return leaf.1;
    }

    match events_get_splitting(leaves, height) {
        SubTreeSplitting::PartitionPoint(pp) => {
            let (zero_leaves, one_leaves) = leaves.split_at(pp);
            let bit = bit_at(index, height);
            if !bit {
                let child_hash = events_get_hash_and_proof(zero_leaves, height + 1, index, proof);
                let sibling_hash = events_get_hash(one_leaves, height + 1);
                proof.push(EventsMerkleProofNode::Binary {
                    height,
                    sibling: sibling_hash,
                    is_left: true,
                });
                poseidon_hash(child_hash, sibling_hash)
            } else {
                let sibling_hash = events_get_hash(zero_leaves, height + 1);
                let child_hash = events_get_hash_and_proof(one_leaves, height + 1, index, proof);
                proof.push(EventsMerkleProofNode::Binary {
                    height,
                    sibling: sibling_hash,
                    is_left: false,
                });
                poseidon_hash(sibling_hash, child_hash)
            }
        }
        SubTreeSplitting::CommonZerosPrefix(n_zeros) => {
            let child_hash = events_get_hash_and_proof(leaves, height + n_zeros, index, proof);
            proof.push(EventsMerkleProofNode::Edge { height, n_zeros });
            let child_and_path = poseidon_hash(child_hash, Felt::ZERO);
            child_and_path + Felt::from(n_zeros as u64)
        }
    }
}

fn events_merkle_proof(
    event_hashes: &[Felt],
    n: usize,
    index: usize,
) -> Result<(Felt, Vec<EventsMerkleProofNode>)> {
    if n == 0 {
        bail!("cannot build proof for empty events tree");
    }
    if index >= n {
        bail!("event index {} out of bounds for {} events", index, n);
    }
    let leaves: Vec<(u64, Felt)> = (0..n as u64).zip(event_hashes.iter().copied()).collect();
    let mut proof = Vec::new();
    let root = events_get_hash_and_proof(&leaves, 0, index as u64, &mut proof);
    Ok((root, proof))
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
    expected_block_hash: &str,
    event_path: &str,
    block_header_path: &str,
    block_with_receipts_path: &str,
) -> Result<()> {
    let event_json: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(event_path).with_context(|| format!("read event: {event_path}"))?,
    )
    .with_context(|| format!("parse event JSON: {event_path}"))?;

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

    // Determine the global event index within the block for the given event.
    let tx_hash = event_json
        .get("transaction_hash")
        .and_then(|v| v.as_str())
        .context("event JSON missing transaction_hash")?;
    let local_event_index = event_json
        .get("event_index")
        .and_then(|v| v.as_u64())
        .context("event JSON missing event_index")? as usize;

    let mut global_event_index: Option<usize> = None;
    let mut prefix_events = 0usize;
    for tx in transactions {
        let receipt = tx.get("receipt").context("tx missing receipt")?;
        let r_tx_hash = receipt
            .get("transaction_hash")
            .and_then(|v| v.as_str())
            .context("receipt missing transaction_hash")?;
        let events = receipt
            .get("events")
            .and_then(|v| v.as_array())
            .context("receipt missing events")?;

        if r_tx_hash == tx_hash {
            if local_event_index >= events.len() {
                bail!(
                    "event_index {} out of bounds for tx with {} events",
                    local_event_index,
                    events.len()
                );
            }
            global_event_index = Some(prefix_events + local_event_index);
            break;
        } else {
            prefix_events += events.len();
        }
    }

    let global_event_index =
        global_event_index.context("event transaction_hash not found in block_with_receipts")?;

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

    // Build Merkle proof for the target event and compute the commitment root via the same traversal.
    let (computed_root, proof_nodes) = events_merkle_proof(&event_hashes, n, global_event_index)?;
    let computed_hex = format!("0x{:x}", computed_root);

    eprintln!("Events in block: {}", n);
    eprintln!("Expected event_commitment: {}", expected_commitment);
    eprintln!("Computed Merkle root:       {}", computed_hex);

    // Save Merkle proof in JSON format compatible with the NEAR contract.
    let serializable_proof: Vec<SerializableProofStep> = proof_nodes
        .iter()
        .map(|node| match node {
            EventsMerkleProofNode::Binary {
                sibling,
                is_left,
                ..
            } => SerializableProofStep::Binary {
                sibling: format!("0x{:x}", sibling),
                is_left: *is_left,
            },
            EventsMerkleProofNode::Edge { n_zeros, .. } => SerializableProofStep::Edge { n_zeros: *n_zeros },
        })
        .collect();
    let proof_path = "merkle_proof.json";
    fs::write(
        proof_path,
        serde_json::to_string_pretty(&serializable_proof)?,
    )
    .with_context(|| format!("write {proof_path}"))?;
    eprintln!("Saved Merkle proof to {}", proof_path);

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

    let computed_block_hash = compute_block_hash(&header_json)?;
    let block_hash_hex = format!("0x{:x}", computed_block_hash);
    let expected_bh = expected_block_hash.trim_start_matches("0x").to_lowercase();
    let computed_bh = block_hash_hex.trim_start_matches("0x").to_lowercase();
    eprintln!("Expected block_hash: {}", expected_block_hash);
    eprintln!("Computed block_hash: {}", block_hash_hex);
    if expected_bh == computed_bh {
        println!("OK: Block hash matches");
    } else {
        bail!(
            "Block hash mismatch: computed {} != expected {}",
            block_hash_hex,
            expected_block_hash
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
