#!/usr/bin/env bash
# Signs 6529 AI's Windows installer and macOS disk image through a signing
# workflow in another GitHub repository, SIGNING_REPO, and brings the
# signed files back here, decrypted and checked. The Apple and Windows
# signing identities live only in that repository's secrets, never here.
# The workflow, SIGNING_WORKFLOW (sign-6529-ai.yml unless set), takes the
# inputs version, bundle_url, bundle_sha256, recipient_cert, notarize, kind
# and systems, and returns its artifacts encrypted to recipient_cert.
# Without such a repository the packages stay unsigned
# (deploy/release/README.md, Signing).
#
#   deploy/release/sign-remote.sh windows
#       after build.sh windows-x64-cpu and windows-x64-vulkan, in Git Bash:
#       package-windows.sh layout; one run signs the programs and Inno
#       Setup's uninstaller (kind programs); package-windows.sh installer
#       builds the installer around them; a second run signs the installer
#       (kind installer). Writes $OUT/dist/6529-ai-VERSION-windows-x64-setup.exe.
#   deploy/release/sign-remote.sh windows-installer
#       for the end to end tests' releases alone: one run signs an installer
#       that package-windows.sh all built, its programs and uninstaller
#       unsigned, so the updater's check of the installer's signature can
#       be tested with one run in place of two. Never for a release.
#   deploy/release/sign-remote.sh macos
#       after the Mac's 6529-ai-VERSION-macos-arm64.dmg and its
#       .build-info.json are in $OUT/dist: one run codesigns every program
#       in the app and the app, notarizes and staples the app, makes the
#       disk image again around it, and codesigns, notarizes and staples the
#       disk image. Replaces the .dmg in $OUT/dist.
#   deploy/release/sign-remote.sh check
#       every step but the workflow, with a small test file: the bucket, the
#       pre-signed link, the certificate, and the decryption of a file
#       encrypted to it as the workflow encrypts.
#
# Each run:
#   1. a zip of the files and build-info.json (release.py bundle), which
#      refuses a build from a tree with changes not committed
#   2. the zip into the private transfer bucket SIGNING_BUCKET
#   3. a pre-signed link to it, good for 10 minutes, made with a fresh
#      15-minute session of the profile's role, so it dies with the session
#   4. a throwaway RSA key and certificate: a public repository's run
#      artifacts are public too, so the workflow encrypts what it signed to
#      this certificate
#   5. the workflow, started on SIGNING_REPO's SIGNING_REF and watched to
#      its end
#   6. its artifacts, decrypted and checked against its SHA256SUMS, then
#      by release.py check-signed: on Windows each file's Authenticode
#      signature, which must be Valid, timestamped and made with 6529's
#      certificate, by its thumbprint; for the disk image, the Developer
#      ID identity its signature names, its stapled ticket and, on a Mac,
#      Gatekeeper. A file that fails stops the script, and nothing is
#      recorded as signed
#   7. the zip removed from the bucket; the key deleted when the script ends
# It writes FILE.signed.json beside each package it signed, which
# release.py manifest reads: what was checked here, then what the run
# said of a disk image.
#
# Environment:
#   SIGNING_REPO     the repository that holds the workflow and the
#                    identities, as OWNER/NAME (required)
#   SIGNING_WORKFLOW the workflow's file name; sign-6529-ai.yml unless set
#   SIGNING_REF      the branch whose copy of the workflow runs; main
#                    unless set. GitHub starts it only while the default
#                    branch holds the workflow too
#   SIGNING_BUCKET   the transfer bucket's name (required; never committed)
#   SIGNING_PROFILE  the AWS profile for the bucket, with role_arn and
#                    source_profile (required)
#   NOTARIZE         false codesigns without notarizing, for tests only
#   OUT              build.sh's work folder; target/release-pkg unless set
#   ALLOW_DIRTY      1 lets a build with changes not committed through, for
#                    tests only
#   GH_GAP           the least time between two calls to GitHub's API, in
#                    seconds; 30 unless set, so a signing run is read about
#                    every 30 seconds
# It needs gh, signed in with the right to start SIGNING_REPO's workflows, the
# AWS CLI, OpenSSL and Python 3.
set -euo pipefail
# Git Bash would rewrite openssl's -subj /CN=... as a path.
export MSYS_NO_PATHCONV=1

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CORE="${SIGNING_REPO:-}"
WORKFLOW="${SIGNING_WORKFLOW:-sign-6529-ai.yml}"
CORE_REF="${SIGNING_REF:-main}"
PROFILE="${SIGNING_PROFILE:-}"
NOTARIZE="${NOTARIZE:-true}"
VERSION=$(awk -F'"' '/^version/ {print $2; exit}' "$REPO/Cargo.toml")

