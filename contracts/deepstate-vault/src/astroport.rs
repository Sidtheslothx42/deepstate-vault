use cosmwasm_schema::{cw_serde, QueryResponses};
use cosmwasm_std::{Decimal, Uint128};

use crate::error::ContractError;
use crate::math::LUNA_DENOM;

/// Astroport asset identifier. Field names match the pair and router JSON.
#[cw_serde]
pub enum AssetInfo {
    Token { contract_addr: String },
    NativeToken { denom: String },
}

#[cw_serde]
pub struct Asset {
    pub info: AssetInfo,
    pub amount: Uint128,
}

#[cw_serde]
pub enum SwapOperation {
    AstroSwap {
        offer_asset_info: AssetInfo,
        ask_asset_info: AssetInfo,
    },
    PoolSwap {
        pool: String,
        offer_asset_info: AssetInfo,
        ask_asset_info: AssetInfo,
    },
}

impl SwapOperation {
    pub fn offer(&self) -> &AssetInfo {
        match self {
            Self::AstroSwap {
                offer_asset_info, ..
            }
            | Self::PoolSwap {
                offer_asset_info, ..
            } => offer_asset_info,
        }
    }

    pub fn ask(&self) -> &AssetInfo {
        match self {
            Self::AstroSwap { ask_asset_info, .. } | Self::PoolSwap { ask_asset_info, .. } => {
                ask_asset_info
            }
        }
    }
}

#[cw_serde]
pub enum PairExecuteMsg {
    Swap {
        offer_asset: Asset,
        ask_asset_info: Option<AssetInfo>,
        belief_price: Option<Decimal>,
        max_spread: Option<Decimal>,
        #[serde(skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
}

#[cw_serde]
#[derive(QueryResponses)]
pub enum PairQueryMsg {
    #[returns(PairInfoResponse)]
    Pair {},
    #[returns(SimulationResponse)]
    Simulation { offer_asset: Asset },
    #[returns(CumulativePricesResponse)]
    CumulativePrices {},
}

#[cw_serde]
pub struct PairInfoResponse {
    pub asset_infos: Vec<AssetInfo>,
}

#[cw_serde]
pub struct SimulationResponse {
    pub return_amount: Uint128,
}

#[cw_serde]
pub struct CumulativePricesResponse {
    pub assets: Vec<Asset>,
    pub total_share: Uint128,
    /// `(offer, ask, cumulative)` where cumulative is ask-per-offer, scaled by 10^6, summed over seconds.
    pub cumulative_prices: Vec<(AssetInfo, AssetInfo, Uint128)>,
}

#[cw_serde]
pub enum RouterExecuteMsg {
    ExecuteSwapOperations {
        operations: Vec<SwapOperation>,
        minimum_receive: Uint128,
        #[serde(skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
}

#[cw_serde]
#[derive(QueryResponses)]
pub enum RouterQueryMsg {
    #[returns(SimulateSwapOperationsResponse)]
    SimulateSwapOperations {
        offer_amount: Uint128,
        operations: Vec<SwapOperation>,
    },
}

#[cw_serde]
pub struct SimulateSwapOperationsResponse {
    pub amount: Uint128,
}

#[cw_serde]
pub enum Cw20ExecuteMsg {
    Transfer { recipient: String, amount: Uint128 },
}

#[cw_serde]
#[derive(QueryResponses)]
pub enum Cw20QueryMsg {
    #[returns(BalanceResponse)]
    Balance { address: String },
}

#[cw_serde]
pub struct BalanceResponse {
    pub balance: Uint128,
}

pub fn validate_route(ops: &[SwapOperation], deepstate: &str) -> Result<(), ContractError> {
    let Some(first) = ops.first() else {
        return Err(ContractError::InvalidRoute);
    };
    match first.offer() {
        AssetInfo::NativeToken { denom } if denom == LUNA_DENOM => {}
        _ => return Err(ContractError::InvalidRoute),
    }
    match ops.last().unwrap().ask() {
        AssetInfo::Token { contract_addr } if contract_addr == deepstate => Ok(()),
        _ => Err(ContractError::InvalidRoute),
    }
}

pub fn pool_matches(infos: &[AssetInfo], deepstate: &str) -> bool {
    if infos.len() != 2 {
        return false;
    }
    let luna = infos.iter().any(|info| {
        matches!(info, AssetInfo::NativeToken { denom } if denom == LUNA_DENOM)
    });
    let token = infos.iter().any(|info| {
        matches!(info, AssetInfo::Token { contract_addr } if contract_addr == deepstate)
    });
    luna && token
}
