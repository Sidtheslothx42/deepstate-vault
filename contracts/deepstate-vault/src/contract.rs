//! Stake deposited `uluna` with one validator and stream the rewards out as DeepState.
//!
//! Principal and rewards share one bank balance, so they are separated by how
//! the coins arrived. An undelegate increases `principal_liability` immediately.
//! Only the balance increase inside `WithdrawDelegatorReward` increases
//! `reward_float`. Harvest spends the float, and never spends the balance below
//! the liability. `withdraw_unbonded` pays the owner of those entries and cannot
//! be paid from the float.

use cosmwasm_std::{
    coin, to_json_binary, BankMsg, CosmosMsg, Decimal, Deps, DepsMut, Env, Event, MessageInfo,
    Reply, Response, StakingMsg, StdError, StdResult, Storage, SubMsg, SubMsgResult, Uint128,
    Uint256, WasmMsg,
};
use cw2::set_contract_version;

use crate::astroport::{
    pool_matches, validate_route, Asset, AssetInfo, BalanceResponse, Cw20ExecuteMsg, Cw20QueryMsg,
    PairExecuteMsg, PairInfoResponse, PairQueryMsg, RouterExecuteMsg, RouterQueryMsg,
    SimulateSwapOperationsResponse, SimulationResponse, SwapOperation,
};
use crate::error::ContractError;
use crate::math::{
    credit_index, luna_for_shares, pending_rewards, shares_for_deposit, split_fee,
    DEFAULT_UNBONDING_PERIOD, LUNA_DENOM, MAX_FEE_BPS, MAX_UNBONDINGS_PER_USER,
    MAX_UNBONDING_PERIOD,
};
use crate::msg::{
    ConfigResponse, ExecuteMsg, InstantiateMsg, PendingRewardsResponse, QueryMsg, StateResponse,
    UnbondingResponse, UnbondingsResponse, UserResponse,
};
use crate::state::{
    Config, Unbonding, UserStake, VaultState, CONFIG, HARVEST_LOCK, LIQUID_RESERVED,
    MATURED_CURSOR, NEXT_UNBONDING_ID, PRECLAIM_BALANCE, PRINCIPAL_LIABILITY, REWARD_FLOAT, STATE,
    UNBONDINGS, USERS, USER_UNBONDINGS,
};

const CONTRACT_NAME: &str = "crates.io:deepstate-vault";
const CONTRACT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CLAIM_REPLY_ID: u64 = 1;
const SWAP_REPLY_ID: u64 = 2;

#[cfg_attr(not(feature = "library"), cosmwasm_std::entry_point)]
pub fn instantiate(
    deps: DepsMut,
    _env: Env,
    _info: MessageInfo,
    msg: InstantiateMsg,
) -> Result<Response, ContractError> {
    set_contract_version(deps.storage, CONTRACT_NAME, CONTRACT_VERSION)?;
    let config = build_config(deps.as_ref(), msg)?;
    CONFIG.save(deps.storage, &config)?;
    STATE.save(
        deps.storage,
        &VaultState {
            total_shares: Uint128::zero(),
            reward_index: Uint256::zero(),
            total_deepstate_indexed: Uint128::zero(),
            total_deepstate_claimed: Uint128::zero(),
        },
    )?;
    NEXT_UNBONDING_ID.save(deps.storage, &0)?;
    MATURED_CURSOR.save(deps.storage, &0)?;
    LIQUID_RESERVED.save(deps.storage, &Uint128::zero())?;
    PRINCIPAL_LIABILITY.save(deps.storage, &Uint128::zero())?;
    REWARD_FLOAT.save(deps.storage, &Uint128::zero())?;
    PRECLAIM_BALANCE.save(deps.storage, &Uint128::zero())?;
    HARVEST_LOCK.save(deps.storage, &false)?;

    Ok(Response::new()
        .add_attribute("action", "instantiate")
        .add_attribute("validator", config.validator)
        .add_attribute("team_fee_bps", config.team_fee_bps.to_string())
        .add_attribute("treasury", config.treasury))
}

