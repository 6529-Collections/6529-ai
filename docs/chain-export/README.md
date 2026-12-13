# Example export files

Each file here is what `6529-ai-cli chain export` writes for one
transaction from the chain's accepted test vectors, in
`crates/ai-chain/tests/first-cut.json` and `part-a-models.json`. The test
`the_export_examples_are_what_the_code_writes` in
`crates/ai-chain/tests/api.rs` checks each file against what the code
writes.

| File | Transaction |
| --- | --- |
| `provider-register.json` | PROVIDER_REGISTER, opType `0x1004` |
| `provider-update.json` | PROVIDER_UPDATE, opType `0x1005`: a pause |
| `grant-form-1.json` | SERVING_GRANT's signed form, variantCase 1 |
| `grant-form-2.json` | SERVING_GRANT's own form, variantCase 2: the form `chain export grant` writes |
| `model.json` | MODEL_REGISTER, opType `0x1001` |

The files hold test data. The network is the test vectors' network, and
the accounts are test accounts whose private keys are public. Build and
test a page against them, but never post them to a chain. Both grants'
`postBefore` is 1797416400000, 16 December 2026 at 10:20 UTC, and a chain
refuses either grant after that time.

Section 3.3 of [the specification](../specification.md) gives each
field, its type, and what a page checks before the wallet signs.
