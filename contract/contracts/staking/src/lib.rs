#![no_std]

//! Staking Contract
//!
//! Lets users lock tokens into individually tracked staking positions, keeps
//! per staker / per token balances, and enforces the position state machine
//! (`Active -> Locked -> Claimable -> Withdrawn`) with lock period checks,
//! admin gated pausing and a penalised emergency exit.
//!
//! See [`staking_impl`] for the documented state machine.

pub mod errors;
pub mod events;
pub mod staking_impl;
pub mod storage;
pub mod types;
pub mod upgrade;

#[cfg(test)]
mod tests;

// Re-export public APIs
pub use errors::StakingError;
pub use staking_impl::{StakingContract, StakingContractClient};
pub use storage::StakingStorage;
pub use types::{
    DataKey, PositionState, StakingConfig, StakingPosition, BPS_DENOMINATOR,
    MAX_LOCK_DURATION_SECS, MIN_LOCK_DURATION_SECS,
};
pub use upgrade::UpgradeProposal;