#[cfg_attr(not(feature = "library"), cosmwasm_std::entry_point)]
pub fn execute(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    msg: ExecuteMsg,
) -> Result<Response, ContractError> {
    match msg {
        ExecuteMsg::Deposit {} => execute_deposit(deps, env, info),
        ExecuteMsg::Withdraw { shares } => execute_withdraw(deps, env, info, shares),
        ExecuteMsg::WithdrawUnbonded {} => execute_withdraw_unbonded(deps, env, info),
        ExecuteMsg::Harvest {} => execute_harvest(deps, env, info),
        ExecuteMsg::Claim {} => execute_claim(deps, env, info),
        ExecuteMsg::UpdateConfig {
            treasury,
            team_fee_bps,
            astroport_pool,
            astroport_router,
            swap_operations,
            use_direct_pool,
            max_spread,
            min_harvest,
            deposits_paused,
            withdrawals_paused,
            harvest_paused,
        } => execute_update_config(
            deps,
            info,
            treasury,
            team_fee_bps,
            astroport_pool,
            astroport_router,
            swap_operations,
            use_direct_pool.unwrap_or(false),
            max_spread,
            min_harvest,
            deposits_paused,
            withdrawals_paused,
            harvest_paused,
        ),
        ExecuteMsg::UpdateAdmin { admin } => execute_update_admin(deps, info, admin),
        ExecuteMsg::AcknowledgeShortfall { id, new_amount } => {
            execute_acknowledge_shortfall(deps, env, info, id, new_amount)
        }
    }
}

#[cfg_attr(not(feature = "library"), cosmwasm_std::entry_point)]
pub fn reply(deps: DepsMut, env: Env, msg: Reply) -> Result<Response, ContractError> {
    match msg.id {
        CLAIM_REPLY_ID => after_claim(deps, env, msg),
        SWAP_REPLY_ID => after_swap(deps, env),
        id => Err(ContractError::UnknownReply { id }),
    }
}

#[cfg_attr(not(feature = "library"), cosmwasm_std::entry_point)]
pub fn query(deps: Deps, env: Env, msg: QueryMsg) -> StdResult<cosmwasm_std::Binary> {
    match msg {
        QueryMsg::Config {} => to_json_binary(&query_config(deps)?),
        QueryMsg::State {} => to_json_binary(&query_state(deps, env)?),
        QueryMsg::User { address } => to_json_binary(&query_user(deps, env, address)?),
        QueryMsg::PendingRewards { address } => {
            to_json_binary(&PendingRewardsResponse {
                pending_deepstate: query_user(deps, env, address)?.pending_deepstate,
            })
        }
        QueryMsg::Unbondings { address } => to_json_binary(&UnbondingsResponse {
            unbondings: query_user(deps, env, address)?.unbondings,
        }),
    }
}

#[cfg_attr(not(feature = "library"), cosmwasm_std::entry_point)]
pub fn migrate(
    deps: DepsMut,
    _env: Env,
    _msg: crate::msg::MigrateMsg,
) -> Result<Response, ContractError> {
    let stored = cw2::ensure_from_older_version(deps.storage, CONTRACT_NAME, CONTRACT_VERSION)?;
    Ok(Response::new()
        .add_attribute("action", "migrate")
        .add_attribute("from", stored.to_string()))
}

fn execute_deposit(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
) -> Result<Response, ContractError> {
    let config = CONFIG.load(deps.storage)?;
    if config.deposits_paused {
        return Err(ContractError::DepositsPaused);
    }
    let amount = must_pay_uluna(&info)?;
    accrue_matured(deps.storage, env.block.time.seconds())?;

    let mut state = STATE.load(deps.storage)?;
    let delegated = delegated_amount(deps.as_ref(), &env.contract.address, &config.validator)?;
    let minted = shares_for_deposit(amount, state.total_shares, delegated).map_err(|err| {
        if err.to_string().contains("fully slashed") {
            ContractError::FullySlashed
        } else if err.to_string().contains("too small") {
            ContractError::DepositTooSmall
        } else {
            ContractError::Std(err)
        }
    })?;

    let mut user = load_user(deps.storage, &info.sender)?;
    settle(&mut user, state.reward_index)?;
    user.shares = user.shares.checked_add(minted)?;
    USERS.save(deps.storage, &info.sender, &user)?;

    state.total_shares = state.total_shares.checked_add(minted)?;
    STATE.save(deps.storage, &state)?;

    Ok(Response::new()
        .add_message(CosmosMsg::Staking(StakingMsg::Delegate {
            validator: config.validator,
            amount: coin(amount.u128(), LUNA_DENOM),
        }))
        .add_event(
            Event::new("deposit")
                .add_attribute("user", info.sender)
                .add_attribute("uluna", amount)
                .add_attribute("shares", minted)
                .add_attribute("total_shares", state.total_shares),
        ))
}

