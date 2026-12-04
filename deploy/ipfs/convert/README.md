# Converting pinned models to GGUF

These scripts run on an IPFS node and convert safetensors models that
the node already holds into files llama.cpp or whisper.cpp loads. For
the registry, that node is 6529's IPFS origin. llama.cpp b12110's `convert_hf_to_gguf.py` makes GGUF files, and
whisper.cpp v1.9.5's `models/convert-h5-to-ggml.py` makes whisper.cpp
files. Each output is added to the node pinned, with the CID settings of
[../pin-from-urls.sh](../pin-from-urls.sh), and copied into the model's
folder under `/6529-ai/models/` as `gguf__<name>`.

They made the 60 converted files that
[pins/ipfs.tsv](../../../pins/ipfs.tsv) lists, for 26 models. They ran
once, on the origin, as they are here, and have run nowhere else. No
test covers them.

| File | Does |
| --- | --- |
| `run.sh` | Runs the steps in order and starts `convert.py` in the background |
| `fetch-sources.sh` | Downloads the llama.cpp and whisper.cpp sources that `pins/engines.tsv` pins and checks their size and SHA-256 |
| `setup-venv.sh` | Makes the Python environment the two converters need, from binary wheels only |
| `make-mel-filters.py` | Writes the mel filter banks that whisper.cpp's converter reads from OpenAI's whisper repository |
| `convert.py` | Converts each model in the plan, adds the outputs and records them |
| `verify.py` | Checks every recorded CID against the node and the model's folder |
| `survey.py` | Reads each model's `config.json` and safetensors headers, to decide what goes in the plan; `run.sh` doesn't run it |
| `plan.jsonl` | The plan that ran: one conversion a line, in the format `convert.py` describes |
| `set-split.py` | Copies a GGUF file with its `split.no` and `split.count` set, from a file or an HTTPS URL, with nothing on disk |
| `pin-set-split.sh` | Streams a file through `set-split.py` into Kubo, and makes a model folder of the copy and another folder's files |

## What they need

- Linux with Kubo running as its own user, and root, for `sudo -u` to
  that user and for `systemd-run`.
- The pin runs' output files, `out*.tsv` and `*/out*.tsv`, in one
  folder. `convert.py` converts a model only when every source file of
  it is `ok` there, and copies the outputs into its folder only after
  the run has pinned that folder.
- Python 3 with `venv`, `curl`, `sha256sum` and `ionice`.
- HTTPS to `codeload.github.com` for the sources, and to PyPI and
  `download.pytorch.org` for the wheels in llama.cpp's
  `requirements/requirements-convert_hf_to_gguf.txt`.
- Free disk. A model needs three times the size of its source files,
  and 1 GB more for each of its lines in the plan. `convert.py` waits
  until the disk would keep `RESERVE` bytes after that, 220 GB unless
  set.

## Running them

Put the scripts in `$W/bin`, where `W` is a new work folder; `run.sh`
takes the folder above its own as `W`. Make `FILES.tsv`, one source file
a line: model, file name, SHA-256, size, and the git blob SHA-1 for a
file with no SHA-256, as in the pin lists. Then, as root, with
`IPFS_USER` set when the node's user isn't `ipfs`:

```bash
export W=/path/to/work
PIN_DIR=/path/to/pin-run IPFS_PATH=/path/to/ipfs-repo "$W/bin/run.sh" "$W/bin/plan.jsonl" FILES.tsv
```

`convert.py` runs for hours and logs to `$W/log-convert.txt`. Started
again, it skips each model whose `$W/state/<model>.done` exists. When the
log ends with `done in`, check the results:

```bash
IPFS_PATH=/path/to/ipfs-repo python3 -I "$W/bin/verify.py" "$W/records"
```

`convert.py` appends to three files in `$W/records/`:

- `tier-b-gguf.tsv`: model, file name, CID, SHA-256, size, quantization,
  each source file with its SHA-256, the tool, and the command;
- `tier-b-gguf-dirs.tsv`: model and the folder's new CID;
- `tier-b-gguf-failed.tsv`: model and the error, for each model that
  failed.

The registry's metadata files take each entry's `[conversion]` from
`tier-b-gguf.tsv`. Of the 32 models in `plan.jsonl`, 26 converted, and
the converter stopped on six. The plan asks for a 4-bit file of some
models (`"q4": true`), and `convert.py` makes none, since llama.cpp's
`llama-quantize` isn't built on the origin.

## DeepSeek V4.1 Flash's eighth shard

`set-split.py` and `pin-set-split.sh` made the eighth shard of the
registry entry `deepseek-v4.1-flash-q6k-engram`.
[pins/README.md](../../../pins/README.md) says why. They ran on the
origin on 16 November 2026, as Kubo's user, with no other program to
install. `set-split.py self-test` checks the patch, its refusals, and a
range request that breaks halfway; it passed on Windows and on the
origin. Run it on its own:

```bash
python3 -I set-split.py --split-no 7 --split-count 9 \
  DeepSeek-V4.1-Flash-1017-engram-Q6_K.gguf_file DeepSeek-V4.1-Flash-1017-UD-Q4_K_XL-00008-of-00009.gguf
```

The run on the origin set these variables for `pin-set-split.sh`:

| Variable | Value |
| --- | --- |
| `URL` | `https://huggingface.co/unsloth/DeepSeek-V4.1-Flash-1017-GGUF/resolve/2688c0c3c2c3b052ec4f6d10a8417b0ef7ee4eba/engram/DeepSeek-V4.1-Flash-1017-engram-Q6_K.gguf_file` |
| `SHA256`, `BYTES` | `5c2a5a4aa87c72cecc0fc2a8898cb2b91ab9ae5a61a5c8befe21df1b3db26179`, 161284798692 |
| `SPLIT_NO`, `SPLIT_COUNT` | 7, 9 |
| `FROM`, `MODEL` | `deepseek-v4.1-flash`, `deepseek-v4.1-flash-q6k-engram` |
| `NAME` | `DeepSeek-V4.1-Flash-1017-UD-Q4_K_XL-00008-of-00009.gguf` |
| `INPUT_MODEL`, `INPUT_NAME` | `deepseek-v4.1-flash-engram-input`, `DeepSeek-V4.1-Flash-1017-engram-Q6_K.gguf_file` |
| `CONNECTIONS` | 12 |

It moved the 161 GB in 11 to 15 minutes, in 12 range requests at once,
into two `ipfs add` processes. The copy's SHA-256 is
`b325072807a59638e439e17d8bd204f06a7b3ead315d105eae006a0a632bb0fd`. Two
runs gave the same SHA-256 and the same CIDs. `set-split.py` parses only the
header's keys, within the limits of the service's own GGUF check, and
loads no code from the file.

## What a model's files can do

The model files are untrusted. `convert.py` checks each source file's
SHA-256, or git blob SHA-1, against `FILES.tsv` before any converter
runs. It copies no `.py` file of a model, and the converters run with
Hugging Face's offline settings, so they load no code from a model's
repository. Each converter runs at the lowest CPU and I/O priority, in a
systemd scope whose memory is capped at `MEMORY_MAX`, 7 GB unless set.
The converters and the Python packages they load still run as root and
parse the model's files, so a flaw in them that a crafted file reaches
runs code as root on the origin.
