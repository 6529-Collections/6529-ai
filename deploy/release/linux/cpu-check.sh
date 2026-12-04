#!/bin/sh
# Warns when this computer's processor lacks the instructions 6529 AI's
# engines are built for (deploy/release/build.sh): dot products and half
# floats on 64-bit ARM, which /proc/cpuinfo lists as asimddp, fphp and
# asimdhp, and AVX2, FMA, F16C and BMI2 on x86_64. Without them an engine
# stops at its first model, and the service starts none. setup.sh runs it
# at every install and upgrade; it prints nothing when the processor has
# them, and always exits 0, so the install goes on:
#
#   cpu-check.sh [ARCH [CPUINFO]]
#
# ARCH is what uname -m prints, and CPUINFO a file in /proc/cpuinfo's
# form. ai-probe's tests give both.

arch="${1:-$(uname -m)}"
info="${2:-/proc/cpuinfo}"
case "$arch" in
  aarch64) key=Features need="asimddp fphp asimdhp" ;;
  x86_64) key=flags need="avx2 fma f16c bmi2" ;;
  *) exit 0 ;;
esac
[ -r "$info" ] || exit 0

# The features some core lacks, as "a, b and c". An engine's threads run
# on any core, so a feature counts only when every core lists it. Without
# a Features or flags line nothing is known, and nothing is printed.
missing=$(awk -v key="$key" -v need="$need" '
  {
    i = index($0, ":")
    if (i == 0) next
    name = substr($0, 1, i - 1)
    gsub(/[ \t]+$/, "", name)
    if (name != key) next
    lines++
    n = split(substr($0, i + 1), have, " ")
    for (j = 1; j <= n; j++) seen[have[j]]++
  }
  END {
    if (!lines) exit
    n = split(need, f, " ")
    out = ""
    k = 0
    for (j = 1; j <= n; j++) if (seen[f[j]] < lines) lacking[++k] = f[j]
    for (j = 1; j <= k; j++) {
      if (j > 1) out = out (j == k ? " and " : ", ")
      out = out lacking[j]
    }
    print out
  }' "$info" 2>/dev/null)
[ -n "$missing" ] || exit 0

case "$arch" in
  aarch64)
    echo "6529 AI: this processor can't run models. 6529 AI's engines need an ARM processor with" \
      "dot-product instructions (ARMv8.2), such as a Raspberry Pi 5, and this one lacks $missing." \
      "A Raspberry Pi 4 is ARMv8.0."
    ;;
  x86_64)
    echo "6529 AI: this processor can't run models. 6529 AI's engines need an x86-64 processor with" \
      "AVX2, such as an Intel Core from 2013 on or an AMD Ryzen, and this one lacks $missing."
    ;;
esac
echo "6529 AI: the install goes on. Models from other companies, added in the page's Settings, and IPFS" \
  "need no engine, and work here."
exit 0