fn execute_withdraw(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    shares: Uint128,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let config = CONFIG.load(deps.storage)?;
    if config.withdrawals_paused {
        return Err(ContractError::WithdrawalsPaused);
    }
    if shares.is_zero() {
        return Err(ContractError::ZeroAmount);
    }
    accrue_matured(deps.storage, env.block.time.seconds())?;

    let mut state = STATE.load(deps.storage)?;
    let mut user = load_user(deps.storage, &info.sender)?;
    if shares > user.shares {
        return Err(ContractError::InsufficientShares);
    }

    settle(&mut user, state.reward_index)?;
    let supply_before = state.total_shares;
    let delegated = delegated_amount(deps.as_ref(), &env.contract.address, &config.validator)?;
    let luna = luna_for_shares(shares, supply_before, delegated)?;
    if luna.is_zero() {
        return Err(ContractError::ZeroAmount);
    }

    user.shares = user.shares.checked_sub(shares)?;
    state.total_shares = state.total_shares.checked_sub(shares)?;
    USERS.save(deps.storage, &info.sender, &user)?;
    STATE.save(deps.storage, &state)?;

    let mut ids = USER_UNBONDINGS
        .may_load(deps.storage, &info.sender)?
        .unwrap_or_default();
    if ids.len() >= MAX_UNBONDINGS_PER_USER {
        return Err(ContractError::TooManyUnbondings);
    }
    let id = NEXT_UNBONDING_ID.load(deps.storage)?;
    let completion = env
        .block
        .time
        .seconds()
        .checked_add(config.unbonding_period)
        .ok_or_else(|| StdError::msg("unbonding time overflow"))?;
    UNBONDINGS.save(
        deps.storage,
        id,
        &Unbonding {
            id,
            owner: info.sender.clone(),
            amount: luna,
            completion_time: completion,
        },
    )?;
    ids.push(id);
    USER_UNBONDINGS.save(deps.storage, &info.sender, &ids)?;
    NEXT_UNBONDING_ID.save(deps.storage, &(id + 1))?;
    let liability = PRINCIPAL_LIABILITY.load(deps.storage)?;
    PRINCIPAL_LIABILITY.save(deps.storage, &liability.checked_add(luna)?)?;

    Ok(Response::new()
        .add_message(CosmosMsg::Staking(StakingMsg::Undelegate {
            validator: config.validator,
            amount: coin(luna.u128(), LUNA_DENOM),
        }))
        .add_event(
            Event::new("withdraw")
                .add_attribute("user", info.sender)
                .add_attribute("shares", shares)
                .add_attribute("uluna", luna)
                .add_attribute("completion_time", completion.to_string())
                .add_attribute("unbonding_id", id.to_string()),
        ))
}

fn execute_withdraw_unbonded(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let now = env.block.time.seconds();
    accrue_matured(deps.storage, now)?;

    let ids = USER_UNBONDINGS
        .may_load(deps.storage, &info.sender)?
        .unwrap_or_default();
    let mut still = Vec::new();
    let mut owed = Uint128::zero();
    let mut releasing = Vec::new();
    for id in ids {
        let entry = UNBONDINGS.load(deps.storage, id)?;
        if entry.owner != info.sender {
            return Err(ContractError::Unauthorized);
        }
        if entry.completion_time <= now {
            owed = owed.checked_add(entry.amount)?;
            releasing.push(id);
        } else {
            still.push(id);
        }
    }
    if owed.is_zero() {
        return Err(ContractError::NothingToRelease);
    }

    let balance = uluna_balance(deps.as_ref(), &env.contract.address)?;
    let reserved = LIQUID_RESERVED.load(deps.storage)?;
    let float = REWARD_FLOAT.load(deps.storage)?;
    // Rewards stay in the float. What remains is principal (and donations).
    let principal_cash = balance.saturating_sub(float);
    let available = min_u128(principal_cash, reserved);
    if available < owed {
        return Err(ContractError::UnbondingNotReleased);
    }

    for id in &releasing {
        UNBONDINGS.remove(deps.storage, *id);
    }
    LIQUID_RESERVED.save(deps.storage, &reserved.checked_sub(owed)?)?;
    let liability = PRINCIPAL_LIABILITY.load(deps.storage)?;
    PRINCIPAL_LIABILITY.save(deps.storage, &liability.checked_sub(owed)?)?;
    USER_UNBONDINGS.save(deps.storage, &info.sender, &still)?;

    Ok(Response::new()
        .add_message(BankMsg::Send {
            to_address: info.sender.to_string(),
            amount: vec![coin(owed.u128(), LUNA_DENOM)],
        })
        .add_event(
            Event::new("withdraw_unbonded")
                .add_attribute("user", info.sender)
                .add_attribute("uluna", owed),
        ))
}

fn execute_harvest(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let config = CONFIG.load(deps.storage)?;
    if config.harvest_paused {
        return Err(ContractError::HarvestPaused);
    }
    if HARVEST_LOCK.load(deps.storage)? {
        return Err(ContractError::HarvestInProgress);
    }
    accrue_matured(deps.storage, env.block.time.seconds())?;
    let pending = staking_rewards(deps.as_ref(), &env.contract.address, &config.validator)?;
    if pending.is_zero() {
        return distribute_liquid_rewards(deps, env);
    }
    let snapshot = uluna_balance(deps.as_ref(), &env.contract.address)?;
    PRECLAIM_BALANCE.save(deps.storage, &snapshot)?;
    HARVEST_LOCK.save(deps.storage, &true)?;

    Ok(Response::new()
        .add_submessage(SubMsg::reply_on_success(
            CosmosMsg::Distribution(cosmwasm_std::DistributionMsg::WithdrawDelegatorReward {
                validator: config.validator,
            }),
            CLAIM_REPLY_ID,
        ))
        .add_event(
            Event::new("harvest")
                .add_attribute("stage", "claim")
                .add_attribute("caller", info.sender),
        ))
}

