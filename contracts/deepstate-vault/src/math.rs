use cosmwasm_schema::cw_serde;
use cosmwasm_std::{StdError, StdResult, Uint128, Uint256};

/// DeepState credited per share, scaled by 1e18 so pro-rata splits stay integral.
pub fn index_scale() -> Uint256 {
    Uint256::from(1_000_000_000_000_000_000u128)
}

pub const FEE_DENOM: u128 = 10_000;
pub const MAX_FEE_BPS: u16 = 5_000;
pub const MAX_UNBONDINGS_PER_USER: usize = 32;
pub const MAX_UNBONDING_PERIOD: u64 = 31 * 24 * 60 * 60;
pub const DEFAULT_UNBONDING_PERIOD: u64 = 21 * 24 * 60 * 60;
/// phoenix-1 `max_entries`: one delegator can have this many open unbondings per validator.
pub const MAX_CHAIN_UNBONDING_ENTRIES: u64 = 7;
/// One undelegate batch per window. 21 days / 7 entries = 3 days, so a full queue cannot exceed the chain cap.
pub const UNBONDING_BATCH_INTERVAL: u64 = 3 * 24 * 60 * 60;
/// Direct-pool harvest uses an Astroport cumulative price at least this old.
pub const TWAP_WINDOW: u64 = 30 * 60;
/// Astroport `TWAP_PRECISION`. Cumulative price is scaled by 10^6.
pub const TWAP_PRECISION: u128 = 1_000_000;
/// Direct-pool buys may fill at most this far under the 30-minute average.
pub const TWAP_DISCOUNT_BPS: u128 = 100;
pub const LUNA_DENOM: &str = "uluna";

/// Rewards auto-paid when a staking message spends `spent` liquid uluna.
/// `after = before - spent + rewards` on a delegate.
pub fn rewards_from_staking(before: Uint128, after: Uint128, spent: Uint128) -> Uint128 {
    after.saturating_add(spent).saturating_sub(before)
}

/// Floor the team fee. Dust stays in the swap leg, so it is bought for depositors.
pub fn split_fee(gross: Uint128, fee_bps: u16) -> StdResult<(Uint128, Uint128)> {
    let fee = gross.checked_multiply_ratio(u128::from(fee_bps), FEE_DENOM)?;
    let swap = gross.checked_sub(fee)?;
    Ok((fee, swap))
}

/// 1 share per uluna on an empty vault. Afterwards, shares are pro-rata to the
/// live delegation so a slash is socialised across shareholders.
pub fn shares_for_deposit(
    amount: Uint128,
    total_shares: Uint128,
    total_delegated: Uint128,
) -> Result<Uint128, StdError> {
    if amount.is_zero() {
        return Err(StdError::msg("zero deposit"));
    }
    if total_shares.is_zero() {
        return Ok(amount);
    }
    if total_delegated.is_zero() {
        return Err(StdError::msg("fully slashed"));
    }
    let shares = amount.checked_multiply_ratio(total_shares, total_delegated)?;
    if shares.is_zero() {
        return Err(StdError::msg("deposit too small"));
    }
    Ok(shares)
}

pub fn luna_for_shares(
    shares: Uint128,
    total_shares: Uint128,
    total_delegated: Uint128,
) -> StdResult<Uint128> {
    if shares.is_zero() || total_shares.is_zero() {
        return Err(StdError::msg("zero shares"));
    }
    if shares > total_shares {
        return Err(StdError::msg("shares exceed supply"));
    }
    Ok(shares.checked_multiply_ratio(total_delegated, total_shares)?)
}

/// Share price after a slash of stake that is still delegated.
/// Queued exits take the same percent as the LUNA that stays.
/// The remainder of the division stays with the active side, matching `sync_slash`.
pub fn fair_active(live: Uint128, active: Uint128, queued: Uint128) -> Uint128 {
    let book = active.saturating_add(queued);
    if book.is_zero() || live >= book {
        return active;
    }
    if queued.is_zero() {
        return live;
    }
    let new_queued = queued.multiply_ratio(live, book);
    live.saturating_sub(new_queued)
}

