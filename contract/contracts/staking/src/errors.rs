//! Custom error types for the Staking contract.
//! Each error maps to a unique contract error code.
use soroban_sdk::contracterror;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum StakingError {
    /// Contract has not been initialized yet
    NotInitialized = 1,
    /// Contract has already been initialized
    AlreadyInitialized = 2,
    /// Caller is not authorized to perform this action
    Unauthorized = 3,
    /// Contract is paused; new stakes are rejected
    Paused = 4,
    /// Stake amount must be strictly positive
    InvalidAmount = 5,
    /// Lock duration outside of the accepted `[MIN, MAX]` range
    InvalidLockDuration = 6,
    /// Penalty basis points exceed 10_000 (100%)
    InvalidPenalty = 7,
    /// No position exists for the requested id
    PositionNotFound = 8,
    /// Position is not in a state that allows this operation
    InvalidState = 9,
    /// Lock period has not elapsed yet
    LockPeriodNotExpired = 10,
    /// Position has already been withdrawn (terminal state)
    AlreadyWithdrawn = 11,
    /// Arithmetic overflow/underflow while updating balances
    ArithmeticError = 12,
    /// Staker and treasury/admin addresses must be distinct where required
    InvalidAddress = 13,
    /// Upgrade proposal does not exist
    UpgradeProposalNotFound = 14,
    /// An upgrade proposal with this id already exists
    UpgradeProposalExists = 15,
    /// Upgrade proposal has already been executed
    UpgradeAlreadyExecuted = 16,
    /// Upgrade time lock has not elapsed yet
    UpgradeNotReady = 17,
}
