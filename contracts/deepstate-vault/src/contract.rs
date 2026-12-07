//! Stake deposited `uluna` with one validator and stream the rewards out as DeepState.
//!
//! Withdrawals are queued and undelegated in one batch every 3 days, because
//! phoenix-1 allows only 7 unbonding entries per delegator and validator.
//! A delegate or undelegate auto-pays pending rewards; the balance around that
//! message is what gets added to `reward_float`, and only for LUNA that was
//! already delegated. A direct-pool harvest is permissionless and cannot fill
//! more than 1% under the 30-minute Astroport average. A router hop stays
//! keeper-only. Earning stops when that LUNA is undelegated.

use cosmwasm_std::{
    coin, to_json_binary, BankMsg, CosmosMsg, Decimal, Deps, DepsMut, Env, Event, MessageInfo,
    Reply, Response, StakingMsg, StdError, StdResult, Storage, SubMsg, SubMsgResult, Uint128,
    Uint256, WasmMsg,
};
use cw2::set_contract_version;

use crate::astroport::{
    pool_matches, validate_route, Asset, AssetInfo, BalanceResponse, Cw20ExecuteMsg, Cw20QueryMsg,
    PairExecuteMsg, PairInfoResponse, PairQueryMsg, RouterExecuteMsg, RouterQueryMsg,
    SimulateSwapOperationsResponse, SimulationResponse, SwapOperation, CumulativePricesResponse,
};
use crate::error::ContractError;
use crate::math::{
    bump_yield_index, fair_active, freeze_yield, luna_for_shares, project_yield,
    rewards_from_staking, shares_for_deposit, split_fee, RewardEpoch, YieldPos,
    DEFAULT_UNBONDING_PERIOD, LUNA_DENOM, MAX_CHAIN_UNBONDING_ENTRIES, MAX_FEE_BPS,
    MAX_UNBONDINGS_PER_USER, MAX_UNBONDING_PERIOD, TWAP_DISCOUNT_BPS, TWAP_PRECISION, TWAP_WINDOW,
    UNBONDING_BATCH_INTERVAL,
};
use crate::msg::{
    ConfigResponse, ExecuteMsg, InstantiateMsg, PendingRewardsResponse, QueryMsg, QueuedResponse,
    StateResponse, UnbondingResponse, UnbondingsResponse, UserResponse,
};
use crate::state::{
    BalanceSnapshot, CloseYield, Config, QueuedWithdrawal, TwapObservation, Unbonding,
    UnbondingBatch, UserStake, VaultState, ACTIVE_STAKE, BATCHES, BATCH_CURSOR, CLOSING,
    CLOSING_COUNT, CONFIG, EPOCHS, HARVEST_GROSS, HARVEST_LOCK, HARVEST_MIN, LAST_BATCH_TIME,
    LIQUID_RESERVED, MATURED_CURSOR, NEXT_BATCH_ID, NEXT_EPOCH, NEXT_QUEUE_ID, NEXT_UNBONDING_ID,
    PRINCIPAL_LIABILITY, QUEUE, QUEUE_HEAD, QUEUED_LUNA, REWARD_FLOAT, SNAPSHOT, STATE,
    TOTAL_YIELDING, TWAP, UNBONDINGS, USERS, USER_QUEUE, USER_UNBONDINGS,
};

const CONTRACT_NAME: &str = "crates.io:deepstate-vault";
const CONTRACT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CLAIM_REPLY_ID: u64 = 1;
const SWAP_REPLY_ID: u64 = 2;
const DEPOSIT_REPLY_ID: u64 = 3;
const UNDELEGATE_REPLY_ID: u64 = 4;
/// Epochs folded in one message. `withdraw` does not walk epochs.
const MAX_EPOCH_STEPS: usize = 32;

#[cfg_attr(not(feature = "library"), cosmwasm_std::entry_point)]
pub fn instantiate(
    deps: DepsMut,
    env: Env,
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
    NEXT_QUEUE_ID.save(deps.storage, &0)?;
    QUEUE_HEAD.save(deps.storage, &0)?;
    QUEUED_LUNA.save(deps.storage, &Uint128::zero())?;
    ACTIVE_STAKE.save(deps.storage, &Uint128::zero())?;
    LAST_BATCH_TIME.save(deps.storage, &0)?;
    NEXT_BATCH_ID.save(deps.storage, &0)?;
    BATCH_CURSOR.save(deps.storage, &0)?;
    MATURED_CURSOR.save(deps.storage, &0)?;
    LIQUID_RESERVED.save(deps.storage, &Uint128::zero())?;
    PRINCIPAL_LIABILITY.save(deps.storage, &Uint128::zero())?;
    REWARD_FLOAT.save(deps.storage, &Uint128::zero())?;
    TOTAL_YIELDING.save(deps.storage, &Uint128::zero())?;
    NEXT_EPOCH.save(deps.storage, &0)?;
    CLOSING_COUNT.save(deps.storage, &0)?;
    SNAPSHOT.save(
        deps.storage,
        &BalanceSnapshot {
            balance: Uint128::zero(),
            spent: Uint128::zero(),
            deposit_user: None,
            deposit_amount: Uint128::zero(),
            stop_yielding: false,
        },
    )?;
    HARVEST_LOCK.save(deps.storage, &false)?;
    HARVEST_MIN.save(deps.storage, &Uint128::zero())?;
    HARVEST_GROSS.save(deps.storage, &Uint128::zero())?;
    let cumulative = read_twap_cumulative(deps.as_ref(), &config)?;
    TWAP.save(
        deps.storage,
        &TwapObservation {
            cumulative,
            updated_at: env.block.time.seconds(),
        },
    )?;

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
        ExecuteMsg::ProcessQueue {} => execute_process_queue(deps, env, info),
        ExecuteMsg::WithdrawUnbonded {} => execute_withdraw_unbonded(deps, env, info),
        ExecuteMsg::Harvest { min_deepstate } => execute_harvest(deps, env, info, min_deepstate),
        ExecuteMsg::Claim {} => execute_claim(deps, env, info),
        ExecuteMsg::Sync { user } => execute_sync(deps, info, user),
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
            keeper,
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
            keeper,
        ),
        ExecuteMsg::UpdateAdmin { admin } => execute_update_admin(deps, info, admin),
        ExecuteMsg::SettleShortfall {} => execute_settle_shortfall(deps, env, info),
    }
}

