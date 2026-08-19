//! Tests for the Staking contract.

use soroban_sdk::testutils::storage::Persistent as _;
use soroban_sdk::testutils::{Address as _, Events as _, Ledger};
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{Address, Bytes, Env, String};

use crate::errors::StakingError;
use crate::staking_impl::{StakingContract, StakingContractClient};
use crate::types::{
    DataKey, PositionState, BPS_DENOMINATOR, LEDGER_TTL, MAX_LOCK_DURATION_SECS,
    MIN_LOCK_DURATION_SECS,
};

/// 10% emergency withdrawal penalty used by most tests.
const PENALTY_BPS: u32 = 1_000;
/// 30 day lock period used by most tests.
const LOCK: u64 = 30 * 86_400;
/// Default stake size.
const AMOUNT: i128 = 1_000_000;

fn create_client(env: &Env) -> StakingContractClient<'_> {
    let contract_id = env.register(StakingContract, ());
    StakingContractClient::new(env, &contract_id)
}

fn create_token(env: &Env) -> Address {
    let token_admin = Address::generate(env);
    env.register_stellar_asset_contract_v2(token_admin)
        .address()
}

fn mint(env: &Env, token: &Address, to: &Address, amount: i128) {
    TokenAdminClient::new(env, token).mint(to, &amount);
}

fn balance_of(env: &Env, token: &Address, who: &Address) -> i128 {
    TokenClient::new(env, token).balance(who)
}

/// Initialized contract plus an admin, a treasury, a funded staker and a token.
struct Fixture<'a> {
    client: StakingContractClient<'a>,
    admin: Address,
    treasury: Address,
    staker: Address,
    token: Address,
}

fn setup(env: &Env, penalty_bps: u32) -> Fixture<'_> {
    let client = create_client(env);
    let admin = Address::generate(env);
    let treasury = Address::generate(env);
    let staker = Address::generate(env);
    let token = create_token(env);

    client.initialize(&admin, &penalty_bps, &treasury);
    mint(env, &token, &staker, AMOUNT);

    Fixture {
        client,
        admin,
        treasury,
        staker,
        token,
    }
}

// --- Initialization ---

#[test]
fn test_initialize_stores_config() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let config = f.client.get_config();

    assert_eq!(config.admin, f.admin);
    assert_eq!(config.treasury, f.treasury);
    assert_eq!(config.penalty_bps, PENALTY_BPS);
    assert!(!config.paused);
}

#[test]
fn test_initialize_twice_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let result = f.client.try_initialize(&f.admin, &PENALTY_BPS, &f.treasury);

    assert_eq!(
        result.err().unwrap().unwrap(),
        StakingError::AlreadyInitialized
    );
}

#[test]
fn test_initialize_rejects_penalty_above_max() {
    let env = Env::default();
    env.mock_all_auths();

    let client = create_client(&env);
    let admin = Address::generate(&env);
    let treasury = Address::generate(&env);

    let result = client.try_initialize(&admin, &(BPS_DENOMINATOR + 1), &treasury);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::InvalidPenalty);
}

#[test]
fn test_initialize_rejects_contract_as_treasury() {
    let env = Env::default();
    env.mock_all_auths();

    let client = create_client(&env);
    let admin = Address::generate(&env);
    let treasury = client.address.clone();

    let result = client.try_initialize(&admin, &PENALTY_BPS, &treasury);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::InvalidAddress);
}

#[test]
fn test_config_query_before_initialization_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let client = create_client(&env);

    assert_eq!(
        client.try_get_config().err().unwrap().unwrap(),
        StakingError::NotInitialized
    );
}

// --- Staking ---