log() { printf '%s  %s\n' "$(date -u +%H:%M:%S)" "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
on_windows() { case "$(uname -s)" in MINGW* | MSYS*) return 0 ;; *) return 1 ;; esac; }
# Native programs on Windows (Python, the AWS CLI, OpenSSL) take Windows
# paths; C:/x/y works in Git Bash too. The long form, never an 8.3 short
# name, which some of them refuse.
native() { if on_windows; then cygpath -m -l "$1"; else printf '%s' "$1"; fi; }
sha256_of() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }
PY=python3
on_windows && PY=python
# Python reads release.py by this path, so it is a native one too.
R="$(native "$REPO")/deploy/release"

# Every call to GitHub's API goes through ghc, which waits until GH_GAP
# seconds have passed since the last one. The time is kept in a file, since
# most calls run in a subshell.
GH_GAP="${GH_GAP:-30}"
[[ "$GH_GAP" =~ ^[0-9]+$ ]] || { printf 'error: GH_GAP is a number of seconds\n' >&2; exit 1; }
GH_STAMP=$(mktemp)
printf '0' >"$GH_STAMP"
ghc() {
  local last now wait
  last=$(cat "$GH_STAMP")
  now=$(date +%s)
  wait=$((last + GH_GAP - now))
  if [ "$wait" -gt 0 ]; then sleep "$wait"; fi
  date +%s >"$GH_STAMP"
  gh "$@"
}

