# DeepState Auto-Buy Vault

Stake native LUNA (`uluna`) with the DeepState house validator on Terra `phoenix-1`. Staking rewards are claimed, a team fee is skimmed in LUNA, and the rest is bought into the DeepState CW20 on Astroport and paid to depositors pro-rata. Principal is not compounded and is not sold.

House validator, set at instantiate and immutable after that:

```text
terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr
```

## Reward flow

1. A depositor sends `uluna`. The contract mints shares and delegates that coin to the house validator in the same transaction.
2. Anyone calls `harvest`.
3. The contract claims `WithdrawDelegatorReward` for the house validator.
4. Matured, unpaid unbondings are subtracted from the contract's `uluna` balance. That remainder is the gross reward. It is never delegated back.
5. `fee = gross * team_fee_bps / 10_000` (floor). The fee is sent to the treasury in `uluna`.
6. `swap = gross - fee` is sold through the configured Astroport pool, or through the Astroport router when a route is set.
7. DeepState received by the contract is credited to a share index. Depositors call `claim` for their balance. Unclaimed tokens stay in the contract.

While `gross` is below `min_harvest`, the claim still happens and the LUNA sits in the contract until a later harvest clears the threshold. It is not delegated.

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

If the contract's period is longer than the chain's, released principal sits unreserved and the next harvest will sell it. If it is shorter, depositors are told the LUNA is ready before the chain has released it. Set them equal.

Each address may have 32 open unbondings. Completing an unbonding stays available while new withdrawals are paused, so a pause cannot trap LUNA that has already been undelegated.

A slash during unbonding can make the contract's balance smaller than the amount it recorded. `withdraw_unbonded` then waits rather than paying out of someone else's rewards. The admin can `acknowledge_shortfall` to lower a recorded unbonding. That entry point cannot raise an amount, and it does not move tokens. It is the escape hatch so a shortfall cannot freeze harvest forever. Abusing it before the chain has released the LUNA would let a later harvest treat principal as reward.

## Swap safety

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

Covers share and fee maths, deposit and the unbonding delay, harvest fee plus swap plus pro-rata claim, a router route, and the rule that matured principal is reserved out of the swap.