#[test]
fn test_stake_success() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);

    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    // Lifecycle events of the stake invocation: the `Active -> Locked`
    // transition, the token transfer and the `Staked` event.
    let stake_events = env.events().all().len();

    // Funds actually moved into the contract.
    assert_eq!(balance_of(&env, &f.token, &f.staker), 0);
    assert_eq!(balance_of(&env, &f.token, &f.client.address), AMOUNT);

    // Position stored with the expected shape.
    let position = f.client.get_position(&position_id);
    assert_eq!(position.id, position_id);
    assert_eq!(position.staker, f.staker);
    assert_eq!(position.token, f.token);
    assert_eq!(position.amount, AMOUNT);
    assert_eq!(position.staked_at, 0);
    assert_eq!(position.lock_duration, LOCK);
    assert_eq!(position.unlock_at, LOCK);
    assert_eq!(position.state, PositionState::Locked);
    assert_eq!(position.withdrawn_at, None);
    assert_eq!(position.penalty_bps, PENALTY_BPS);
    assert_eq!(position.penalty_paid, 0);

    // Balance index and staker index updated.
    assert_eq!(f.client.get_balance(&f.staker, &f.token), AMOUNT);
    assert_eq!(f.client.get_staker_positions(&f.staker).len(), 1);
    assert_eq!(
        f.client.get_staker_positions(&f.staker).get(0),
        Some(position_id)
    );

    assert_eq!(stake_events, 3);
}

#[test]
fn test_stake_before_initialization_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let client = create_client(&env);
    let staker = Address::generate(&env);
    let token = create_token(&env);

    let result = client.try_stake(&staker, &token, &AMOUNT, &LOCK);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::NotInitialized);
}

#[test]
fn test_stake_zero_amount_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let result = f.client.try_stake(&f.staker, &f.token, &0i128, &LOCK);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::InvalidAmount);
}

#[test]
fn test_stake_negative_amount_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let result = f.client.try_stake(&f.staker, &f.token, &-1i128, &LOCK);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::InvalidAmount);
}

#[test]
fn test_stake_lock_duration_too_short_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let result = f
        .client
        .try_stake(&f.staker, &f.token, &AMOUNT, &(MIN_LOCK_DURATION_SECS - 1));

    assert_eq!(
        result.err().unwrap().unwrap(),
        StakingError::InvalidLockDuration
    );
}

#[test]
fn test_stake_lock_duration_too_long_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let result = f
        .client
        .try_stake(&f.staker, &f.token, &AMOUNT, &(MAX_LOCK_DURATION_SECS + 1));

    assert_eq!(
        result.err().unwrap().unwrap(),
        StakingError::InvalidLockDuration
    );
}

#[test]
fn test_stake_boundary_lock_durations_accepted() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    mint(&env, &f.token, &f.staker, AMOUNT);

    let min_id = f
        .client
        .stake(&f.staker, &f.token, &1i128, &MIN_LOCK_DURATION_SECS);
    let max_id = f
        .client
        .stake(&f.staker, &f.token, &1i128, &MAX_LOCK_DURATION_SECS);

    assert_eq!(
        f.client.get_position(&min_id).unlock_at,
        MIN_LOCK_DURATION_SECS
    );
    assert_eq!(
        f.client.get_position(&max_id).unlock_at,
        MAX_LOCK_DURATION_SECS
    );
}

#[test]
fn test_position_ids_are_sequential() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);

    let first = f.client.stake(&f.staker, &f.token, &1i128, &LOCK);
    let second = f.client.stake(&f.staker, &f.token, &1i128, &LOCK);
    let third = f.client.stake(&f.staker, &f.token, &1i128, &LOCK);

    assert_eq!(first, 1);
    assert_eq!(second, 2);
    assert_eq!(third, 3);
}

// --- Unstaking ---

#[test]
fn test_unstake_before_unlock_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    env.ledger().with_mut(|li| li.timestamp = LOCK - 1);
    let result = f.client.try_unstake(&f.staker, &position_id);

    assert_eq!(
        result.err().unwrap().unwrap(),
        StakingError::LockPeriodNotExpired
    );
    // Funds are untouched.
    assert_eq!(balance_of(&env, &f.token, &f.client.address), AMOUNT);
    assert_eq!(f.client.get_balance(&f.staker, &f.token), AMOUNT);
}

