//! Core staking lifecycle: staking, unstaking, emergency exits and queries.
//!
//! # Position state machine
//!
//! ```text
//!                      stake()
//!                         │  (tokens transferred in, lock applied atomically)
//!                         ▼
//!                    ┌────────┐   lock applied    ┌────────┐
//!                    │ Active │ ────────────────► │ Locked │
//!                    └────────┘                   └────────┘
//!                         │                        │      │
//!                         │                        │      │ now >= unlock_at
//!                         │                        │      │ (update_position_state
//!                         │  emergency_withdraw()  │      │  or lazily in unstake)
//!                         │  (no penalty, lock     │      ▼
//!                         │   never applied)       │ ┌───────────┐
//!                         │                        │ │ Claimable │
//!                         │   emergency_withdraw() │ └───────────┘
//!                         │   (penalty_bps applies)│      │
//!                         │                        │      │ unstake()
//!                         ▼                        ▼      ▼
//!                       ┌───────────────────────────────────┐
//!                       │            Withdrawn              │  (terminal)
//!                       └───────────────────────────────────┘
//! ```
//!
//! * `Active` is the creation state. `stake()` applies the lock in the same
//!   invocation, so a freshly created position is observed as `Locked`.
//! * `Locked` positions are **immutable**: no entry point may change any field
//!   of a locked position other than performing one of the two transitions
//!   above (`Locked -> Claimable` once the lock elapsed, or
//!   `Locked -> Withdrawn` through the penalised emergency exit).
//! * `Claimable` is reached once `now >= unlock_at`. The transition can be
//!   realised explicitly through [`StakingContract::update_position_state`] or
//!   lazily inside [`StakingContract::unstake`]. Read-only queries report the
//!   effective (time-adjusted) state so callers never see a stale `Locked`.
//! * `Withdrawn` is terminal; every further mutation is rejected with
//!   `AlreadyWithdrawn`.
//!
//! # Pausing
//!
//! `set_paused(true)` blocks `stake` only. `unstake`, `update_position_state`
//! and `emergency_withdraw` stay available on purpose: a user must always be
//! able to exit a position, even while the contract is paused.
//!
//! # Immutable position terms
//!
//! The emergency withdrawal rate is snapshotted into the position when it is
//! opened. Admin changes to [`StakingConfig::penalty_bps`] therefore only
//! affect future positions and can never retroactively increase the penalty
//! charged on funds that are already locked.
use soroban_sdk::{contract, contractimpl, token, Address, Env, String, Vec};

use crate::errors::StakingError;
use crate::events;
use crate::storage::StakingStorage;
use crate::types::{
    PositionState, StakingConfig, StakingPosition, BPS_DENOMINATOR, MAX_LOCK_DURATION_SECS,
    MIN_LOCK_DURATION_SECS,
};
use crate::upgrade;

/// Staking positions and balance management contract.
#[contract]
pub struct StakingContract;

#[contractimpl]
impl StakingContract {
    /// Initialize the contract configuration. Callable exactly once.
    ///
    /// # Arguments
    /// * `admin` - Address allowed to pause the contract and edit the penalty
    /// * `penalty_bps` - Emergency withdrawal penalty in basis points (<= 10_000)
    /// * `treasury` - Address receiving the emergency withdrawal penalties
    ///
    /// # Errors
    /// * `AlreadyInitialized` - Configuration already exists
    /// * `InvalidPenalty` - `penalty_bps` exceeds 10_000 (100%)
    /// * `InvalidAddress` - Admin or treasury is the staking contract itself
    pub fn initialize(
        env: Env,
        admin: Address,
        penalty_bps: u32,
        treasury: Address,
    ) -> Result<(), StakingError> {
        if StakingStorage::has_config(&env) {
            return Err(StakingError::AlreadyInitialized);
        }
        if penalty_bps > BPS_DENOMINATOR {
            return Err(StakingError::InvalidPenalty);
        }
        let contract = env.current_contract_address();
        // The contract can never authorize itself, so either address pointing
        // at the contract would permanently brick the admin entry points or
        // trap the penalty share inside the contract.
        if treasury == contract || admin == contract {
            return Err(StakingError::InvalidAddress);
        }

        admin.require_auth();

        let config = StakingConfig {
            admin: admin.clone(),
            penalty_bps,
            treasury: treasury.clone(),
            paused: false,
        };
        StakingStorage::save_config(&env, &config);

        events::contract_initialized(&env, admin, treasury, penalty_bps);

        Ok(())
    }

