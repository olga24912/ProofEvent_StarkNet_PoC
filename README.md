## StarkNet Event Proofs PoC

This repository demonstrates how to:
- deploy a minimal StarkNet contract that emits a simple event;
- fetch this event from a StarkNet JSON-RPC endpoint using a Rust script;
- verify that the event really belongs to a given block via another Rust script.

### Step 1. Build and check the contract locally

The contract lives in `contracts/` and is written in Cairo 2.

1. **Install Cairo / Scarb toolchain** (if you don't have it yet):
   - follow the official guide: `https://docs.swmansion.com/scarb/download`
2. **Build the contract:**
   ```bash
   cd contracts
   scarb build
   ```
   You should see build artifacts appear under `target/dev/`.

Once this step works (the contract builds without errors), you can move on to **Step 2 – deploy and call `emit_value` on a StarkNet testnet**.

### Step 2. Deploy to StarkNet testnet and emit an event

This guide assumes you use **Starknet Foundry**'s `sncast`, which is installed automatically by `starkup`.

1. **Create a local account using `sncast`** (if you don't have one yet):
   ```bash
   sncast account create \
     --name my_account \
     --network sepolia 
   ```
   This will:
   - Generate a new account keypair and save it to `~/.starknet_accounts/starknet_open_zeppelin_accounts.json`
   - Add a profile named `my_account` to your local `snfoundry.toml` (if it exists) or create one
   - Output the account address (save it as `<ACCOUNT_ADDRESS>`)

2. **Fund your account on Sepolia testnet**:
   - Use a StarkNet Sepolia faucet to send testnet ETH to `<ACCOUNT_ADDRESS>`:
     - https://faucet.starknet.io/
   - Wait for the transaction to be confirmed (check on https://sepolia.starkscan.co/)

3. **Deploy the account to StarkNet Sepolia**:
   ```bash
   sncast account deploy \
     --name my_account \
     --network sepolia
   ```
   This will deploy your account contract to the network. Note the transaction hash.

4. **Build and deploy the contract using `sncast`** (from the `contracts/` directory).

   - Ensure the contract is built. From the repo root:
     ```bash
     cd contracts
     scarb build
     ```
   - Deploy (sncast will declare first if needed). Use `--package event_emitter` so sncast finds the contract:
     ```bash
     sncast \
       --account my_account \
       deploy \
       --package event_emitter \
       --network sepolia \
       --contract-name event_emitter
     ```

   In the output, note down at least:
   - **Contract Address** – `<CONTRACT_ADDRESS>`
   - **Deploy Transaction Hash** – `<DEPLOY_TX_HASH>`

5. **Call `emit_value` so that the contract emits an event**:
   ```bash
   sncast \
     --account my_account \
     invoke \
     --network sepolia \
     --contract-address <CONTRACT_ADDRESS> \
     --function emit_value \
     --calldata 42
   ```

   This sends a transaction that calls `emit_value(42)` and emits the `ValueEmitted` event with:
   - `from` = caller's address (your account),
   - `value` = `42`.

   From the output, note down:
   - **Invoke Transaction Hash** – `<INVOKE_TX_HASH>`
   - optionally the **block hash/number** where this transaction was included.

These values (`<CONTRACT_ADDRESS>`, `<INVOKE_TX_HASH>`, block hash/number) will be used later by the Rust scripts:
- one script will query the StarkNet RPC for events;
- another script will verify that the event really belongs to the given block.

### Step 3. Run the Rust script (config-based)

1. Update `config.toml` with your real values:
   ```toml
   [get_events]
   rpc_url = "https://your-rpc-url"
   contract_address = "0x..."
   from_block = 0
   to_block = 0

   [verify_event]
   block_hash = "0x..."
   event = "event.json"
   block_header = "block_header.json"
   ```

   To use the faster `starknet_getEvents` API (one call per page), use an RPC that supports it, e.g. [Alchemy](https://www.alchemy.com/docs/chains/starknet/starknet-api-endpoints/starknet-get-events) (`https://starknet-mainnet.g.alchemy.com/v2/YOUR_KEY` or Sepolia). If the RPC does not support `starknet_getEvents`, the script falls back to fetching blocks and transaction receipts.

2. Run:
   ```bash
   cargo run -- get-events --config config.toml
   ```
   Save the printed event to a file, e.g. `event.json`.

### Step 4. Verify event belongs to block (stub)

To check that an event really belongs to a given block, set `[verify_event]` in `config.toml` (see above) and run:

   ```bash
   cargo run -- verify-event --config config.toml
   ```

   You can override any value from the CLI: `--block-hash`, `--event`, `--block-header`. The verification logic (commitment check) is not yet implemented; the command currently only loads and prints the inputs.