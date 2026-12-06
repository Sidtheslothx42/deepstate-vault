# DeepState Auto-Buy Vault

Stake native LUNA (`uluna`) with the DeepState house validator on Terra `phoenix-1`. Staking rewards are claimed, a team fee is skimmed in LUNA, and the rest is bought into the DeepState CW20 on Astroport and paid to depositors pro-rata. Principal is not compounded and is not sold.

House validator, set at instantiate and immutable after that:

```text
terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr
```

## Before you instantiate

Two admins exist, and they are not the same key.

| Admin | Where it is set | What it can do |
|---|---|---|
| In-contract `admin` | Field in the instantiate message | Fee, treasury, pool, route, spread, harvest threshold, pause flags, `acknowledge_shortfall`, and `update_admin`. Cannot change the validator, the DeepState token, or the unbonding period. |
| Chain admin | `--admin` on the instantiate transaction | Migrate only. `migrate` accepts a newer `cw2` build of `crates.io:deepstate-vault` and nothing else. Leave this unset and the code is immutable. |

These three message fields are permanent. A mistake means a new code id and a new contract.

| Field | Set it to | If it is wrong |
|---|---|---|
| `validator` | `terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr` | Deposits delegate here forever. A jailed or missing validator fails deposits. The contract cannot be pointed at another one. |
| `deepstate_token` | The DeepState CW20 | Claims transfer that token. The wrong address pays the wrong token forever. |
| `unbonding_period` | `1814400` (21 days, phoenix-1) | Longer than the chain, and depositors wait past the real release. Shorter, and they are told LUNA is ready before the chain has released it. Either way the coins are not sold: liability starts at the undelegate, and only a staking-reward claim can feed the swap. |

Instantiate sends no messages and takes no coins. Do not attach `uluna`.

### What the transaction checks

Direct pool: omit `astroport_router` and `swap_operations`. Instantiate queries `pair {}` on `astroport_pool` and requires exactly two assets, `uluna` and `deepstate_token`. Any other pair reverts. The pool can be changed later. The token cannot, so read `pair {}` yourself and confirm the token side before you sign.

Router: set `astroport_router` and `swap_operations` together. One without the other reverts with an invalid route config. The first hop must offer `uluna`. The last hop must ask for the same `deepstate_token`. Only the shape is checked. A route with no liquidity still instantiates, and harvest fails later. `astroport_pool` is still required and must be a valid address. Put the real pair there even in router mode.

`team_fee_bps` above `5000` reverts. `max_spread` above `"0.15"` reverts. `admin`, `treasury`, `deepstate_token`, `astroport_pool`, and `astroport_router` must be valid `terra1` addresses. `unbonding_period` must be from 1 second through 31 days. Omitting it defaults to `1814400`, which is correct for phoenix-1. Set it anyway.

The validator check is the prefix `terravaloper1`, a length of 40 to 90, and lowercase alphanumeric characters. It does not check the bech32 checksum, and it does not check that the validator exists or is bonded. Confirm that on chain before you send.

`treasury` should be a wallet or multisig you control, not this contract. Fees arrive there as `uluna`.

### The numbers

`team_fee_bps` is out of `10_000`, taken from gross staking rewards and paid in `uluna`. `1000` is 10%. The division floors, so dust stays with depositors: a 1 uluna reward at 10% pays a 0 fee. `0` is allowed. `5000` (50%) is the cap.

`min_harvest` is in `uluna` (6 decimals). `"1000000"` is 1 LUNA. Below that, harvest still claims, and the LUNA sits in the contract. It is not delegated and it is not swapped until a later harvest clears the threshold. `"0"` tries to swap every dust claim and will revert on a thin pool.