#[cfg_attr(not(feature = "library"), cosmwasm_std::entry_point)]
pub fn reply(deps: DepsMut, env: Env, msg: Reply) -> Result<Response, ContractError> {
    match msg.id {
        CLAIM_REPLY_ID => after_claim(deps, env, msg),
        SWAP_REPLY_ID => after_swap(deps, env),
        DEPOSIT_REPLY_ID | UNDELEGATE_REPLY_ID => after_staking(deps, env, msg),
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
    mut deps: DepsMut,
    env: Env,
    info: MessageInfo,
) -> Result<Response, ContractError> {
    let config = CONFIG.load(deps.storage)?;
    if config.deposits_paused {
        return Err(ContractError::DepositsPaused);
    }
    ensure_active_validator(deps.as_ref(), &config.validator)?;
    let amount = must_pay_uluna(&info)?;
    settle_due(deps.branch(), &env)?;
    let mut budget = MAX_EPOCH_STEPS;
    let mut applied = 0usize;
    if !sync_slash(deps.branch(), &env, &mut budget, &mut applied, false)? {
        return Err(ContractError::SyncRequired);
    }

    let mut state = STATE.load(deps.storage)?;
    // Queued stake is still delegated. Price new shares on what is left.
    // If a slash already ate that queue, a new deposit would be undelegated to pay it.
    if state.total_shares.is_zero() {
        let delegated = delegated_amount(deps.as_ref(), &env.contract.address, &config.validator)?;
        let queued = QUEUED_LUNA.load(deps.storage)?;
        if delegated < queued {
            return Err(ContractError::FullySlashed);
        }
    }
    let backing = share_backing(deps.as_ref(), &env.contract.address, &config.validator)?;
    let minted = shares_for_deposit(amount, state.total_shares, backing).map_err(|err| {
        if err.to_string().contains("fully slashed") {
            ContractError::FullySlashed
        } else if err.to_string().contains("too small") {
            ContractError::DepositTooSmall
        } else {
            ContractError::Std(err)
        }
    })?;

    let mut user = load_user(deps.storage, &info.sender)?;
    let behind = epochs_behind(deps.storage, user.epoch)?;
    if behind > MAX_EPOCH_STEPS as u64 {
        return Err(ContractError::SyncRequired);
    }
    if behind > 0 {
        fold_user(deps.storage, &mut user, behind as usize)?;
    }
    user.shares = user.shares.checked_add(minted)?;
    USERS.save(deps.storage, &info.sender, &user)?;

    state.total_shares = state.total_shares.checked_add(minted)?;
    STATE.save(deps.storage, &state)?;
    save_snapshot(deps.branch(), &env, amount, Some(info.sender.clone()), amount, false)?;

    Ok(Response::new()
        .add_submessage(SubMsg::reply_on_success(
            CosmosMsg::Staking(StakingMsg::Delegate {
                validator: config.validator,
                amount: coin(amount.u128(), LUNA_DENOM),
            }),
            DEPOSIT_REPLY_ID,
        ))
        .add_event(
            Event::new("deposit")
                .add_attribute("user", info.sender)
                .add_attribute("uluna", amount)
                .add_attribute("shares", minted)
                .add_attribute("total_shares", state.total_shares),
        ))
}

fn execute_withdraw(
    mut deps: DepsMut,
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
    settle_due(deps.branch(), &env)?;
    let mut budget = MAX_EPOCH_STEPS;
    let mut applied = 0usize;
    if !sync_slash(deps.branch(), &env, &mut budget, &mut applied, false)? {
        return Err(ContractError::SyncRequired);
    }

    let mut state = STATE.load(deps.storage)?;
    let mut user = load_user(deps.storage, &info.sender)?;
    if shares > user.shares {
        return Err(ContractError::InsufficientShares);
    }

    let supply_before = state.total_shares;
    let backing = ACTIVE_STAKE.load(deps.storage)?;
    let luna = luna_for_shares(shares, supply_before, backing)?;
    if luna.is_zero() {
        return Err(ContractError::ZeroAmount);
    }
    let free = user
        .yielding
        .checked_sub(user.queued_yield)
        .map_err(|_| ContractError::QueuedYieldInvariant)?;
    let yield_stop = if free.is_zero() {
        Uint128::zero()
    } else {
        free.checked_multiply_ratio(shares, user.shares)?
    };
    user.queued_yield = user.queued_yield.checked_add(yield_stop)?;

    user.shares = user.shares.checked_sub(shares)?;
    state.total_shares = state.total_shares.checked_sub(shares)?;
    USERS.save(deps.storage, &info.sender, &user)?;
    STATE.save(deps.storage, &state)?;
    let active = ACTIVE_STAKE.load(deps.storage)?;
    ACTIVE_STAKE.save(deps.storage, &active.checked_sub(luna)?)?;

    let mut queued_ids = USER_QUEUE
        .may_load(deps.storage, &info.sender)?
        .unwrap_or_default();
    let open_unbondings = USER_UNBONDINGS
        .may_load(deps.storage, &info.sender)?
        .unwrap_or_default();
    if queued_ids.len() + open_unbondings.len() >= MAX_UNBONDINGS_PER_USER {
        return Err(ContractError::TooManyUnbondings);
    }
    let id = NEXT_QUEUE_ID.load(deps.storage)?;
    QUEUE.save(
        deps.storage,
        id,
        &QueuedWithdrawal {
            id,
            owner: info.sender.clone(),
            amount: luna,
            yield_stop,
        },
    )?;
    queued_ids.push(id);
    USER_QUEUE.save(deps.storage, &info.sender, &queued_ids)?;
    NEXT_QUEUE_ID.save(deps.storage, &(id + 1))?;
    let queued = QUEUED_LUNA.load(deps.storage)?;
    QUEUED_LUNA.save(deps.storage, &queued.checked_add(luna)?)?;

    Ok(Response::new().add_event(
        Event::new("withdraw")
            .add_attribute("user", info.sender)
            .add_attribute("shares", shares)
            .add_attribute("uluna", luna)
            .add_attribute("yield_stop", yield_stop)
            .add_attribute("queued_id", id.to_string())
            .add_attribute("status", "queued"),
    ))
}

fn execute_process_queue(
    mut deps: DepsMut,
    env: Env,
    info: MessageInfo,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let config = CONFIG.load(deps.storage)?;
    let now = env.block.time.seconds();
    settle_due(deps.branch(), &env)?;
    let mut budget = MAX_EPOCH_STEPS;
    let mut applied = 0usize;
    if !sync_slash(deps.branch(), &env, &mut budget, &mut applied, true)? {
        let remaining = queued_epochs_remaining(deps.storage)?;
        return Ok(sync_response(applied, remaining));
    }
    let owners = queued_owners(deps.storage)?;
    if any_epochs_behind(deps.storage, &owners)? {
        applied += fold_owners(deps.storage, &owners, &mut budget)?;
        let remaining = queued_epochs_remaining(deps.storage)?;
        return Ok(sync_response(applied, remaining));
    }
    let open = sweep_batches(deps.storage, now)?;
    let last = LAST_BATCH_TIME.load(deps.storage)?;
    if last != 0 && now < last.saturating_add(UNBONDING_BATCH_INTERVAL) {
        return Err(ContractError::BatchTooSoon);
    }
    if open >= MAX_CHAIN_UNBONDING_ENTRIES {
        return Err(ContractError::ChainUnbondingFull);
    }

    let queued_total = QUEUED_LUNA.load(deps.storage)?;
    if queued_total.is_zero() {
        return Err(ContractError::NothingQueued);
    }
    let delegated = delegated_amount(deps.as_ref(), &env.contract.address, &config.validator)?;
    if delegated.is_zero() {
        return Err(ContractError::FullySlashed);
    }
    let actual = min_u128(queued_total, delegated);
    let mut entries = drain_queue(deps.storage)?;
    let yield_stops: Vec<Uint128> = entries.iter().map(|entry| entry.yield_stop).collect();
    scale_queue(&mut entries, actual, queued_total)?;
    QUEUED_LUNA.save(deps.storage, &Uint128::zero())?;

    let completion = now
        .checked_add(config.unbonding_period)
        .ok_or_else(|| StdError::msg("unbonding time overflow"))?;
    let mut released = Uint128::zero();
    let first_id = NEXT_UNBONDING_ID.load(deps.storage)?;
    CLOSING_COUNT.save(deps.storage, &0)?;
    for (entry, yield_stop) in entries.into_iter().zip(yield_stops) {
        drop_queued_id(deps.storage, &entry.owner, entry.id)?;
        if !yield_stop.is_zero() {
            let n = CLOSING_COUNT.load(deps.storage)?;
            CLOSING.save(
                deps.storage,
                n,
                &CloseYield {
                    owner: entry.owner.clone(),
                    amount: yield_stop,
                },
            )?;
            CLOSING_COUNT.save(deps.storage, &(n + 1))?;
        }
        if entry.amount.is_zero() {
            continue;
        }
        let id = NEXT_UNBONDING_ID.load(deps.storage)?;
        UNBONDINGS.save(
            deps.storage,
            id,
            &Unbonding {
                id,
                owner: entry.owner.clone(),
                amount: entry.amount,
                yield_stop,
                completion_time: completion,
            },
        )?;
        let mut ids = USER_UNBONDINGS
            .may_load(deps.storage, &entry.owner)?
            .unwrap_or_default();
        ids.push(id);
        USER_UNBONDINGS.save(deps.storage, &entry.owner, &ids)?;
        NEXT_UNBONDING_ID.save(deps.storage, &(id + 1))?;
        released = released.checked_add(entry.amount)?;
    }

    let batch_id = NEXT_BATCH_ID.load(deps.storage)?;
    let next_unbonding = NEXT_UNBONDING_ID.load(deps.storage)?;
    BATCHES.save(
        deps.storage,
        batch_id,
        &UnbondingBatch {
            id: batch_id,
            completion_time: completion,
            released,
            recognized: Uint128::zero(),
            first_id,
            next_id: next_unbonding,
        },
    )?;
    NEXT_BATCH_ID.save(deps.storage, &(batch_id + 1))?;
    LAST_BATCH_TIME.save(deps.storage, &now)?;
    let liability = PRINCIPAL_LIABILITY.load(deps.storage)?;
    PRINCIPAL_LIABILITY.save(deps.storage, &liability.checked_add(released)?)?;
    if released.is_zero() {
        return Err(ContractError::FullySlashed);
    }
    save_snapshot(
        deps.branch(),
        &env,
        Uint128::zero(),
        None,
        Uint128::zero(),
        true,
    )?;

    Ok(Response::new()
        .add_submessage(SubMsg::reply_on_success(
            CosmosMsg::Staking(StakingMsg::Undelegate {
                validator: config.validator,
                amount: coin(released.u128(), LUNA_DENOM),
            }),
            UNDELEGATE_REPLY_ID,
        ))
        .add_event(
            Event::new("process_queue")
                .add_attribute("uluna", released)
                .add_attribute("completion_time", completion.to_string())
                .add_attribute("open_batches", (open + 1).to_string()),
        ))
}

fn execute_withdraw_unbonded(
    mut deps: DepsMut,
    env: Env,
    info: MessageInfo,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    settle_due(deps.branch(), &env)?;
    let now = env.block.time.seconds();

    let ids = USER_UNBONDINGS
        .may_load(deps.storage, &info.sender)?
        .unwrap_or_default();
    let mut still = Vec::new();
    let mut owed = Uint128::zero();
    let mut releasing = Vec::new();
    let mut waiting = false;
    for id in ids {
        let entry = UNBONDINGS.load(deps.storage, id)?;
        if entry.owner != info.sender {
            return Err(ContractError::Unauthorized);
        }
        if entry.completion_time > now {
            still.push(id);
            continue;
        }
        let batch = batch_for(deps.storage, id)?;
        if !batch_payable(&batch) {
            waiting = true;
            still.push(id);
            continue;
        }
        owed = owed.checked_add(entry.amount)?;
        releasing.push(id);
    }
    if owed.is_zero() {
        return Err(if waiting {
            ContractError::UnbondingNotReleased
        } else {
            ContractError::NothingToRelease
        });
    }

    let reserved = LIQUID_RESERVED.load(deps.storage)?;
    if reserved < owed {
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
    mut deps: DepsMut,
    env: Env,
    info: MessageInfo,
    min_deepstate: Uint128,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let config = CONFIG.load(deps.storage)?;
    let direct = config.swap_operations.is_empty();
    if !direct {
        if info.sender != config.keeper {
            return Err(ContractError::NotKeeper);
        }
        if min_deepstate.is_zero() {
            return Err(ContractError::MinReceiveRequired);
        }
    } else if !twap_window_open(deps.storage, env.block.time.seconds())? {
        return Err(ContractError::TwapNotReady);
    }
    if config.harvest_paused {
        return Err(ContractError::HarvestPaused);
    }
    if HARVEST_LOCK.load(deps.storage)? {
        return Err(ContractError::HarvestInProgress);
    }
    settle_due(deps.branch(), &env)?;
    let pending = staking_rewards(deps.as_ref(), &env.contract.address, &config.validator)?;
    if pending.is_zero() {
        return distribute_liquid_rewards(deps, env, min_deepstate);
    }
    HARVEST_MIN.save(deps.storage, &min_deepstate)?;
    save_snapshot(
        deps.branch(),
        &env,
        Uint128::zero(),
        None,
        Uint128::zero(),
        false,
    )?;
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
    let unowed = credit_snapshot(deps.branch(), &env)?;
    let min_deepstate = HARVEST_MIN.load(deps.storage)?;
    let response = distribute_liquid_rewards(deps.branch(), env, min_deepstate)?;
    pay_unowed(deps, response, unowed)
}

fn after_staking(mut deps: DepsMut, env: Env, msg: Reply) -> Result<Response, ContractError> {
    if let SubMsgResult::Err(err) = msg.result {
        return Err(StdError::msg(err).into());
    }
    let unowed = credit_snapshot(deps.branch(), &env)?;
    reweight_after_staking(deps.branch())?;
    let response = Response::new().add_event(
        Event::new("staking_delta").add_attribute(
            "reward_uluna",
            if unowed.is_zero() { "indexed" } else { "unowed" },
        ),
    );
    pay_unowed(deps, response, unowed)
}

fn distribute_liquid_rewards(
    mut deps: DepsMut,
    env: Env,
    min_deepstate: Uint128,
) -> Result<Response, ContractError> {
    settle_due(deps.branch(), &env)?;
    let config = CONFIG.load(deps.storage)?;
    let principal = PRINCIPAL_LIABILITY.load(deps.storage)?;
    let float = REWARD_FLOAT.load(deps.storage)?;
    let gross = harvestable(deps.as_ref(), &env)?;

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

    HARVEST_GROSS.save(deps.storage, &gross)?;
    let floor = if config.swap_operations.is_empty() {
        twap_floor(deps.branch(), &env, &config, swap_amount)?
    } else {
        min_deepstate
    };
    let swap = build_swap(
        deps.as_ref(),
        &config,
        swap_amount,
        &env.contract.address,
        floor,
    )?;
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

    let gross = HARVEST_GROSS.load(deps.storage)?;
    if gross.is_zero() {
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
                    .add_attribute("reason", "unowed"),
            ));
    }

    let id = NEXT_EPOCH.load(deps.storage)?;
    EPOCHS.save(
        deps.storage,
        id,
        &RewardEpoch {
            uluna_index: state.reward_index,
            gross,
            deep: received,
        },
    )?;
    NEXT_EPOCH.save(deps.storage, &(id + 1))?;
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
    let fold = fold_user(deps.storage, &mut user, MAX_EPOCH_STEPS)?;
    if user.pending.is_zero() {
        if fold.remaining > 0 {
            USERS.save(deps.storage, &info.sender, &user)?;
            return Ok(Response::new().add_event(
                Event::new("partial_sync")
                    .add_attribute("user", info.sender)
                    .add_attribute("epochs_applied", fold.applied.to_string())
                    .add_attribute("epochs_remaining", fold.remaining.to_string()),
            ));
        }
        return Err(ContractError::NothingToClaim);
    }
    let pending = user.pending;
    user.pending = Uint128::zero();
    state.total_deepstate_claimed = state.total_deepstate_claimed.checked_add(pending)?;
    USERS.save(deps.storage, &info.sender, &user)?;
    STATE.save(deps.storage, &state)?;

    let mut response = Response::new()
        .add_message(transfer_deepstate(
            &config.deepstate_token,
            &info.sender,
            pending,
        )?)
        .add_event(
            Event::new("claim")
                .add_attribute("user", info.sender.clone())
                .add_attribute("deepstate", pending),
        );
    if fold.remaining > 0 {
        response = response.add_event(
            Event::new("partial_sync")
                .add_attribute("user", info.sender)
                .add_attribute("epochs_applied", fold.applied.to_string())
                .add_attribute("epochs_remaining", fold.remaining.to_string()),
        );
    }
    Ok(response)
}

