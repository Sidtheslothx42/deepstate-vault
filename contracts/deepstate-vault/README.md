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
| In-contract `admin` | Field in the instantiate message | Fee, treasury, pool, route, spread, harvest threshold, pause flags, keeper, and `update_admin`. Cannot change the validator, the DeepState token, or the unbonding period, and cannot set what a withdrawal pays. |
| Chain admin | `--admin` on the instantiate transaction | Migrate only. `migrate` accepts a newer `cw2` build of `crates.io:deepstate-vault` and nothing else. Leave this unset and the code is immutable. |

These three message fields are permanent. A mistake means a new code id and a new contract.

| Field | Set it to | If it is wrong |
|---|---|---|
| `validator` | `terravaloper1re2zywqcy5j9a55mzln0c8wya35qluen2w5vnr` | Deposits delegate here forever. Instantiate does not ask the chain if this validator exists. A later `deposit` reverts when `query_validator` returns nothing. The contract cannot be pointed at another validator. |
| `deepstate_token` | The DeepState CW20 | Claims transfer that token. The wrong address pays the wrong token forever. |
| `unbonding_period` | `1814400` (21 days, phoenix-1) | Longer than the chain, and depositors wait past the real release. Shorter, and they are told LUNA is ready before the chain has released it. Either way the coins are not sold. Liability starts when a batch undelegates, not when a user queues, and only the balance delta of a staking message can feed the swap. |

Instantiate sends no messages and takes no coins. Do not attach `uluna`.

### What the transaction checks

Direct pool: omit `astroport_router` and `swap_operations`. Instantiate queries `pair {}` on `astroport_pool` and requires exactly two assets, `uluna` and `deepstate_token`. Any other pair reverts. The pool can be changed later. The token cannot, so read `pair {}` yourself and confirm the token side before you sign.

Router: set `astroport_router` and `swap_operations` together. One without the other reverts with an invalid route config. The first hop must offer `uluna`. The last hop must ask for the same `deepstate_token`. Only the shape is checked. A route with no liquidity still instantiates, and harvest fails later. `astroport_pool` is still required and must be a valid address. Put the real pair there even in router mode.

`team_fee_bps` above `5000` reverts. `max_spread` above `"0.15"` reverts. `admin`, `treasury`, `keeper`, `deepstate_token`, `astroport_pool`, and `astroport_router` must be valid addresses. `unbonding_period` must be from 1 second through 31 days. Omitting it defaults to `1814400`, which is correct for phoenix-1. Set it anyway. `keeper` is required. It is the only address that may harvest a router route. A direct pool does not check it.

The validator string check is the prefix `terravaloper1`, a length of 40 to 90, and lowercase alphanumeric characters. It does not check the bech32 checksum. `deposit` is what checks the active set. Confirm the validator is bonded before you instantiate anyway.

`treasury` should be a wallet or multisig you control, not this contract. Fees arrive there as `uluna`.

### The numbers

`team_fee_bps` is out of `10_000`, taken from gross staking rewards and paid in `uluna`. `1000` is 10%. The division floors, so dust stays with depositors: a 1 uluna reward at 10% pays a 0 fee. `0` is allowed. `5000` (50%) is the cap.

`min_harvest` is in `uluna` (6 decimals). `"1000000"` is 1 LUNA. Below that, harvest still claims, and the LUNA sits in the contract. It is not delegated and it is not swapped until a later harvest clears the threshold. `"0"` tries to swap every dust claim and will revert on a thin pool.

`max_spread` is still stored, and the admin can change it, but a direct-pool harvest does not use it as the price check. That harvest is permissionless. It reads the Astroport cumulative price (`uluna` into DeepState, scaled by 10^6 the way the pair accumulates it) and refuses to swap until the stored observation is at least 30 minutes old. The floor is that average minus 1%. The pair message uses `belief_price = uluna_in / floor` and `max_spread = 0`. A caller-supplied `min_deepstate` is ignored on this path. The first harvest after instantiate waits out the window. A router hop has no single average. Only the keeper can send it, and `min_deepstate` is `minimum_receive`. `0` reverts. If the simulated return is already under the floor, harvest reverts before the swap.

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