`max_spread` is a decimal string. `"0.01"` is 1%. On a direct pair that is Astroport `max_spread`, with `belief_price = offer / simulated return`. On the router, `minimum_receive = simulated × (1 − max_spread)`.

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
  "unbonding_period": 1814400
}
```

Nothing is staked until the first `deposit` with `uluna` attached. That deposit mints 1 share per uluna. There is no dead-share mint. A later deposit prices shares off the live delegation, so a slash is shared. If the delegation is fully slashed while shares still exist, new deposits revert.

## Reward flow

1. A depositor sends `uluna`. The contract mints shares and delegates that coin to the house validator in the same transaction.
2. Anyone calls `harvest`.
3. The contract claims `WithdrawDelegatorReward` for the house validator.
4. The contract claims `WithdrawDelegatorReward` for the house validator. Only the `uluna` that arrives in that claim is added to the reward float. Principal already sitting in the contract is not part of the float.
5. While the float is below `min_harvest`, it stays in the contract. It is not delegated and it is not swapped.
6. `fee = gross * team_fee_bps / 10_000` (floor), where `gross` is the float, and never more than `balance - principal_liability`. The fee is sent to the treasury in `uluna`.
7. `swap = gross - fee` is sold through the configured Astroport pool, or through the Astroport router when a route is set.
8. DeepState received by the contract is credited to a share index. Depositors call `claim` for their balance. Unclaimed tokens stay in the contract.

## Fee maths

`team_fee_bps` is out of 10_000. `1000` is 10%. The cap is `5000` (50%). The floor favours depositors: a 1 uluna reward at 10% pays a 0 fee and swaps 1 uluna.

```text
gross     = 100_000_000 uluna     (100 LUNA)
fee_bps   = 1_000
fee       = 100_000_000 * 1_000 / 10_000 = 10_000_000 uluna   (10 LUNA to treasury)
swap      = 90_000_000 uluna                                   (90 LUNA bought)
```

DeepState is then split by shares held at harvest time. The index is scaled by `10^18`:

```text
index += received * 10^18 / total_shares
pending = shares * (index_now - index_user) / 10^18 + stored
```

Worked split, exact in integers: 4_000_000 shares outstanding, Alice holds 3_000_000, Bob holds 1_000_000, the swap returns 400 DeepState base units.

```text
Alice pending = 300
Bob pending   = 100
```

A later deposit does not dilute rewards already in the index. Rewards are not restaked, so until a slash, 1 share is 1 uluna of principal.

## Withdrawals

`withdraw` burns shares and undelegates that share of the **live** delegation, so a slash is shared by everyone still in the vault. Terra then locks the LUNA for the unbonding period. `withdraw_unbonded` pays it out once that period has passed.

`unbonding_period` is fixed at instantiate. It must be the chain value. On phoenix-1 that is 21 days:

```text
1_814_400 seconds
```

Set them equal so depositors are not told the LUNA is ready before the chain has released it, and so they are not made to wait longer than the chain. A mismatch does **not** let harvest sell principal. The undelegate is a liability from the moment it is sent, and only coins that arrived inside `WithdrawDelegatorReward` can be fee'd or swapped.

Each address may have 32 open unbondings. `withdraw_unbonded` pays the caller, and only entries whose owner is that caller. There is no recipient field. Someone else's matured LUNA cannot be claimed. Completing an unbonding stays available while new withdrawals are paused, so a pause cannot trap LUNA that has already been undelegated. The payout cannot be taken from the reward float: if the float still holds the staking rewards, principal is paid from the coins underneath it.

A slash during unbonding can make the contract's balance smaller than the amount it recorded. `withdraw_unbonded` then waits rather than paying out of someone else's rewards. The admin can `acknowledge_shortfall` to lower a recorded unbonding. That entry point cannot raise an amount, and it does not move tokens. It is the escape hatch so a shortfall cannot freeze harvest forever. Abusing it before the chain has released the LUNA would let a later harvest treat principal as reward.

## Swap safety

Principal and rewards sit in the same `uluna` balance, so the contract does not guess by subtraction alone.

- `withdraw` records `principal_liability` immediately, for the full undelegated amount, not when the unbonding clock later matures. Harvest may not spend the balance below that liability. Coins the chain releases early are already inside it.
- `reward_float` grows only by the balance increase inside the `WithdrawDelegatorReward` submessage. Unbonding credits arrive in the bank begin-blocker, outside that delta, so they never enter the float. A donation sent straight to the contract does not enter it either.
- The fee and the swap debit the float, and only the part of the float that sits above the liability. `acknowledge_shortfall` can lower a recorded unbonding. It does not move those coins into the float, so a write-down cannot turn principal into a buy.

Direct mode queries the pool and requires the pair to be `uluna` plus the DeepState CW20. The harvest simulates the swap, then sends Astroport `swap` with `belief_price = offer / return` and the configured `max_spread` (cap 15%).

Router mode is for a hop such as LUNA to USDC.inj to DeepState. `astroport_router` and `swap_operations` must be set together. The route must offer `uluna` first and ask for the DeepState token last. `minimum_receive` is the simulated return reduced by `max_spread`.

The DeepState token and the validator cannot be changed. The pool, route, fee, treasury, spread, threshold, and pause flags can, by the in-contract admin.

## Messages

Instantiate:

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
  "unbonding_period": 1814400
}
```

Execute:

```json
{ "deposit": {} }
```

with `uluna` attached.

```json
{ "withdraw": { "shares": "1000000" } }
{ "withdraw_unbonded": {} }
{ "harvest": {} }
{ "claim": {} }
```

```json
{
  "update_config": {
    "team_fee_bps": 800,
    "min_harvest": "5000000",
    "deposits_paused": false
  }
}
```

Router route (instead of a direct pool), set at instantiate or via `update_config`:

```json
{
  "astroport_router": "terra1...",
  "swap_operations": [
    {
      "astro_swap": {
        "offer_asset_info": { "native_token": { "denom": "uluna" } },
        "ask_asset_info": { "native_token": { "denom": "ibc/..." } }
      }
    },
    {
      "astro_swap": {
        "offer_asset_info": { "native_token": { "denom": "ibc/..." } },
        "ask_asset_info": { "token": { "contract_addr": "terra1...deepstate" } }
      }
    }
  ]
}
```

Queries: `config`, `state`, `user`, `pending_rewards`, `unbondings`.

## Events

`deposit`, `withdraw`, `withdraw_unbonded`, `harvest` (`stage` = `claim`, `skipped`, or `swap`), `swap`, `claim`.

`harvest` with `stage = swap` carries `gross`, `fee`, and `swap_amount`. `swap` carries `deepstate_out`.

## Admin and migration

The in-contract `admin` updates parameters and can hand itself off with `update_admin`. The validator is not on that list.

The chain-level contract admin (set in the instantiate transaction, separate from this admin) may migrate. `migrate` only accepts a newer `cw2` version of this contract. Leaving the chain admin unset makes the code immutable.

## What this is not

One validator. No auto-compound into LUNA. No DeepState staking or lockup. No leverage, no borrowing, no other deposit token. The only native coin accepted on `deposit` is `uluna`. DeepState leaves the contract by CW20 `transfer`, not `send`, so a token hook cannot re-enter.

## Tests

From this directory:

```shell
cargo test
```

Covers share and fee maths, deposit and the unbonding delay, harvest fee plus swap plus pro-rata claim, a router route, principal that the chain releases early, and the rule that only the unbonding's owner is paid.