#[test]
fn test_unstake_after_unlock_succeeds() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    env.ledger().with_mut(|li| li.timestamp = LOCK);
    let returned = f.client.unstake(&f.staker, &position_id);

    assert_eq!(returned, AMOUNT);
    assert_eq!(balance_of(&env, &f.token, &f.staker), AMOUNT);
    assert_eq!(balance_of(&env, &f.token, &f.client.address), 0);

    let position = f.client.get_position(&position_id);
    assert_eq!(position.state, PositionState::Withdrawn);
    assert_eq!(position.withdrawn_at, Some(LOCK));
    assert_eq!(position.penalty_paid, 0);
    assert_eq!(f.client.get_balance(&f.staker, &f.token), 0);
}

#[test]
fn test_double_unstake_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    env.ledger().with_mut(|li| li.timestamp = LOCK);
    f.client.unstake(&f.staker, &position_id);
    let result = f.client.try_unstake(&f.staker, &position_id);

    assert_eq!(
        result.err().unwrap().unwrap(),
        StakingError::AlreadyWithdrawn
    );
    assert_eq!(balance_of(&env, &f.token, &f.staker), AMOUNT);
}

#[test]
fn test_unstake_by_non_owner_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    let intruder = Address::generate(&env);

    env.ledger().with_mut(|li| li.timestamp = LOCK);
    let result = f.client.try_unstake(&intruder, &position_id);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::Unauthorized);
    assert_eq!(balance_of(&env, &f.token, &intruder), 0);
    assert_eq!(balance_of(&env, &f.token, &f.client.address), AMOUNT);
}

#[test]
fn test_unstake_missing_position_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let result = f.client.try_unstake(&f.staker, &42u64);

    assert_eq!(
        result.err().unwrap().unwrap(),
        StakingError::PositionNotFound
    );
}

#[test]
fn test_unstake_is_allowed_while_paused() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    f.client.set_paused(&f.admin, &true);
    env.ledger().with_mut(|li| li.timestamp = LOCK);

    assert_eq!(f.client.unstake(&f.staker, &position_id), AMOUNT);
}

// --- State machine ---

#[test]
fn test_state_transition_rules() {
    assert!(PositionState::Active.can_transition_to(PositionState::Locked));
    assert!(PositionState::Active.can_transition_to(PositionState::Withdrawn));
    assert!(PositionState::Locked.can_transition_to(PositionState::Claimable));
    assert!(PositionState::Locked.can_transition_to(PositionState::Withdrawn));
    assert!(PositionState::Claimable.can_transition_to(PositionState::Withdrawn));

    // Invalid edges.
    assert!(!PositionState::Active.can_transition_to(PositionState::Claimable));
    assert!(!PositionState::Locked.can_transition_to(PositionState::Active));
    assert!(!PositionState::Claimable.can_transition_to(PositionState::Locked));
    assert!(!PositionState::Withdrawn.can_transition_to(PositionState::Claimable));
    assert!(!PositionState::Withdrawn.can_transition_to(PositionState::Withdrawn));

    assert!(PositionState::Withdrawn.is_terminal());
    assert!(!PositionState::Locked.is_terminal());
}

#[test]
fn test_locked_to_claimable_to_withdrawn() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    // Locked while the lock is in force, and the explicit transition is a no-op.
    assert_eq!(
        f.client.get_position(&position_id).state,
        PositionState::Locked
    );
    assert_eq!(
        f.client.update_position_state(&position_id),
        PositionState::Locked
    );

    // Claimable once the lock elapsed: reported lazily and realised explicitly.
    env.ledger().with_mut(|li| li.timestamp = LOCK);
    assert_eq!(
        f.client.get_position(&position_id).state,
        PositionState::Claimable
    );
    assert_eq!(
        f.client.update_position_state(&position_id),
        PositionState::Claimable
    );
    assert_eq!(
        f.client.update_position_state(&position_id),
        PositionState::Claimable
    );

    // Terminal after unstaking.
    f.client.unstake(&f.staker, &position_id);
    assert_eq!(
        f.client.get_position(&position_id).state,
        PositionState::Withdrawn
    );
    assert_eq!(
        f.client
            .try_update_position_state(&position_id)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::AlreadyWithdrawn
    );
}