Nothing is staked until the first `deposit` with `uluna` attached. That deposit mints 1 share per uluna. There is no dead-share mint. A later deposit prices shares off the active book: live delegation after a slash has been split between people staying and people queued. A queued exit is not given to the next depositor. A new deposit does not take principal or yield already earned. If that backing is fully slashed while shares still exist, new deposits revert.

## Reward flow

1. A depositor sends `uluna`. The contract mints shares and delegates that coin to the house validator in the same transaction. Delegating auto-pays pending staking rewards on phoenix-1. Those rewards were earned before this deposit, so they are indexed to stake that was already yielding. The new uluna starts yielding only after that. The deposit itself is not a reward.
2. `withdraw` burns shares and queues the uluna. It does not undelegate, and it does not walk reward epochs. Yield weight stays until the batch undelegates. Each withdraw reserves `free * shares / shares_held`, where `free` is yielding not already reserved by an earlier queue row. A second withdraw in the same window cannot reserve the same weight twice.
3. Anyone may call `process_queue`. If a queued address is behind on reward epochs, that call folds at most 32 epochs and does not undelegate, does not start the 3-day clock, and does not open a chain unbonding. A later call, once every queued address is caught up, undelegates. The first of those can run immediately. After that, at most once every 3 days, and only while this contract has fewer than 7 open unbondings to the house validator. One call undelegates the whole queue as a single chain entry. The undelegate auto-claims rewards first, and that delta is indexed while the queued uluna is still yielding. Then that uluna stops earning. The 21-day unbonding does not yield, on the chain or in the contract.
4. A direct-pool `harvest` is permissionless, once the 30-minute price is old enough. A router `harvest` is keeper-only and needs `min_deepstate` greater than zero.
5. If the validator still owes rewards, harvest claims `WithdrawDelegatorReward` and adds that balance delta to the float. Pending rewards of zero skip the claim and use whatever is already in the float.
6. While the spendable float is below `min_harvest`, it stays in the contract. It is not delegated and it is not swapped.
7. `fee = gross * team_fee_bps / 10_000` (floor). `gross` is the float the contract is allowed to spend. In-flight unbonding is not in the bank, so it does not block the buy. Coins that have come back, or that might be an early return, are held out of `gross`. The fee is sent to the treasury in `uluna`.
8. `swap = gross - fee` is sold through the configured Astroport pool, or through the Astroport router when a route is set. A direct pool cannot fill more than 1% under the 30-minute average. A router cannot fill below `min_deepstate`.
9. Each harvest still appends one reward epoch. Nothing deletes them. `claim` folds at most 32 epochs into the caller's stored position and transfers whatever DeepState that produced. If epochs remain, the claim still succeeds and emits `partial_sync`. `sync` does the same fold for any address, pays nothing, and does not change yielding. A deposit from an address more than 32 epochs behind reverts with `sync required` and does not delegate. Within 32, the deposit folds the rest first, so the new uluna does not earn epochs from before it landed. Unclaimed tokens stay in the contract. `withdraw` does not stop earning. Shares burn at once, but yielding lasts until the batch undelegates.

Delegating and undelegating are what used to leak rewards. The balance around each staking message is `after + spent - before`. `spent` is the deposit on a delegate and 0 on an undelegate or an explicit claim. A donation sent straight to the contract, and the coins the chain releases when an unbonding finishes, are not inside that delta, so they do not enter the float. If that delta arrives while nobody's LUNA is still delegated, it is sent to the treasury instead of being shared later.

## Fee maths

`team_fee_bps` is out of 10_000. `1000` is 10%. The cap is `5000` (50%). The floor favours depositors: a 1 uluna reward at 10% pays a 0 fee and swaps 1 uluna.

```text
gross     = 100_000_000 uluna     (100 LUNA)
fee_bps   = 1_000
fee       = 100_000_000 * 1_000 / 10_000 = 10_000_000 uluna   (10 LUNA to treasury)
swap      = 90_000_000 uluna                                   (90 LUNA bought)
```

DeepState is split by yielding uluna, not by shares held at the swap. The yield index is scaled by `10^18`. A bump is `incoming * 10^18 / total_yielding` at the moment the rewards are observed. A later swap converts each address's uluna claim at `deepstate / gross`.

Worked split, while both are still staked: Alice's LUNA is 3_000_000, Bob's is 1_000_000, the swap returns 400 DeepState.

```text
Alice pending = 300
Bob pending   = 100
```

