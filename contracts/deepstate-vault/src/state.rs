use cosmwasm_schema::cw_serde;
use cosmwasm_std::{Addr, Decimal, Uint128, Uint256};
use cw_storage_plus::{Item, Map};

use crate::astroport::SwapOperation;
use crate::math::RewardEpoch;

#[cw_serde]
pub struct Config {
    pub admin: Addr,
    pub treasury: Addr,
    pub validator: String,
    pub deepstate_token: Addr,
    pub astroport_pool: Addr,
    pub astroport_router: Option<Addr>,
    pub swap_operations: Vec<SwapOperation>,
    pub team_fee_bps: u16,
    pub max_spread: Decimal,
    pub min_harvest: Uint128,
    pub unbonding_period: u64,
    pub deposits_paused: bool,
    pub withdrawals_paused: bool,
    pub harvest_paused: bool,
    /// The only address allowed to swap staking rewards on a router route.
    /// Direct-pool harvest does not check this.
    pub keeper: Addr,
}

#[cw_serde]
pub struct VaultState {
    pub total_shares: Uint128,
    pub reward_index: Uint256,
    pub total_deepstate_indexed: Uint128,
    pub total_deepstate_claimed: Uint128,
}

#[cw_serde]
pub struct UserStake {
    pub shares: Uint128,
    /// uluna of this user that is still delegated. Reward weight, not the principal claim.
    pub yielding: Uint128,
    /// Weight reserved by queue rows that have not undelegated yet. Not removed from `yielding`.
    pub queued_yield: Uint128,
    /// Checkpoint in the yield index.
    pub index: Uint256,
    /// Yield already assigned, not yet bought into DeepState.
    pub pending_uluna: Uint128,
    pub epoch: u64,
    /// DeepState bought and waiting for `claim`.
    pub pending: Uint128,
}

#[cw_serde]
pub struct Unbonding {
    pub id: u64,
    pub owner: Addr,
    pub amount: Uint128,
    /// Yielding removed when the batch is undelegated. The pre-slash amount.
    pub yield_stop: Uint128,
    pub completion_time: u64,
}

#[cw_serde]
pub struct QueuedWithdrawal {
    pub id: u64,
    pub owner: Addr,
    /// Principal still owed. A slash of delegated LUNA scales this. `yield_stop` does not scale.
    pub amount: Uint128,
    /// Yielding weight to drop when this row undelegates. Set at withdraw, before any later slash.
    pub yield_stop: Uint128,
}

#[cw_serde]
pub struct UnbondingBatch {
    pub id: u64,
    pub completion_time: u64,
    /// Sum of the unbonding rows created for this batch, after the delegated-slash scale.
    pub released: Uint128,
    /// Cash in the bank already assigned to this batch. Equals `released` once it is payable.
    pub recognized: Uint128,
    pub first_id: u64,
    /// Exclusive end of the unbonding id range created for this batch.
    pub next_id: u64,
}

/// Last direct-pool cumulative price. Harvest waits until this is 30 minutes old.
#[cw_serde]
pub struct TwapObservation {
    pub cumulative: Uint128,
    pub updated_at: u64,
}

/// Balance around a staking message. `spent` is liquid uluna that message removes
/// (the deposit on delegate, zero on undelegate and on an explicit reward claim).
#[cw_serde]
pub struct BalanceSnapshot {
    pub balance: Uint128,
    pub spent: Uint128,
    /// Set when this snapshot is a deposit. Yielding is added after the auto-claim is indexed.
    pub deposit_user: Option<Addr>,
    pub deposit_amount: Uint128,
    /// Set when this snapshot is an undelegate. Queued stake stops yielding after the auto-claim.
    pub stop_yielding: bool,
}

#[cw_serde]
pub struct CloseYield {
    pub owner: Addr,
    pub amount: Uint128,
}

pub const CONFIG: Item<Config> = Item::new("config");
pub const STATE: Item<VaultState> = Item::new("state");
pub const USERS: Map<&Addr, UserStake> = Map::new("users");
pub const UNBONDINGS: Map<u64, Unbonding> = Map::new("unbondings");
pub const USER_UNBONDINGS: Map<&Addr, Vec<u64>> = Map::new("user_unbondings");
pub const NEXT_UNBONDING_ID: Item<u64> = Item::new("next_unbonding_id");
pub const QUEUE: Map<u64, QueuedWithdrawal> = Map::new("queue");
pub const USER_QUEUE: Map<&Addr, Vec<u64>> = Map::new("user_queue");
pub const NEXT_QUEUE_ID: Item<u64> = Item::new("next_queue_id");
pub const QUEUE_HEAD: Item<u64> = Item::new("queue_head");
pub const QUEUED_LUNA: Item<Uint128> = Item::new("queued_luna");
/// Book value of delegated LUNA that is not queued. Slashes scale this with the queue.
pub const ACTIVE_STAKE: Item<Uint128> = Item::new("active_stake");
pub const LAST_BATCH_TIME: Item<u64> = Item::new("last_batch_time");
pub const BATCHES: Map<u64, UnbondingBatch> = Map::new("batches");
pub const NEXT_BATCH_ID: Item<u64> = Item::new("next_batch_id");
pub const BATCH_CURSOR: Item<u64> = Item::new("batch_cursor");
pub const MATURED_CURSOR: Item<u64> = Item::new("matured_cursor");
pub const LIQUID_RESERVED: Item<Uint128> = Item::new("liquid_reserved");
/// Undelegated principal from the moment the batch is sent until it is paid out.
/// Queued withdrawals are still staked, so they are not part of this number.
pub const PRINCIPAL_LIABILITY: Item<Uint128> = Item::new("principal_liability");
/// uluna observed arriving from a staking message, beyond the coins that message spends.
/// Fees and swaps debit this bucket and nothing else.
pub const REWARD_FLOAT: Item<Uint128> = Item::new("reward_float");
pub const TOTAL_YIELDING: Item<Uint128> = Item::new("total_yielding");
pub const EPOCHS: Map<u64, RewardEpoch> = Map::new("epochs");
pub const NEXT_EPOCH: Item<u64> = Item::new("next_epoch");
pub const CLOSING: Map<u64, CloseYield> = Map::new("closing");
pub const CLOSING_COUNT: Item<u64> = Item::new("closing_count");
pub const SNAPSHOT: Item<BalanceSnapshot> = Item::new("stake_snapshot");
pub const HARVEST_GROSS: Item<Uint128> = Item::new("harvest_gross");
pub const HARVEST_MIN: Item<Uint128> = Item::new("harvest_min");
pub const HARVEST_LOCK: Item<bool> = Item::new("harvest_lock");
pub const TWAP: Item<TwapObservation> = Item::new("twap");