#[test]
fn test_update_position_state_missing_position_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);

    assert_eq!(
        f.client
            .try_update_position_state(&7u64)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::PositionNotFound
    );
}

// --- Emergency withdrawal ---

#[test]
fn test_emergency_withdraw_applies_penalty_split() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    let expected_penalty = AMOUNT * i128::from(PENALTY_BPS) / i128::from(BPS_DENOMINATOR);
    assert_eq!(
        f.client.quote_emergency_penalty(&position_id),
        expected_penalty
    );

    env.ledger().with_mut(|li| li.timestamp = LOCK / 2);
    let penalty = f.client.emergency_withdraw(&f.staker, &position_id);

    assert_eq!(penalty, expected_penalty);
    assert_eq!(balance_of(&env, &f.token, &f.treasury), expected_penalty);
    assert_eq!(
        balance_of(&env, &f.token, &f.staker),
        AMOUNT - expected_penalty
    );
    assert_eq!(balance_of(&env, &f.token, &f.client.address), 0);

    let position = f.client.get_position(&position_id);
    assert_eq!(position.state, PositionState::Withdrawn);
    assert_eq!(position.penalty_paid, expected_penalty);
    assert_eq!(position.withdrawn_at, Some(LOCK / 2));
    assert_eq!(f.client.get_balance(&f.staker, &f.token), 0);
}

#[test]
fn test_emergency_withdraw_with_zero_penalty_bps() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, 0);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    let penalty = f.client.emergency_withdraw(&f.staker, &position_id);

    assert_eq!(penalty, 0);
    assert_eq!(balance_of(&env, &f.token, &f.treasury), 0);
    assert_eq!(balance_of(&env, &f.token, &f.staker), AMOUNT);
}

#[test]
fn test_emergency_withdraw_with_full_penalty_bps() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, BPS_DENOMINATOR);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    let penalty = f.client.emergency_withdraw(&f.staker, &position_id);

    assert_eq!(penalty, AMOUNT);
    assert_eq!(balance_of(&env, &f.token, &f.treasury), AMOUNT);
    assert_eq!(balance_of(&env, &f.token, &f.staker), 0);
}

#[test]
fn test_emergency_withdraw_after_unlock_charges_no_penalty() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    env.ledger().with_mut(|li| li.timestamp = LOCK);
    assert_eq!(f.client.quote_emergency_penalty(&position_id), 0);

    let penalty = f.client.emergency_withdraw(&f.staker, &position_id);

    assert_eq!(penalty, 0);
    assert_eq!(balance_of(&env, &f.token, &f.staker), AMOUNT);
    assert_eq!(balance_of(&env, &f.token, &f.treasury), 0);
}

#[test]
fn test_emergency_withdraw_already_withdrawn_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    f.client.emergency_withdraw(&f.staker, &position_id);
    let result = f.client.try_emergency_withdraw(&f.staker, &position_id);

    assert_eq!(
        result.err().unwrap().unwrap(),
        StakingError::AlreadyWithdrawn
    );
    assert_eq!(
        f.client
            .try_quote_emergency_penalty(&position_id)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::AlreadyWithdrawn
    );
}

#[test]
fn test_emergency_withdraw_by_non_owner_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    let intruder = Address::generate(&env);

    let result = f.client.try_emergency_withdraw(&intruder, &position_id);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::Unauthorized);
    assert_eq!(balance_of(&env, &f.token, &f.client.address), AMOUNT);
}

#[test]
fn test_emergency_withdraw_is_allowed_while_paused() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    // Users must always be able to exit, even while new stakes are blocked.
    f.client.set_paused(&f.admin, &true);
    let penalty = f.client.emergency_withdraw(&f.staker, &position_id);

    assert_eq!(
        penalty,
        AMOUNT * i128::from(PENALTY_BPS) / i128::from(BPS_DENOMINATOR)
    );
}

