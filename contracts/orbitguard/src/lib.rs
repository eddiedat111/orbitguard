#![no_std]
//! OrbitGuard — a policy-guarded spending wallet for AI agents on Stellar.
//!
//! The owner funds this contract once and writes a spending policy per agent:
//! a cap per payment, a cap per period, a recipient allowlist, an expiry,
//! and a global kill switch. The agent holds no funds of its own; it can only
//! ask this contract to pay. Every attempt — allowed or denied — is recorded
//! on-chain as a receipt with a reason code, so the guard's decisions are
//! inspectable after the fact instead of disappearing into a failed
//! transaction.
//!
//! Enforcement lives here, in the contract. A prompt injection, a buggy
//! agent, or a stolen agent key cannot move more than the policy allows,
//! because the money never sits in the agent's account.

use soroban_sdk::{
    contract, contractimpl, contracttype, symbol_short, token, Address, Env, Vec,
};

/// Reason codes returned by `pay` and stored in each receipt.
pub const OK: u32 = 0;
pub const DENY_PAUSED: u32 = 1;
pub const DENY_NO_POLICY: u32 = 2;
pub const DENY_EXPIRED: u32 = 3;
pub const DENY_RECIPIENT: u32 = 4;
pub const DENY_PER_PAYMENT: u32 = 5;
pub const DENY_PERIOD: u32 = 6;
pub const DENY_AMOUNT: u32 = 7;
pub const DENY_BALANCE: u32 = 8;

const MAX_RECEIPTS: u32 = 50;

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    pub per_payment: i128,
    pub period_cap: i128,
    pub period_secs: u64,
    pub expires_at: u64,
    pub spent: i128,
    pub period_start: u64,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Receipt {
    pub agent: Address,
    pub to: Address,
    pub amount: i128,
    pub code: u32,
    pub at: u64,
}

#[contracttype]
enum Key {
    Owner,
    Token,
    Paused,
    Policy(Address),
    Allowed(Address, Address),
    Receipts,
}

#[contract]
pub struct OrbitGuard;

#[contractimpl]
impl OrbitGuard {
    pub fn __constructor(env: Env, owner: Address, token: Address) {
        env.storage().instance().set(&Key::Owner, &owner);
        env.storage().instance().set(&Key::Token, &token);
        env.storage().instance().set(&Key::Paused, &false);
    }

    // ---- owner controls -------------------------------------------------

    /// Create or replace an agent's policy. Replacing keeps the amount
    /// already spent in the current period, so tightening a cap mid-period
    /// takes effect immediately instead of handing out a fresh budget.
    pub fn set_policy(
        env: Env,
        agent: Address,
        per_payment: i128,
        period_cap: i128,
        period_secs: u64,
        expires_at: u64,
    ) {
        Self::owner(&env).require_auth();
        assert!(per_payment > 0 && period_cap > 0 && period_secs > 0);
        let now = env.ledger().timestamp();
        let (spent, period_start) = match Self::policy(&env, &agent) {
            Some(p) => (p.spent, p.period_start),
            None => (0, now),
        };
        env.storage().persistent().set(
            &Key::Policy(agent),
            &Policy { per_payment, period_cap, period_secs, expires_at, spent, period_start },
        );
    }

    pub fn revoke_policy(env: Env, agent: Address) {
        Self::owner(&env).require_auth();
        env.storage().persistent().remove(&Key::Policy(agent));
    }

    pub fn allow_recipient(env: Env, agent: Address, to: Address, allowed: bool) {
        Self::owner(&env).require_auth();
        let key = Key::Allowed(agent, to);
        if allowed {
            env.storage().persistent().set(&key, &true);
        } else {
            env.storage().persistent().remove(&key);
        }
    }

    /// Kill switch. While paused every payment is denied and recorded.
    pub fn set_paused(env: Env, paused: bool) {
        Self::owner(&env).require_auth();
        env.storage().instance().set(&Key::Paused, &paused);
    }

    pub fn deposit(env: Env, from: Address, amount: i128) {
        from.require_auth();
        assert!(amount > 0);
        Self::token(&env).transfer(&from, &env.current_contract_address(), &amount);
    }

