//! Storage operations for the Staking contract.
//!
//! Configuration and the id counter live in *instance* storage (small,
//! contract wide, cheap to keep alive with the contract itself). Positions,
//! balances and per-staker indexes live in *persistent* storage because they
//! grow unboundedly with usage. All arithmetic on balances is checked.
use soroban_sdk::{Address, Env, Vec};

use crate::errors::StakingError;
use crate::types::{DataKey, StakingConfig, StakingPosition, LEDGER_TTL};

/// Staking storage management.
pub struct StakingStorage;

impl StakingStorage {
    // --- Configuration ---

    /// Return the stored configuration, or `NotInitialized` when absent.
    pub fn get_config(env: &Env) -> Result<StakingConfig, StakingError> {
        env.storage()
            .instance()
            .get::<_, StakingConfig>(&DataKey::Config)
            .ok_or(StakingError::NotInitialized)
    }

    /// True when the contract has already been initialized.
    pub fn has_config(env: &Env) -> bool {
        env.storage().instance().has(&DataKey::Config)
    }

    /// Persist the configuration and bump the instance TTL.
    pub fn save_config(env: &Env, config: &StakingConfig) {
        env.storage().instance().set(&DataKey::Config, config);
        env.storage().instance().extend_ttl(LEDGER_TTL, LEDGER_TTL);
    }

    // --- Position id counter ---

    /// Consume the next position id, starting at 1.
    pub fn next_position_id(env: &Env) -> Result<u64, StakingError> {
        let current: u64 = env
            .storage()
            .instance()
            .get(&DataKey::NextPositionId)
            .unwrap_or(1);
        let next = current
            .checked_add(1)
            .ok_or(StakingError::ArithmeticError)?;
        env.storage()
            .instance()
            .set(&DataKey::NextPositionId, &next);
        env.storage().instance().extend_ttl(LEDGER_TTL, LEDGER_TTL);
        Ok(current)
    }

    /// Id that will be handed out by the next call to [`Self::next_position_id`].
    pub fn peek_position_id(env: &Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::NextPositionId)
            .unwrap_or(1)
    }

    // --- Positions ---

    /// Fetch a position by id, or `None` when it does not exist.
    pub fn get_position(env: &Env, position_id: u64) -> Option<StakingPosition> {
        let key = DataKey::Position(position_id);
        env.storage().persistent().get::<_, StakingPosition>(&key)
    }

    /// Fetch a position by id, mapping a miss to `PositionNotFound`.
    pub fn require_position(env: &Env, position_id: u64) -> Result<StakingPosition, StakingError> {
        Self::get_position(env, position_id).ok_or(StakingError::PositionNotFound)
    }

    /// Create or update a position and bump its TTL.
    pub fn save_position(env: &Env, position: &StakingPosition) {
        let key = DataKey::Position(position.id);
        env.storage().persistent().set(&key, position);
        env.storage()
            .persistent()
            .extend_ttl(&key, LEDGER_TTL, LEDGER_TTL);
    }

    /// Bump the TTL of every entry a position depends on without writing them.
    ///
    /// Lock periods may last far longer than [`LEDGER_TTL`] ledgers, so without
    /// a keep alive path the position, the staker balance and the staker index
    /// would be archived before the staker is allowed to unstake. This is the
    /// permissionless refresh used by
    /// [`crate::staking_impl::StakingContract::update_position_state`].
    pub fn extend_position_ttl(env: &Env, position: &StakingPosition) {
        let storage = env.storage().persistent();
        storage.extend_ttl(&DataKey::Position(position.id), LEDGER_TTL, LEDGER_TTL);

        let balance_key = DataKey::Balance(position.staker.clone(), position.token.clone());
        if storage.has(&balance_key) {
            storage.extend_ttl(&balance_key, LEDGER_TTL, LEDGER_TTL);
        }

        let index_key = DataKey::StakerPositions(position.staker.clone());
        if storage.has(&index_key) {
            storage.extend_ttl(&index_key, LEDGER_TTL, LEDGER_TTL);
        }
    }

    // --- Per staker position index ---

    /// Every position id ever opened by `staker` (withdrawn ones included).
    pub fn get_staker_positions(env: &Env, staker: &Address) -> Vec<u64> {
        let key = DataKey::StakerPositions(staker.clone());
        env.storage()
            .persistent()
            .get::<_, Vec<u64>>(&key)
            .unwrap_or_else(|| Vec::new(env))
    }

    /// Append a position id to the staker index.
    pub fn add_staker_position(env: &Env, staker: &Address, position_id: u64) {
        let mut positions = Self::get_staker_positions(env, staker);
        positions.push_back(position_id);
        let key = DataKey::StakerPositions(staker.clone());
        env.storage().persistent().set(&key, &positions);
        env.storage()
            .persistent()
            .extend_ttl(&key, LEDGER_TTL, LEDGER_TTL);
    }

    // --- Balances ---

    /// Total principal currently staked by `staker` for `token` (0 when none).
    pub fn get_balance(env: &Env, staker: &Address, token: &Address) -> i128 {
        let key = DataKey::Balance(staker.clone(), token.clone());
        env.storage().persistent().get::<_, i128>(&key).unwrap_or(0)
    }

    /// Add `amount` to the staker balance using checked arithmetic.
    pub fn increase_balance(
        env: &Env,
        staker: &Address,
        token: &Address,
        amount: i128,
    ) -> Result<i128, StakingError> {
        let updated = Self::get_balance(env, staker, token)
            .checked_add(amount)
            .ok_or(StakingError::ArithmeticError)?;
        Self::set_balance(env, staker, token, updated);
        Ok(updated)
    }

    /// Subtract `amount` from the staker balance using checked arithmetic.
    /// Underflowing the balance is treated as an arithmetic error.
    pub fn decrease_balance(
        env: &Env,
        staker: &Address,
        token: &Address,
        amount: i128,
    ) -> Result<i128, StakingError> {
        let updated = Self::get_balance(env, staker, token)
            .checked_sub(amount)
            .ok_or(StakingError::ArithmeticError)?;
        if updated < 0 {
            return Err(StakingError::ArithmeticError);
        }
        Self::set_balance(env, staker, token, updated);
        Ok(updated)
    }

    fn set_balance(env: &Env, staker: &Address, token: &Address, amount: i128) {
        let key = DataKey::Balance(staker.clone(), token.clone());
        env.storage().persistent().set(&key, &amount);
        env.storage()
            .persistent()
            .extend_ttl(&key, LEDGER_TTL, LEDGER_TTL);
    }
}