Alice does not get that 300 if she had already been undelegated before the yield was earned. Bob does not get a cut of yield that was auto-claimed by his own deposit. Rewards are not restaked. Until a slash, 1 share is 1 uluna of principal that has not been queued. Queued uluna is still yielding.

## Withdrawals

phoenix-1 allows 7 pending unbonding entries per delegator per validator (`max_entries`). This contract is one delegator. Seven immediate undelegates in a 21-day window, including seven dust ones, would make every later withdrawal fail until an entry matured. The test staking mock does not enforce that cap. The contract does.

`withdraw` burns shares and appends a queue row. The luna stays staked, and its yield weight stays too. The row's `yield_stop` is only the weight that this withdraw newly reserves. `process_queue` undelegates the sum as one `StakingMsg::Undelegate` once every queued address has caught up on epochs, 32 per call. That is one chain entry for every queued user in the window. The 3-day spacing and the 7-entry cap are checked only on the call that undelegates.

```text
batch interval     = 3 days (259_200 seconds)
open batches       = at most 7
unbonding period   = 21 days on phoenix-1
```

21 / 7 = 3, so a batch every 3 days cannot exceed the chain cap. The first `process_queue` after instantiate is allowed at once (`last_batch_time` starts at 0). Each later call must wait 3 days from the previous one. A batch slot frees when its `completion_time` is reached, which is `unbonding_period` after that batch was sent. On a matched 21-day clock the oldest slot frees as the next 3-day window opens, so an honest queue keeps moving. If 7 batches are already open, `process_queue` reverts and the queue waits. It does not undelegate one user at a time.

If the live delegation is smaller than the active book plus the queue, both sides are scaled by `live / book` before the next share price and before the next undelegate. A queued exit does not stay whole while the people who remain eat the slash. The last queued row takes the remainder so the two sides still add up to the live delegation. `yield_stop` on a queued row is set at `withdraw` and is not scaled: earning weight is unchanged by the slash, and it drops when the batch undelegates. `principal_liability` increases by the amount actually undelegated.

`withdraw_unbonded` pays the caller, and only entries whose owner is that caller, once `completion_time` has passed and the batch has been matched to coins in the bank. There is no recipient field. If the coins come back short, every row in that batch is scaled to `amount × coins returned / batch` before anyone is paid. The first caller cannot take the original amount. Completing an unbonding stays available while new withdrawals are paused. `process_queue` is also available while withdrawals are paused, so a pause cannot trap luna that was already queued. The payout cannot be taken from the reward float.

If a due batch comes back as zero, it is not written off on the first empty block. That looks the same as a clock that is early. Anyone may call `settle_shortfall` after one extra `unbonding_period`. The same settle runs at the start of deposit, withdraw, process, harvest, and `withdraw_unbonded`. It sets the batch to the coins on hand. It does not take an amount, and it cannot raise one.

Each address may have 32 open rows in total, counting the queue and the unbondings together.

## Swap safety

Principal and rewards sit in the same `uluna` balance, so the contract does not guess by subtraction alone.

- Queued withdrawals are still delegated. They are not a liability and they are not in the bank, so harvest cannot sell them. `principal_liability` starts when `process_queue` sends the undelegate, for the amount actually undelegated, not when the user queues.
- `reward_float` grows only by `after + spent - before` around a delegate, an undelegate, or `WithdrawDelegatorReward`. Unbonding credits arrive in the bank begin-blocker, outside that delta, so they do not enter the float. A donation does not enter it either.
- Harvest spends the float, minus principal cash already reserved and minus unexplained cash up to the in-flight liability. That last piece keeps an early return from being sold while the contract clock is still running. Rewards can be bought during the 21 days. Returned principal cannot.
- A short return scales the batch down. The written-off part leaves `principal_liability`. It is not moved into the float, so a haircut cannot turn principal into a buy.

Direct mode queries the pool and requires the pair to be `uluna` plus the DeepState CW20. The floor is the 30-minute cumulative price minus 1%, not the spot and not the number in the message. Harvest simulates first and reverts if the quote is under that floor. The pair message uses `belief_price = uluna_in / floor` and `max_spread = 0`.

Router mode is for a hop such as LUNA to USDC.inj to DeepState. `astroport_router` and `swap_operations` must be set together. The route must offer `uluna` first and ask for the DeepState token last. `minimum_receive` is the keeper's `min_deepstate`.

