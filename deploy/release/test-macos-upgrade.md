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

Run the commands from the repository root in the same shell. Keep all test files, keys and sign-in links on this Mac. Stop if the app or its data folder already exists. Uninstalling the app at the end of this test removes the test data.

```sh
APP="/Applications/6529 AI.app"
CLI="$APP/Contents/Resources/6529-ai/bin/6529-ai-cli"
DATA="$HOME/Library/Application Support/6529-ai"
DOMAIN="gui/$(id -u)"
FEED=$(mktemp -d "$RUNNER_TEMP/upgrade.XXXXXX")
```

### Verify both releases

1. Ask the release maintainer for the previous signed Mac image and the expected pair identifier, file hashes, channel, sequence and versions for this test.
2. Save `releases.json` and `releases.json.sig` from the [published addresses](../../docs/updates.md#1-where-it-is) in `$FEED`. Both responses must carry the expected `X-Release-List-Pair` header.
3. Run `shasum -a 256 "$FEED/releases.json" "$FEED/releases.json.sig"`. Both hashes must match the maintainer's values.
4. Run `openssl version`. The [release tool](release.py) needs OpenSSL 3.5 or later to check the second signature.
5. Run `python3 deploy/release/release.py verify-feed --feed "$FEED"`. Expect `post-quantum co-signature verified` and the agreed sequence, versions and channel. Stop if either release is missing.
6. Download the new Mac image from the [release file address](../../docs/updates.md#1-where-it-is) for its version and file name.
7. Put both images in `$FEED` under their exact names in the signed list.

### Check each disk image

Check both images before opening either one. Set `VERSION` to the older version first. Repeat the checks with the new version. For example, the upgrade to `0.1.0-rc.14` started from `0.1.0-rc.13`.

```sh
VERSION=0.1.0-rc.13
IMAGE="$FEED/6529-ai-$VERSION-macos-arm64.dmg"
```

1. Run `python3 deploy/release/release.py verify-feed --feed "$FEED" --files "$FEED" --version "$VERSION"`. The line for this image must say `matches`. The tool checks both size and SHA-256.
2. Run `hdiutil verify "$IMAGE"`. It must exit with status zero.
3. Run `codesign --verify --strict "$IMAGE"`. It must exit with status zero.
4. Run `codesign -dv --verbose=4 "$IMAGE"`. Expect a timestamp and the same Developer ID team for 6529 Collection LLC on both images.
5. Run `spctl -a -vv -t open --context context:primary-signature "$IMAGE"`. Expect `source=Notarized Developer ID` and the same publisher.
6. Run `xcrun stapler validate "$IMAGE"`. It must exit with status zero.

### Install the older app

1. Open the verified older image in Finder.
2. Drag `6529 AI.app` to Applications as described in [The macOS app](README.md#the-macos-app). Leave the app closed.
3. Run `codesign --verify --strict --deep "$APP"`. It must exit with status zero.
4. Run `"$CLI" --version`. Expect `6529-ai-cli` followed by the older version.
5. Run `"$CLI" update check --feed "$FEED/releases.json"`. Expect `signed by a key this release trusts`, `post-quantum co-signature verified` and the published `min_supported` version.

### Turn off automatic installation before the first launch

Automatic installation is on by default. Turn it off before you open the app so you can record the starting state before the download begins. Stop if the supplied `alone.toml` already has an `[update]` section.

```sh
(
  set -eu
  umask 077
  mkdir -m 700 "$DATA"
  cp "$APP/Contents/Resources/6529-ai/config/alone.toml" "$DATA/6529-ai.toml"
  printf '\n[update]\ncheck = true\nauto = false\nchannel = "test"\n' >> "$DATA/6529-ai.toml"
)
```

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
11. Record the service and menu process IDs with the commands below. Each command must print one number.

```sh
launchctl print "$DOMAIN/io.6529.ai" | awk '$1 == "pid" {print $3}'
launchctl print "$DOMAIN/io.6529.ai.menu" | awk '$1 == "pid" {print $3}'
```

### Run the update

Automate the image checks below. The updater can start installing the image as soon as the download finishes.

1. Run `"$CLI" --data "$DATA" update now`. For version `0.1.0-rc.14`, expect `6529 AI downloads 0.1.0-rc.14 now`.
2. Compare the version, file name, size and SHA-256 in `update/ready.json` with the signed list before installation starts.
3. Hash the image in `update/download`. Its SHA-256 must match the signed list.
4. Repeat the two `launchctl` commands. Both process IDs must change.
5. Run `ps -p "$PID"` for each old process ID, setting `PID` to the recorded number. Expect status one and no process row.
6. Run `"$CLI" --data "$DATA" status`. The first line must start with `6529-ai` and the new version. Its process ID must match the new service ID.
7. Run `"$CLI" --data "$DATA" update auto`. For version `0.1.0-rc.14`, expect `Updated to 0.1.0-rc.14.`
8. Compare the four saved files with the current files, byte for byte.
9. Send another chat request with the same test key. Expect a reply.
10. Reload the browser page. It must still show `Signed in`.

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
10. Run `"$APP/Contents/Resources/uninstall.sh" --data` on this disposable Mac only.
11. Run the cleanup checks below. Expect `Cleanup passed`. Any remaining job, file, folder or symbolic link fails the check.
12. Compare the published pair with the saved pair. A change during the run invalidates the result.

```sh
(
  launchctl print "$DOMAIN" >/dev/null || exit 1
  for label in io.6529.ai io.6529.ai.menu io.6529.ai.updater; do
    if launchctl print "$DOMAIN/$label" >/dev/null 2>&1; then exit 1; fi
    file="$HOME/Library/LaunchAgents/$label.plist"
    if [ -e "$file" ] || [ -L "$file" ]; then exit 1; fi
  done
  if [ -e "$DATA" ] || [ -L "$DATA" ]; then exit 1; fi
  echo "Cleanup passed"
)
```

Record the app result separately from the final TLS check. Discard the Mac after the job. If the published pair changed, repeat the test with the new pair.