    /// Lock `amount` of `token` for `lock_duration` seconds.
    ///
    /// CHECKS: contract initialized and not paused, positive amount, lock
    /// duration inside `[MIN_LOCK_DURATION_SECS, MAX_LOCK_DURATION_SECS]`.
    ///
    /// EFFECTS: creates the position (`Active` -> `Locked`), snapshots the
    /// emergency penalty rate, indexes the position under the staker and
    /// increases the staker/token balance.
    ///
    /// INTERACTIONS: pulls `amount` from the staker into the contract.
    ///
    /// # Returns
    /// The id of the newly created position.
    ///
    /// # Errors
    /// * `NotInitialized` - Contract has no configuration yet
    /// * `Paused` - New stakes are currently disabled
    /// * `InvalidAmount` - `amount` is zero or negative
    /// * `InvalidLockDuration` - Lock duration outside the accepted range
    /// * `InvalidAddress` - `token` is the staking contract itself
    /// * `ArithmeticError` - Balance or timestamp arithmetic overflowed
    pub fn stake(
        env: Env,
        staker: Address,
        token: Address,
        amount: i128,
        lock_duration: u64,
    ) -> Result<u64, StakingError> {
        let config = StakingStorage::get_config(&env)?;
        if config.paused {
            return Err(StakingError::Paused);
        }
        if amount <= 0 {
            return Err(StakingError::InvalidAmount);
        }
        if !(MIN_LOCK_DURATION_SECS..=MAX_LOCK_DURATION_SECS).contains(&lock_duration) {
            return Err(StakingError::InvalidLockDuration);
        }
        if token == env.current_contract_address() {
            return Err(StakingError::InvalidAddress);
        }

        staker.require_auth();

        let now = env.ledger().timestamp();
        let unlock_at = now
            .checked_add(lock_duration)
            .ok_or(StakingError::ArithmeticError)?;
        let position_id = StakingStorage::next_position_id(&env)?;

        // EFFECTS: the position is created in `Active` and the lock is applied
        // atomically, so it is never observable in the `Active` state.
        let mut position = StakingPosition {
            id: position_id,
            staker: staker.clone(),
            token: token.clone(),
            amount,
            staked_at: now,
            lock_duration,
            unlock_at,
            state: PositionState::Active,
            withdrawn_at: None,
            // Snapshot the penalty rate: the terms a staker agreed to when
            // locking the funds must not change under them afterwards.
            penalty_bps: config.penalty_bps,
            penalty_paid: 0,
        };
        Self::transition(&env, &mut position, PositionState::Locked)?;

        StakingStorage::save_position(&env, &position);
        StakingStorage::add_staker_position(&env, &staker, position_id);
        StakingStorage::increase_balance(&env, &staker, &token, amount)?;

        // INTERACTIONS: pull the funds in only after the state is committed.
        let contract = env.current_contract_address();
        token::Client::new(&env, &token).transfer(&staker, &contract, &amount);

        events::staked(
            &env,
            staker,
            token,
            position_id,
            amount,
            lock_duration,
            unlock_at,
        );

        Ok(position_id)
    }

