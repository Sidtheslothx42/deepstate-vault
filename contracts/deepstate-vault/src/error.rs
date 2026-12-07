use cosmwasm_std::{
    CheckedMultiplyRatioError, ConversionOverflowError, OverflowError, StdError,
};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum ContractError {
    #[error("{0}")]
    Std(#[from] StdError),

    #[error("{0}")]
    Overflow(#[from] OverflowError),

    #[error("{0}")]
    Conversion(#[from] ConversionOverflowError),

    #[error("{0}")]
    Ratio(#[from] CheckedMultiplyRatioError),

    #[error("unauthorized")]
    Unauthorized,

    #[error("deposits are paused")]
    DepositsPaused,

    #[error("withdrawals are paused")]
    WithdrawalsPaused,

    #[error("harvest is paused")]
    HarvestPaused,

    #[error("harvest already in progress")]
    HarvestInProgress,

    #[error("no uluna sent")]
    NoFunds,

    #[error("amount must be greater than zero")]
    ZeroAmount,

    #[error("send only native uluna")]
    InvalidFunds,

    #[error("this entry point does not accept funds")]
    UnexpectedFunds,

    #[error("insufficient shares")]
    InsufficientShares,

    #[error("deposit is too small to mint a share")]
    DepositTooSmall,

    #[error("delegation was fully slashed")]
    FullySlashed,

    #[error("nothing currently unbonded and matured")]
    NothingToRelease,

    #[error("unbonded luna is not in the contract yet")]
    UnbondingNotReleased,

    #[error("too many open unbondings")]
    TooManyUnbondings,

    #[error("unbonding entry not found")]
    UnbondingNotFound,

    #[error("nothing to claim")]
    NothingToClaim,

    #[error("sync required")]
    SyncRequired,

    #[error("queued yield exceeds yielding")]
    QueuedYieldInvariant,

    #[error("harvest is restricted to the keeper")]
    NotKeeper,

    #[error("min_deepstate must be greater than zero")]
    MinReceiveRequired,

    #[error("simulated return is below min_deepstate")]
    Slippage,

    #[error("unbonding batch is not due yet")]
    BatchTooSoon,

    #[error("phoenix-1 allows only 7 open unbondings to one validator")]
    ChainUnbondingFull,

    #[error("nothing queued to unstake")]
    NothingQueued,

    #[error("team fee cannot exceed {max} bps")]
    FeeTooHigh { max: u16 },

    #[error("max spread cannot exceed 15%")]
    SpreadTooHigh,

    #[error("unbonding period must be from 1 second through 31 days")]
    InvalidUnbondingPeriod,

    #[error("validator must be a terravaloper address")]
    InvalidValidator,

    #[error("validator is not in the active set")]
    ValidatorInactive,

    #[error("direct-pool price is younger than 30 minutes")]
    TwapNotReady,

    #[error("pool must be a two-sided uluna / deepstate pair")]
    InvalidPool,

    #[error("router and swap operations must be set together")]
    InvalidRouteConfig,

    #[error("swap route must start with uluna and end in the deepstate token")]
    InvalidRoute,

    #[error("swap simulation returned zero")]
    NoLiquidity,

    #[error("unknown reply id {id}")]
    UnknownReply { id: u64 },
}