fn execute_sync(
    deps: DepsMut,
    info: MessageInfo,
    user: Option<String>,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    let addr = match user {
        Some(raw) => deps.api.addr_validate(&raw)?,
        None => info.sender,
    };
    let mut stake = load_user(deps.storage, &addr)?;
    let fold = fold_user(deps.storage, &mut stake, MAX_EPOCH_STEPS)?;
    USERS.save(deps.storage, &addr, &stake)?;
    Ok(sync_response(fold.applied, fold.remaining).add_attribute("user", addr))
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
    keeper: Option<String>,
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
    if let Some(keeper) = keeper {
        config.keeper = deps.api.addr_validate(&keeper)?;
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

fn execute_settle_shortfall(
    mut deps: DepsMut,
    env: Env,
    info: MessageInfo,
) -> Result<Response, ContractError> {
    no_funds(&info)?;
    settle_due(deps.branch(), &env)?;
    Ok(Response::new().add_attribute("action", "settle_shortfall"))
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
        keeper: config.keeper.into(),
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
        harvestable_uluna: harvestable(deps, &env)?,
        deepstate_balance: deepstate,
        queued_luna: QUEUED_LUNA.load(deps.storage)?,
        open_unbonding_batches: open_batches(deps.storage, env.block.time.seconds())?,
        total_yielding: TOTAL_YIELDING.load(deps.storage)?,
    })
}

