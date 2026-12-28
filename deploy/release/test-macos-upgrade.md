# Test a signed update on a Mac

Check that the app updates and keeps the user's settings. Check separately that the Mac's user and administrator trust settings match their original values. Both checks must pass.

## Check the temporary server

Use a fresh GitHub-hosted Mac with Apple silicon and Python 3. The Homebrew version of OpenSSL 3 must support `req -not_after`. The [TLS test](test-macos-tls.py) needs no app package, signing key or administrator access.

Run this command from the repository root.

```sh
python3 -IBu deploy/release/test-macos-tls.py exercise 2>"$RUNNER_TEMP/mac-tls-exercise.log"
```

The test records a digest of the user and administrator trust settings. It creates a different certificate for each run. Each certificate lasts at most ten minutes and names only `localhost`. Only the test client trusts it. The test never installs the certificate in a keychain or imports trust settings.

The first run interrupts setup while the private key is still on disk. The second raises an assertion after the TLS checks. The third completes normally. In the last two runs the client must accept the certificate for `localhost` and reject it for `wrong.invalid` because the name differs.

Cleanup runs twice after each case. Both times the listener must refuse connections, the files holding the key and certificate must be gone, the certificate must be absent from the keychains and both trust digests must match.

Run this command in a separate step on the same Mac. Set the step's condition to `if: always()` so it runs even when the previous step fails.

```sh
python3 -IBu deploy/release/test-macos-tls.py check 2>"$RUNNER_TEMP/mac-tls-check.log"
```

Expect `Cleanup passed twice` for each case and `Listener, key, certificate and trust checks passed` in the final step. On failure, the job reports the stage, case and source line. A worker that raises an exception also reports its own line. Keep the results of both steps. Leave the raw logs on the disposable Mac. Never restore a saved trust store over a changed one.

## Check the signed upgrade

Use another fresh GitHub-hosted Mac with a logged-in graphical session. Repeat the TLS exercise there. Run the upgrade in its own step before the final cleanup check. The installed app uses the published [test channel](../../docs/updates.md) and the Mac's normal HTTPS checks.

In the commands below, `$CLI` is the installed app's `Contents/Resources/6529-ai/bin/6529-ai-cli` and `$DATA` is its data folder, `$HOME/Library/Application Support/6529-ai`. Keep all test files, keys and sign-in links on this Mac.

### Verify both releases

1. Save the signed list and its signature as `releases.json` and `releases.json.sig` in the same folder.
2. Compare the pair identifier, both file hashes, channel, sequence and release versions with the publication record.
3. Get the previous signed disk image from the release archive. The download page serves the newest release.
4. Compare each image's size and SHA-256 with the signed list.
5. Verify each image's signature, notarization and stapled ticket.
6. Install the older app.
7. Run `"$CLI" update check --feed releases.json` from the folder with the saved pair. Expect `signed by a key this release trusts`, `post-quantum co-signature verified` and the published `min_supported` version.

### Record the starting state

1. Start the older app with update checks on.
2. Run `"$CLI" --data "$DATA" update auto off`. Expect `Install updates automatically: off.`
3. Run `"$CLI" --data "$DATA" registry serve qwen3-0.6b`. The model must appear in `served.json`.
4. Run `"$CLI" --data "$DATA" update check`. The app must offer the new version without downloading it or creating `update/ready.json`.
5. Compare the list and signature inside `update/releases.envelope` with the saved pair, byte for byte.
6. Create a temporary chat key with `"$CLI" --data "$DATA" keys create QA --models qwen3-0.6b --days 1`. Save the key ID as `$KEY_ID` on this Mac.
7. Send a chat request with the test key. Expect a reply from the model.
8. Sign in through the browser with the link from `"$CLI" --data "$DATA" open --print`. Expect `Signed in`.
9. Run `"$CLI" --data "$DATA" update auto on`. Expect `Install updates automatically: on.`
10. Save copies of `6529-ai.toml`, `served.json`, `update.json` and `ui/sessions.json` outside the data folder.

### Run the update

Automate the image checks below. The updater can start installing the image as soon as the download finishes.

1. Run `"$CLI" --data "$DATA" update now`. For version `0.1.0-rc.14`, expect `6529 AI downloads 0.1.0-rc.14 now`.
2. Compare the version, file name, size and SHA-256 in `update/ready.json` with the signed list before installation starts.
3. Hash the image in `update/download`. Its SHA-256 must match the signed list.
4. Confirm that the old processes exit.
5. Verify that the running app has the new version.
6. Run `"$CLI" --data "$DATA" update auto`. For version `0.1.0-rc.14`, expect `Updated to 0.1.0-rc.14.`
7. Compare the four saved files with the current files, byte for byte.
8. Send another chat request with the same test key. Expect a reply.
9. Reload the browser page. It must still show `Signed in`.

### Check reinstallation and cleanup

1. Reinstall the new app from its signed image.
2. Compare the same four files again. Each must match its original copy.
3. Send a chat request with the same key. Expect a reply.
4. Reload the browser page. It must still show `Signed in`.
5. Switch to Basque. Expect translated settings and a visible translation warning in the language picker.
6. Switch to Arabic. Expect right-to-left text and a visible warning in Arabic.
7. Switch back to US English. The translation warning must disappear.
8. Sign out. Expect `No key`.
9. Revoke the test key with `"$CLI" --data "$DATA" keys revoke "$KEY_ID"`.
10. Run the installed app's `Contents/Resources/uninstall.sh --data` on this disposable Mac only.
11. Confirm that the app's launch agents, their property lists and the data folder are gone.
12. Compare the published pair with the saved pair. A change during the run invalidates the result.

Record the app result separately from the final TLS check. Discard the Mac after the job. If the published pair changed, repeat the test with the new pair.