fn after_claim(mut deps: DepsMut, env: Env, msg: Reply) -> Result<Response, ContractError> {
    if let SubMsgResult::Err(err) = msg.result {
        HARVEST_LOCK.save(deps.storage, &false)?;
        return Err(StdError::msg(err).into());
    }
    credit_claimed_rewards(deps.branch(), &env)?;
    distribute_liquid_rewards(deps, env)
}

/// The claim submessage is the only path that may enlarge the reward float.
/// Unbonding credits land in a bank begin-blocker, outside this delta, so they
/// cannot become harvestable.
fn credit_claimed_rewards(deps: DepsMut, env: &Env) -> Result<(), ContractError> {
    let before = PRECLAIM_BALANCE.load(deps.storage)?;
    let now = uluna_balance(deps.as_ref(), &env.contract.address)?;
    let incoming = now.saturating_sub(before);
    if incoming.is_zero() {
        return Ok(());
    }
    let float = REWARD_FLOAT.load(deps.storage)?.checked_add(incoming)?;
    REWARD_FLOAT.save(deps.storage, &float)?;
    Ok(())
}

fn distribute_liquid_rewards(deps: DepsMut, env: Env) -> Result<Response, ContractError> {
    let config = CONFIG.load(deps.storage)?;
    let balance = uluna_balance(deps.as_ref(), &env.contract.address)?;
    let principal = PRINCIPAL_LIABILITY.load(deps.storage)?;
    let float = REWARD_FLOAT.load(deps.storage)?;
    let gross = min_u128(float, balance.saturating_sub(principal));

    if gross < config.min_harvest || gross.is_zero() {
        HARVEST_LOCK.save(deps.storage, &false)?;
        return Ok(Response::new().add_event(
            Event::new("harvest")
                .add_attribute("stage", "skipped")
                .add_attribute("gross", gross)
                .add_attribute("reward_float", float)
                .add_attribute("principal_liability", principal)
                .add_attribute("min_harvest", config.min_harvest),
        ));
    }

    let (fee, swap_amount) = split_fee(gross, config.team_fee_bps)?;
    REWARD_FLOAT.save(deps.storage, &float.checked_sub(gross)?)?;
    let mut response = Response::new().add_event(
        Event::new("harvest")
            .add_attribute("stage", "swap")
            .add_attribute("gross", gross)
            .add_attribute("fee", fee)
            .add_attribute("swap_amount", swap_amount)
            .add_attribute("principal_liability", principal),
    );

    if !fee.is_zero() {
        response = response.add_message(BankMsg::Send {
            to_address: config.treasury.to_string(),
            amount: vec![coin(fee.u128(), LUNA_DENOM)],
        });
    }

    if swap_amount.is_zero() {
        HARVEST_LOCK.save(deps.storage, &false)?;
        return Ok(response);
    }

    let swap = build_swap(deps.as_ref(), &config, swap_amount, &env.contract.address)?;
    Ok(response.add_submessage(SubMsg::reply_on_success(swap, SWAP_REPLY_ID)))
}

fn after_swap(deps: DepsMut, env: Env) -> Result<Response, ContractError> {
    HARVEST_LOCK.save(deps.storage, &false)?;
    let config = CONFIG.load(deps.storage)?;
    let balance = cw20_balance(deps.as_ref(), &config.deepstate_token, &env.contract.address)?;
    let mut state = STATE.load(deps.storage)?;
    let outstanding = state
        .total_deepstate_indexed
        .checked_sub(state.total_deepstate_claimed)?;
    let received = balance.saturating_sub(outstanding);
    if received.is_zero() {
        return Ok(Response::new().add_event(
            Event::new("swap").add_attribute("deepstate_out", "0"),
        ));
    }

    if state.total_shares.is_zero() {
        return Ok(Response::new()
            .add_message(transfer_deepstate(
                &config.deepstate_token,
                &config.treasury,
                received,
            )?)
            .add_event(
                Event::new("swap")
                    .add_attribute("deepstate_out", received)
                    .add_attribute("recipient", config.treasury)
                    .add_attribute("reason", "no_shareholders"),
            ));
    }

    state.reward_index = credit_index(state.reward_index, state.total_shares, received)?;
    state.total_deepstate_indexed = state.total_deepstate_indexed.checked_add(received)?;
    STATE.save(deps.storage, &state)?;

    Ok(Response::new().add_event(
        Event::new("swap")
            .add_attribute("deepstate_out", received)
            .add_attribute("reward_index", state.reward_index)
            .add_attribute("total_shares", state.total_shares),
    ))
}

