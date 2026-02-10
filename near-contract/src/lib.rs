use near_sdk::borsh::{self, BorshDeserialize, BorshSerialize};
use near_sdk::serde::{Deserialize, Serialize};
use near_sdk::{near_bindgen, PanicOnDefault};
use starknet_crypto::{poseidon_hash, poseidon_hash_many, Felt};

/// ---------- Helper functions for Felt and StarkNet ----------

fn felt_from_hex(s: &str) -> Felt {
    let s = s.trim_start_matches("0x");
    Felt::from_hex(s).expect("invalid felt hex")
}

/// ASCII string as a Felt (big-endian bytes as integer).
fn ascii_as_felt(s: &str) -> Felt {
    let hex_str: String = s.bytes().map(|b| format!("{:02x}", b)).collect();
    felt_from_hex(&hex_str)
}

/// concatenated_counts: [tx_count (64b) | event_count (64b) | state_diff_length (64b) | l1_da (1b) | 0..0].
fn concat_counts(tx_count: u64, event_count: u64, state_diff_length: u64, l1_da_mode: &str) -> Felt {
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
    felt_from_hex(&hex_str)
}

/// gas_prices_hash = Poseidon("STARKNET_GAS_PRICES0", l1_wei, l1_fri, l1_data_wei, l1_data_fri, l2_wei, l2_fri).
fn gas_prices_hash(
    l1_wei: &str,
    l1_fri: &str,
    l1_data_wei: &str,
    l1_data_fri: &str,
    l2_wei: &str,
    l2_fri: &str,
) -> Felt {
    let prefix = ascii_as_felt("STARKNET_GAS_PRICES0");
    let elems = [
        prefix,
        felt_from_hex(l1_wei),
        felt_from_hex(l1_fri),
        felt_from_hex(l1_data_wei),
        felt_from_hex(l1_data_fri),
        felt_from_hex(l2_wei),
        felt_from_hex(l2_fri),
    ];
    poseidon_hash_many(&elems)
}

/// Block hash = Poseidon(block_hash_constant, block_number, state_root, sequencer, timestamp,
/// concatenated_counts, state_diff_commitment, tx_commitment, event_commitment, receipt_commitment,
/// gas_prices_hash, starknet_version_felt, 0, parent_hash).
fn compute_block_hash(header: &serde_json::Value) -> Felt {
    let block_hash_constant = ascii_as_felt("STARKNET_BLOCK_HASH1");
    let block_number = header["block_number"]
        .as_u64()
        .expect("block_number missing");
    let state_root = header
        .get("new_root")
        .or_else(|| header.get("global_state_root"))
        .and_then(|v| v.as_str())
        .expect("new_root/global_state_root missing");
    let sequencer = header["sequencer_address"]
        .as_str()
        .expect("sequencer_address missing");
    let timestamp = header
        .get("timestamp")
        .or_else(|| header.get("block_timestamp"))
        .and_then(|v| v.as_u64())
        .expect("timestamp missing");
    let tx_count = header["transaction_count"]
        .as_u64()
        .expect("transaction_count missing");
    let event_count = header
        .get("event_count")
        .or_else(|| header.get("events_count"))
        .and_then(|v| v.as_u64())
        .expect("event_count/events_count missing");
    let state_diff_length = header["state_diff_length"]
        .as_u64()
        .expect("state_diff_length missing");
    let l1_da_mode = header
        .get("l1_da_mode")
        .and_then(|v| v.as_str())
        .unwrap_or("CALLDATA");
    let concat = concat_counts(tx_count, event_count, state_diff_length, l1_da_mode);
    let state_diff_commitment = header["state_diff_commitment"]
        .as_str()
        .expect("state_diff_commitment missing");
    let tx_commitment = header["transaction_commitment"]
        .as_str()
        .expect("transaction_commitment missing");
    let event_commitment = header
        .get("event_commitment")
        .or_else(|| header.get("events_commitment"))
        .and_then(|v| v.as_str())
        .expect("event_commitment/events_commitment missing");
    let receipt_commitment = header["receipt_commitment"]
        .as_str()
        .expect("receipt_commitment missing");

    let l1_gas = header["l1_gas_price"]
        .as_object()
        .expect("l1_gas_price missing");
    let l1_data_gas = header["l1_data_gas_price"]
        .as_object()
        .expect("l1_data_gas_price missing");
    let l2_gas = header["l2_gas_price"]
        .as_object()
        .expect("l2_gas_price missing");

    let gas_hash = gas_prices_hash(
        l1_gas
            .get("price_in_wei")
            .and_then(|v| v.as_str())
            .unwrap_or("0x0"),
        l1_gas
            .get("price_in_fri")
            .and_then(|v| v.as_str())
            .unwrap_or("0x0"),
        l1_data_gas
            .get("price_in_wei")
            .and_then(|v| v.as_str())
            .unwrap_or("0x0"),
        l1_data_gas
            .get("price_in_fri")
            .and_then(|v| v.as_str())
            .unwrap_or("0x0"),
        l2_gas
            .get("price_in_wei")
            .and_then(|v| v.as_str())
            .unwrap_or("0x0"),
        l2_gas
            .get("price_in_fri")
            .and_then(|v| v.as_str())
            .unwrap_or("0x0"),
    );

    let version_str = header
        .get("starknet_version")
        .or_else(|| header.get("protocol_version"))
        .and_then(|v| v.as_str())
        .expect("starknet_version/protocol_version missing");
    let version_felt = ascii_as_felt(version_str);
    let parent_hash = header
        .get("parent_hash")
        .or_else(|| header.get("parent_block_hash"))
        .and_then(|v| v.as_str())
        .expect("parent_hash/parent_block_hash missing");

    let chain = [
        block_hash_constant,
        Felt::from(block_number),
        felt_from_hex(state_root),
        felt_from_hex(sequencer),
        Felt::from(timestamp),
        concat,
        felt_from_hex(state_diff_commitment),
        felt_from_hex(tx_commitment),
        felt_from_hex(event_commitment),
        felt_from_hex(receipt_commitment),
        gas_hash,
        version_felt,
        Felt::ZERO,
        felt_from_hex(parent_hash),
    ];
    poseidon_hash_many(&chain)
}