#[test]
fn test_emergency_withdraw_rounds_penalty_down() {
    let env = Env::default();
    env.mock_all_auths();

    // 1 bps of 5 units rounds down to 0.
    let f = setup(&env, 1);
    let position_id = f.client.stake(&f.staker, &f.token, &5i128, &LOCK);

    assert_eq!(f.client.emergency_withdraw(&f.staker, &position_id), 0);
    assert_eq!(balance_of(&env, &f.token, &f.treasury), 0);
}

// --- Balances and queries ---

#[test]
fn test_get_balance_aggregates_positions_and_tokens() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let other_token = create_token(&env);
    mint(&env, &other_token, &f.staker, 500);

    let first = f.client.stake(&f.staker, &f.token, &400i128, &LOCK);
    f.client.stake(&f.staker, &f.token, &600i128, &LOCK);
    f.client.stake(&f.staker, &other_token, &500i128, &LOCK);

    assert_eq!(f.client.get_balance(&f.staker, &f.token), 1_000);
    assert_eq!(f.client.get_balance(&f.staker, &other_token), 500);
    assert_eq!(f.client.get_staker_positions(&f.staker).len(), 3);

    // Closing one position only reduces that token's balance.
    env.ledger().with_mut(|li| li.timestamp = LOCK);
    f.client.unstake(&f.staker, &first);

    assert_eq!(f.client.get_balance(&f.staker, &f.token), 600);
    assert_eq!(f.client.get_balance(&f.staker, &other_token), 500);
    // The index keeps withdrawn positions for history.
    assert_eq!(f.client.get_staker_positions(&f.staker).len(), 3);
}

#[test]
fn test_balances_are_isolated_per_staker() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let other = Address::generate(&env);
    mint(&env, &f.token, &other, 700);

    f.client.stake(&f.staker, &f.token, &300i128, &LOCK);
    f.client.stake(&other, &f.token, &700i128, &LOCK);

    assert_eq!(f.client.get_balance(&f.staker, &f.token), 300);
    assert_eq!(f.client.get_balance(&other, &f.token), 700);
    assert_eq!(f.client.get_staker_positions(&other).len(), 1);
}

#[test]
fn test_get_balance_unknown_pair_is_zero() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let stranger = Address::generate(&env);

    assert_eq!(f.client.get_balance(&stranger, &f.token), 0);
    assert!(f.client.get_staker_positions(&stranger).is_empty());
}

#[test]
fn test_get_position_missing_id_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let result = f.client.try_get_position(&999u64);

    assert_eq!(
        result.err().unwrap().unwrap(),
        StakingError::PositionNotFound
    );
}

// --- Admin controls ---

#[test]
fn test_pause_blocks_stake_and_unpause_restores_it() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);

    f.client.set_paused(&f.admin, &true);
    assert!(f.client.get_config().paused);

    let result = f.client.try_stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    assert_eq!(result.err().unwrap().unwrap(), StakingError::Paused);

    f.client.set_paused(&f.admin, &false);
    assert!(!f.client.get_config().paused);
    assert_eq!(f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK), 1);
}

#[test]
fn test_set_paused_rejects_non_admin() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let intruder = Address::generate(&env);

    let result = f.client.try_set_paused(&intruder, &true);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::Unauthorized);
    assert!(!f.client.get_config().paused);
}

#[test]
fn test_update_penalty_success() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    f.client.update_penalty(&f.admin, &2_500u32);

    assert_eq!(f.client.get_config().penalty_bps, 2_500);

    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    assert_eq!(
        f.client.emergency_withdraw(&f.staker, &position_id),
        AMOUNT / 4
    );
}

#[test]
fn test_update_penalty_rejects_non_admin() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let intruder = Address::generate(&env);

    let result = f.client.try_update_penalty(&intruder, &0u32);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::Unauthorized);
    assert_eq!(f.client.get_config().penalty_bps, PENALTY_BPS);
}

#[test]
fn test_update_penalty_rejects_value_above_max() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let result = f
        .client
        .try_update_penalty(&f.admin, &(BPS_DENOMINATOR + 1));

    assert_eq!(result.err().unwrap().unwrap(), StakingError::InvalidPenalty);
}

