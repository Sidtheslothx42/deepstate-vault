use cosmwasm_schema::{cw_serde, QueryResponses};
use cosmwasm_std::{Decimal, Uint128, Uint256};

use crate::astroport::SwapOperation;

#[cw_serde]
pub struct InstantiateMsg {
    pub admin: String,
    pub treasury: String,
    /// phoenix-1 validator operator. Immutable after instantiate.
    pub validator: String,
    pub deepstate_token: String,
    /// Direct DEEPSTATE/LUNA pair. Still required when a router route is set,
    /// and used whenever `swap_operations` is empty.
    pub astroport_pool: String,
    pub astroport_router: Option<String>,
    /// Empty or omitted: swap `uluna` on `astroport_pool`.
    /// Set together with `astroport_router` for a multi-hop (for example LUNA → USDC.inj → DEEPSTATE).
    pub swap_operations: Option<Vec<SwapOperation>>,
    /// Performance fee on staking rewards. 1000 = 10%. Hard cap 5000.
    pub team_fee_bps: u16,
    /// Astroport max spread, for example "0.01". Hard cap "0.15".
    pub max_spread: Decimal,
    /// Do not swap until claimable reward uluna reaches this amount.
    pub min_harvest: Uint128,
    /// Seconds. Must equal the chain unbonding period. Defaults to 21 days.
    pub unbonding_period: Option<u64>,
    /// The only address that may call `harvest` on a router route.
    /// A direct pool is permissionless and prices off the 30-minute average.
    pub keeper: String,
}

#[cw_serde]
pub enum ExecuteMsg {
    /// Stake attached `uluna` with the house validator. Mints shares.
    Deposit {},
    /// Burn `shares` and queue the uluna. It is undelegated in the next batch, not in this message.
    Withdraw { shares: Uint128 },
    /// Undelegate every queued withdrawal as one chain entry. Permissionless.
    /// At most once every 3 days, and only while the contract has fewer than 7 open unbondings.
    ProcessQueue {},
    /// Send matured unbonded uluna to the caller. Does not sell it.
    WithdrawUnbonded {},
    /// Claim staking rewards, take the fee, and swap the rest.
    /// A direct pool ignores `min_deepstate` and uses the 30-minute average minus 1%.
    /// A router route is keeper-only and `min_deepstate` is the absolute floor.
    Harvest { min_deepstate: Uint128 },
    /// Transfer the caller's accrued DeepState. At most 32 epochs are folded per call.
    Claim {},
    /// Fold at most 32 reward epochs into `user`, or into the caller when `user` is omitted.
    /// Anyone may call it. It does not pay out and it does not change yielding.
    Sync { user: Option<String> },
    UpdateConfig {
        treasury: Option<String>,
        team_fee_bps: Option<u16>,
        astroport_pool: Option<String>,
        astroport_router: Option<String>,
        swap_operations: Option<Vec<SwapOperation>>,
        /// Clear the router and operations, returning to a direct pool swap.
        use_direct_pool: Option<bool>,
        max_spread: Option<Decimal>,
        min_harvest: Option<Uint128>,
        deposits_paused: Option<bool>,
        withdrawals_paused: Option<bool>,
        harvest_paused: Option<bool>,
        keeper: Option<String>,
    },
    UpdateAdmin {
        admin: String,
    },
    /// Finalize a matured batch that the chain never paid, once a full extra
    /// unbonding period has passed. Pays nothing by itself. Permissionless.
    /// Cannot set an amount. A batch the chain did pay is settled on withdraw.
    SettleShortfall {},
}

#[cw_serde]
pub struct MigrateMsg {}

#[cw_serde]
#[derive(QueryResponses)]
pub enum QueryMsg {
    #[returns(ConfigResponse)]
    Config {},
    #[returns(StateResponse)]
    State {},
    #[returns(UserResponse)]
    User { address: String },
    #[returns(PendingRewardsResponse)]
    PendingRewards { address: String },
    #[returns(UnbondingsResponse)]
    Unbondings { address: String },
}

#[cw_serde]
pub struct ConfigResponse {
    pub admin: String,
    pub treasury: String,
    pub validator: String,
    pub deepstate_token: String,
    pub astroport_pool: String,
    pub astroport_router: Option<String>,
    pub swap_operations: Vec<SwapOperation>,
    pub team_fee_bps: u16,
    pub max_spread: Decimal,
    pub min_harvest: Uint128,
    pub unbonding_period: u64,
    pub deposits_paused: bool,
    pub withdrawals_paused: bool,
    pub harvest_paused: bool,
    pub keeper: String,
}

#[cw_serde]
pub struct StateResponse {
    pub total_shares: Uint128,
    pub total_delegated: Uint128,
    pub reward_index: Uint256,
    pub total_deepstate_indexed: Uint128,
    pub total_deepstate_claimed: Uint128,
    pub deepstate_unclaimed: Uint128,
    pub liquid_reserved: Uint128,
    /// Open unbondings, including ones the chain has not released yet.
    pub principal_liability: Uint128,
    /// Staking rewards observed from the claim, still sitting in the contract.
    pub reward_float: Uint128,
    pub uluna_balance: Uint128,
    /// What harvest may fee and swap. Never includes principal.
    pub harvestable_uluna: Uint128,
    pub deepstate_balance: Uint128,
    /// Uluna owed to queued withdrawals. Still delegated, not a chain unbonding yet.
    pub queued_luna: Uint128,
    /// Open chain unbonding entries this contract has created and not yet finished.
    pub open_unbonding_batches: u64,
    /// uluna still delegated and therefore still earning. Includes queued withdrawals.
    pub total_yielding: Uint128,
}

#[cw_serde]
pub struct UnbondingResponse {
    pub id: u64,
    pub amount: Uint128,
    pub completion_time: u64,
    pub matured: bool,
}

#[cw_serde]
pub struct QueuedResponse {
    pub id: u64,
    pub amount: Uint128,
}

#[cw_serde]
pub struct UserResponse {
    pub shares: Uint128,
    pub deposited_luna: Uint128,
    pub pending_deepstate: Uint128,
    /// uluna of this user that is still delegated.
    pub yielding: Uint128,
    /// Staking yield assigned to this user that has not been bought yet.
    pub unconverted_uluna: Uint128,
    /// Stored backlog: epochs not yet written into this checkpoint. Not the count omitted from this response.
    /// This response already folds at most 32 of those epochs into `pending_deepstate` and `unconverted_uluna`.
    /// Those two numbers are short only when `epochs_behind` is greater than 32.
    /// A non-zero value at or below 32 still means the pending figures are complete.
    pub epochs_behind: u64,
    pub queued: Vec<QueuedResponse>,
    pub unbondings: Vec<UnbondingResponse>,
}

#[cw_serde]
pub struct PendingRewardsResponse {
    pub pending_deepstate: Uint128,
}

#[cw_serde]
pub struct UnbondingsResponse {
    pub unbondings: Vec<UnbondingResponse>,
}