    pub fn withdraw(env: Env, amount: i128) {
        let owner = Self::owner(&env);
        owner.require_auth();
        assert!(amount > 0);
        Self::token(&env).transfer(&env.current_contract_address(), &owner, &amount);
    }

    // ---- the guarded payment --------------------------------------------

    /// Ask the wallet to pay. Returns 0 when the money moved, otherwise the
    /// reason code for the denial. Denials do not revert: they are written
    /// to the receipt log so an owner can see what the agent tried.
    pub fn pay(env: Env, agent: Address, to: Address, amount: i128) -> u32 {
        agent.require_auth();
        let now = env.ledger().timestamp();
        let code = Self::evaluate(&env, &agent, &to, amount, now);
        if code == OK {
            let mut p = Self::policy(&env, &agent).unwrap();
            if now >= p.period_start.saturating_add(p.period_secs) {
                p.spent = 0;
                p.period_start = now;
            }
            p.spent += amount;
            env.storage().persistent().set(&Key::Policy(agent.clone()), &p);
            Self::token(&env).transfer(&env.current_contract_address(), &to, &amount);
        }
        Self::record(&env, Receipt { agent, to, amount, code, at: now });
        code
    }

    /// Dry-run the same checks without moving money or writing a receipt.
    pub fn check(env: Env, agent: Address, to: Address, amount: i128) -> u32 {
        Self::evaluate(&env, &agent, &to, amount, env.ledger().timestamp())
    }

    fn evaluate(env: &Env, agent: &Address, to: &Address, amount: i128, now: u64) -> u32 {
        if amount <= 0 {
            return DENY_AMOUNT;
        }
        if env.storage().instance().get(&Key::Paused).unwrap_or(false) {
            return DENY_PAUSED;
        }
        let p = match Self::policy(env, agent) {
            Some(p) => p,
            None => return DENY_NO_POLICY,
        };
        if now >= p.expires_at {
            return DENY_EXPIRED;
        }
        if !env
            .storage()
            .persistent()
            .get::<_, bool>(&Key::Allowed(agent.clone(), to.clone()))
            .unwrap_or(false)
        {
            return DENY_RECIPIENT;
        }
        if amount > p.per_payment {
            return DENY_PER_PAYMENT;
        }
        let spent = if now >= p.period_start.saturating_add(p.period_secs) { 0 } else { p.spent };
        if spent + amount > p.period_cap {
            return DENY_PERIOD;
        }
        if Self::token(env).balance(&env.current_contract_address()) < amount {
            return DENY_BALANCE;
        }
        OK
    }

    fn record(env: &Env, r: Receipt) {
        let mut all: Vec<Receipt> =
            env.storage().persistent().get(&Key::Receipts).unwrap_or(Vec::new(env));
        all.push_back(r.clone());
        while all.len() > MAX_RECEIPTS {
            all.pop_front();
        }
        env.storage().persistent().set(&Key::Receipts, &all);
        env.events().publish((symbol_short!("pay"), r.code), r);
    }

    // ---- views ----------------------------------------------------------

    pub fn get_policy(env: Env, agent: Address) -> Option<Policy> {
        Self::policy(&env, &agent)
    }

    pub fn is_allowed(env: Env, agent: Address, to: Address) -> bool {
        env.storage().persistent().get(&Key::Allowed(agent, to)).unwrap_or(false)
    }

    pub fn receipts(env: Env) -> Vec<Receipt> {
        env.storage().persistent().get(&Key::Receipts).unwrap_or(Vec::new(&env))
    }

    pub fn balance(env: Env) -> i128 {
        Self::token(&env).balance(&env.current_contract_address())
    }

    pub fn is_paused(env: Env) -> bool {
        env.storage().instance().get(&Key::Paused).unwrap_or(false)
    }

    pub fn get_owner(env: Env) -> Address {
        Self::owner(&env)
    }

    // ---- helpers --------------------------------------------------------

    fn owner(env: &Env) -> Address {
        env.storage().instance().get(&Key::Owner).unwrap()
    }

    fn token(env: &Env) -> token::TokenClient<'_> {
        let id: Address = env.storage().instance().get(&Key::Token).unwrap();
        token::TokenClient::new(env, &id)
    }

    fn policy(env: &Env, agent: &Address) -> Option<Policy> {
        env.storage().persistent().get(&Key::Policy(agent.clone()))
    }
}

mod test;