    /// Realise the time based `Locked -> Claimable` transition of a position
    /// and keep its storage entries alive.
    ///
    /// Permissionless: it only reflects the passage of time and never moves
    /// funds. Positions that are not `Locked`, or whose lock has not elapsed,
    /// are returned unchanged.
    ///
    /// Lock periods may run for far longer than the storage TTL window, so
    /// this entry point doubles as the keep alive for the position, the staker
    /// balance and the staker index: anyone may call it to stop a long lived
    /// position from being archived before its lock elapses.
    ///
    /// # Returns
    /// The state of the position after the call.
    ///
    /// # Errors
    /// * `PositionNotFound` - No position with this id
    /// * `AlreadyWithdrawn` - Position is in the terminal state
    pub fn update_position_state(
        env: Env,
        position_id: u64,
    ) -> Result<PositionState, StakingError> {
        let mut position = StakingStorage::require_position(&env, position_id)?;
        if position.state.is_terminal() {
            return Err(StakingError::AlreadyWithdrawn);
        }

        if position.state == PositionState::Locked && env.ledger().timestamp() >= position.unlock_at
        {
            Self::transition(&env, &mut position, PositionState::Claimable)?;
            StakingStorage::save_position(&env, &position);
        }

        // Refresh the TTLs even when nothing changed, so a still locked
        // position stays reachable for the whole lock period.
        StakingStorage::extend_position_ttl(&env, &position);

        Ok(position.state)
    }

    /// Withdraw a position in full once its lock period elapsed.
    ///
    /// CHECKS: caller owns the position, position is not withdrawn, the lock
    /// has expired.
    ///
    /// EFFECTS: `Locked -> Claimable -> Withdrawn`, balance decreased.
    ///
    /// INTERACTIONS: returns the full principal to the staker.
    ///
    /// # Returns
    /// The amount transferred back to the staker.
    ///
    /// # Errors
    /// * `PositionNotFound` - No position with this id
    /// * `Unauthorized` - Caller is not the owner of the position
    /// * `AlreadyWithdrawn` - Position has already been closed
    /// * `LockPeriodNotExpired` - `now < unlock_at`
    /// * `InvalidState` - Position is in a state that cannot be unstaked
    pub fn unstake(env: Env, staker: Address, position_id: u64) -> Result<i128, StakingError> {
        let mut position = StakingStorage::require_position(&env, position_id)?;
        if position.staker != staker {
            return Err(StakingError::Unauthorized);
        }
        if position.state.is_terminal() {
            return Err(StakingError::AlreadyWithdrawn);
        }

        staker.require_auth();

        let now = env.ledger().timestamp();
        if now < position.unlock_at {
            return Err(StakingError::LockPeriodNotExpired);
        }

        // Lazily realise `Locked -> Claimable` before closing the position.
        if position.state == PositionState::Locked {
            Self::transition(&env, &mut position, PositionState::Claimable)?;
        }
        if position.state != PositionState::Claimable {
            return Err(StakingError::InvalidState);
        }

        let amount = position.amount;
        let token = position.token.clone();

        // EFFECTS
        Self::transition(&env, &mut position, PositionState::Withdrawn)?;
        position.withdrawn_at = Some(now);
        StakingStorage::save_position(&env, &position);
        StakingStorage::decrease_balance(&env, &staker, &token, amount)?;

        // INTERACTIONS
        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &staker,
            &amount,
        );

        events::unstaked(&env, staker, token, position_id, amount);

