#!/usr/bin/env bash
# OrbitGuard end-to-end demo on Stellar testnet.
#
# Creates three throwaway testnet identities (owner, agent, shop), deploys
# the contract from the checked-in wasm, funds it, writes a policy, and then
# has the agent try six payments. Two are allowed, four are denied for four
# different reasons, and the on-chain receipt log is printed at the end.
#
# Requires: the Stellar CLI (https://developers.stellar.org/docs/tools/cli)
# on PATH. No keys, funds, or configuration are needed; Friendbot pays.
set -euo pipefail
cd "$(dirname "$0")"

NET=testnet
WASM=${WASM:-orbitguard.wasm}
NATIVE=$(stellar contract id asset --asset native --network $NET)
XLM=10000000   # stroops per XLM
RUN=og$(date +%s)

say() { printf '\n== %s\n' "$*"; }

say "Identities (Friendbot-funded testnet accounts)"
for r in owner agent shop stranger; do
  stellar keys generate "$RUN-$r" --network $NET >/dev/null 2>&1
  addr=$(stellar keys address "$RUN-$r")
  curl -s "https://friendbot.stellar.org/?addr=$addr" >/dev/null
  for _ in $(seq 1 30); do
    curl -s -o /dev/null -w '%{http_code}' \
      "https://horizon-testnet.stellar.org/accounts/$addr" | grep -q 200 && break
    sleep 2
  done
  printf '%-9s %s\n' "$r" "$addr"
done
OWNER=$(stellar keys address "$RUN-owner")
AGENT=$(stellar keys address "$RUN-agent")
SHOP=$(stellar keys address "$RUN-shop")
STRANGER=$(stellar keys address "$RUN-stranger")

say "Deploy OrbitGuard"
ID=$(stellar contract deploy --wasm "$WASM" --source "$RUN-owner" --network $NET \
      -- --owner "$OWNER" --token "$NATIVE" 2>/tmp/og-deploy.log)
echo "contract  $ID"
grep -Eo 'https://stellar\.expert/explorer/testnet/tx/[a-f0-9]+' /tmp/og-deploy.log | tail -1 || true

invoke() { # source fn args...
  local src=$1; shift
  stellar contract invoke --id "$ID" --source "$src" --network $NET -- "$@" 2>>/tmp/og-tx.log
}

say "Owner deposits 100 XLM and writes the agent policy"
echo "policy: 5 XLM per payment, 12 XLM per day, shop only, expires in 30 days"
invoke "$RUN-owner" deposit --from "$OWNER" --amount $((100 * XLM)) >/dev/null
invoke "$RUN-owner" set_policy --agent "$AGENT" --per_payment $((5 * XLM)) \
  --period_cap $((12 * XLM)) --period_secs 86400 \
  --expires_at $(( $(date +%s) + 30 * 86400 )) >/dev/null
invoke "$RUN-owner" allow_recipient --agent "$AGENT" --to "$SHOP" --allowed true >/dev/null

code() {
  case "$1" in
    0) echo "ALLOWED";; 1) echo "DENIED kill switch on";;
    2) echo "DENIED no policy";; 3) echo "DENIED policy expired";;
    4) echo "DENIED recipient not on allowlist";;
    5) echo "DENIED over the per-payment cap";;
    6) echo "DENIED over the period cap";;
    7) echo "DENIED bad amount";; 8) echo "DENIED wallet balance too low";;
    *) echo "code $1";;
  esac
}

try() { # label to xlm
  local label=$1 to=$2 xlm=$3 out
  out=$(invoke "$RUN-agent" pay --agent "$AGENT" --to "$to" --amount $((xlm * XLM)))
  printf '%-52s %s\n' "$label" "$(code "$(echo "$out" | tr -d '"[:space:]')")"
}

say "The agent spends"
try "pay the shop 4 XLM (inside policy)"        "$SHOP"     4
try "pay the shop 50 XLM (injected invoice)"    "$SHOP"    50
try "pay a stranger 1 XLM"                      "$STRANGER" 1
try "pay the shop 5 XLM"                        "$SHOP"     5
try "pay the shop 5 XLM again (day cap is 12)"  "$SHOP"     5

say "Owner hits the kill switch"
invoke "$RUN-owner" set_paused --paused true >/dev/null
try "pay the shop 1 XLM while paused"           "$SHOP"     1

say "On-chain receipt log"
invoke "$RUN-owner" receipts
say "Wallet balance (stroops)"
invoke "$RUN-owner" balance
say "Transactions"
grep -Eo 'https://stellar\.expert/explorer/testnet/tx/[a-f0-9]+' /tmp/og-tx.log | awk '!seen[$0]++' || true
echo
echo "Contract: $ID"