fn execute_claim(
    deps: DepsMut,
    _env: Env,
    info: MessageInfo,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let config = CONFIG.load(deps.storage)?;
    let mut state = STATE.load(deps.storage)?;
    let mut user = load_user(deps.storage, &info.sender)?;
    let pending = pending_rewards(user.shares, user.index, state.reward_index, user.pending)?;
    if pending.is_zero() {
        return Err(ContractError::NothingToClaim);
    }
    user.pending = Uint128::zero();
    user.index = state.reward_index;
    state.total_deepstate_claimed = state.total_deepstate_claimed.checked_add(pending)?;
    USERS.save(deps.storage, &info.sender, &user)?;
    STATE.save(deps.storage, &state)?;

    Ok(Response::new()
        .add_message(transfer_deepstate(
            &config.deepstate_token,
            &info.sender,
            pending,
        )?)
        .add_event(
            Event::new("claim")
                .add_attribute("user", info.sender)
                .add_attribute("deepstate", pending),
        ))
}

fn execute_update_admin(
    deps: DepsMut,
    info: MessageInfo,
    admin: String,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let mut config = CONFIG.load(deps.storage)?;
    only_admin(&info, &config)?;
    config.admin = deps.api.addr_validate(&admin)?;
    CONFIG.save(deps.storage, &config)?;
    Ok(Response::new()
        .add_attribute("action", "update_admin")
        .add_attribute("admin", config.admin))
}

#[allow(clippy::too_many_arguments)]
fn execute_update_config(
    deps: DepsMut,
    info: MessageInfo,
    treasury: Option<String>,
    team_fee_bps: Option<u16>,
    astroport_pool: Option<String>,
    astroport_router: Option<String>,
    swap_operations: Option<Vec<SwapOperation>>,
    use_direct_pool: bool,
    max_spread: Option<Decimal>,
    min_harvest: Option<Uint128>,
    deposits_paused: Option<bool>,
    withdrawals_paused: Option<bool>,
    harvest_paused: Option<bool>,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let mut config = CONFIG.load(deps.storage)?;
    only_admin(&info, &config)?;

    if let Some(treasury) = treasury {
        config.treasury = deps.api.addr_validate(&treasury)?;
    }
    if let Some(fee) = team_fee_bps {
        validate_fee(fee)?;
        config.team_fee_bps = fee;
    }
    if let Some(spread) = max_spread {
        validate_spread(spread)?;
        config.max_spread = spread;
    }
    if let Some(min_harvest) = min_harvest {
        config.min_harvest = min_harvest;
    }
    if let Some(paused) = deposits_paused {
        config.deposits_paused = paused;
    }
    if let Some(paused) = withdrawals_paused {
        config.withdrawals_paused = paused;
    }
    if let Some(paused) = harvest_paused {
        config.harvest_paused = paused;
    }
    if let Some(pool) = astroport_pool {
        config.astroport_pool = deps.api.addr_validate(&pool)?;
    }
    if use_direct_pool {
        config.astroport_router = None;
        config.swap_operations.clear();
    } else {
        if let Some(router) = astroport_router {
            config.astroport_router = Some(deps.api.addr_validate(&router)?);
        }
        if let Some(ops) = swap_operations {
            config.swap_operations = ops;
        }
    }

    validate_swap_config(deps.as_ref(), &config)?;
    CONFIG.save(deps.storage, &config)?;

    Ok(Response::new()
        .add_attribute("action", "update_config")
        .add_attribute("team_fee_bps", config.team_fee_bps.to_string())
        .add_attribute("treasury", config.treasury))
}

fn execute_acknowledge_shortfall(
    deps: DepsMut,
    _env: Env,
    info: MessageInfo,
    id: u64,
    new_amount: Uint128,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let config = CONFIG.load(deps.storage)?;
    only_admin(&info, &config)?;

    let mut entry = UNBONDINGS
        .may_load(deps.storage, id)?
        .ok_or(ContractError::UnbondingNotFound)?;
    if new_amount >= entry.amount {
        return Err(ContractError::InvalidShortfall);
    }
    let diff = entry.amount.checked_sub(new_amount)?;
    let cursor = MATURED_CURSOR.load(deps.storage)?;
    if id < cursor {
        let reserved = LIQUID_RESERVED.load(deps.storage)?;
        LIQUID_RESERVED.save(deps.storage, &reserved.checked_sub(diff)?)?;
    }
    let liability = PRINCIPAL_LIABILITY.load(deps.storage)?;
    PRINCIPAL_LIABILITY.save(deps.storage, &liability.checked_sub(diff)?)?;

    if new_amount.is_zero() {
        UNBONDINGS.remove(deps.storage, id);
        let mut ids = USER_UNBONDINGS
            .may_load(deps.storage, &entry.owner)?
            .unwrap_or_default();
        ids.retain(|open| *open != id);
        USER_UNBONDINGS.save(deps.storage, &entry.owner, &ids)?;
    } else {
        entry.amount = new_amount;
        UNBONDINGS.save(deps.storage, id, &entry)?;
    }

    Ok(Response::new()
        .add_attribute("action", "acknowledge_shortfall")
        .add_attribute("unbonding_id", id.to_string())
        .add_attribute("new_amount", new_amount)
        .add_attribute("written_off", diff))
}

