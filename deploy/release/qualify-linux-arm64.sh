#!/usr/bin/env bash
# Only for disposable Linux ARM64 CI runners. Each stage starts in a fresh
# network namespace. systemd joins the install step's loopback network.
set -Eeuo pipefail
trap 'echo "ARM64 check failed at line $LINENO" >&2' ERR
[[ $# == 2 && $(uname -m) == aarch64 && $(dpkg --print-architecture) == arm64 ]]
[[ $(cat /proc/1/comm) == systemd && $(ip -o link show | wc -l) == 1 ]]
ip link show lo >/dev/null
if [[ $EUID == 0 ]]; then [[ ! /proc/1/ns/net -ef /proc/self/ns/net ]]; fi
export OUT=$2
target=linux-arm64-cpu
version=$(awk -F'"' '/^version/ {print $2; exit}' Cargo.toml)
[[ -n $version && $OUT == /*/arm64-updater ]]
deb="$OUT/dist/6529-ai_${version}_arm64.deb"
archive="$OUT/dist/6529-ai-$version-$target.tar.gz"

old_version=0.1.0-rc.9
old_deb="$OUT/old/dist/6529-ai_${old_version}_arm64.deb"
old_archive="$OUT/old/dist/6529-ai-$old_version-$target.tar.gz"

if [[ $1 == build ]]; then
  [[ $EUID -ne 0 ]]
  export CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
  export CARGO_NET_OFFLINE=true AWS_LC_SYS_CMAKE_BUILDER=0 AWS_LC_SYS_USE_SYSTEM=0
  mkdir -m 700 "$OUT"
  python3 -IB -m unittest discover -s scripts -p test_linux_package.py
  cargo test --locked --offline -p updater-6529 -p ai-releases --lib | tee "$OUT/libraries"
  cargo test --locked --offline -p ai-cli -p ai-service --bins update | tee "$OUT/apps"
  for log in libraries apps; do
    [[ $(grep -Ec '^test result: ok\. [1-9][0-9]* passed' "$OUT/$log") == 2 ]]
  done
  # Each export uses its own lockfile, CLI, service and release tooling.
  # No models, inference engines or signing material enter either package.
  package() (
    cd "$1"
    local destination=$2
    local expected=$3 mask=$4 stage="$destination/stage/$target" name
    local built_deb="$destination/dist/6529-ai_${expected}_arm64.deb"
    local built_archive="$destination/dist/6529-ai-$expected-$target.tar.gz"
    cargo build --locked --offline -p ai-service -p ai-cli
    umask "$mask"
    mkdir -p "$stage/bin" "$stage/config"
    for name in 6529-ai 6529-ai-cli; do
      strip --strip-all -o "$stage/bin/$name" "target/debug/$name"
      if [[ $mask == 077 ]]; then chmod 700 "$stage/bin/$name"; else chmod 755 "$stage/bin/$name"; fi
      readelf -h "$stage/bin/$name" | grep -F AArch64
      "$stage/bin/$name" --version | grep -Fx "$name $expected"
    done
    python3 -IB deploy/release/release.py config --target "$target" --out "$stage/config"
    grep -Fxq 'enabled = false' "$stage/config/alone.toml"
    printf '{\n  "target": "%s",\n  "version": "%s",\n  "min_glibc": "2.39"\n}\n' \
      "$target" "$expected" > "$stage/build-info.json"
    OUT="$destination" bash deploy/release/package-linux.sh "$target"
    [[ $(dpkg-deb -f "$built_deb" Architecture) == arm64 && $(dpkg-deb -f "$built_deb" Package) == 6529-ai ]]
    sha256sum "$built_deb" "$built_archive"
  )
  package "$PWD" "$OUT" "$version" 077
  # RC9 predates support for packaging with a private builder umask.
  package "$(dirname "$OUT")/arm64-rc9" "$OUT/old" "$old_version" 022
  dpkg --compare-versions "$(dpkg-deb -f "$old_deb" Version)" lt "$(dpkg-deb -f "$deb" Version)"
  exit 0
fi

[[ $1 == install && $EUID == 0 && -f $deb && -f $archive ]]
for path in /opt/6529-ai /etc/6529-ai /var/lib/6529-ai* /etc/systemd/system/6529-ai* \
            /usr/bin/6529-ai-cli /usr/local/bin/6529-ai-cli /lib/systemd/system/6529-ai*; do
  [[ ! -e $path && ! -L $path ]]
done
if getent passwd ai6529 >/dev/null; then exit 1; fi
ip link set lo up
export DEBIAN_FRONTEND=noninteractive
for service in 6529-ai 6529-ai-update 6529-ai-sandbox; do
  dir=/run/systemd/system/$service.service.d
  mkdir "$dir"
  printf '[Service]\nNetworkNamespacePath=/proc/%s/ns/net\n' "$$" >"$dir/offline.conf"
done
trap 'systemctl stop 6529-ai-update.timer 6529-ai-update.path 6529-ai-update.service 6529-ai.service 2>/dev/null || true' EXIT
systemctl daemon-reload
cli() { runuser -u ai6529 -- /opt/6529-ai/bin/6529-ai-cli --data /var/lib/6529-ai "$@"; }
check_service() {
  local pid expected=$1
  systemctl is-active --quiet 6529-ai.service
  pid=$(systemctl show -p MainPID --value 6529-ai.service)
  [[ $pid -gt 1 && $(stat -c %U "/proc/$pid") == ai6529 ]]
  [[ /proc/$pid/exe -ef /opt/6529-ai/bin/6529-ai ]]
  [[ $(readlink "/proc/$pid/ns/net") == "$(readlink /proc/self/ns/net)" ]]
  /opt/6529-ai/bin/6529-ai --version | grep -Fx "6529-ai $expected"
}
cd /
check_data() {
  cmp /etc/6529-ai/6529-ai.toml "$OUT/settings"
  grep -qx retained /var/lib/6529-ai/qualification-marker
}
# Keep one-time login URLs out of CI output.
mkdir "$OUT/old-unpacked" "$OUT/unpacked"
tar -xzf "$old_archive" -C "$OUT/old-unpacked" --strip-components=1
"$OUT/old-unpacked/install.sh" --alone >/dev/null 2>&1
check_service "$old_version"
echo '# historical installation' >> /etc/6529-ai/6529-ai.toml
cp /etc/6529-ai/6529-ai.toml "$OUT/settings"
echo retained >/var/lib/6529-ai/qualification-marker
(umask 077; tar --no-same-permissions -xzf "$archive" -C "$OUT/unpacked" --strip-components=1)
(umask 077; "$OUT/unpacked/install.sh" --alone) >/dev/null 2>&1
check_service "$version"
check_data
cli update auto | grep -F 'updates by hand'
test ! -e /lib/systemd/system/6529-ai-update.timer
/opt/6529-ai/share/uninstall.sh >/dev/null
test ! -e /opt/6529-ai
echo 'Historical archive upgraded and removed'

apply_release() {
  local package=$1 expected=$2 tree=$3
  echo "Installing $(dpkg-deb -f "$package" Version)"
  dpkg -i "$package" >/dev/null 2>&1
  check_service "$expected"
  [[ $(dpkg-query -W -f='${Status}' 6529-ai) == "install ok installed" ]]
  [[ $(dpkg-query -W -f='${Version}' 6529-ai) == "$(dpkg-deb -f "$package" Version)" ]]
  cmp /opt/6529-ai/bin/6529-ai "$tree/bin/6529-ai"
  cmp /opt/6529-ai/bin/6529-ai-cli "$tree/bin/6529-ai-cli"
  check_data
}
apply_release "$old_deb" "$old_version" "$OUT/old-unpacked"
apply_release "$deb" "$version" "$OUT/unpacked"
systemctl is-active --quiet 6529-ai-update.timer
systemctl is-active --quiet 6529-ai-update.path
cli update auto off | grep -F 'automatically: off'
systemctl start 6529-ai-update.service
systemctl disable --now 6529-ai-update.timer
if "$OUT/unpacked/install.sh" --alone >"$OUT/refusal" 2>&1; then exit 1; fi
grep -F 'Debian package owns' "$OUT/refusal"
# Reinstall, roll back and upgrade again with both switches disabled.
for slot in current previous current; do
  if [[ $slot == previous ]]; then
    apply_release "$old_deb" "$old_version" "$OUT/old-unpacked"
  else
    apply_release "$deb" "$version" "$OUT/unpacked"
  fi
  if systemctl is-enabled --quiet 6529-ai-update.timer; then exit 1; fi
  if systemctl is-active --quiet 6529-ai-update.timer; then exit 1; fi
  cli update auto | grep -F 'automatically: off'
done
systemctl enable --now 6529-ai-update.timer
systemctl is-active --quiet 6529-ai-update.timer
cli update auto on | grep -F 'automatically: on'
echo 'Debian reinstall, downgrade and re-upgrade retained settings, data marker and disabled updates'
