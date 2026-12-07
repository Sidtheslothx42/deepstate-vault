# DeepState Auto-Buy Vault

Stake native LUNA (`uluna`) with the DeepState house validator on Terra `phoenix-1`. Staking rewards are claimed, a team fee is skimmed in LUNA, and the rest is bought into the DeepState CW20 on Astroport and paid to depositors pro-rata. Principal is not compounded and is not sold.

```text
contracts/deepstate-vault/   CosmWasm crate, tests, and instantiate examples
```

Build and test from that directory with `cargo test`. Release wasm is `cargo build --release --target wasm32-unknown-unknown`. Do not commit `target/` or the `.wasm`. Run the binary through the CosmWasm optimizer before storing it on phoenix-1. Instantiate attaches no coins. The message and the fields that lock forever are below.

## Before you instantiate

Two admins exist, and they are not the same key.

| Admin | Where it is set | What it can do |
|---|---|---|
| In-contract `admin` | Field in the instantiate message | Fee, treasury, pool, route, spread, harvest threshold, pause flags, keeper, `acknowledge_shortfall`, and `update_admin`. Cannot change the validator, the DeepState token, or the unbonding period. |
| Chain admin | `--admin` on the instantiate transaction | Migrate only. `migrate` accepts a newer `cw2` build of `crates.io:deepstate-vault` and nothing else. Leave this unset and the code is immutable. |

These three message fields are permanent. A mistake means a new code id and a new contract.

| Field | Set it to | If it is wrong |
|---|---|---|
| `validator` | `terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr` | Deposits delegate here forever. A jailed or missing validator fails deposits. The contract cannot be pointed at another one. |
| `deepstate_token` | The DeepState CW20 | Claims transfer that token. The wrong address pays the wrong token forever. |
| `unbonding_period` | `1814400` (21 days, phoenix-1) | Longer than the chain, and depositors wait past the real release. Shorter, and they are told LUNA is ready before the chain has released it. Coins are not sold either way. A withdrawal only queues. Liability starts when `process_queue` undelegates the batch. |

Instantiate sends no messages and takes no coins. Do not attach `uluna`.

### What the transaction checks

Direct pool: omit `astroport_router` and `swap_operations`. Instantiate queries `pair {}` on `astroport_pool` and requires exactly two assets, `uluna` and `deepstate_token`. Any other pair reverts. The pool can be changed later. The token cannot, so read `pair {}` yourself and confirm the token side before you sign.

Router: set `astroport_router` and `swap_operations` together. One without the other reverts with an invalid route config. The first hop must offer `uluna`. The last hop must ask for the same `deepstate_token`. Only the shape is checked. A route with no liquidity still instantiates, and harvest fails later. `astroport_pool` is still required and must be a valid address. Put the real pair there even in router mode.

`team_fee_bps` above `5000` reverts. `max_spread` above `"0.15"` reverts. `admin`, `treasury`, `keeper`, `deepstate_token`, `astroport_pool`, and `astroport_router` must be valid addresses. `unbonding_period` must be from 1 second through 31 days. Omitting it defaults to `1814400`, which is correct for phoenix-1. Set it anyway. `keeper` is required. Only that address can call `harvest`.

The validator check is the prefix `terravaloper1`, a length of 40 to 90, and lowercase alphanumeric characters. It does not check the bech32 checksum, and it does not check that the validator exists or is bonded. Confirm that on chain before you send.

`treasury` should be a wallet or multisig you control, not this contract. Fees arrive there as `uluna`.

### The numbers

`team_fee_bps` is out of `10_000`, taken from gross staking rewards and paid in `uluna`. `1000` is 10%. The division floors, so dust stays with depositors: a 1 uluna reward at 10% pays a 0 fee. `0` is allowed. `5000` (50%) is the cap.

`min_harvest` is in `uluna` (6 decimals). `"1000000"` is 1 LUNA. Below that, harvest still claims, and the LUNA sits in the contract. It is not delegated and it is not swapped until a later harvest clears the threshold. `"0"` tries to swap every dust claim and will revert on a thin pool.

`keeper` calls `harvest` with `min_deepstate`, an absolute DeepState floor from off-chain, not the spot price. `0` reverts. The direct pair is sent with `belief_price = uluna_in / min_deepstate` and `max_spread = 0`. The router uses that same floor as `minimum_receive`. The stored `max_spread` is not the sandwich defence. Anyone can call `process_queue`, at most once every 3 days, and it will not undelegate while 7 unbondings are already open. That is the phoenix-1 `max_entries` limit. Withdrawals queue until that batch.

### Message

```json
{
  "admin": "terra1...",
  "treasury": "terra1...",
  "validator": "terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr",
  "deepstate_token": "terra1...",
  "astroport_pool": "terra1...",
  "team_fee_bps": 1000,
  "max_spread": "0.01",
  "min_harvest": "1000000",
  "unbonding_period": 1814400,
  "keeper": "terra1..."
}
```

Nothing is staked until the first `deposit` with `uluna` attached. That deposit mints 1 share per uluna. There is no dead-share mint. A later deposit prices shares off the live delegation minus luna already queued, so a slash is shared and a queued exit is not sold to the next depositor. If that backing is fully slashed while shares still exist, new deposits revert. DeepState is earned only while that depositor's LUNA is still delegated: not before the deposit lands, and not after its batch undelegates.

Worked fee, using the same integers as the contract: 100 LUNA of rewards at 10% sends 10 LUNA to the treasury and buys DeepState with 90 LUNA. The batch queue, the reward snapshot, the keeper floor, and four limits that are still trusted behaviour are in the [contract README](contracts/deepstate-vault/README.md).