case "${1:-}" in windows | windows-installer | macos | check) ;; *) sed -n '2,/^set -euo/p' "$0" | sed '$d' | cut -c3-; exit 2 ;; esac
[[ "$NOTARIZE" =~ ^(true|false)$ ]] || die "NOTARIZE is true or false"
[ -n "${SIGNING_BUCKET:-}" ] || die "SIGNING_BUCKET is not set: the name of the private transfer bucket"
[ -n "$PROFILE" ] || die "SIGNING_PROFILE is not set: the AWS profile, with role_arn and source_profile, that writes to SIGNING_BUCKET"
[ "$1" = check ] || [[ "$CORE" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] \
  || die "SIGNING_REPO is not set: the repository that holds the signing workflow, as OWNER/NAME"
[[ "$WORKFLOW" =~ ^[A-Za-z0-9_.-]+\.ya?ml$ ]] || die "SIGNING_WORKFLOW is a workflow's file name, such as sign-6529-ai.yml"
for t in aws openssl "$PY"; do command -v "$t" >/dev/null || die "$t is not on PATH"; done
[ "$1" = check ] || command -v gh >/dev/null || die "gh is not on PATH"
OUT="$(native "${OUT:-$REPO/target/release-pkg}")"
DIST="$OUT/dist"
WORK="$(native "$(mktemp -d)")"
UPLOADED=""
RUNS=()
cleanup() {
  if [ -n "$UPLOADED" ]; then
    aws --profile "$PROFILE" s3 rm "s3://$SIGNING_BUCKET/$UPLOADED" >/dev/null && log "the zip removed from the bucket"
  fi
  rm -rf "$WORK"
  rm -f "$GH_STAMP"
}
trap cleanup EXIT

# --- The transfer. ------------------------------------------------------------------
upload() { # zip kind -> sets UPLOADED
  local sha
  sha=$(sha256_of "$1")
  UPLOADED="6529-ai/$VERSION/$sha.zip"
  aws --profile "$PROFILE" s3api put-object --bucket "$SIGNING_BUCKET" --key "$UPLOADED" --body "$1" \
    --checksum-algorithm SHA256 --metadata "sha256=$sha,version=$VERSION,kind=$2" >/dev/null
  log "uploaded $(wc -c <"$1" | tr -d ' ') bytes, SHA-256 $sha"
}

remove_upload() {
  aws --profile "$PROFILE" s3 rm "s3://$SIGNING_BUCKET/$UPLOADED" >/dev/null
  UPLOADED=""
  log "the zip removed from the bucket"
}

presign() { # -> prints a GET link to UPLOADED, good for 600 s
  local role src region creds ak sk st
  role=$(aws configure get role_arn --profile "$PROFILE" | tr -d '\r' || true)
  src=$(aws configure get source_profile --profile "$PROFILE" | tr -d '\r' || true)
  region=$(aws configure get region --profile "$PROFILE" | tr -d '\r' || true)
  if [ -z "$role" ] || [ -z "$src" ]; then
    die "the AWS profile $PROFILE names no role_arn and source_profile; the link must come from a fresh role session"
  fi
  # 900 s is the shortest session STS gives; the link dies with it.
  creds=$(aws --profile "$src" sts assume-role --role-arn "$role" --role-session-name 6529-ai-signing-presign \
    --duration-seconds 900 --query 'Credentials.[AccessKeyId,SecretAccessKey,SessionToken]' --output text | tr -d '\r')
  read -r ak sk st <<<"$creds"
  env -u AWS_PROFILE AWS_ACCESS_KEY_ID="$ak" AWS_SECRET_ACCESS_KEY="$sk" AWS_SESSION_TOKEN="$st" \
    aws s3 presign "s3://$SIGNING_BUCKET/$UPLOADED" --expires-in 600 ${region:+--region "$region"} | tr -d '\r'
}

make_certificate() {
  [ -f "$WORK/transfer.pem" ] && return 0
  openssl req -x509 -newkey rsa:3072 -nodes -keyout "$WORK/transfer.key" -out "$WORK/transfer.pem" \
    -days 2 -subj "/CN=6529 AI signing transfer" 2>/dev/null
  log "a throwaway certificate: $(openssl x509 -in "$WORK/transfer.pem" -noout -subject -enddate | tr '\n' ' ')"
}

decrypt() { # file.tar.p7m dir: the tar it holds, unpacked into dir
  local tar="$WORK/decrypted.tar"
  openssl smime -decrypt -binary -inform DER -in "$1" -inkey "$WORK/transfer.key" -out "$tar"
  if tar -tf - <"$tar" | grep -E '(^/|(^|/)\.\.(/|$))'; then die "$(basename "$1") holds a path outside its folder"; fi
  (cd "$2" && tar -xf - <"$tar")
  rm -f "$tar"
}

check_sums() { # dir: holds SHA256SUMS and exactly the files it lists
  local listed found sum=sha256sum
  command -v sha256sum >/dev/null || sum="shasum -a 256"
  # shellcheck disable=SC2086 # sum is a command and its flags
  (cd "$1" && $sum -c SHA256SUMS >"$WORK/sums-check.txt") \
    || { grep -v ': OK$' "$WORK/sums-check.txt" >&2; die "the signed files in $1 don't match the run's SHA256SUMS"; }
  listed=$(cut -c67- "$1/SHA256SUMS" | LC_ALL=C sort)
  found=$(cd "$1" && find . -type f ! -name SHA256SUMS | sed 's|^\./||' | LC_ALL=C sort)
  [ "$listed" = "$found" ] || die "$1 holds files the run's SHA256SUMS doesn't list, or the reverse"
}

# check_signed ARGS: release.py check-signed, which exits 1 at a fault;
# CHECKED is set to its last line, what it checked here.
check_signed() {
  local out
  out=$("$PY" -I "$R/release.py" check-signed "$@") || die "the run's files fail the check here: nothing recorded as signed"
  printf '%s\n' "$out"
  CHECKED=$(tail -n 1 <<<"$out")
}

# authenticode DIR: every file under it a program whose signature is Valid,
# timestamped, and made with 6529's certificate, by its thumbprint.
authenticode() {
  on_windows || die "Authenticode signatures are checked on Windows alone"
  check_signed --windows "$1"
}

# remote_sign KIND SYSTEMS ZIP DIR: one run of the workflow; the signed
# files end up in DIR, with the run's SHA256SUMS.
remote_sign() {
  local kind=$1 systems=$2 zip=$3 dir=$4 sha url before started crun st last="" failing_since="" deadline tries=0 p
  sha=$(sha256_of "$zip")
  log "== $kind ($systems): into the transfer bucket"
  upload "$zip" "$kind"
  url=$(presign)
  curl -fsS -r 0-0 "$url" >/dev/null || die "the pre-signed link doesn't work"
  log "a pre-signed link, good for 10 minutes (not printed)"
  make_certificate
  log "starting $WORKFLOW on $CORE $CORE_REF"
  before=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  started=$(ghc workflow run "$WORKFLOW" -R "$CORE" --ref "$CORE_REF" -f version="$VERSION" \
    -f bundle_url="$url" -f bundle_sha256="$sha" -f recipient_cert="$(cat "$WORK/transfer.pem")" \
    -f notarize="$NOTARIZE" -f kind="$kind" -f systems="$systems" 2>&1) || die "gh workflow run failed: $started"
  unset url
  crun=$(grep -oE 'actions/runs/[0-9]+' <<<"$started" | grep -oE '[0-9]+$' || true)
  # The run can take a while to show in the list: look for 5 minutes, and
  # at least 3 times, whatever GH_GAP is.
  deadline=$((SECONDS + 300))
  while [ -z "$crun" ] && { [ "$SECONDS" -lt "$deadline" ] || [ "$tries" -lt 3 ]; }; do
    sleep 5
    tries=$((tries + 1))
    crun=$(ghc run list -R "$CORE" --workflow "$WORKFLOW" --event workflow_dispatch --limit 5 \
      --json databaseId,createdAt --jq "[.[] | select(.createdAt >= \"$before\")] | last | .databaseId // empty")
  done
  [ -n "$crun" ] || die "the run did not appear: $started"
  RUNS+=("https://github.com/$CORE/actions/runs/$crun")
  log "https://github.com/$CORE/actions/runs/$crun"
  while :; do
    # A run just created can answer 404 for a few seconds. Reads that keep
    # failing for 15 minutes end the wait, whatever GH_GAP is.
    if ! st=$(ghc run view "$crun" -R "$CORE" --json status,conclusion,jobs \
      --jq '"\(.status) \(.conclusion // "") | " + ([.jobs[] | "\(.name): \(if .status == "completed" then .conclusion else .status end)"] | join("; "))' 2>&1); then
      [ -n "$failing_since" ] || failing_since=$SECONDS
      log "gh run view failed, $((SECONDS - failing_since)) s of 900: $(tail -n 1 <<<"$st" | cut -c1-160)"
      [ $((SECONDS - failing_since)) -lt 900 ] || die "the run could not be read: https://github.com/$CORE/actions/runs/$crun"
      sleep 15
      continue
    fi
    failing_since=""
    if [ "$st" != "$last" ]; then log "$st"; last=$st; fi
    case "$st" in completed*) break ;; esac
    sleep 30
  done
  case "$st" in
    "completed success "*) ;;
    *) ghc run view "$crun" -R "$CORE" --log-failed | tail -n 80 || true
       die "the signing run did not succeed: https://github.com/$CORE/actions/runs/$crun" ;;
  esac
  remove_upload
  ghc run download "$crun" -R "$CORE" -D "$WORK/run-$crun"
  mkdir -p "$dir"
  for p in "$WORK/run-$crun"/*/*.tar.p7m; do
    [ -f "$p" ] || die "the run left no encrypted files"
    decrypt "$p" "$dir"
  done
  cp "$WORK/run-$crun/6529-ai-$VERSION-$kind-SHA256SUMS/SHA256SUMS" "$dir/SHA256SUMS"
  check_sums "$dir"
  log "the signed files match the run's SHA256SUMS:"
  sed 's/^/    /' "$dir/SHA256SUMS"
  LAST_RUN=$crun
}

job_log() { # run job-name-prefix pattern: the lines of that job's log that match
  local id
  id=$(ghc run view "$1" -R "$CORE" --json jobs --jq ".jobs[] | select(.name | startswith(\"$2\")) | .databaseId")
  ghc run view -R "$CORE" --job "$id" --log | cut -f3- | sed -E 's/^[0-9TZ:.-]+ //' | grep -vF '[36;1m' \
    | grep -E "$3" | sort -u || true
}

record() { # file signing-text: FILE.signed.json for release.py manifest
  "$PY" -I - "$1" "$2" "${RUNS[@]}" <<'PY'
import hashlib, json, pathlib, sys
p = pathlib.Path(sys.argv[1])
h = hashlib.sha256()
with open(p, "rb") as f:
    for chunk in iter(lambda: f.read(1 << 20), b""):
        h.update(chunk)
with open(str(p) + ".signed.json", "w", encoding="utf-8", newline="\n") as f:
    json.dump({"file": p.name, "sha256": h.hexdigest(), "signing": sys.argv[2], "runs": sys.argv[3:]}, f, indent=2)
    f.write("\n")
PY
  log "wrote $1.signed.json"
}

# --- Windows. ------------------------------------------------------------------------
sign_windows() {
  on_windows || die "sign-remote.sh windows runs in Git Bash on Windows, where Inno Setup builds the installer"
  local pkg="$OUT/work/pkg-windows-x64" name="6529-ai-$VERSION-windows-x64-setup.exe" line sha rel dest n=0 programs_checked
  log "== laying out the installer's files"
  OUT="$OUT" "$R/package-windows.sh" layout
  "$PY" -I "$R/release.py" bundle --kind programs --windows-src "$pkg/src" --uninstaller "$pkg/uninstaller" \
    --out "$WORK/programs.zip" ${ALLOW_DIRTY:+--allow-dirty}
  remote_sign programs windows "$WORK/programs.zip" "$WORK/programs"
  authenticode "$WORK/programs"
  programs_checked=${CHECKED#checked here: }
  # Each signed file in place of the one sent; the run returns exactly those.
  while IFS= read -r line; do
    sha=${line%%  *}
    rel=${line#*  windows/}
    case "$rel" in uninstaller/*) dest="$pkg/$rel" ;; *) dest="$pkg/src/$rel" ;; esac
    [ -f "$dest" ] || die "the run returned windows/$rel, which was not sent"
    cp "$WORK/programs/windows/$rel" "$dest"
    [ "$(sha256_of "$dest")" = "$sha" ] || die "$dest differs from the run's SHA256SUMS after the copy"
    n=$((n + 1))
  done <"$WORK/programs/SHA256SUMS"
  [ "$n" = "$("$PY" -I -c 'import json,sys,zipfile; print(len(json.loads(zipfile.ZipFile(sys.argv[1]).read("build-info.json"))["windows"]["files"]))' "$WORK/programs.zip")" ] \
    || die "the run returned $n files, not the ones sent"
  # The signed programs' SHA-256, installed beside the build records: the
  # stages' build-info.json lists the files before signing.
  grep -v '  windows/uninstaller/' "$WORK/programs/SHA256SUMS" | sed 's|  windows/|  |' \
    >"$pkg/src/build-info/signed-programs.sha256"
  log "== building the installer around the signed programs"
  OUT="$OUT" "$R/package-windows.sh" installer
  "$PY" -I "$R/release.py" bundle --kind installer --installer "$DIST/$name" --out "$WORK/installer.zip" \
    ${ALLOW_DIRTY:+--allow-dirty}
  remote_sign installer windows "$WORK/installer.zip" "$WORK/installer"
  authenticode "$WORK/installer"
  cp "$WORK/installer/windows/$name" "$DIST/$name"
  record "$DIST/$name" "Authenticode with 6529's certificate and an RFC 3161 timestamp: the installer, its uninstaller, and each program it installs. Checked here: the programs and the uninstaller, $programs_checked; the installer, ${CHECKED#checked here: }"
  log "signed: $DIST/$name"
}

# The installer alone, its programs unsigned: for the end to end tests.
sign_windows_installer() {
  on_windows || die "sign-remote.sh windows-installer runs in Git Bash on Windows"
  local name="6529-ai-$VERSION-windows-x64-setup.exe"
  [ -f "$DIST/$name" ] || die "no $DIST/$name: build it with package-windows.sh all"
  "$PY" -I "$R/release.py" bundle --kind installer --installer "$DIST/$name" --out "$WORK/installer.zip" \
    ${ALLOW_DIRTY:+--allow-dirty}
  remote_sign installer windows "$WORK/installer.zip" "$WORK/installer"
  authenticode "$WORK/installer"
  cp "$WORK/installer/windows/$name" "$DIST/$name"
  record "$DIST/$name" "Authenticode with 6529's certificate and an RFC 3161 timestamp: the installer alone, its programs unsigned (an end to end test's release); ${CHECKED#checked here: } (checked here)"
  log "signed: $DIST/$name (the installer alone)"
}

# --- macOS. --------------------------------------------------------------------------
sign_macos() {
  local name="6529-ai-$VERSION-macos-arm64.dmg" lines package programs
  [ -f "$DIST/$name" ] || die "no $DIST/$name: build it on the Mac with package-macos.sh and copy it here with its .build-info.json"
  "$PY" -I "$R/release.py" bundle --kind programs --macos-dmg "$DIST/$name" --out "$WORK/macos.zip" \
    ${ALLOW_DIRTY:+--allow-dirty}
  remote_sign programs macos "$WORK/macos.zip" "$WORK/macos"
  [ -f "$WORK/macos/macos/$name" ] || die "the run returned no macos/$name"
  lines=$(job_log "$LAST_RUN" macOS '^(package|programs): ')
  package=$(grep '^package: ' <<<"$lines" | head -n 1)
  programs=$(grep '^programs: ' <<<"$lines" | head -n 1)
  if [ -z "$package" ] || [ -z "$programs" ]; then
    die "the run's macOS log says nothing of the disk image; read it: https://github.com/$CORE/actions/runs/$LAST_RUN"
  fi
  log "$programs"
  log "$package"
  # Checked here before it takes the unsigned one's place: the identity its
  # signature names, the stapled ticket, and Gatekeeper on a Mac.
  if [ "$NOTARIZE" = true ]; then
    check_signed --dmg "$WORK/macos/macos/$name"
  else
    check_signed --dmg "$WORK/macos/macos/$name" --not-notarized
  fi
  cp "$WORK/macos/macos/$name" "$DIST/$name"
  record "$DIST/$name" "${CHECKED}. The signing run said: ${programs#programs: }; ${package#package: }"
  case "$package" in
    *"NOT notarized"*) log "the disk image is NOT notarized (NOTARIZE=false): for tests only, never for a release" ;;
  esac
}

# --- The transfer alone, for a test. ---------------------------------------------------
check_transfer() {
  local url got
  printf 'sign-remote.sh check, %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >"$WORK/check.txt"
  "$PY" -I -c 'import sys, zipfile; z = zipfile.ZipFile(sys.argv[1], "w"); z.write(sys.argv[2], "check.txt"); z.close()' \
    "$WORK/check.zip" "$WORK/check.txt"
  upload "$WORK/check.zip" check
  url=$(presign)
  curl --proto '=https' --tlsv1.2 -fsS -o "$WORK/fetched.zip" "$url" || die "the pre-signed link doesn't work"
  unset url
  got=$(sha256_of "$WORK/fetched.zip")
  [ "$got" = "$(sha256_of "$WORK/check.zip")" ] || die "the pre-signed link gave other bytes"
  log "the pre-signed link gave the zip back, SHA-256 $got"
  remove_upload
  make_certificate
  # As the workflow does: a tar of the files, encrypted to the certificate.
  mkdir -p "$WORK/enc/windows" "$WORK/dec"
  cp "$WORK/check.txt" "$WORK/enc/windows/check.txt"
  (cd "$WORK/enc" && tar -cf ../check.tar ./*)
  openssl smime -encrypt -binary -aes256 -outform DER -in "$WORK/check.tar" -out "$WORK/check.tar.p7m" "$WORK/transfer.pem"
  decrypt "$WORK/check.tar.p7m" "$WORK/dec"
  cmp "$WORK/check.txt" "$WORK/dec/windows/check.txt" || die "the decrypted file differs"
  log "a file encrypted to the throwaway certificate decrypted with its key"
  log "the transfer works; the workflow itself was not started"
}

case "$1" in
  windows) sign_windows ;;
  windows-installer) sign_windows_installer ;;
  macos) sign_macos ;;
  check) check_transfer ;;
esac