pub fn credit_index(index: Uint256, total_shares: Uint128, amount: Uint128) -> StdResult<Uint256> {
    if total_shares.is_zero() || amount.is_zero() {
        return Ok(index);
    }
    let delta = Uint256::from(amount)
        .checked_mul(index_scale())?
        .checked_div(Uint256::from(total_shares))?;
    index
        .checked_add(delta)
        .map_err(|err| StdError::msg(err.to_string()))
}

pub fn pending_rewards(
    shares: Uint128,
    user_index: Uint256,
    global_index: Uint256,
    stored: Uint128,
) -> StdResult<Uint128> {
    if shares.is_zero() || global_index == user_index {
        return Ok(stored);
    }
    let delta = global_index
        .checked_sub(user_index)
        .map_err(|err| StdError::msg(err.to_string()))?;
    let accrued = Uint256::from(shares)
        .checked_mul(delta)?
        .checked_div(index_scale())?;
    stored
        .checked_add(Uint128::try_from(accrued)?)
        .map_err(StdError::msg)
}

/// One keeper swap. `uluna_index` is the yield index after the uluna in `gross` was assigned.
#[cw_serde]
pub struct RewardEpoch {
    pub uluna_index: Uint256,
    pub gross: Uint128,
    pub deep: Uint128,
}

/// A depositor's place in the yield index. `pending_deep` is DeepState already bought.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YieldPos {
    pub yielding: Uint128,
    pub index: Uint256,
    pub pending_uluna: Uint128,
    pub epoch: u64,
    pub pending_deep: Uint128,
}

pub fn bump_yield_index(
    index: Uint256,
    incoming: Uint128,
    total_yielding: Uint128,
) -> StdResult<Uint256> {
    if incoming.is_zero() || total_yielding.is_zero() {
        return Ok(index);
    }
    let delta = Uint256::from(incoming)
        .checked_mul(index_scale())?
        .checked_div(Uint256::from(total_yielding))?;
    index
        .checked_add(delta)
        .map_err(|err| StdError::msg(err.to_string()))
}

pub fn uluna_slice(yielding: Uint128, from: Uint256, to: Uint256) -> StdResult<Uint128> {
    if yielding.is_zero() || to <= from {
        return Ok(Uint128::zero());
    }
    let delta = to
        .checked_sub(from)
        .map_err(|err| StdError::msg(err.to_string()))?;
    let accrued = Uint256::from(yielding)
        .checked_mul(delta)?
        .checked_div(index_scale())?;
    Uint128::try_from(accrued).map_err(StdError::msg)
}

/// Convert yield that already has a swap. The open tail after the last epoch is returned, not stored.
pub fn project_yield(
    mut pos: YieldPos,
    global_index: Uint256,
    epochs: &[RewardEpoch],
) -> StdResult<(YieldPos, Uint128)> {
    for epoch in epochs {
        if epoch.uluna_index < pos.index {
            pos.epoch += 1;
            continue;
        }
        let accrued = pos
            .pending_uluna
            .checked_add(uluna_slice(pos.yielding, pos.index, epoch.uluna_index)?)?;
        if !epoch.gross.is_zero() && !epoch.deep.is_zero() && !accrued.is_zero() {
            let deep = accrued.checked_multiply_ratio(epoch.deep, epoch.gross)?;
            pos.pending_deep = pos.pending_deep.checked_add(deep)?;
        }
        pos.pending_uluna = Uint128::zero();
        pos.index = epoch.uluna_index;
        pos.epoch += 1;
    }
    let tail = uluna_slice(pos.yielding, pos.index, global_index)?;
    Ok((pos, tail))
}

/// Lock yield earned so far, then the caller may change `yielding`.
pub fn freeze_yield(
    pos: YieldPos,
    global_index: Uint256,
    epochs: &[RewardEpoch],
) -> StdResult<YieldPos> {
    let (mut pos, tail) = project_yield(pos, global_index, epochs)?;
    pos.pending_uluna = pos.pending_uluna.checked_add(tail)?;
    if global_index < pos.index {
        return Err(StdError::msg("yield index went backwards"));
    }
    pos.index = global_index;
    Ok(pos)
}