# OrbitGuard

A spending wallet for AI agents on Stellar, where the limits are enforced by a Soroban contract.

If you let an agent buy things today, you usually give it a key to an account with money in it and hope the prompt holds. A prompt injection, a misread invoice, or a leaked key then has the whole balance to work with. OrbitGuard moves the money into a contract instead. The agent holds no funds. It can only ask the contract to pay, and the contract checks the owner's policy first.

## Run the demo

You need the [Stellar CLI](https://developers.stellar.org/docs/tools/cli) on your PATH, plus `curl`. Nothing else: no keys, no funds, no config file. Friendbot pays for the testnet accounts.

```bash
./demo.sh
```

That creates four throwaway testnet accounts (owner, agent, shop, stranger), deploys the contract from the checked-in `orbitguard.wasm`, deposits 100 XLM, and writes this policy for the agent: at most 5 XLM per payment, at most 12 XLM per day, the shop is the only allowed recipient, and the policy expires in 30 days. The agent then tries six payments.

Output from the run we did on 14 December 2026:

```text
pay the shop 4 XLM (inside policy)                   ALLOWED
pay the shop 50 XLM (injected invoice)               DENIED over the per-payment cap
pay a stranger 1 XLM                                 DENIED recipient not on allowlist
pay the shop 5 XLM                                   ALLOWED
pay the shop 5 XLM again (day cap is 12)             DENIED over the period cap
pay the shop 1 XLM while paused                      DENIED kill switch on
```

The script finishes by printing the receipt log read back from the contract, the wallet balance (91 XLM left, since only 9 moved), and a Stellar Expert link for every transaction. It takes about two minutes, most of it waiting for ledgers.

## Stellar evidence

Testnet, from that same run:

- Contract: `CAJOWOY4KQI5LM3R4CTEDWLEW6LL7JUAWSEEQHLOVTHDPSUIW5Y5NZQJ`
- Deploy: https://stellar.expert/explorer/testnet/tx/0dc3999a9bcf3f6ee7f1fdfee25010ab226de2f29139c5144a8e2d3b8cc7e1dc
- Token: the native XLM Stellar Asset Contract, `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`

`EVIDENCE.md` has the full list of accounts, transaction hashes, and the receipt log. Running `./demo.sh` deploys your own copy and prints fresh hashes, which is the better check.

## Web UI and video

```bash
python3 -m http.server 8000 -d ui
```

Then open `http://localhost:8000`, or just open `ui/index.html` directly. No build step, no dependencies, no secrets. The page shows the real testnet contract, the policy, the 91/100 XLM balance, and all six attempts with reason codes and Stellar Expert links. It also asks Horizon testnet whether the 11 recorded transactions still show as successful, and labels that live check separately from the recorded evidence; if Horizon is unreachable it says so and shows the recorded run only. The policy checker on the page is a local browser preview, clearly labelled, and sends no transaction.

`video/orbitguard-demo.mp4` is a 61-second captioned demo made from real captures of this UI and the recorded testnet evidence, with synthetic narration. It is not a continuous screen recording.

## How it works

One contract, `contracts/orbitguard/src/lib.rs`, about 250 lines.

The owner deposits funds and calls `set_policy` per agent with a per-payment cap, a per-period cap, the period length in seconds, and an expiry. Recipients are allowed one at a time with `allow_recipient`. `set_paused` is a kill switch that stops every agent at once, and `revoke_policy` removes one agent.

`pay(agent, to, amount)` requires the agent's own signature, then runs the checks in order: amount, kill switch, policy exists, expiry, allowlist, per-payment cap, period cap, wallet balance. If everything passes, the contract transfers the token and adds the amount to the agent's spent total for the period. Periods roll over on the first payment after the period ends, so there is no keeper to run.

Denials do not revert. `pay` returns a reason code and writes a receipt either way, capped at the last 50, plus an event. We did it this way on purpose: a reverted transaction tells the owner almost nothing, while a receipt log shows exactly what the agent tried, when, and which rule stopped it. That log is the first thing you would want after an agent does something strange.

Two details worth knowing. Replacing a policy keeps the amount already spent in the current period, so tightening a cap mid-day takes effect at once instead of handing out a fresh budget. And `check` runs the same evaluation without moving money or writing a receipt, which is what an agent framework would call before deciding to attempt a payment.

Reason codes: `0` allowed, `1` paused, `2` no policy, `3` expired, `4` recipient not allowed, `5` per-payment cap, `6` period cap, `7` bad amount, `8` balance too low.

## Why anyone would use this

Agents that spend money are already being shipped for shopping, travel, cloud credits, and API usage. The payment side is the part people are nervous about, and the usual answer is a low-balance account plus careful prompting. A low balance caps the total loss but says nothing about who gets paid or how fast, and it has to be topped up by hand.

Stellar fits this job because fees are small enough that recording every denied attempt on-chain is reasonable, settlement is a few seconds, and the same contract works for XLM or a stablecoin by passing a different asset contract to the constructor. A team running agents for customers could give each customer one wallet and each agent a policy, then hand the customer the receipt log instead of a promise.

We have no users and no traction to report. This was built during the hackathon submission period.

## Build and test it yourself

Rust 1.84 or newer, the `wasm32v1-none` target, and the Stellar CLI:

```bash
rustup target add wasm32v1-none
cargo test              # 6 tests
stellar contract build  # target/wasm32v1-none/release/orbitguard.wasm
```

The tests cover an allowed payment, all the denial reasons, the period cap across several small payments and its rollover, the kill switch, expiry, revocation, tightening a cap mid-period, allowlist removal, low balance, and the `check` dry run.

## Environment

No environment variables are required. `demo.sh` reads one optional variable:

| Name | Meaning |
|---|---|
| `WASM` | Path to the contract wasm to deploy. Defaults to `./orbitguard.wasm`. |

Identities are generated per run by the Stellar CLI and stored in its own config directory, outside this repository. No secret keys are in the code.

## What is unfinished or mocked

- The web UI is read-only evidence plus a local policy preview. It cannot sign or send payments, and there is no agent framework integration yet. The demo is a shell script driving the Stellar CLI, and the "agent" in it is a testnet account signing payment calls, not a language model.
- One token per wallet, set in the constructor. A wallet that holds XLM and USDC would need two deployments or a wider policy struct.
- The receipt log keeps the last 50 attempts in contract storage. Older ones are still in transaction history and events, but the contract will not return them.
- Storage TTL is not extended explicitly, so a wallet left idle for a long time would need its entries restored. Fine for a demo, not for production.
- Policies are per agent, with no shared budget across a team of agents, no approval flow for payments over a threshold, and no scheduled or recurring payments.
- Not audited. Testnet only, and we would not put real money in it yet.

## Layout

```text
contracts/orbitguard/src/lib.rs    the contract
contracts/orbitguard/src/test.rs   6 tests
demo.sh                            one-command testnet demo
orbitguard.wasm                    built contract, so the demo needs no Rust
EVIDENCE.md                        contract ID, hashes, receipt log
ui/index.html                      static evidence UI, no build step
video/orbitguard-demo.mp4          61-second captioned demo
```

MIT licensed.
