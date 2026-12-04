#!/usr/bin/env bash
# Downloads the llama.cpp and whisper.cpp source archives that
# pins/engines.tsv records, checks each one's size and SHA-256, and unpacks
# it under $W/src. An archive whose hash differs is deleted and nothing is
# unpacked. Run as root. W is the work folder (default: the parent of this
# script's folder).
set -euo pipefail
W=${W:-$(dirname "$(dirname "$(realpath "$0")")")}
mkdir -p "$W/src"
cd "$W/src"

fetch() { # name url sha256 bytes
  local name=$1 url=$2 sha=$3 bytes=$4 f=$1.tar.gz
  if [ ! -s "$f" ] || [ "$(sha256sum "$f" | cut -d' ' -f1)" != "$sha" ]; then
    curl -fsSL --proto '=https' --retry 3 -o "$f.tmp" "$url"
    mv "$f.tmp" "$f"
  fi
  got=$(sha256sum "$f" | cut -d' ' -f1)
  size=$(stat -c %s "$f")
  if [ "$got" != "$sha" ] || [ "$size" != "$bytes" ]; then
    echo "MISMATCH $name: sha256 $got, $size bytes" >&2
    rm -f "$f"
    return 1
  fi
  rm -rf "$name"
  mkdir "$name"
  tar -xzf "$f" -C "$name" --strip-components=1
  echo "ok $name $sha $bytes"
}

fetch llama.cpp \
  https://codeload.github.com/ggml-org/llama.cpp/tar.gz/cd959bae99ff4bed22bef2604f45241c09bbb8c8 \
  fbe74146a3cdc00f706773eb233bc4aedb7d8c3c7e2122440e492a99c1ec5a76 39051525
fetch whisper.cpp \
  https://codeload.github.com/ggml-org/whisper.cpp/tar.gz/d1be6fde11ac6e0407606b4e42fe72d34add8037 \
  645445da884df6dbd52b30f82d7be7c01d1767c938714e477e786b88d529e9f4 9631456
