# Test a signed update on a Mac

Check that the app updates and keeps the user's settings. Check separately that the Mac's user and administrator trust settings match their original values. Both checks must pass.

## Check the temporary server

Use a fresh GitHub-hosted Mac with Apple silicon, Python 3 and Homebrew OpenSSL 3 with `req -not_after`. Run the [TLS test](test-macos-tls.py) from the repository root. It needs no package, signing key or administrator access.

```sh
python3 -IBu deploy/release/test-macos-tls.py exercise
```

The test records a digest of the user and administrator trust settings. It creates a different certificate for each run. Each certificate lasts at most ten minutes and names only `localhost`. Only the test client trusts it. The test never installs the certificate in a keychain or imports trust settings.

The first run interrupts setup while the private key is still on disk. The second raises an assertion after the TLS checks. The third completes normally. In the last two runs the client must accept the certificate for `localhost` and reject it for `wrong.invalid` because the name differs.

Cleanup runs twice after each case. Both times the listener must refuse connections, the files holding the key and certificate must be gone, the certificate must be absent from the keychains and both trust digests must match.

Run this command in a separate step on the same Mac. Set the step's condition to `if: always()` so it runs even when the previous step fails.

```sh
python3 -IBu deploy/release/test-macos-tls.py check
```

Keep both results. A missing record, a failed assertion or an incomplete cleanup fails the job. Discard the Mac after the job. Never restore a saved trust store over a changed one.

## Check the signed upgrade

Use another fresh Mac with a logged-in graphical session. Repeat the TLS exercise there. Run the upgrade in its own step before the final cleanup check. The installed app uses the published [test channel](../../docs/updates.md) and the Mac's normal HTTPS checks.

1. Save the signed list and signature. Check the pair identifier, both file hashes, the channel, the sequence and both release versions against the publication record. The download page serves the newest release, so keep the previous signed disk image for this test.
2. Check each image's size and SHA-256 against the signed list. Verify its signature, notarization and stapled ticket. Install the older app, then run `6529-ai-cli update check --feed releases.json` with its own command line. It must accept both signatures and the expected minimum version.
3. Start the older app with automatic installation off and update checks on. Run `6529-ai-cli update check`. Compare the list and signature in `update/releases.envelope` with the saved pair byte for byte. Confirm that the app offers the new release and has no image ready to install.
4. Serve a registry model, send a chat request and sign in through the browser. Turn automatic installation on. Save the configuration, served model list, update settings and browser session for comparison on this Mac only.
5. Run `6529-ai-cli update now`. Check the version, file name, size and SHA-256 in `update/ready.json` and hash the downloaded image. Confirm that the old processes exit, the new release runs and the updater reports success.
6. Compare all four saved files. Check chat and the signed-in page again. Repeat those checks after reinstalling the new app from its signed image. Check language changes and the translation warning, then sign out and revoke the test key.
7. Run the app's uninstaller with `--data`. Confirm that its launch agents, their property lists and the data folder are gone. Check the published pair again. If it changed during the run, repeat with the new pair.

Record the app result separately from the final TLS check. Never post runner logs, keys or sign-in links. Discard this Mac too.
