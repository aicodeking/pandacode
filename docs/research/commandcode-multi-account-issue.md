<!-- Issue body -->
# Command Code: per-account API keys, an accounts card, and separate allowance and top-up credits

## What problem would this solve?

A single globally saved key means every Command Code task uses the same account. A second account cannot be used, and usage cannot be attributed per account. Separately, the Usage dialog combines the included plan allowance with pay-as-you-go top-up credits, hiding when the subscription allowance is spent and paid credits are being used.

## Proposed solution

Use one named connection per account, with its own `COMMAND_CODE_API_KEY` stored as a Secret. Give Command Code the same accounts card as Claude Code and Codex — one row per account with its own usage, and Add account — without automatic rotation, which Command Code cannot support. Fetch usage for each connection with that connection's key, and let each task choose an account. Show the included allowance and purchased top-up credits as separate balances, with a warning when the allowance is nearly spent and no top-up covers overflow.

## Alternatives considered

- Separate config folders are impossible because Command Code has no config-directory override and always uses `$HOME/.commandcode`.
- Swapping the global key per run makes account selection implicit and gives no per-task choice.
- Account pooling cannot work because Command Code emits no mid-run limit signal and has no local session to carry between accounts.
- A single combined balance hides when included allowance is spent and top-up credits are paying.

---

<!-- PR body -->
## What and why

Fix connection-key precedence so a per-connection `COMMAND_CODE_API_KEY` selects the task's account, and fetch usage with that connection's key. Give Command Code the accounts card Claude Code and Codex have, by splitting the native `POOLED` list into `MULTI_ACCOUNT` (rows, per-account usage, Add account) and `POOLED` (automatic rotation, pool switch, browser sign-in), so Command Code gets the first and not the second. Add an Account group to the per-task Task actions menu, and show included monthly allowance separately from purchased top-up credits. This follows merged PR #434 (`feat: show Command Code plan usage in the agent usage dialog`) and closes the issue above.

## How it was tested

- `cargo test --lib commandcode`: 21 passed, 0 failed, 1 ignored.
- `cargo test --lib agent_usage`: 160 passed, 0 failed, 3 ignored.
- `cargo test --lib connections`: 11 passed, 0 failed.
- `cargo test --lib account_pool`: 20 passed, 0 failed.
- `cargo check`: clean, no warnings.
- `npm run build` (typecheck + bundle): clean.
- `npm test`: 1519 passed, 0 failed.
- Playwright, Chrome: `tests/connections.spec.ts` and `tests/account-pool.spec.ts` 41 passed; `tests/agent-usage.spec.ts` 28 passed. WebKit's curated test set does not include these specs, so it was not run.

- [x] `npm run build` (typecheck + bundle)
- [x] `npm test`
- [x] `cargo test --manifest-path src-tauri/Cargo.toml` (if Rust changed)
- [ ] Relevant Playwright tests in Chrome and WebKit (if UI changed) — Chrome done; WebKit does not run these specs

## Checklist

- [ ] Commit messages follow `<type>: <description>`
- [x] Docs updated in `docs/providers.md` and `docs/agent-usage.md`
- [x] No preview mocks needed; no new IPC commands
- [x] No telemetry, secrets or personal paths added