#[test]
fn test_set_treasury() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let new_treasury = Address::generate(&env);
    let intruder = Address::generate(&env);

    assert_eq!(
        f.client
            .try_set_treasury(&intruder, &new_treasury)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::Unauthorized
    );
    assert_eq!(
        f.client
            .try_set_treasury(&f.admin, &f.client.address)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::InvalidAddress
    );

    f.client.set_treasury(&f.admin, &new_treasury);
    assert_eq!(f.client.get_config().treasury, new_treasury);

    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    f.client.emergency_withdraw(&f.staker, &position_id);

    assert_eq!(balance_of(&env, &f.token, &f.treasury), 0);
    assert!(balance_of(&env, &f.token, &new_treasury) > 0);
}

// --- Events ---

#[test]
fn test_lifecycle_emits_events() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    // `initialize` publishes the ContractInitialized event.
    assert_eq!(env.events().all().len(), 1);

    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    env.ledger().with_mut(|li| li.timestamp = LOCK);
    f.client.unstake(&f.staker, &position_id);
    // Claimable transition, Withdrawn transition, token transfer, Unstaked.
    assert_eq!(env.events().all().len(), 4);

    let second = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    f.client.emergency_withdraw(&f.staker, &second);
    // Withdrawn transition, staker transfer, treasury transfer, EmergencyWithdrawn.
    assert_eq!(env.events().all().len(), 4);

    f.client.set_paused(&f.admin, &true);
    assert_eq!(env.events().all().len(), 1);
}

// --- Upgrade workflow ---

#[test]
fn test_upgrade_proposal_flow() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let proposal_id = String::from_str(&env, "upgrade-1");
    let wasm_hash = Bytes::from_array(&env, &[7u8; 32]);
    let notes = String::from_str(&env, "bump");
    let intruder = Address::generate(&env);

    assert_eq!(
        f.client
            .try_propose_upgrade(&intruder, &proposal_id, &wasm_hash, &notes, &100u64)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::Unauthorized
    );

    f.client
        .propose_upgrade(&f.admin, &proposal_id, &wasm_hash, &notes, &100u64);

    assert_eq!(
        f.client
            .try_propose_upgrade(&f.admin, &proposal_id, &wasm_hash, &notes, &100u64)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::UpgradeProposalExists
    );

    f.client.approve_upgrade(&f.admin, &proposal_id);
    assert_eq!(
        f.client.get_upgrade_proposal(&proposal_id).approvals.len(),
        2
    );

    assert_eq!(
        f.client
            .try_execute_upgrade(&f.admin, &proposal_id)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::UpgradeNotReady
    );

    env.ledger().with_mut(|li| li.timestamp = 100);
    f.client.execute_upgrade(&f.admin, &proposal_id);
    assert!(f.client.get_upgrade_proposal(&proposal_id).executed);

    assert_eq!(
        f.client
            .try_execute_upgrade(&f.admin, &proposal_id)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::UpgradeAlreadyExecuted
    );
}

#[test]
fn test_get_unknown_upgrade_proposal_fails() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let missing = String::from_str(&env, "nope");

    assert_eq!(
        f.client
            .try_get_upgrade_proposal(&missing)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::UpgradeProposalNotFound
    );
    assert_eq!(
        f.client
            .try_approve_upgrade(&f.admin, &missing)
            .err()
            .unwrap()
            .unwrap(),
        StakingError::UpgradeProposalNotFound
    );
}

// --- Regression coverage for confirmed defects ---

#[test]
fn test_initialize_rejects_contract_as_admin() {
    let env = Env::default();
    env.mock_all_auths();

    let client = create_client(&env);
    let treasury = Address::generate(&env);
    let admin = client.address.clone();

    let result = client.try_initialize(&admin, &PENALTY_BPS, &treasury);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::InvalidAddress);
}

#[test]
fn test_stake_rejects_contract_as_token() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let token = f.client.address.clone();

    let result = f.client.try_stake(&f.staker, &token, &AMOUNT, &LOCK);

    assert_eq!(result.err().unwrap().unwrap(), StakingError::InvalidAddress);
}

