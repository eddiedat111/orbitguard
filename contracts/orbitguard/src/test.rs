#![cfg(test)]

use super::*;
use soroban_sdk::testutils::{Address as _, Ledger};
use soroban_sdk::{token, Address, Env};

struct Fixture {
    env: Env,
    owner: Address,
    agent: Address,
    shop: Address,
    stranger: Address,
    guard: Address,
    token: Address,
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000_000);
    let owner = Address::generate(&env);
    let agent = Address::generate(&env);
    let shop = Address::generate(&env);
    let stranger = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(owner.clone());
    let token = sac.address();
    token::StellarAssetClient::new(&env, &token).mint(&owner, &10_000);
    let guard = env.register(OrbitGuard, (owner.clone(), token.clone()));
    let c = OrbitGuardClient::new(&env, &guard);
    c.deposit(&owner, &1_000);
    // 100 per payment, 250 per day, expires in 30 days
    c.set_policy(&agent, &100, &250, &86_400, &(1_000_000 + 30 * 86_400));
    c.allow_recipient(&agent, &shop, &true);
    Fixture { env, owner, agent, shop, stranger, guard, token }
}

fn bal(f: &Fixture, a: &Address) -> i128 {
    token::TokenClient::new(&f.env, &f.token).balance(a)
}

#[test]
fn allowed_payment_moves_money_and_writes_receipt() {
    let f = setup();
    let c = OrbitGuardClient::new(&f.env, &f.guard);
    assert_eq!(c.pay(&f.agent, &f.shop, &60), OK);
    assert_eq!(bal(&f, &f.shop), 60);
    assert_eq!(c.balance(), 940);
    assert_eq!(c.get_policy(&f.agent).unwrap().spent, 60);
    let r = c.receipts();
    assert_eq!(r.len(), 1);
    assert_eq!(r.get(0).unwrap().code, OK);
}

#[test]
fn every_denial_is_recorded_with_its_reason() {
    let f = setup();
    let c = OrbitGuardClient::new(&f.env, &f.guard);
    assert_eq!(c.pay(&f.agent, &f.stranger, &10), DENY_RECIPIENT);
    assert_eq!(c.pay(&f.agent, &f.shop, &101), DENY_PER_PAYMENT);
    assert_eq!(c.pay(&f.agent, &f.shop, &0), DENY_AMOUNT);
    assert_eq!(c.pay(&f.stranger, &f.shop, &10), DENY_NO_POLICY);
    assert_eq!(bal(&f, &f.shop), 0);
    assert_eq!(c.balance(), 1_000);
    let r = c.receipts();
    assert_eq!(r.len(), 4);
    assert_eq!(r.get(0).unwrap().code, DENY_RECIPIENT);
    assert_eq!(r.get(1).unwrap().code, DENY_PER_PAYMENT);
    assert_eq!(r.get(2).unwrap().code, DENY_AMOUNT);
    assert_eq!(r.get(3).unwrap().code, DENY_NO_POLICY);
}

#[test]
fn period_cap_holds_across_many_small_payments_then_rolls_over() {
    let f = setup();
    let c = OrbitGuardClient::new(&f.env, &f.guard);
    assert_eq!(c.pay(&f.agent, &f.shop, &100), OK);
    assert_eq!(c.pay(&f.agent, &f.shop, &100), OK);
    assert_eq!(c.pay(&f.agent, &f.shop, &100), DENY_PERIOD);
    assert_eq!(c.pay(&f.agent, &f.shop, &50), OK);
    assert_eq!(c.pay(&f.agent, &f.shop, &1), DENY_PERIOD);
    f.env.ledger().set_timestamp(1_000_000 + 86_400);
    assert_eq!(c.pay(&f.agent, &f.shop, &100), OK);
    assert_eq!(c.get_policy(&f.agent).unwrap().spent, 100);
}

#[test]
fn kill_switch_and_expiry_and_revocation() {
    let f = setup();
    let c = OrbitGuardClient::new(&f.env, &f.guard);
    c.set_paused(&true);
    assert_eq!(c.pay(&f.agent, &f.shop, &10), DENY_PAUSED);
    c.set_paused(&false);
    assert_eq!(c.pay(&f.agent, &f.shop, &10), OK);
    f.env.ledger().set_timestamp(1_000_000 + 31 * 86_400);
    assert_eq!(c.pay(&f.agent, &f.shop, &10), DENY_EXPIRED);
    c.revoke_policy(&f.agent);
    assert_eq!(c.pay(&f.agent, &f.shop, &10), DENY_NO_POLICY);
}

#[test]
fn tightening_a_cap_does_not_reset_spent() {
    let f = setup();
    let c = OrbitGuardClient::new(&f.env, &f.guard);
    assert_eq!(c.pay(&f.agent, &f.shop, &100), OK);
    c.set_policy(&f.agent, &100, &120, &86_400, &(1_000_000 + 30 * 86_400));
    assert_eq!(c.pay(&f.agent, &f.shop, &30), DENY_PERIOD);
    assert_eq!(c.pay(&f.agent, &f.shop, &20), OK);
}

#[test]
fn allowlist_removal_balance_and_check_dry_run() {
    let f = setup();
    let c = OrbitGuardClient::new(&f.env, &f.guard);
    assert_eq!(c.check(&f.agent, &f.shop, &50), OK);
    assert_eq!(c.receipts().len(), 0);
    c.allow_recipient(&f.agent, &f.shop, &false);
    assert!(!c.is_allowed(&f.agent, &f.shop));
    assert_eq!(c.pay(&f.agent, &f.shop, &50), DENY_RECIPIENT);
    c.allow_recipient(&f.agent, &f.shop, &true);
    c.withdraw(&980);
    assert_eq!(c.pay(&f.agent, &f.shop, &50), DENY_BALANCE);
    assert_eq!(bal(&f, &f.owner), 10_000 - 20);
}
