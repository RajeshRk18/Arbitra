//! Data structures, constants and enums for the Staking contract.
use soroban_sdk::{contracttype, Address, String};

/// Minimum accepted lock duration in seconds (1 hour).
pub const MIN_LOCK_DURATION_SECS: u64 = 3_600;

/// Maximum accepted lock duration in seconds (~4 years).
pub const MAX_LOCK_DURATION_SECS: u64 = 126_144_000;

/// Basis point denominator: 10_000 bps == 100%.
pub const BPS_DENOMINATOR: u32 = 10_000;

/// TTL threshold/extension used for persistent and instance storage entries.
/// Mirrors the value used by the sibling contracts in this workspace.
pub const LEDGER_TTL: u32 = 500_000;

/// Lifecycle state of a [`StakingPosition`].
///
/// See the module documentation of [`crate::staking_impl`] for the full
/// state machine and the list of transitions that are considered valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[contracttype]
pub enum PositionState {
    /// Position has been created and funded, the lock has not been applied yet.
    /// Transient: `stake()` applies the lock in the same invocation.
    Active = 0,
    /// Lock period is in force (`now < unlock_at`). The position is immutable
    /// apart from the transitions to `Claimable` or `Withdrawn`.
    Locked = 1,
    /// Lock period has elapsed (`now >= unlock_at`); the staker may unstake.
    Claimable = 2,
    /// Terminal state. Funds have left the contract, the position is closed.
    Withdrawn = 3,
}

impl PositionState {
    /// Whether moving from `self` to `next` is a valid state machine edge.
    ///
    /// Valid edges:
    /// * `Active    -> Locked`     (lock applied by `stake`)
    /// * `Active    -> Withdrawn`  (emergency exit of an unlocked position)
    /// * `Locked    -> Claimable`  (lock period elapsed)
    /// * `Locked    -> Withdrawn`  (emergency exit, penalty applies)
    /// * `Claimable -> Withdrawn`  (normal unstake)
    ///
    /// `Withdrawn` is terminal: no edge leaves it.
    pub fn can_transition_to(&self, next: PositionState) -> bool {
        matches!(
            (self, next),
            (PositionState::Active, PositionState::Locked)
                | (PositionState::Active, PositionState::Withdrawn)
                | (PositionState::Locked, PositionState::Claimable)
                | (PositionState::Locked, PositionState::Withdrawn)
                | (PositionState::Claimable, PositionState::Withdrawn)
        )
    }

    /// True when the position can no longer change (terminal state).
    pub fn is_terminal(&self) -> bool {
        matches!(self, PositionState::Withdrawn)
    }
}

/// A single staking position: an amount of one token locked by one staker.
#[derive(Clone, Debug, PartialEq, Eq)]
#[contracttype]
pub struct StakingPosition {
    /// Monotonically increasing identifier, unique per contract instance.
    pub id: u64,
    /// Address that owns the position and is allowed to withdraw it.
    pub staker: Address,
    /// Token contract address holding the staked asset.
    pub token: Address,
    /// Staked principal (always strictly positive).
    pub amount: i128,
    /// Ledger timestamp at which the position was created.
    pub staked_at: u64,
    /// Requested lock duration in seconds.
    pub lock_duration: u64,
    /// Ledger timestamp at which the lock expires (`staked_at + lock_duration`).
    pub unlock_at: u64,
    /// Current lifecycle state.
    pub state: PositionState,
    /// Ledger timestamp of the withdrawal, set once the position is `Withdrawn`.
    pub withdrawn_at: Option<u64>,
    /// Emergency withdrawal penalty rate in basis points, captured from the
    /// configuration when the position was opened. Later admin changes to
    /// [`StakingConfig::penalty_bps`] never apply to an existing position: the
    /// terms of a locked position are immutable.
    pub penalty_bps: u32,
    /// Penalty charged on an emergency withdrawal (0 for a normal unstake).
    pub penalty_paid: i128,
}

/// Contract level configuration, stored in instance storage.
#[derive(Clone, Debug, PartialEq, Eq)]
#[contracttype]
pub struct StakingConfig {
    /// Address allowed to pause the contract and change the penalty settings.
    pub admin: Address,
    /// Emergency withdrawal penalty in basis points (0..=10_000) applied to
    /// positions opened from now on. Existing positions keep the rate they
    /// were opened with (see [`StakingPosition::penalty_bps`]).
    pub penalty_bps: u32,
    /// Address receiving the emergency withdrawal penalties.
    pub treasury: Address,
    /// When true new stakes are rejected. Exits are never blocked.
    pub paused: bool,
}

/// Storage key variants used by the staking contract.
#[derive(Clone, Debug, Eq, PartialEq)]
#[contracttype]
pub enum DataKey {
    /// Contract configuration (instance storage).
    Config,
    /// Staking position by id: `DataKey::Position(position_id)`.
    Position(u64),
    /// Counter handing out the next position id (instance storage).
    NextPositionId,
    /// Total staked principal per staker per token:
    /// `DataKey::Balance(staker, token) => i128`.
    Balance(Address, Address),
    /// Ids of every position ever opened by a staker:
    /// `DataKey::StakerPositions(staker) => Vec<u64>`.
    StakerPositions(Address),
    /// Upgrade proposal by id.
    UpgradeProposal(String),
}