/// The penalty rate is part of the terms a staker agreed to. Raising it after
/// the funds are locked must not let the admin confiscate the principal.
#[test]
fn test_penalty_rate_is_snapshotted_at_stake_time() {
    let env = Env::default();
    env.mock_all_auths();

    // Staker locks funds while the advertised penalty is 0%.
    let f = setup(&env, 0);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    assert_eq!(f.client.get_position(&position_id).penalty_bps, 0);

    // Admin raises the penalty to 100% afterwards.
    f.client.update_penalty(&f.admin, &BPS_DENOMINATOR);
    assert_eq!(f.client.get_config().penalty_bps, BPS_DENOMINATOR);

    // The existing position keeps its original terms.
    assert_eq!(f.client.quote_emergency_penalty(&position_id), 0);
    assert_eq!(f.client.emergency_withdraw(&f.staker, &position_id), 0);
    assert_eq!(balance_of(&env, &f.token, &f.staker), AMOUNT);
    assert_eq!(balance_of(&env, &f.token, &f.treasury), 0);
}

/// The mirror case: lowering the rate does not change locked positions either,
/// and the new rate applies to positions opened afterwards.
#[test]
fn test_penalty_update_only_applies_to_new_positions() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, BPS_DENOMINATOR);
    mint(&env, &f.token, &f.staker, AMOUNT);
    let old_position = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    f.client.update_penalty(&f.admin, &0u32);
    let new_position = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    assert_eq!(f.client.get_position(&old_position).penalty_bps, 10_000);
    assert_eq!(f.client.get_position(&new_position).penalty_bps, 0);
    assert_eq!(f.client.quote_emergency_penalty(&old_position), AMOUNT);
    assert_eq!(f.client.quote_emergency_penalty(&new_position), 0);

    assert_eq!(f.client.emergency_withdraw(&f.staker, &new_position), 0);
    assert_eq!(
        f.client.emergency_withdraw(&f.staker, &old_position),
        AMOUNT
    );
    assert_eq!(f.client.get_position(&old_position).penalty_bps, 10_000);
    assert_eq!(f.client.get_position(&old_position).penalty_paid, AMOUNT);
}

/// Lock periods may outlast the storage TTL window, so `update_position_state`
/// has to keep the position and its balance entries reachable even while there
/// is no state change to realise.
#[test]
fn test_update_position_state_refreshes_ttls() {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().with_mut(|li| {
        li.sequence_number = 1_000;
        li.min_persistent_entry_ttl = 1_000;
        li.max_entry_ttl = 2_000_000;
    });

    let f = setup(&env, PENALTY_BPS);
    // A lock far longer than a single TTL window.
    let position_id = f
        .client
        .stake(&f.staker, &f.token, &AMOUNT, &MAX_LOCK_DURATION_SECS);

    let position_key = DataKey::Position(position_id);
    let balance_key = DataKey::Balance(f.staker.clone(), f.token.clone());
    let index_key = DataKey::StakerPositions(f.staker.clone());
    let ttls = || {
        env.as_contract(&f.client.address, || {
            (
                env.storage().persistent().get_ttl(&position_key),
                env.storage().persistent().get_ttl(&balance_key),
                env.storage().persistent().get_ttl(&index_key),
            )
        })
    };

    assert_eq!(ttls(), (LEDGER_TTL, LEDGER_TTL, LEDGER_TTL));

    // Move most of the way through the TTL window without touching the entries.
    let elapsed = LEDGER_TTL - 1_000;
    env.ledger()
        .with_mut(|li| li.sequence_number = 1_000 + elapsed);
    assert_eq!(ttls().0, 1_000);

    // The position is still locked, so nothing transitions, but the TTLs of the
    // position, the balance and the staker index are all refreshed.
    assert_eq!(
        f.client.update_position_state(&position_id),
        PositionState::Locked
    );
    assert_eq!(ttls(), (LEDGER_TTL, LEDGER_TTL, LEDGER_TTL));
}

// --- Authorization coverage ---