fn query_config(deps: Deps) -> StdResult<ConfigResponse> {
    let config = CONFIG.load(deps.storage)?;
    Ok(ConfigResponse {
        admin: config.admin.into(),
        treasury: config.treasury.into(),
        validator: config.validator,
        deepstate_token: config.deepstate_token.into(),
        astroport_pool: config.astroport_pool.into(),
        astroport_router: config.astroport_router.map(Into::into),
        swap_operations: config.swap_operations,
        team_fee_bps: config.team_fee_bps,
        max_spread: config.max_spread,
        min_harvest: config.min_harvest,
        unbonding_period: config.unbonding_period,
        deposits_paused: config.deposits_paused,
        withdrawals_paused: config.withdrawals_paused,
        harvest_paused: config.harvest_paused,
    })
}

fn query_state(deps: Deps, env: Env) -> StdResult<StateResponse> {
    let config = CONFIG.load(deps.storage)?;
    let state = STATE.load(deps.storage)?;
    let delegated = delegated_amount(deps, &env.contract.address, &config.validator)?;
    let reserved = LIQUID_RESERVED.load(deps.storage)?;
    let principal = PRINCIPAL_LIABILITY.load(deps.storage)?;
    let float = REWARD_FLOAT.load(deps.storage)?;
    let balance = uluna_balance(deps, &env.contract.address)?;
    let deepstate = cw20_balance(deps, &config.deepstate_token, &env.contract.address)?;
    Ok(StateResponse {
        total_shares: state.total_shares,
        total_delegated: delegated,
        reward_index: state.reward_index,
        total_deepstate_indexed: state.total_deepstate_indexed,
        total_deepstate_claimed: state.total_deepstate_claimed,
        deepstate_unclaimed: state
            .total_deepstate_indexed
            .checked_sub(state.total_deepstate_claimed)?,
        liquid_reserved: reserved,
        principal_liability: principal,
        reward_float: float,
        uluna_balance: balance,
        harvestable_uluna: min_u128(float, balance.saturating_sub(principal)),
        deepstate_balance: deepstate,
    })
}

fn query_user(deps: Deps, env: Env, address: String) -> StdResult<UserResponse> {
    let config = CONFIG.load(deps.storage)?;
    let state = STATE.load(deps.storage)?;
    let addr = deps.api.addr_validate(&address)?;
    let user = load_user(deps.storage, &addr)?;
    let pending = pending_rewards(user.shares, user.index, state.reward_index, user.pending)?;
    let delegated = delegated_amount(deps, &env.contract.address, &config.validator)?;
    let deposited = if user.shares.is_zero() || state.total_shares.is_zero() {
        Uint128::zero()
    } else {
        luna_for_shares(user.shares, state.total_shares, delegated)?
    };
    let now = env.block.time.seconds();
    Ok(UserResponse {
        shares: user.shares,
        deposited_luna: deposited,
        pending_deepstate: pending,
        unbondings: user_unbondings(deps.storage, &addr, now)?,
    })
}

fn build_config(deps: Deps, msg: InstantiateMsg) -> Result<Config, ContractError> {
    validate_validator(&msg.validator)?;
    validate_fee(msg.team_fee_bps)?;
    validate_spread(msg.max_spread)?;
    let unbonding_period = msg.unbonding_period.unwrap_or(DEFAULT_UNBONDING_PERIOD);
    if unbonding_period == 0 || unbonding_period > MAX_UNBONDING_PERIOD {
        return Err(ContractError::InvalidUnbondingPeriod);
    }

    let config = Config {
        admin: deps.api.addr_validate(&msg.admin)?,
        treasury: deps.api.addr_validate(&msg.treasury)?,
        validator: msg.validator,
        deepstate_token: deps.api.addr_validate(&msg.deepstate_token)?,
        astroport_pool: deps.api.addr_validate(&msg.astroport_pool)?,
        astroport_router: msg
            .astroport_router
            .as_deref()
            .map(|addr| deps.api.addr_validate(addr))
            .transpose()?,
        swap_operations: msg.swap_operations.unwrap_or_default(),
        team_fee_bps: msg.team_fee_bps,
        max_spread: msg.max_spread,
        min_harvest: msg.min_harvest,
        unbonding_period,
        deposits_paused: false,
        withdrawals_paused: false,
        harvest_paused: false,
    };
    validate_swap_config(deps, &config)?;
    Ok(config)
}

