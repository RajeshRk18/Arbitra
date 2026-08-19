//! Time locked, admin gated upgrade proposal workflow.
//!
//! Mirrors the pattern used by the sibling contracts in this workspace, with
//! the admin sourced from the staking [`StakingConfig`](crate::types::StakingConfig).
use soroban_sdk::{Address, Bytes, Env, String, Vec};

use crate::errors::StakingError;
use crate::storage::StakingStorage;
use crate::types::{DataKey, LEDGER_TTL};

/// Contract upgrade proposal.
#[derive(Clone)]
#[soroban_sdk::contracttype]
pub struct UpgradeProposal {
    pub id: String,
    pub proposer: Address,
    pub wasm_hash: Bytes,
    pub approvals: Vec<Address>,
    pub required_signatures: u32,
    pub eta: u64,
    pub executed: bool,
    pub notes: String,
    pub created_at: u64,
}

/// Propose a contract upgrade (admin only).
pub fn propose_upgrade(
    env: &Env,
    proposer: Address,
    proposal_id: String,
    wasm_hash: Bytes,
    notes: String,
    delay_seconds: u64,
) -> Result<(), StakingError> {
    let config = StakingStorage::get_config(env)?;
    if proposer != config.admin {
        return Err(StakingError::Unauthorized);
    }

    proposer.require_auth();

    let key = DataKey::UpgradeProposal(proposal_id.clone());
    if env.storage().persistent().has(&key) {
        return Err(StakingError::UpgradeProposalExists);
    }

    let mut approvals = Vec::new(env);
    approvals.push_back(proposer.clone());

    let eta = env
        .ledger()
        .timestamp()
        .checked_add(delay_seconds)
        .ok_or(StakingError::ArithmeticError)?;

    let proposal = UpgradeProposal {
        id: proposal_id,
        proposer,
        wasm_hash,
        approvals,
        required_signatures: 1,
        eta,
        executed: false,
        notes,
        created_at: env.ledger().timestamp(),
    };

    env.storage().persistent().set(&key, &proposal);
    env.storage()
        .persistent()
        .extend_ttl(&key, LEDGER_TTL, LEDGER_TTL);

    Ok(())
}

/// Approve an upgrade proposal (admin only).
pub fn approve_upgrade(
    env: &Env,
    approver: Address,
    proposal_id: String,
) -> Result<(), StakingError> {
    let config = StakingStorage::get_config(env)?;
    if approver != config.admin {
        return Err(StakingError::Unauthorized);
    }

    approver.require_auth();

    let key = DataKey::UpgradeProposal(proposal_id);
    let mut proposal: UpgradeProposal = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(StakingError::UpgradeProposalNotFound)?;

    if proposal.executed {
        return Err(StakingError::UpgradeAlreadyExecuted);
    }

    proposal.approvals.push_back(approver);
    env.storage().persistent().set(&key, &proposal);
    env.storage()
        .persistent()
        .extend_ttl(&key, LEDGER_TTL, LEDGER_TTL);

    Ok(())
}

/// Execute an approved upgrade (admin only).
pub fn execute_upgrade(
    env: &Env,
    executor: Address,
    proposal_id: String,
) -> Result<(), StakingError> {
    let config = StakingStorage::get_config(env)?;
    if executor != config.admin {
        return Err(StakingError::Unauthorized);
    }

    executor.require_auth();

    let key = DataKey::UpgradeProposal(proposal_id);
    let mut proposal: UpgradeProposal = env
        .storage()
        .persistent()
        .get(&key)
        .ok_or(StakingError::UpgradeProposalNotFound)?;

    if proposal.executed {
        return Err(StakingError::UpgradeAlreadyExecuted);
    }

    if env.ledger().timestamp() < proposal.eta {
        return Err(StakingError::UpgradeNotReady);
    }

    proposal.executed = true;
    env.storage().persistent().set(&key, &proposal);
    env.storage()
        .persistent()
        .extend_ttl(&key, LEDGER_TTL, LEDGER_TTL);

    Ok(())
}

/// Get an upgrade proposal.
pub fn get_upgrade_proposal(
    env: &Env,
    proposal_id: String,
) -> Result<UpgradeProposal, StakingError> {
    env.storage()
        .persistent()
        .get(&DataKey::UpgradeProposal(proposal_id))
        .ok_or(StakingError::UpgradeProposalNotFound)
}
