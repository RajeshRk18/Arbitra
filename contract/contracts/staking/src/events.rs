//! Contract events covering the whole staking position lifecycle.
use soroban_sdk::{contractevent, Address, Env};

use crate::types::PositionState;

/// Emitted once, when the contract configuration is written.
/// Topics: ["initialized", admin: Address]
#[contractevent(topics = ["initialized"])]
pub struct ContractInitialized {
    #[topic]
    pub admin: Address,
    pub treasury: Address,
    pub penalty_bps: u32,
}

/// Emitted when a staker locks funds into a new position.
/// Topics: ["staked", staker: Address, token: Address]
#[contractevent(topics = ["staked"])]
pub struct Staked {
    #[topic]
    pub staker: Address,
    #[topic]
    pub token: Address,
    pub position_id: u64,
    pub amount: i128,
    pub lock_duration: u64,
    pub unlock_at: u64,
}

/// Emitted on a normal withdrawal after the lock period elapsed.
/// Topics: ["unstaked", staker: Address, token: Address]
#[contractevent(topics = ["unstaked"])]
pub struct Unstaked {
    #[topic]
    pub staker: Address,
    #[topic]
    pub token: Address,
    pub position_id: u64,
    pub amount: i128,
}

/// Emitted when a staker exits a position early and pays a penalty.
/// Topics: ["emergency_withdrawn", staker: Address, token: Address]
#[contractevent(topics = ["emergency_withdrawn"])]
pub struct EmergencyWithdrawn {
    #[topic]
    pub staker: Address,
    #[topic]
    pub token: Address,
    pub position_id: u64,
    pub returned_amount: i128,
    pub penalty_amount: i128,
}

/// Emitted for every state machine transition of a position.
/// Topics: ["position_state", staker: Address]
#[contractevent(topics = ["position_state"])]
pub struct PositionStateChanged {
    #[topic]
    pub staker: Address,
    pub position_id: u64,
    pub from: PositionState,
    pub to: PositionState,
}

/// Emitted when the admin changes the penalty settings.
/// Topics: ["config_updated", admin: Address]
#[contractevent(topics = ["config_updated"])]
pub struct ConfigUpdated {
    #[topic]
    pub admin: Address,
    pub treasury: Address,
    pub penalty_bps: u32,
}

/// Emitted when the admin pauses or unpauses new stakes.
/// Topics: ["paused", admin: Address]
#[contractevent(topics = ["paused"])]
pub struct PauseChanged {
    #[topic]
    pub admin: Address,
    pub paused: bool,
}

pub(crate) fn contract_initialized(env: &Env, admin: Address, treasury: Address, penalty_bps: u32) {
    ContractInitialized {
        admin,
        treasury,
        penalty_bps,
    }
    .publish(env);
}

pub(crate) fn staked(
    env: &Env,
    staker: Address,
    token: Address,
    position_id: u64,
    amount: i128,
    lock_duration: u64,
    unlock_at: u64,
) {
    Staked {
        staker,
        token,
        position_id,
        amount,
        lock_duration,
        unlock_at,
    }
    .publish(env);
}

pub(crate) fn unstaked(env: &Env, staker: Address, token: Address, position_id: u64, amount: i128) {
    Unstaked {
        staker,
        token,
        position_id,
        amount,
    }
    .publish(env);
}

pub(crate) fn emergency_withdrawn(
    env: &Env,
    staker: Address,
    token: Address,
    position_id: u64,
    returned_amount: i128,
    penalty_amount: i128,
) {
    EmergencyWithdrawn {
        staker,
        token,
        position_id,
        returned_amount,
        penalty_amount,
    }
    .publish(env);
}

pub(crate) fn position_state_changed(
    env: &Env,
    staker: Address,
    position_id: u64,
    from: PositionState,
    to: PositionState,
) {
    PositionStateChanged {
        staker,
        position_id,
        from,
        to,
    }
    .publish(env);
}

pub(crate) fn config_updated(env: &Env, admin: Address, treasury: Address, penalty_bps: u32) {
    ConfigUpdated {
        admin,
        treasury,
        penalty_bps,
    }
    .publish(env);
}

pub(crate) fn pause_changed(env: &Env, admin: Address, paused: bool) {
    PauseChanged { admin, paused }.publish(env);
}