fn validate_swap_config(deps: Deps, config: &Config) -> Result<(), ContractError> {
    let direct = config.swap_operations.is_empty();
    match (&config.astroport_router, direct) {
        (None, true) => assert_direct_pool(deps, &config.astroport_pool, &config.deepstate_token),
        (Some(_), false) => {
            validate_route(&config.swap_operations, config.deepstate_token.as_str())
        }
        _ => Err(ContractError::InvalidRouteConfig),
    }
}

fn assert_direct_pool(deps: Deps, pool: &cosmwasm_std::Addr, token: &cosmwasm_std::Addr) -> Result<(), ContractError> {
    let info: PairInfoResponse = deps
        .querier
        .query_wasm_smart(pool, &PairQueryMsg::Pair {})?;
    if pool_matches(&info.asset_infos, token.as_str()) {
        Ok(())
    } else {
        Err(ContractError::InvalidPool)
    }
}

fn build_swap(
    deps: Deps,
    config: &Config,
    amount: Uint128,
    recipient: &cosmwasm_std::Addr,
) -> Result<CosmosMsg, ContractError> {
    let funds = vec![coin(amount.u128(), LUNA_DENOM)];
    if config.swap_operations.is_empty() {
        let offer = Asset {
            info: AssetInfo::NativeToken {
                denom: LUNA_DENOM.to_string(),
            },
            amount,
        };
        let sim: SimulationResponse = deps.querier.query_wasm_smart(
            &config.astroport_pool,
            &PairQueryMsg::Simulation {
                offer_asset: offer.clone(),
            },
        )?;
        if sim.return_amount.is_zero() {
            return Err(ContractError::NoLiquidity);
        }
        let msg = PairExecuteMsg::Swap {
            offer_asset: offer,
            ask_asset_info: Some(AssetInfo::Token {
                contract_addr: config.deepstate_token.to_string(),
            }),
            belief_price: Some(Decimal::from_ratio(amount, sim.return_amount)),
            max_spread: Some(config.max_spread),
            to: None,
        };
        Ok(WasmMsg::Execute {
            contract_addr: config.astroport_pool.to_string(),
            msg: to_json_binary(&msg)?,
            funds,
        }
        .into())
    } else {
        let router = config
            .astroport_router
            .as_ref()
            .ok_or(ContractError::InvalidRouteConfig)?;
        let sim: SimulateSwapOperationsResponse = deps.querier.query_wasm_smart(
            router,
            &RouterQueryMsg::SimulateSwapOperations {
                offer_amount: amount,
                operations: config.swap_operations.clone(),
            },
        )?;
        if sim.amount.is_zero() {
            return Err(ContractError::NoLiquidity);
        }
        let msg = RouterExecuteMsg::ExecuteSwapOperations {
            operations: config.swap_operations.clone(),
            minimum_receive: min_receive(sim.amount, config.max_spread)?,
            to: Some(recipient.to_string()),
        };
        Ok(WasmMsg::Execute {
            contract_addr: router.to_string(),
            msg: to_json_binary(&msg)?,
            funds,
        }
        .into())
    }
}

fn min_receive(return_amount: Uint128, max_spread: Decimal) -> Result<Uint128, ContractError> {
    let keep = Decimal::one()
        .checked_sub(max_spread)
        .map_err(|_| ContractError::SpreadTooHigh)?;
    return_amount
        .checked_multiply_ratio(keep.atomics(), Decimal::one().atomics())
        .map_err(|err| StdError::msg(err.to_string()).into())
}

fn transfer_deepstate(
    token: &cosmwasm_std::Addr,
    to: &cosmwasm_std::Addr,
    amount: Uint128,
) -> StdResult<WasmMsg> {
    Ok(WasmMsg::Execute {
        contract_addr: token.to_string(),
        msg: to_json_binary(&Cw20ExecuteMsg::Transfer {
            recipient: to.to_string(),
            amount,
        })?,
        funds: vec![],
    })
}

fn accrue_matured(storage: &mut dyn Storage, now: u64) -> StdResult<()> {
    let mut cursor = MATURED_CURSOR.load(storage)?;
    let next_id = NEXT_UNBONDING_ID.load(storage)?;
    let mut reserved = LIQUID_RESERVED.load(storage)?;
    while cursor < next_id {
        match UNBONDINGS.may_load(storage, cursor)? {
            Some(entry) if entry.completion_time > now => break,
            Some(entry) => {
                reserved = reserved.checked_add(entry.amount)?;
                cursor += 1;
            }
            None => cursor += 1,
        }
    }
    MATURED_CURSOR.save(storage, &cursor)?;
    LIQUID_RESERVED.save(storage, &reserved)?;
    Ok(())
}

