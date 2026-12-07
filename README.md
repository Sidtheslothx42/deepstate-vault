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
| In-contract `admin` | Field in the instantiate message | Fee, treasury, pool, route, spread, harvest threshold, pause flags, keeper, and `update_admin`. Cannot change the validator, the DeepState token, or the unbonding period, and cannot set what a withdrawal pays. |
| Chain admin | `--admin` on the instantiate transaction | Migrate only. `migrate` accepts a newer `cw2` build of `crates.io:deepstate-vault` and nothing else. Leave this unset and the code is immutable. |

These three message fields are permanent. A mistake means a new code id and a new contract.

| Field | Set it to | If it is wrong |
|---|---|---|
| `validator` | `terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr` | Deposits delegate here forever. Instantiate does not ask the chain if this validator exists. A later `deposit` does: if `query_validator` returns nothing, the deposit reverts. Pause is still there if you want deposits off before that. The contract cannot be pointed at another validator. |
| `deepstate_token` | The DeepState CW20 | Claims transfer that token. The wrong address pays the wrong token forever. |
| `unbonding_period` | `1814400` (21 days, phoenix-1) | Longer than the chain, and depositors wait past the real release. Shorter, and they are told LUNA is ready before the chain has released it. Coins are not sold either way. `withdraw` does not walk epochs. It only queues. A second withdraw reserves `free * shares / shares_held`, where `free` is yielding not already reserved. Liability starts when `process_queue` undelegates the batch. |

Instantiate sends no messages and takes no coins. Do not attach `uluna`.

### What the transaction checks

Direct pool: omit `astroport_router` and `swap_operations`. Instantiate queries `pair {}` on `astroport_pool` and requires exactly two assets, `uluna` and `deepstate_token`. Any other pair reverts. The pool can be changed later. The token cannot, so read `pair {}` yourself and confirm the token side before you sign.

Router: set `astroport_router` and `swap_operations` together. One without the other reverts with an invalid route config. The first hop must offer `uluna`. The last hop must ask for the same `deepstate_token`. Only the shape is checked. A route with no liquidity still instantiates, and harvest fails later. `astroport_pool` is still required and must be a valid address. Put the real pair there even in router mode.

`team_fee_bps` above `5000` reverts. `max_spread` above `"0.15"` reverts. `admin`, `treasury`, `keeper`, `deepstate_token`, `astroport_pool`, and `astroport_router` must be valid addresses. `unbonding_period` must be from 1 second through 31 days. Omitting it defaults to `1814400`, which is correct for phoenix-1. Set it anyway. `keeper` is required. It is the only address that may harvest a router route. A direct pool does not check it.

The validator string check is the prefix `terravaloper1`, a length of 40 to 90, and lowercase alphanumeric characters. It does not check the bech32 checksum. `deposit` is what checks the active set. Confirm the validator is bonded before you send the instantiate transaction anyway. A wrong address still means a new contract.

`treasury` should be a wallet or multisig you control, not this contract. Fees arrive there as `uluna`.

### The numbers

`team_fee_bps` is out of `10_000`, taken from gross staking rewards and paid in `uluna`. `1000` is 10%. The division floors, so dust stays with depositors: a 1 uluna reward at 10% pays a 0 fee. `0` is allowed. `5000` (50%) is the cap.

`min_harvest` is in `uluna` (6 decimals). `"1000000"` is 1 LUNA. Below that, harvest still claims, and the LUNA sits in the contract. It is not delegated and it is not swapped until a later harvest clears the threshold. `"0"` tries to swap every dust claim and will revert on a thin pool.

A direct-pool `harvest` is permissionless. It ignores `min_deepstate`. The floor is the Astroport cumulative price of `uluna` into DeepState, and the observation has to be at least 30 minutes old. The swap may fill at most 1% under that average (`belief_price = uluna_in / floor`, `max_spread = 0`). The first harvest waits out that window from instantiate. A one-block pump does not move the average. A router route has no single average, so that path stays keeper-only and `min_deepstate` is required. `0` reverts. Set it too low and a bot can still move the hop. Set it too high and the buy reverts. The uluna stays in the contract either way.

Rewards can be bought while a batch is unbonding. Coins already back in the bank, and coins that might be an early return, are reserved. They are not swapped. Anyone can call `process_queue`. If a queued address is behind on reward epochs, that call folds at most 32 and does not undelegate or start the 3-day clock. The call that finishes the fold also does not undelegate. A later call undelegates, once every queued address is caught up, at most once every 3 days, and it will not undelegate while 7 unbondings are already open.

`claim` and `sync` fold at most 32 epochs. `sync` pays nothing and does not change yielding. A deposit more than 32 epochs behind reverts with `sync required` and does not delegate. `epochs_behind` on `user` is the stored backlog; pending in that query includes at most 32 of those epochs, and those numbers are short only when the value is above 32.

A slash of LUNA that is still delegated, including LUNA that is only queued, is split by the same percent. A slash after the undelegate is split across that batch as `amount × coins that came back ÷ the batch`. The first caller does not take a full payout. If nothing comes back, anyone can call `settle_shortfall` after one extra unbonding period. It writes the batch down to the coins on hand. It does not take an amount.

`admin` should still be a multisig. It sets the fee, the treasury, the pool, and the pause flags. It cannot cut a withdrawal. Run one deposit, one harvest, and one exit on a testnet before phoenix-1. The unit tests slash in the mock. They do not auto-claim the way phoenix-1 does, and they do not enforce the chain's 7-entry cap.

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

Nothing is staked until the first `deposit` with `uluna` attached. That deposit mints 1 share per uluna. There is no dead-share mint. A later deposit prices shares off the active book, which is the live delegation minus what is queued, after a slash has been split. A new deposit does not take principal or yield already earned. If that backing is fully slashed while shares still exist, new deposits revert. DeepState is earned only while that depositor's LUNA is still delegated: not before the deposit lands, and not after its batch undelegates.

```json
{ "deposit": {} }
{ "withdraw": { "shares": "1000000" } }
{ "process_queue": {} }
{ "withdraw_unbonded": {} }
{ "harvest": { "min_deepstate": "1000000" } }
{ "claim": {} }
{ "sync": {} }
```

Worked fee, using the same integers as the contract: 100 LUNA of rewards at 10% sends 10 LUNA to the treasury and buys DeepState with 90 LUNA. The batch queue, the reward snapshot, the 30-minute price, and the slash split are in the [contract README](contracts/deepstate-vault/README.md).
