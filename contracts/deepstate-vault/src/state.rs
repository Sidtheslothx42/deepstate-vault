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

pub const CONFIG: Item<Config> = Item::new("config");
pub const STATE: Item<VaultState> = Item::new("state");
pub const USERS: Map<&Addr, UserStake> = Map::new("users");
pub const UNBONDINGS: Map<u64, Unbonding> = Map::new("unbondings");
pub const USER_UNBONDINGS: Map<&Addr, Vec<u64>> = Map::new("user_unbondings");
pub const NEXT_UNBONDING_ID: Item<u64> = Item::new("next_unbonding_id");
pub const MATURED_CURSOR: Item<u64> = Item::new("matured_cursor");
pub const LIQUID_RESERVED: Item<Uint128> = Item::new("liquid_reserved");
/// Every open unbonding, from the undelegate message until it is paid out.
/// Harvest may not spend the contract balance below this, even if the coins
/// arrive before `completion_time`.
pub const PRINCIPAL_LIABILITY: Item<Uint128> = Item::new("principal_liability");
/// uluna observed as the balance increase from `WithdrawDelegatorReward`.
/// Fees and swaps debit this bucket and nothing else.
pub const REWARD_FLOAT: Item<Uint128> = Item::new("reward_float");
pub const PRECLAIM_BALANCE: Item<Uint128> = Item::new("preclaim_balance");
pub const HARVEST_LOCK: Item<bool> = Item::new("harvest_lock");
