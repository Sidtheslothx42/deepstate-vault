use cosmwasm_schema::cw_serde;
use cosmwasm_std::{Addr, Decimal, Uint128, Uint256};
use cw_storage_plus::{Item, Map};

use crate::astroport::SwapOperation;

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
    /// The only address allowed to swap staking rewards.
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
    pub index: Uint256,
    pub pending: Uint128,
}

#[cw_serde]
pub struct Unbonding {
    pub id: u64,
    pub owner: Addr,
    pub amount: Uint128,
    pub completion_time: u64,
}

#[cw_serde]
pub struct QueuedWithdrawal {
    pub id: u64,
    pub owner: Addr,
    pub amount: Uint128,
}

#[cw_serde]
pub struct UnbondingBatch {
    pub id: u64,
    pub completion_time: u64,
}

/// Balance around a staking message. `spent` is liquid uluna that message removes
/// (the deposit on delegate, zero on undelegate and on an explicit reward claim).
#[cw_serde]
pub struct BalanceSnapshot {
    pub balance: Uint128,
    pub spent: Uint128,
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
pub const SNAPSHOT: Item<BalanceSnapshot> = Item::new("stake_snapshot");
pub const HARVEST_MIN: Item<Uint128> = Item::new("harvest_min");
pub const HARVEST_LOCK: Item<bool> = Item::new("harvest_lock");