        Ok(amount)
    }

    /// Exit a position before its lock elapsed, paying the configured penalty.
    ///
    /// The penalty (`amount * penalty_bps / 10_000`) is routed to the treasury
    /// and the remainder is returned to the staker. The rate used is the one
    /// snapshotted on the position when it was opened, never the current
    /// configuration, so an admin cannot raise the penalty on funds that are
    /// already locked. Withdrawing a position whose lock already elapsed
    /// charges no penalty. Emergency withdrawal is intentionally **not**
    /// blocked while the contract is paused.
    ///
    /// # Returns
    /// The penalty amount that was routed to the treasury.
    ///
    /// # Errors
    /// * `NotInitialized` - Contract has no configuration yet
    /// * `PositionNotFound` - No position with this id
    /// * `Unauthorized` - Caller is not the owner of the position
    /// * `AlreadyWithdrawn` - Position has already been closed
    /// * `ArithmeticError` - Penalty or balance arithmetic overflowed
    pub fn emergency_withdraw(
        env: Env,
        staker: Address,
        position_id: u64,
    ) -> Result<i128, StakingError> {
        let config = StakingStorage::get_config(&env)?;
        let mut position = StakingStorage::require_position(&env, position_id)?;
        if position.staker != staker {
            return Err(StakingError::Unauthorized);
        }
        if position.state.is_terminal() {
            return Err(StakingError::AlreadyWithdrawn);
        }

        staker.require_auth();

        let now = env.ledger().timestamp();
        let amount = position.amount;
        let token = position.token.clone();

        // A position whose lock already elapsed pays no penalty.
        let penalty = if now < position.unlock_at {
            Self::penalty_for(amount, position.penalty_bps)?
        } else {
            0
        };
        let payout = amount
            .checked_sub(penalty)
            .ok_or(StakingError::ArithmeticError)?;

        // EFFECTS
        Self::transition(&env, &mut position, PositionState::Withdrawn)?;
        position.withdrawn_at = Some(now);
        position.penalty_paid = penalty;
        StakingStorage::save_position(&env, &position);
        StakingStorage::decrease_balance(&env, &staker, &token, amount)?;

        // INTERACTIONS
        let client = token::Client::new(&env, &token);
        let contract = env.current_contract_address();
        if payout > 0 {
            client.transfer(&contract, &staker, &payout);
        }
        if penalty > 0 {
            client.transfer(&contract, &config.treasury, &penalty);
        }

        events::emergency_withdrawn(&env, staker, token, position_id, payout, penalty);

        Ok(penalty)
    }

    // --- Admin controls ---

    /// Pause or unpause new stakes (admin only). Exits are never blocked.
    ///
    /// # Errors
    /// * `NotInitialized` - Contract has no configuration yet
    /// * `Unauthorized` - Caller is not the configured admin
    pub fn set_paused(env: Env, admin: Address, paused: bool) -> Result<(), StakingError> {
        let mut config = Self::require_admin(&env, &admin)?;
        config.paused = paused;
        StakingStorage::save_config(&env, &config);
        events::pause_changed(&env, admin, paused);
        Ok(())
    }

    /// Update the emergency withdrawal penalty (admin only).
    ///
    /// Applies to positions opened after this call only. Positions that are
    /// already locked keep the rate they were opened with.
    ///
    /// # Errors
    /// * `NotInitialized` - Contract has no configuration yet
    /// * `Unauthorized` - Caller is not the configured admin
    /// * `InvalidPenalty` - `penalty_bps` exceeds 10_000 (100%)
    pub fn update_penalty(env: Env, admin: Address, penalty_bps: u32) -> Result<(), StakingError> {
        if penalty_bps > BPS_DENOMINATOR {
            return Err(StakingError::InvalidPenalty);
        }
        let mut config = Self::require_admin(&env, &admin)?;
        config.penalty_bps = penalty_bps;
        StakingStorage::save_config(&env, &config);
        events::config_updated(&env, admin, config.treasury, penalty_bps);
        Ok(())
    }

    /// Update the penalty recipient (admin only).
    ///
    /// # Errors
    /// * `NotInitialized` - Contract has no configuration yet
    /// * `Unauthorized` - Caller is not the configured admin
    /// * `InvalidAddress` - Treasury is the staking contract itself
    pub fn set_treasury(env: Env, admin: Address, treasury: Address) -> Result<(), StakingError> {
        if treasury == env.current_contract_address() {
            return Err(StakingError::InvalidAddress);
        }
        let mut config = Self::require_admin(&env, &admin)?;
        config.treasury = treasury.clone();
        StakingStorage::save_config(&env, &config);
        events::config_updated(&env, admin, treasury, config.penalty_bps);
        Ok(())
    }

    // --- Queries (no authorization required) ---

    /// Fetch a position by id, reporting its effective (time adjusted) state.
    ///
    /// # Errors
    /// * `PositionNotFound` - No position with this id
    pub fn get_position(env: Env, position_id: u64) -> Result<StakingPosition, StakingError> {
        let mut position = StakingStorage::require_position(&env, position_id)?;
        if position.state == PositionState::Locked && env.ledger().timestamp() >= position.unlock_at
        {
            position.state = PositionState::Claimable;
        }
        Ok(position)
    }

    /// Total principal currently staked by `staker` for `token` (0 when none).
    pub fn get_balance(env: Env, staker: Address, token: Address) -> i128 {
        StakingStorage::get_balance(&env, &staker, &token)
    }

    /// Ids of every position ever opened by `staker`, withdrawn ones included.
    pub fn get_staker_positions(env: Env, staker: Address) -> Vec<u64> {
        StakingStorage::get_staker_positions(&env, &staker)
    }

    /// Current contract configuration.
    ///
    /// # Errors
    /// * `NotInitialized` - Contract has no configuration yet
    pub fn get_config(env: Env) -> Result<StakingConfig, StakingError> {
        StakingStorage::get_config(&env)
    }

    /// Penalty that an emergency withdrawal of `position_id` would charge now,
    /// using the rate snapshotted on the position.
    ///
    /// # Errors
    /// * `PositionNotFound` - No position with this id
    /// * `AlreadyWithdrawn` - Position has already been closed
    /// * `ArithmeticError` - Penalty arithmetic overflowed
    pub fn quote_emergency_penalty(env: Env, position_id: u64) -> Result<i128, StakingError> {
        let position = StakingStorage::require_position(&env, position_id)?;
        if position.state.is_terminal() {
            return Err(StakingError::AlreadyWithdrawn);
        }
        if env.ledger().timestamp() >= position.unlock_at {
            return Ok(0);
        }
        Self::penalty_for(position.amount, position.penalty_bps)
    }

    // --- Upgrade functions ---

    /// Propose a contract upgrade (admin only).
    pub fn propose_upgrade(
        env: Env,
        proposer: Address,
        proposal_id: String,
        wasm_hash: soroban_sdk::Bytes,
        notes: String,
        delay_seconds: u64,
    ) -> Result<(), StakingError> {
        upgrade::propose_upgrade(&env, proposer, proposal_id, wasm_hash, notes, delay_seconds)
    }

    /// Approve an upgrade proposal (admin only).
    pub fn approve_upgrade(
        env: Env,
        approver: Address,
        proposal_id: String,
    ) -> Result<(), StakingError> {
        upgrade::approve_upgrade(&env, approver, proposal_id)
    }

    /// Execute an approved upgrade (admin only).
    pub fn execute_upgrade(
        env: Env,
        executor: Address,
        proposal_id: String,
    ) -> Result<(), StakingError> {
        upgrade::execute_upgrade(&env, executor, proposal_id)
    }

    /// Get an upgrade proposal.
    pub fn get_upgrade_proposal(
        env: Env,
        proposal_id: String,
    ) -> Result<upgrade::UpgradeProposal, StakingError> {
        upgrade::get_upgrade_proposal(&env, proposal_id)
    }
}

impl StakingContract {
    /// Load the config and assert that `caller` is the configured admin.
    fn require_admin(env: &Env, caller: &Address) -> Result<StakingConfig, StakingError> {
        let config = StakingStorage::get_config(env)?;
        if &config.admin != caller {
            return Err(StakingError::Unauthorized);
        }
        caller.require_auth();
        Ok(config)
    }

    /// Apply a state machine edge, rejecting invalid transitions and emitting
    /// the `PositionStateChanged` event.
    fn transition(
        env: &Env,
        position: &mut StakingPosition,
        next: PositionState,
    ) -> Result<(), StakingError> {
        if !position.state.can_transition_to(next) {
            return Err(StakingError::InvalidState);
        }
        let previous = position.state;
        position.state = next;
        events::position_state_changed(env, position.staker.clone(), position.id, previous, next);
        Ok(())
    }

    /// `amount * penalty_bps / 10_000` using checked arithmetic.
    fn penalty_for(amount: i128, penalty_bps: u32) -> Result<i128, StakingError> {
        amount
            .checked_mul(i128::from(penalty_bps))
            .ok_or(StakingError::ArithmeticError)?
            .checked_div(i128::from(BPS_DENOMINATOR))
            .ok_or(StakingError::ArithmeticError)
    }
}