fn user_unbondings(storage: &dyn Storage, owner: &cosmwasm_std::Addr, now: u64) -> StdResult<Vec<UnbondingResponse>> {
    let ids = USER_UNBONDINGS
        .may_load(storage, owner)?
        .unwrap_or_default();
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let entry = UNBONDINGS.load(storage, id)?;
        rows.push(UnbondingResponse {
            id: entry.id,
            amount: entry.amount,
            completion_time: entry.completion_time,
            matured: entry.completion_time <= now,
        });
    }
    Ok(rows)
}

fn load_user(storage: &dyn Storage, owner: &cosmwasm_std::Addr) -> StdResult<UserStake> {
    Ok(USERS.may_load(storage, owner)?.unwrap_or(UserStake {
        shares: Uint128::zero(),
        index: Uint256::zero(),
        pending: Uint128::zero(),
    }))
}

fn settle(user: &mut UserStake, global_index: Uint256) -> StdResult<()> {
    user.pending = pending_rewards(user.shares, user.index, global_index, user.pending)?;
    user.index = global_index;
    Ok(())
}

fn to_u128(amount: Uint256) -> StdResult<Uint128> {
    Uint128::try_from(amount).map_err(StdError::msg)
}

fn staking_rewards(
    deps: Deps,
    delegator: &cosmwasm_std::Addr,
    validator: &str,
) -> StdResult<Uint128> {
    let Some(delegation) = deps.querier.query_delegation(delegator, validator)? else {
        return Ok(Uint128::zero());
    };
    let amount = delegation
        .accumulated_rewards
        .into_iter()
        .find(|reward| reward.denom == LUNA_DENOM)
        .map(|reward| reward.amount)
        .unwrap_or_default();
    to_u128(amount)
}

fn delegated_amount(
    deps: Deps,
    delegator: &cosmwasm_std::Addr,
    validator: &str,
) -> StdResult<Uint128> {
    match deps.querier.query_delegation(delegator, validator)? {
        Some(delegation) => to_u128(delegation.amount.amount),
        None => Ok(Uint128::zero()),
    }
}

fn uluna_balance(deps: Deps, account: &cosmwasm_std::Addr) -> StdResult<Uint128> {
    to_u128(deps.querier.query_balance(account, LUNA_DENOM)?.amount)
}

fn cw20_balance(deps: Deps, token: &cosmwasm_std::Addr, account: &cosmwasm_std::Addr) -> StdResult<Uint128> {
    let response: BalanceResponse = deps.querier.query_wasm_smart(
        token,
        &Cw20QueryMsg::Balance {
            address: account.to_string(),
        },
    )?;
    Ok(response.balance)
}

fn must_pay_uluna(info: &MessageInfo) -> Result<Uint128, ContractError> {
    match info.funds.as_slice() {
        [coin] if coin.denom == LUNA_DENOM && !coin.amount.is_zero() => to_u128(coin.amount).map_err(Into::into),
        [coin] if coin.denom == LUNA_DENOM => Err(ContractError::ZeroAmount),
        [] => Err(ContractError::NoFunds),
        _ => Err(ContractError::InvalidFunds),
    }
}

fn no_funds(info: &MessageInfo) -> Result<(), ContractError> {
    if info.funds.is_empty() {
        Ok(())
    } else {
        Err(ContractError::UnexpectedFunds)
    }
}

fn only_admin(info: &MessageInfo, config: &Config) -> Result<(), ContractError> {
    if info.sender == config.admin {
        Ok(())
    } else {
        Err(ContractError::Unauthorized)
    }
}

fn validate_validator(validator: &str) -> Result<(), ContractError> {
    let bytes = validator.as_bytes();
    if !(validator.starts_with("terravaloper1")
        && (40..=90).contains(&bytes.len())
        && bytes
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'z')))
    {
        return Err(ContractError::InvalidValidator);
    }
    Ok(())
}

fn validate_fee(fee_bps: u16) -> Result<(), ContractError> {
    if fee_bps > MAX_FEE_BPS {
        Err(ContractError::FeeTooHigh { max: MAX_FEE_BPS })
    } else {
        Ok(())
    }
}

fn validate_spread(spread: Decimal) -> Result<(), ContractError> {
    if spread > Decimal::percent(15) {
        Err(ContractError::SpreadTooHigh)
    } else {
        Ok(())
    }
}

fn min_u128(left: Uint128, right: Uint128) -> Uint128 {
    if left < right {
        left
    } else {
        right
    }
}