fn query_user(deps: Deps, env: Env, address: String) -> StdResult<UserResponse> {
    let config = CONFIG.load(deps.storage)?;
    let state = STATE.load(deps.storage)?;
    let addr = deps.api.addr_validate(&address)?;
    let user = load_user(deps.storage, &addr)?;
    let behind = epochs_behind(deps.storage, user.epoch)?;
    let take = MAX_EPOCH_STEPS.min(behind as usize);
    let epochs = load_epoch_slice(deps.storage, user.epoch, take)?;
    let preview_all = take as u64 == behind;
    let (pos, tail) = if preview_all {
        project_yield(pos_of(&user), state.reward_index, &epochs)?
    } else {
        let (pos, _) = project_yield(pos_of(&user), user.index, &epochs)?;
        (pos, Uint128::zero())
    };
    let unconverted = pos.pending_uluna.checked_add(tail)?;
    let backing = share_backing(deps, &env.contract.address, &config.validator)?;
    let deposited = if user.shares.is_zero() || state.total_shares.is_zero() {
        Uint128::zero()
    } else {
        luna_for_shares(user.shares, state.total_shares, backing)?
    };
    let now = env.block.time.seconds();
    Ok(UserResponse {
        shares: user.shares,
        deposited_luna: deposited,
        pending_deepstate: pos.pending_deep,
        yielding: pos.yielding,
        unconverted_uluna: unconverted,
        epochs_behind: behind,
        queued: user_queued(deps.storage, &addr)?,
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
        keeper: deps.api.addr_validate(&msg.keeper)?,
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
    min_out: Uint128,
) -> Result<CosmosMsg, ContractError> {
    if min_out.is_zero() {
        return Err(ContractError::MinReceiveRequired);
    }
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
        if sim.return_amount < min_out {
            return Err(ContractError::Slippage);
        }
        // belief_price = offer / floor and max_spread = 0. On a direct pool the
        // floor is the 30-minute average minus 1%. On a router it is min_deepstate.
        let msg = PairExecuteMsg::Swap {
            offer_asset: offer,
            ask_asset_info: Some(AssetInfo::Token {
                contract_addr: config.deepstate_token.to_string(),
            }),
            belief_price: Some(Decimal::from_ratio(amount, min_out)),
            max_spread: Some(Decimal::zero()),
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
        if sim.amount < min_out {
            return Err(ContractError::Slippage);
        }
        let msg = RouterExecuteMsg::ExecuteSwapOperations {
            operations: config.swap_operations.clone(),
            minimum_receive: min_out,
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

fn ensure_active_validator(deps: Deps, validator: &str) -> Result<(), ContractError> {
    if deps.querier.query_validator(validator)?.is_none() {
        return Err(ContractError::ValidatorInactive);
    }
    Ok(())
}

fn settle_due(deps: DepsMut, env: &Env) -> Result<(), ContractError> {
    let config = CONFIG.load(deps.storage)?;
    let now = env.block.time.seconds();
    let grace = config.unbonding_period;
    let next = NEXT_BATCH_ID.load(deps.storage)?;
    for id in 0..next {
        let Some(mut batch) = BATCHES.may_load(deps.storage, id)? else {
            continue;
        };
        if batch.completion_time > now {
            break;
        }
        if batch.released.is_zero() || batch.recognized >= batch.released {
            continue;
        }
        let unpaid = batch.released.checked_sub(batch.recognized)?;
        let spare = principal_spare(deps.as_ref(), env)?;
        if spare >= unpaid {
            batch.recognized = batch.released;
            let reserved = LIQUID_RESERVED.load(deps.storage)?.checked_add(unpaid)?;
            LIQUID_RESERVED.save(deps.storage, &reserved)?;
            BATCHES.save(deps.storage, id, &batch)?;
            continue;
        }
        if !spare.is_zero() {
            let final_cash = batch.recognized.checked_add(spare)?;
            haircut_batch(deps.storage, &batch, final_cash)?;
            let reserved = LIQUID_RESERVED.load(deps.storage)?.checked_add(spare)?;
            LIQUID_RESERVED.save(deps.storage, &reserved)?;
            let liability = PRINCIPAL_LIABILITY.load(deps.storage)?;
            PRINCIPAL_LIABILITY.save(
                deps.storage,
                &liability.checked_sub(unpaid.checked_sub(spare)?)?,
            )?;
            batch.released = final_cash;
            batch.recognized = final_cash;
            BATCHES.save(deps.storage, id, &batch)?;
            continue;
        }
        if now >= batch.completion_time.saturating_add(grace) {
            haircut_batch(deps.storage, &batch, batch.recognized)?;
            let liability = PRINCIPAL_LIABILITY.load(deps.storage)?;
            PRINCIPAL_LIABILITY.save(deps.storage, &liability.checked_sub(unpaid)?)?;
            batch.released = batch.recognized;
            BATCHES.save(deps.storage, id, &batch)?;
            continue;
        }
        break;
    }
    Ok(())
}

fn haircut_batch(
    storage: &mut dyn Storage,
    batch: &UnbondingBatch,
    final_cash: Uint128,
) -> StdResult<()> {
    let mut entries = Vec::new();
    for id in batch.first_id..batch.next_id {
        if let Some(entry) = UNBONDINGS.may_load(storage, id)? {
            entries.push(entry);
        }
    }
    if entries.is_empty() {
        return Ok(());
    }
    let owed = entries.iter().try_fold(Uint128::zero(), |acc, entry| {
        acc.checked_add(entry.amount)
    })?;
    let mut remaining = final_cash;
    let last = entries.len() - 1;
    for (index, entry) in entries.iter_mut().enumerate() {
        let scaled = if index == last || owed.is_zero() {
            remaining
        } else {
            min_u128(entry.amount.multiply_ratio(final_cash, owed), remaining)
        };
        entry.amount = scaled;
        remaining = remaining.checked_sub(scaled)?;
        if entry.amount.is_zero() {
            UNBONDINGS.remove(storage, entry.id);
            let mut ids = USER_UNBONDINGS
                .may_load(storage, &entry.owner)?
                .unwrap_or_default();
            ids.retain(|open| *open != entry.id);
            USER_UNBONDINGS.save(storage, &entry.owner, &ids)?;
        } else {
            UNBONDINGS.save(storage, entry.id, entry)?;
        }
    }
    Ok(())
}

fn principal_spare(deps: Deps, env: &Env) -> StdResult<Uint128> {
    let balance = uluna_balance(deps, &env.contract.address)?;
    let float = REWARD_FLOAT.load(deps.storage)?;
    let reserved = LIQUID_RESERVED.load(deps.storage)?;
    Ok(balance.saturating_sub(float).saturating_sub(reserved))
}

fn harvestable(deps: Deps, env: &Env) -> StdResult<Uint128> {
    let balance = uluna_balance(deps, &env.contract.address)?;
    let float = REWARD_FLOAT.load(deps.storage)?;
    let reserved = LIQUID_RESERVED.load(deps.storage)?;
    let liability = PRINCIPAL_LIABILITY.load(deps.storage)?;
    let spare = balance.saturating_sub(float).saturating_sub(reserved);
    let in_flight = liability.saturating_sub(reserved);
    let held = min_u128(spare, in_flight);
    Ok(min_u128(
        float,
        balance.saturating_sub(reserved).saturating_sub(held),
    ))
}

fn batch_for(storage: &dyn Storage, unbonding_id: u64) -> StdResult<UnbondingBatch> {
    let next = NEXT_BATCH_ID.load(storage)?;
    for id in 0..next {
        if let Some(batch) = BATCHES.may_load(storage, id)? {
            if unbonding_id >= batch.first_id && unbonding_id < batch.next_id {
                return Ok(batch);
            }
        }
    }
    Err(StdError::msg("unbonding batch missing"))
}

fn batch_payable(batch: &UnbondingBatch) -> bool {
    !batch.released.is_zero() && batch.recognized >= batch.released
}

fn sync_slash(
    deps: DepsMut,
    env: &Env,
    budget: &mut usize,
    applied: &mut usize,
    crank: bool,
) -> Result<bool, ContractError> {
    let config = CONFIG.load(deps.storage)?;
    let live = delegated_amount(deps.as_ref(), &env.contract.address, &config.validator)?;
    let active = ACTIVE_STAKE.load(deps.storage)?;
    let queued = QUEUED_LUNA.load(deps.storage)?;
    let book = active.checked_add(queued)?;
    if book.is_zero() || live >= book {
        return Ok(true);
    }
    if live.is_zero() {
        let owners = queued_owners(deps.storage)?;
        if owners.is_empty() {
            ACTIVE_STAKE.save(deps.storage, &Uint128::zero())?;
            QUEUED_LUNA.save(deps.storage, &Uint128::zero())?;
            return Ok(true);
        }
        if any_epochs_behind(deps.storage, &owners)? {
            if crank {
                *applied += fold_owners(deps.storage, &owners, budget)?;
            }
            return Ok(false);
        }
        wipe_queue(deps.storage)?;
        ACTIVE_STAKE.save(deps.storage, &Uint128::zero())?;
        QUEUED_LUNA.save(deps.storage, &Uint128::zero())?;
        return Ok(true);
    }
    let new_queued = if queued.is_zero() {
        Uint128::zero()
    } else {
        queued.multiply_ratio(live, book)
    };
    let new_active = live.checked_sub(new_queued)?;
    if !queued.is_zero() {
        scale_stored_queue(deps.storage, new_queued, queued)?;
    }
    ACTIVE_STAKE.save(deps.storage, &new_active)?;
    QUEUED_LUNA.save(deps.storage, &new_queued)?;
    Ok(true)
}

fn scale_stored_queue(storage: &mut dyn Storage, actual: Uint128, queued: Uint128) -> StdResult<()> {
    let mut cursor = QUEUE_HEAD.load(storage)?;
    let end = NEXT_QUEUE_ID.load(storage)?;
    let mut entries = Vec::new();
    let mut indexes = Vec::new();
    while cursor < end {
        if let Some(entry) = QUEUE.may_load(storage, cursor)? {
            entries.push(entry);
            indexes.push(cursor);
        }
        cursor += 1;
    }
    scale_queue(&mut entries, actual, queued)?;
    for (index, entry) in indexes.into_iter().zip(entries) {
        QUEUE.save(storage, index, &entry)?;
    }
    Ok(())
}

fn wipe_queue(storage: &mut dyn Storage) -> Result<(), ContractError> {
    let mut cursor = QUEUE_HEAD.load(storage)?;
    let end = NEXT_QUEUE_ID.load(storage)?;
    while cursor < end {
        if let Some(entry) = QUEUE.may_load(storage, cursor)? {
            stop_yield(storage, &entry.owner, entry.yield_stop)?;
            drop_queued_id(storage, &entry.owner, entry.id)?;
            QUEUE.remove(storage, cursor);
        }
        cursor += 1;
    }
    QUEUE_HEAD.save(storage, &end)?;
    Ok(())
}

fn stop_yield(
    storage: &mut dyn Storage,
    owner: &cosmwasm_std::Addr,
    amount: Uint128,
) -> Result<(), ContractError> {
    if amount.is_zero() {
        return Ok(());
    }
    let mut stake = load_user(storage, owner)?;
    let global = STATE.load(storage)?.reward_index;
    let mut pos = freeze_yield(pos_of(&stake), global, &[])?;
    let stop = min_u128(amount, pos.yielding);
    pos.yielding = pos.yielding.checked_sub(stop)?;
    write_pos(&mut stake, pos);
    stake.queued_yield = stake.queued_yield.saturating_sub(amount);
    USERS.save(storage, owner, &stake)?;
    let total = TOTAL_YIELDING.load(storage)?;
    TOTAL_YIELDING.save(storage, &total.checked_sub(min_u128(stop, total))?)?;
    Ok(())
}

fn twap_window_open(storage: &dyn Storage, now: u64) -> StdResult<bool> {
    let observed = TWAP.load(storage)?;
    Ok(now >= observed.updated_at.saturating_add(TWAP_WINDOW))
}

fn read_twap_cumulative(deps: Deps, config: &Config) -> Result<Uint128, ContractError> {
    let quote: CumulativePricesResponse = deps.querier.query_wasm_smart(
        &config.astroport_pool,
        &PairQueryMsg::CumulativePrices {},
    )?;
    uluna_deepstate_cumulative(&quote.cumulative_prices, config.deepstate_token.as_str())
}

fn uluna_deepstate_cumulative(
    prices: &[(AssetInfo, AssetInfo, Uint128)],
    deepstate: &str,
) -> Result<Uint128, ContractError> {
    for (offer, ask, cumulative) in prices {
        let offer_luna = matches!(offer, AssetInfo::NativeToken { denom } if denom == LUNA_DENOM);
        let ask_deep = matches!(ask, AssetInfo::Token { contract_addr } if contract_addr == deepstate);
        if offer_luna && ask_deep {
            return Ok(*cumulative);
        }
    }
    Err(ContractError::InvalidPool)
}

fn twap_floor(
    deps: DepsMut,
    env: &Env,
    config: &Config,
    offer: Uint128,
) -> Result<Uint128, ContractError> {
    let now = env.block.time.seconds();
    let current = read_twap_cumulative(deps.as_ref(), config)?;
    let stored = TWAP.load(deps.storage)?;
    if now < stored.updated_at.saturating_add(TWAP_WINDOW) {
        return Err(ContractError::TwapNotReady);
    }
    if current < stored.cumulative || now <= stored.updated_at {
        TWAP.save(
            deps.storage,
            &TwapObservation {
                cumulative: current,
                updated_at: now,
            },
        )?;
        return Err(ContractError::TwapNotReady);
    }
    let elapsed = Uint128::new(u128::from(now - stored.updated_at));
    let delta = current.checked_sub(stored.cumulative)?;
    let denom = elapsed.checked_mul(Uint128::new(TWAP_PRECISION))?;
    if denom.is_zero() || delta.is_zero() {
        return Err(ContractError::NoLiquidity);
    }
    let expected = offer.checked_multiply_ratio(delta, denom)?;
    let min_out = expected.checked_multiply_ratio(10_000u128 - TWAP_DISCOUNT_BPS, 10_000u128)?;
    if min_out.is_zero() {
        return Err(ContractError::MinReceiveRequired);
    }
    TWAP.save(
        deps.storage,
        &TwapObservation {
            cumulative: current,
            updated_at: now,
        },
    )?;
    Ok(min_out)
}

fn share_backing(deps: Deps, contract: &cosmwasm_std::Addr, validator: &str) -> StdResult<Uint128> {
    let live = delegated_amount(deps, contract, validator)?;
    let active = ACTIVE_STAKE.load(deps.storage)?;
    let queued = QUEUED_LUNA.load(deps.storage)?;
    Ok(fair_active(live, active, queued))
}

fn save_snapshot(
    deps: DepsMut,
    env: &Env,
    spent: Uint128,
    deposit_user: Option<cosmwasm_std::Addr>,
    deposit_amount: Uint128,
    stop_yielding: bool,
) -> StdResult<()> {
    let balance = uluna_balance(deps.as_ref(), &env.contract.address)?;
    SNAPSHOT.save(
        deps.storage,
        &BalanceSnapshot {
            balance,
            spent,
            deposit_user,
            deposit_amount,
            stop_yielding,
        },
    )
}

/// Index auto-claimed rewards onto stake that was already yielding.
/// Returns uluna that arrived while nobody was yielding; the caller sends it to the treasury.
fn credit_snapshot(deps: DepsMut, env: &Env) -> Result<Uint128, ContractError> {
    let snap = SNAPSHOT.load(deps.storage)?;
    let now = uluna_balance(deps.as_ref(), &env.contract.address)?;
    let incoming = rewards_from_staking(snap.balance, now, snap.spent);
    if incoming.is_zero() {
        return Ok(Uint128::zero());
    }
    let total = TOTAL_YIELDING.load(deps.storage)?;
    if total.is_zero() {
        return Ok(incoming);
    }
    let float = REWARD_FLOAT.load(deps.storage)?.checked_add(incoming)?;
    REWARD_FLOAT.save(deps.storage, &float)?;
    let mut vault = STATE.load(deps.storage)?;
    vault.reward_index = bump_yield_index(vault.reward_index, incoming, total)?;
    STATE.save(deps.storage, &vault)?;
    Ok(Uint128::zero())
}

fn reweight_after_staking(deps: DepsMut) -> Result<(), ContractError> {
    let snap = SNAPSHOT.load(deps.storage)?;
    if let Some(user) = snap.deposit_user {
        let mut stake = load_user(deps.storage, &user)?;
        let global = STATE.load(deps.storage)?.reward_index;
        let mut pos = freeze_yield(pos_of(&stake), global, &[])?;
        pos.yielding = pos.yielding.checked_add(snap.deposit_amount)?;
        write_pos(&mut stake, pos);
        USERS.save(deps.storage, &user, &stake)?;
        let total = TOTAL_YIELDING.load(deps.storage)?.checked_add(snap.deposit_amount)?;
        TOTAL_YIELDING.save(deps.storage, &total)?;
        let active = ACTIVE_STAKE.load(deps.storage)?.checked_add(snap.deposit_amount)?;
        ACTIVE_STAKE.save(deps.storage, &active)?;
    }
    if snap.stop_yielding {
        let count = CLOSING_COUNT.load(deps.storage)?;
        for id in 0..count {
            let close = CLOSING.load(deps.storage, id)?;
            CLOSING.remove(deps.storage, id);
            let mut stake = load_user(deps.storage, &close.owner)?;
            let global = STATE.load(deps.storage)?.reward_index;
            let mut pos = freeze_yield(pos_of(&stake), global, &[])?;
            let stop = min_u128(close.amount, pos.yielding);
            pos.yielding = pos.yielding.checked_sub(stop)?;
            write_pos(&mut stake, pos);
            stake.queued_yield = stake.queued_yield.saturating_sub(close.amount);
            USERS.save(deps.storage, &close.owner, &stake)?;
            let total = TOTAL_YIELDING.load(deps.storage)?;
            TOTAL_YIELDING.save(deps.storage, &total.checked_sub(min_u128(stop, total))?)?;
        }
        CLOSING_COUNT.save(deps.storage, &0)?;
    }
    Ok(())
}

fn pay_unowed(
    deps: DepsMut,
    mut response: Response,
    unowed: Uint128,
) -> Result<Response, ContractError> {
    if unowed.is_zero() {
        return Ok(response);
    }
    let config = CONFIG.load(deps.storage)?;
    response = response.add_message(BankMsg::Send {
        to_address: config.treasury.to_string(),
        amount: vec![coin(unowed.u128(), LUNA_DENOM)],
    });
    Ok(response
        .add_event(Event::new("unowed_rewards").add_attribute("uluna", unowed)))
}

fn load_epoch_slice(storage: &dyn Storage, from: u64, steps: usize) -> StdResult<Vec<RewardEpoch>> {
    let end = NEXT_EPOCH.load(storage)?;
    let mut epochs = Vec::new();
    let mut id = from;
    while epochs.len() < steps && id < end {
        epochs.push(EPOCHS.load(storage, id)?);
        id += 1;
    }
    Ok(epochs)
}

struct FoldProgress {
    applied: usize,
    remaining: u64,
}

fn epochs_behind(storage: &dyn Storage, epoch: u64) -> StdResult<u64> {
    let end = NEXT_EPOCH.load(storage)?;
    Ok(end.saturating_sub(epoch))
}

/// Fold at most `steps` epochs. A partial fold does not pull the open tail across epochs
/// still waiting. The call that consumes the last epoch uses `freeze_yield`, including that tail.
fn fold_user(storage: &dyn Storage, user: &mut UserStake, steps: usize) -> StdResult<FoldProgress> {
    let end = NEXT_EPOCH.load(storage)?;
    let behind = end.saturating_sub(user.epoch);
    let global = STATE.load(storage)?.reward_index;
    if behind == 0 {
        let pos = freeze_yield(pos_of(user), global, &[])?;
        write_pos(user, pos);
        return Ok(FoldProgress {
            applied: 0,
            remaining: 0,
        });
    }
    if steps == 0 {
        return Ok(FoldProgress {
            applied: 0,
            remaining: behind,
        });
    }
    let take = steps.min(behind as usize);
    let epochs = load_epoch_slice(storage, user.epoch, take)?;
    let caught_up = user.epoch + take as u64 >= end;
    if caught_up {
        let pos = freeze_yield(pos_of(user), global, &epochs)?;
        write_pos(user, pos);
    } else {
        let start = user.index;
        let (pos, _) = project_yield(pos_of(user), start, &epochs)?;
        write_pos(user, pos);
    }
    Ok(FoldProgress {
        applied: take,
        remaining: end.saturating_sub(user.epoch),
    })
}

fn queued_owners(storage: &dyn Storage) -> StdResult<Vec<cosmwasm_std::Addr>> {
    let mut cursor = QUEUE_HEAD.load(storage)?;
    let end = NEXT_QUEUE_ID.load(storage)?;
    let mut owners = Vec::new();
    while cursor < end {
        if let Some(entry) = QUEUE.may_load(storage, cursor)? {
            if !owners.iter().any(|owner| owner == &entry.owner) {
                owners.push(entry.owner);
            }
        }
        cursor += 1;
    }
    Ok(owners)
}

fn any_epochs_behind(storage: &dyn Storage, owners: &[cosmwasm_std::Addr]) -> StdResult<bool> {
    for owner in owners {
        let user = load_user(storage, owner)?;
        if epochs_behind(storage, user.epoch)? > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn queued_epochs_remaining(storage: &dyn Storage) -> StdResult<u64> {
    let owners = queued_owners(storage)?;
    let mut remaining = 0u64;
    for owner in owners {
        let user = load_user(storage, &owner)?;
        remaining = remaining.saturating_add(epochs_behind(storage, user.epoch)?);
    }
    Ok(remaining)
}

fn fold_owners(
    storage: &mut dyn Storage,
    owners: &[cosmwasm_std::Addr],
    budget: &mut usize,
) -> StdResult<usize> {
    let mut applied = 0usize;
    for owner in owners {
        if *budget == 0 {
            break;
        }
        let mut user = load_user(storage, owner)?;
        if epochs_behind(storage, user.epoch)? == 0 {
            continue;
        }
        let fold = fold_user(storage, &mut user, *budget)?;
        USERS.save(storage, owner, &user)?;
        applied += fold.applied;
        *budget -= fold.applied;
    }
    Ok(applied)
}

fn sync_response(applied: usize, remaining: u64) -> Response {
    Response::new().add_event(
        Event::new("sync")
            .add_attribute("epochs_applied", applied.to_string())
            .add_attribute("epochs_remaining", remaining.to_string()),
    )
}

fn load_user(storage: &dyn Storage, owner: &cosmwasm_std::Addr) -> StdResult<UserStake> {
    Ok(USERS.may_load(storage, owner)?.unwrap_or(UserStake {
        shares: Uint128::zero(),
        yielding: Uint128::zero(),
        queued_yield: Uint128::zero(),
        index: Uint256::zero(),
        pending_uluna: Uint128::zero(),
        epoch: 0,
        pending: Uint128::zero(),
    }))
}

fn pos_of(user: &UserStake) -> YieldPos {
    YieldPos {
        yielding: user.yielding,
        index: user.index,
        pending_uluna: user.pending_uluna,
        epoch: user.epoch,
        pending_deep: user.pending,
    }
}

fn write_pos(user: &mut UserStake, pos: YieldPos) {
    user.yielding = pos.yielding;
    user.index = pos.index;
    user.pending_uluna = pos.pending_uluna;
    user.epoch = pos.epoch;
    user.pending = pos.pending_deep;
}

fn sweep_batches(storage: &mut dyn Storage, now: u64) -> StdResult<u64> {
    let mut cursor = BATCH_CURSOR.load(storage)?;
    let next = NEXT_BATCH_ID.load(storage)?;
    while cursor < next {
        match BATCHES.may_load(storage, cursor)? {
            Some(batch) if batch.completion_time > now => break,
            Some(_) | None => cursor += 1,
        }
    }
    BATCH_CURSOR.save(storage, &cursor)?;
    Ok(next - cursor)
}

fn open_batches(storage: &dyn Storage, now: u64) -> StdResult<u64> {
    let cursor = BATCH_CURSOR.load(storage)?;
    let next = NEXT_BATCH_ID.load(storage)?;
    let mut open = 0u64;
    for id in cursor..next {
        if let Some(batch) = BATCHES.may_load(storage, id)? {
            if batch.completion_time > now {
                open += 1;
            }
        }
    }
    Ok(open)
}

fn drain_queue(storage: &mut dyn Storage) -> StdResult<Vec<QueuedWithdrawal>> {
    let mut cursor = QUEUE_HEAD.load(storage)?;
    let end = NEXT_QUEUE_ID.load(storage)?;
    let mut entries = Vec::new();
    while cursor < end {
        if let Some(entry) = QUEUE.may_load(storage, cursor)? {
            entries.push(entry);
            QUEUE.remove(storage, cursor);
        }
        cursor += 1;
    }
    QUEUE_HEAD.save(storage, &end)?;
    Ok(entries)
}

fn scale_queue(entries: &mut [QueuedWithdrawal], actual: Uint128, queued: Uint128) -> StdResult<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let mut remaining = actual;
    let last = entries.len() - 1;
    for (index, entry) in entries.iter_mut().enumerate() {
        let scaled = if index == last {
            remaining
        } else {
            min_u128(entry.amount.multiply_ratio(actual, queued), remaining)
        };
        entry.amount = scaled;
        remaining = remaining.checked_sub(scaled)?;
    }
    Ok(())
}

fn drop_queued_id(storage: &mut dyn Storage, owner: &cosmwasm_std::Addr, id: u64) -> StdResult<()> {
    let mut ids = USER_QUEUE.may_load(storage, owner)?.unwrap_or_default();
    ids.retain(|open| *open != id);
    USER_QUEUE.save(storage, owner, &ids)?;
    Ok(())
}

fn user_queued(storage: &dyn Storage, owner: &cosmwasm_std::Addr) -> StdResult<Vec<QueuedResponse>> {
    let ids = USER_QUEUE.may_load(storage, owner)?.unwrap_or_default();
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        let entry = QUEUE.load(storage, id)?;
        rows.push(QueuedResponse {
            id: entry.id,
            amount: entry.amount,
        });
    }
    Ok(rows)
}

fn user_unbondings(
    storage: &dyn Storage,
    owner: &cosmwasm_std::Addr,
    now: u64,
) -> StdResult<Vec<UnbondingResponse>> {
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