Only the keeper can send a router swap. A direct swap is permissionless. The stored `max_spread` is not applied on the hop. The DeepState token and the validator cannot be changed. The pool, route, fee, treasury, keeper, spread, threshold, and pause flags can, by the in-contract admin.

## Known limits

- A stored queue row keeps its old amount until the next `deposit`, `withdraw`, or `process_queue`. The share price and `deposited_luna` already use the live slash. The row itself is scaled on that next call.
- If `unbonding_period` is shorter than the chain, and some uluna is donated into the contract while a batch is marked due, that donation can be treated as a short return and the batch finalized early. Set `1814400` on phoenix-1. A due batch with a zero balance is not finalized until one extra unbonding period has passed.
- Integer rounding gives the remainder to the last row in a slash or a short return. A few base units of DeepState can also sit in the contract because the yield split floors.
- The direct-pool average is only as good as the pair's `cumulative_prices` query. A router hop is not covered by it.

The unit tests assert the batch cap, the 3-day spacing, the 30-minute direct-pool harvest, the keeper check on a router hop, the share price with a live queue, a queued slash split, an unbonding slash split, an inactive validator, the pure reward-delta formula, and that DeepState follows LUNA only while it is still delegated. cw-multi-test does not enforce the chain's 7-entry limit and does not auto-claim on delegate or undelegate, so those two chain behaviours are guarded in the contract and covered by the formula, not by the staking mock. Run one deposit, one harvest, and one exit on a testnet before phoenix-1.

A deposit queue is not part of this. A new deposit does not take existing principal or yield already earned.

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
  "unbonding_period": 1814400,
  "keeper": "terra1..."
}
```

Execute:

```json
{ "deposit": {} }
```

with `uluna` attached.

```json
{ "withdraw": { "shares": "1000000" } }
{ "process_queue": {} }
{ "withdraw_unbonded": {} }
{ "harvest": { "min_deepstate": "1000000" } }
{ "claim": {} }
{ "sync": {} }
{ "sync": { "user": "terra1..." } }
{ "settle_shortfall": {} }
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

`state` includes `total_delegated`, `queued_luna`, `open_unbonding_batches`, `principal_liability`, `reward_float`, `harvestable_uluna`, and `total_yielding`. `user` includes `shares`, `deposited_luna`, `yielding`, `unconverted_uluna`, `pending_deepstate`, `epochs_behind`, `queued`, and `unbondings`. `yielding` is LUNA of that address still delegated, including a queued exit. `epochs_behind` is reward epochs not yet written into that checkpoint. The pending fields add at most 32 of those in memory and are not the full balance when `epochs_behind` is above 32. `unconverted_uluna` is yield assigned to them that has not been bought yet. A harvest still appends one epoch. `sync` and `claim` fold 32 of them per call.

## Events

`deposit`, `withdraw` (`status` = `queued`), `process_queue`, `sync`, `partial_sync`, `staking_delta`, `withdraw_unbonded`, `harvest` (`stage` = `claim`, `skipped`, or `swap`), `swap`, `claim`, `unowed_rewards`, `settle_shortfall`.

`harvest` with `stage = swap` carries `gross`, `fee`, and `swap_amount`. `swap` carries `deepstate_out`.

## Admin and migration

The in-contract `admin` updates parameters, including the keeper, and can hand itself off with `update_admin`. The validator is not on that list. `settle_shortfall` is not an admin message.

The chain-level contract admin (set in the instantiate transaction, separate from this admin) may migrate. `migrate` only accepts a newer `cw2` version of this contract. It does not backfill storage. This shape has to be instantiated fresh. Leaving the chain admin unset makes the code immutable.

## What this is not

One validator. No auto-compound into LUNA. No DeepState staking or lockup. No leverage, no borrowing, no other deposit token. The only native coin accepted on `deposit` is `uluna`. DeepState leaves the contract by CW20 `transfer`, not `send`, so a token hook cannot re-enter.

## Tests

From this directory:

```shell
cargo test
```

Covers share and fee maths, the 3-day unbonding batch and the 7-entry cap, a permissionless direct-pool harvest against a 30-minute price, a keeper-only router hop, a slash split on queued LUNA and on an unbonding batch, an inactive validator, the reward-delta formula, principal the chain releases early, and the rule that only the unbonding's owner is paid.
