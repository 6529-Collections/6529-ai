#!/usr/bin/env bash
# Creates the Python environment for llama.cpp's convert_hf_to_gguf.py and
# whisper.cpp's convert-h5-to-ggml.py under $W/venv. The system Python has
# no ensurepip, so the venv starts without pip and pip comes from its PyPI
# wheel, checked against the SHA-256 below. The packages are the ones the
# converter's own requirements file names (with the CPU build of torch from
# the index that file gives), as binary wheels only, so no package runs a
# build script. sentencepiece is held at 0.2.0, inside the range the file
# allows. Without the hold pip picks 0.2.3, whose model parser needs
# protobuf 5, and the same file holds protobuf below 5, so the converter
# fails on XLM-RoBERTa and T5 tokenizers. Run as root after
# fetch-sources.sh, with W set as there.
set -euo pipefail
W=${W:-$(dirname "$(dirname "$(realpath "$0")")")}
PIP_WHL=pip-26.2.2-py3-none-any.whl
PIP_URL=https://files.pythonhosted.org/packages/3f/06/3e4420302363fbb71be3c7f35ce042f54bfca330e3e66b3a2e3c4cca579f/$PIP_WHL
PIP_SHA=fd7f4dfa8190e014013b9f08f3e973f4e4c26ffd179a204895533a7254813a70
REQ=$W/src/llama.cpp/requirements/requirements-convert_hf_to_gguf.txt

mkdir -p "$W/wheels"
cd "$W"
if [ ! -x venv/bin/python ]; then
  python3 -m venv --without-pip venv
fi
if [ ! -s "wheels/$PIP_WHL" ] || [ "$(sha256sum "wheels/$PIP_WHL" | cut -d' ' -f1)" != "$PIP_SHA" ]; then
  curl -fsSL --proto '=https' --retry 3 -o "wheels/$PIP_WHL" "$PIP_URL"
fi
echo "$PIP_SHA  wheels/$PIP_WHL" | sha256sum -c
venv/bin/python -I "wheels/$PIP_WHL/pip" install --no-cache-dir --no-index "wheels/$PIP_WHL"
export PIP_NO_CACHE_DIR=1 PIP_DISABLE_PIP_VERSION_CHECK=1
echo 'sentencepiece==0.2.0' >"$W/constraints.txt"
venv/bin/python -I -m pip install --only-binary=:all: -r "$REQ" -c "$W/constraints.txt"
venv/bin/python -I -m pip freeze >"$W/venv-freeze.txt"
venv/bin/python -I -c 'import torch, transformers, numpy; from sentencepiece import sentencepiece_model_pb2; print("torch", torch.__version__, "cuda", torch.version.cuda, "transformers", transformers.__version__, "numpy", numpy.__version__)'
if grep -qi '^nvidia' "$W/venv-freeze.txt"; then
  echo "a CUDA package was installed" >&2
  exit 1
fi