/// Event hash per sequencer: Poseidon(from_address, tx_hash, num_keys, key0.., num_data, data0..).
fn event_hash(ev: &serde_json::Value, tx_hash: &str) -> Felt {
    let from_addr = ev["from_address"]
        .as_str()
        .expect("event missing from_address");
    let keys_arr = ev["keys"].as_array().expect("event missing keys");
    let data_arr = ev["data"].as_array().expect("event missing data");

    let keys: Vec<Felt> = keys_arr
        .iter()
        .map(|v| felt_from_hex(v.as_str().expect("key not string")))
        .collect();
    let data: Vec<Felt> = data_arr
        .iter()
        .map(|v| felt_from_hex(v.as_str().expect("data elem not string")))
        .collect();

    let from_f = felt_from_hex(from_addr);
    let tx_f = felt_from_hex(tx_hash);

    let mut elements: Vec<Felt> = vec![from_f, tx_f];
    elements.push(Felt::from(keys.len() as u64));
    elements.extend(keys.iter().copied());
    elements.push(Felt::from(data.len() as u64));
    elements.extend(data.iter().copied());
    poseidon_hash_many(&elements)
}

/// Normalize hex: strip 0x prefix and lowercase.
fn normalize_hex(s: &str) -> String {
    s.trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_lowercase()
}

/// ---------- Proof types for JSON argument ----------

#[derive(Serialize, Deserialize, Clone)]
#[serde(crate = "near_sdk::serde", tag = "type")]
pub enum ProofStep {
    /// Binary step: current node is on the left (is_left = true) or on the right (false),
    /// sibling is the neighbor hash.
    Binary {
        sibling: String, // hex Felt
        is_left: bool,
    },
    /// Edge node (compressed path of n_zeros zero bits).
    Edge {
        n_zeros: u8,
    },
}

/// Apply Merkle proof to a leaf and obtain the root.
fn apply_merkle_proof(mut current: Felt, proof: &[ProofStep]) -> Felt {
    for step in proof {
        match step {
            ProofStep::Binary { sibling, is_left } => {
                let sib_felt = felt_from_hex(sibling);
                current = if *is_left {
                    // текущий узел слева
                    poseidon_hash(current, sib_felt)
                } else {
                    // текущий узел справа
                    poseidon_hash(sib_felt, current)
                };
            }
            ProofStep::Edge { n_zeros } => {
                let child_and_path = poseidon_hash(current, Felt::ZERO);
                current = child_and_path + Felt::from(*n_zeros as u64);
            }
        }
    }
    current
}

/// ---------- NEAR contract ----------

#[near_bindgen]
#[derive(BorshDeserialize, BorshSerialize, PanicOnDefault)]
pub struct StarknetEventVerifier {}

#[near_bindgen]
impl StarknetEventVerifier {
    #[init]
    pub fn new() -> Self {
        Self {}
    }

    /// Verify one StarkNet event:
    /// - `block_header` — JSON with the same fields as starknet_getBlockWithTxHashes.
    /// - `block_hash` — expected block hash.
    /// - `event` — event JSON (like your event.json, with field transaction_hash).
    /// - `proof` — Merkle proof for this event.
    ///
    /// Returns true if both block_hash and Merkle proof are valid.
    pub fn verify_starknet_event(
        &self,
        block_header: String,
        block_hash: String,
        event: String,
        proof: Vec<ProofStep>,
    ) -> bool {
        // Parse JSON inputs
        let header_json: serde_json::Value =
            serde_json::from_str(&block_header).expect("invalid block_header JSON");
        let event_json: serde_json::Value =
            serde_json::from_str(&event).expect("invalid event JSON");

        let tx_hash = event_json["transaction_hash"]
            .as_str()
            .expect("event.transaction_hash missing");

        // 1) Verify block_hash
        let computed_block_hash = compute_block_hash(&header_json);
        let computed_bh_hex = format!("0x{:x}", computed_block_hash);
        if normalize_hex(&computed_bh_hex) != normalize_hex(&block_hash) {
            return false;
        }

        // 2) Extract event_commitment from the header
        let expected_commitment = header_json
            .get("event_commitment")
            .or_else(|| header_json.get("events_commitment"))
            .and_then(|v| v.as_str())
            .expect("block header has no event_commitment / events_commitment");

        // 3) Compute leaf = event_hash(event, tx_hash)
        let leaf = event_hash(&event_json, tx_hash);

        // 4) Apply Merkle proof and obtain the root.
        let root = apply_merkle_proof(leaf, &proof);
        let root_hex = format!("0x{:x}", root);

        // 5) Compare with event_commitment
        if normalize_hex(&root_hex) != normalize_hex(expected_commitment) {
            return false;
        }

        true
    }
}

