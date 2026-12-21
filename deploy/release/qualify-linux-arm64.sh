#!/usr/bin/env bash
# Only for disposable Linux ARM64 CI runners. Each stage starts in a fresh
# network namespace. systemd joins the install step's loopback network.
set -euo pipefail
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
  cargo build --locked --offline -p ai-service -p ai-cli
  # Package just the real service, CLI and offline config. No models,
  # engines, GPU dependencies, production feed credentials or user data.
  umask 077
  stage="$OUT/stage/$target"
  mkdir -p "$stage/bin" "$stage/config"
  for name in 6529-ai 6529-ai-cli; do
    strip --strip-all -o "$stage/bin/$name" "target/debug/$name"
    chmod 700 "$stage/bin/$name"
    readelf -h "$stage/bin/$name" | grep -F AArch64
    "$stage/bin/$name" --version | grep -F "$version"
  done
  python3 -IB deploy/release/release.py config --target "$target" --out "$stage/config"
  grep -Fxq 'enabled = false' "$stage/config/alone.toml"
  printf '{\n  "target": "%s",\n  "version": "%s",\n  "min_glibc": "2.39"\n}\n' \
    "$target" "$version" > "$stage/build-info.json"
  bash deploy/release/package-linux.sh "$target"
  [[ $(dpkg-deb -f "$deb" Architecture) == arm64 && $(dpkg-deb -f "$deb" Package) == 6529-ai ]]
  sha256sum "$deb" "$archive"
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
  local pid
  systemctl is-active --quiet 6529-ai.service
  pid=$(systemctl show -p MainPID --value 6529-ai.service)
  [[ $pid -gt 1 && $(stat -c %U "/proc/$pid") == ai6529 ]]
  [[ /proc/$pid/exe -ef /opt/6529-ai/bin/6529-ai ]]
  [[ $(readlink "/proc/$pid/ns/net") == "$(readlink /proc/self/ns/net)" ]]
  /opt/6529-ai/bin/6529-ai --version | grep -F "$version"
}
cd /
mkdir "$OUT/unpacked"
(umask 077; tar --no-same-permissions -xzf "$archive" -C "$OUT/unpacked" --strip-components=1)
# Keep the one-time login URL out of CI output.
(umask 077; "$OUT/unpacked/install.sh" --alone) >/dev/null 2>&1
check_service
cli update auto | grep -F 'updates by hand'
test ! -e /lib/systemd/system/6529-ai-update.timer
cp /etc/6529-ai/6529-ai.toml "$OUT/settings"
echo retained >/var/lib/6529-ai/qualification-marker
/opt/6529-ai/share/uninstall.sh >/dev/null
test ! -e /opt/6529-ai
echo 'Archive installed, started and removed'

dpkg -i "$deb" >/dev/null 2>&1
check_service
[[ $(dpkg-query -W -f='${Status}' 6529-ai) == "install ok installed" ]]
[[ $(dpkg-query -W -f='${Version}' 6529-ai) == "$(dpkg-deb -f "$deb" Version)" ]]
cmp /opt/6529-ai/bin/6529-ai "$OUT/unpacked/bin/6529-ai"
cmp /opt/6529-ai/bin/6529-ai-cli "$OUT/unpacked/bin/6529-ai-cli"
systemctl is-active --quiet 6529-ai-update.timer
systemctl is-active --quiet 6529-ai-update.path
cli update auto off | grep -F 'automatically: off'
systemctl start 6529-ai-update.service
systemctl disable --now 6529-ai-update.timer
if "$OUT/unpacked/install.sh" --alone >"$OUT/refusal" 2>&1; then exit 1; fi
grep -F 'Debian package owns' "$OUT/refusal"
dpkg -i "$deb" >/dev/null 2>&1
check_service
if systemctl is-enabled --quiet 6529-ai-update.timer; then exit 1; fi
cli update auto | grep -F 'automatically: off'
cmp /etc/6529-ai/6529-ai.toml "$OUT/settings"
grep -qx retained /var/lib/6529-ai/qualification-marker
systemctl enable --now 6529-ai-update.timer
systemctl is-active --quiet 6529-ai-update.timer
cli update auto on | grep -F 'automatically: on'
echo 'Debian reinstall retained settings, data marker and disabled updates'