#[test]
fn test_entry_points_require_auth_from_the_expected_address() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);

    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);
    assert_eq!(env.auths().len(), 1);
    assert_eq!(env.auths().first().unwrap().0, f.staker);

    f.client.set_paused(&f.admin, &true);
    assert_eq!(env.auths().first().unwrap().0, f.admin);
    f.client.set_paused(&f.admin, &false);

    f.client.update_penalty(&f.admin, &PENALTY_BPS);
    assert_eq!(env.auths().first().unwrap().0, f.admin);

    f.client.set_treasury(&f.admin, &f.treasury);
    assert_eq!(env.auths().first().unwrap().0, f.admin);

    // Permissionless: reflects the passage of time only.
    f.client.update_position_state(&position_id);
    assert!(env.auths().is_empty());

    f.client.emergency_withdraw(&f.staker, &position_id);
    assert_eq!(env.auths().first().unwrap().0, f.staker);

    let second = f.client.stake(&f.staker, &f.token, &1i128, &LOCK);
    env.ledger().with_mut(|li| li.timestamp = LOCK);
    f.client.unstake(&f.staker, &second);
    assert_eq!(env.auths().first().unwrap().0, f.staker);
}

// --- Accounting invariants ---

#[test]
fn test_contract_holdings_match_tracked_balances() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let other = Address::generate(&env);
    mint(&env, &f.token, &other, 900);

    let a = f.client.stake(&f.staker, &f.token, &400i128, &LOCK);
    f.client.stake(&f.staker, &f.token, &600i128, &LOCK);
    let c = f.client.stake(&other, &f.token, &900i128, &LOCK);

    let tracked =
        || f.client.get_balance(&f.staker, &f.token) + f.client.get_balance(&other, &f.token);
    assert_eq!(balance_of(&env, &f.token, &f.client.address), tracked());

    // Early exit of one position: principal leaves as payout plus penalty.
    f.client.emergency_withdraw(&other, &c);
    assert_eq!(balance_of(&env, &f.token, &f.client.address), tracked());
    assert_eq!(f.client.get_balance(&other, &f.token), 0);

    // Normal exit of another one.
    env.ledger().with_mut(|li| li.timestamp = LOCK);
    f.client.unstake(&f.staker, &a);
    assert_eq!(balance_of(&env, &f.token, &f.client.address), tracked());
    assert_eq!(f.client.get_balance(&f.staker, &f.token), 600);
}

#[test]
fn test_emergency_withdraw_from_explicit_claimable_state() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    env.ledger().with_mut(|li| li.timestamp = LOCK);
    assert_eq!(
        f.client.update_position_state(&position_id),
        PositionState::Claimable
    );

    // `Claimable -> Withdrawn` is a valid edge and charges no penalty.
    assert_eq!(f.client.emergency_withdraw(&f.staker, &position_id), 0);
    assert_eq!(balance_of(&env, &f.token, &f.staker), AMOUNT);
    assert_eq!(f.client.get_balance(&f.staker, &f.token), 0);
}

#[test]
fn test_withdrawn_position_is_immutable() {
    let env = Env::default();
    env.mock_all_auths();

    let f = setup(&env, PENALTY_BPS);
    let position_id = f.client.stake(&f.staker, &f.token, &AMOUNT, &LOCK);

    env.ledger().with_mut(|li| li.timestamp = LOCK);
    f.client.unstake(&f.staker, &position_id);
    let snapshot = f.client.get_position(&position_id);

    // Every mutating entry point refuses to touch a terminal position.
    for err in [
        f.client
            .try_unstake(&f.staker, &position_id)
            .err()
            .unwrap()
            .unwrap(),
        f.client
            .try_emergency_withdraw(&f.staker, &position_id)
            .err()
            .unwrap()
            .unwrap(),
        f.client
            .try_update_position_state(&position_id)
            .err()
            .unwrap()
            .unwrap(),
    ] {
        assert_eq!(err, StakingError::AlreadyWithdrawn);
    }

    assert_eq!(f.client.get_position(&position_id), snapshot);
    assert_eq!(balance_of(&env, &f.token, &f.staker), AMOUNT);
    assert_eq!(balance_of(&env, &f.token, &f.client.address), 0);
}
