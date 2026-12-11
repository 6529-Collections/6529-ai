# Pins

These tables pin files by hash. They cover the engine sources the AWS
setup builds, and the Kubo, gVisor and Firecracker releases it installs.
They also cover the inputs of the Firecracker guest image, the model
files kept in a local download cache, and the CIDs of model files on
6529's IPFS origin. The catalog models the AWS configs serve are pinned
in demo-catalog.toml and cpu-catalog.toml under
[deploy/aws/](../deploy/aws/), and the registry models in
[registry/](registry/). [docs/models.md](../docs/models.md) lists
them. The files themselves never enter this repository. They live in a
cache folder outside it and are treated as untrusted data until their
hashes match.

| File | Lists |
| --- | --- |
| [engines.tsv](engines.tsv) | Sources the builds compile, the engines' and OpenVMM's: repository, release tag, commit, the source archive's URL, SHA-256 and size, and the license |
| [models.tsv](models.tsv) | Model files: the URL at a pinned revision, SHA-256, git blob SHA-1 for small files, size, license and the engine that loads it |
| [ipfs.tsv](ipfs.tsv) | Model files pinned on 6529's IPFS origin: each file's CID, SHA-256 and size, and the directory CID of each model whose files are all pinned |
| [binaries.tsv](binaries.tsv) | Release archives of Kubo, for IPFS, gVisor's runsc and Firecracker, for VMs and hosting, and NVIDIA's CUDA libraries for the CUDA package, used as their projects build them. Also the two archives OpenVMM's build reads: its vendored crates and protoc |
| [test-inputs.tsv](test-inputs.tsv) | Files a test downloads, which no build or package uses: two Apache-2.0 SDXL LoRAs for the LoRA test on AWS, by URL at a pinned revision, SHA-256, size and license, as models.tsv lists model files |
| [vllm.tsv](vllm.tsv) | The wheels of vLLM 0.34.0 for CPython 3.12 on Linux, x86_64 and aarch64: each one's project, version, processor, URL, SHA-256, size and license, and a note for the content check |
| [mlx.tsv](mlx.tsv) | The 39 wheels of MLX 0.32.5 and mlx-lm 0.32.2's dependencies for CPython 3.12 on macOS 14 or later with Apple silicon, 84.6 MB: each one's project, version, URL, SHA-256, size and license |
| [guest.tsv](guest.tsv) | The Linux guest's inputs: the Linux source, Firecracker's guest kernel configs and the Debian snapshot's signed release files. Also what is built from them, the archives 6529 publishes, and their IPFS folder |
| [registry/](registry/) | The interim model registry built from ipfs.tsv: `meta/` holds a metadata file per registry entry, `manifests/` and `index.json` what the build makes from them, and `left-out.tsv` the models kept out, with the reason |

Each row of binaries.tsv gives the release's URL, a mirror where there
is one (Kubo's GitHub release), the archive's SHA-256 and size, the
SHA-512 the project publishes, the program inside the archive, and the
license. Firecracker publishes a
SHA-256 only, so its row has no SHA-512. A row named for the program
alone is for Linux on x86_64. `kubo-aarch64` and `gvisor-aarch64` are the
same releases for Linux on 64-bit ARM, such as AWS Graviton, and
bootstrap.sh takes the row named for the machine's architecture.
`kubo-darwin-arm64` is Kubo's release for macOS on Apple silicon, which
bootstrap-mac.sh installs, and `kubo-windows-amd64` its release for
Windows on x64. Firecracker is pinned for x86_64 only.
`python-darwin-arm64` is python-build-standalone's CPython 3.12 for
macOS on Apple silicon, the Python of the Mac app's MLX engine. Its
project publishes a SHA-256 alone, in the release's `SHA256SUMS`, so
its row has no SHA-512. The project builds it without GDBM, which is
under the GPL, and with libedit in place of GNU readline.

OpenVMM, the virtual machine monitor for sessions on Windows, is built
from source on Windows: the `openvmm` row of engines.tsv. The crates
come from `openvmm-vendor`, the archive OpenVMM's release publishes
beside the source, so the build runs offline. `protoc-win64` is the protobuf
compiler that build runs, release 27.1, the one OpenVMM's own build
tools name. Only the program built from them is shipped; neither archive
is.

[deploy/release/build.sh](../deploy/release/build.sh) puts the Kubo of
each system into its release package. The Linux CUDA package also
carries two of NVIDIA's redistributable archives:
`cuda-cudart-linux-x86_64`, the CUDA 12.9 runtime, and
`cuda-cublas-linux-x86_64`, cuBLAS. Their SHA-256 and size come from
NVIDIA's `redistrib_12.9.1.json`, which lists every archive of that CUDA
release; NVIDIA publishes no SHA-512. Their license is NVIDIA's CUDA
Toolkit end user license agreement, which lets an application carry
these libraries, and each package carries the archive's `LICENSE`. The
cuBLAS row has a twelfth field, a marker that tells the content check
its version, four numbers with dots between them, is not an IP address.

vllm.tsv lists 199 wheels for each processor, 4.2 GB to download for
x86_64 and 4.3 GB for aarch64. No package of 6529 AI holds any of them.
The Linux CUDA packages carry the table and
[vllm-install.sh](../deploy/release/linux/vllm-install.sh), which the
person runs as root to make vLLM's Python environment in
`/opt/6529-ai/vllm`. It installs its processor's rows with pip, each by
its URL and with `--require-hashes`, so pip fetches those files alone and
keeps none whose SHA-256 differs. Most are under the MIT, Apache-2.0 or
BSD licenses. 23 are NVIDIA's CUDA 13 libraries and CUTLASS's Python
packages, under NVIDIA's own licenses. `pycountry` is under the
LGPL-2.1. Seven name no license in their metadata: `cuda-toolkit`,
`instanttensor`, `oss-harmony`, `quack-kernels`, `tiktoken`,
`tokenspeed-mla` and `torchcodec`. No wheel is under the GPL.
[scripts/pin_vllm.py](../scripts/pin_vllm.py) writes the table for a
vLLM release: it runs pip's resolver for each processor on Linux and
reads only the packages' metadata.

Each row of guest.tsv gives a name, the release, the URL, the SHA-256 and
size, the license, the status and the IPFS CID. [deploy/guest/build.sh](../deploy/guest/build.sh)
downloads each input and stops unless both match. The rows whose names
hold `arm64` are the aarch64 build's, for a Mac's sessions; the others are
x86_64's, for Windows and Firecracker. A Debian snapshot is
pinned by its signed release file, `InRelease`, which holds the hash of
every package list, and each list the hash of every package; apt checks
them as it installs. The `built` rows hold the SHA-256 of what the
script made from these inputs, and the script says whether a build
matches them. The image holds `ai6529-init` from this repository, so any
change to `crates/ai-guest` or `crates/ai-host`, a comment included,
changes the image's hash, and so does a new workspace version in
`Cargo.toml`. Its row is then recorded again from a build of the new
source.

The last four rows are what 6529 publishes, and the service builds them
in: it accepts only the guest they name.

| Row | Pins |
| --- | --- |
| `6529-ai-guest-x86_64.tar.zst`, `6529-ai-guest-arm64.tar.zst` | Each archive build.sh makes: its SHA-256, size and CID. The service fetches it by that CID and keeps it only when the SHA-256 and size match |
| `guest-source` | The CID and size of `source/`, what [deploy/guest/source.sh](../deploy/guest/source.sh) gathers: the kernel's and each Debian package's source, the configs, the build scripts and the license texts |
| `guest-folder` | The CID and size of the folder that holds both archives, `source/`, `LICENSES.txt`, `README.txt` and `SHA256SUMS`, which the page links to |

Each CID is made as the model files' CIDs are, below: CIDv1, raw leaves,
SHA-256 and 1 MiB chunks. Kubo 0.43.1 made these with `ipfs add -r
--only-hash` from source.sh's folder. `deploy/guest/publish.sh` adds the
folder to 6529's IPFS origin and pins it only when the origin's Kubo
makes the same CIDs. A new guest gets new rows, and the old folder stays
pinned for the releases that name it.

## Rules

- A source is pinned by its commit. The tag is for people. The
  archive's own header must name the pinned commit, and its SHA-256 must
  match the row. That SHA-256 comes from the first download, so it proves
  only that later downloads are the same bytes. GitHub makes each archive
  when asked, and has changed the bytes of archives for the same commit
  before. A later download with the right commit in its header that still
  shows `MISMATCH` is that case. Unpack it into a new, empty folder
  outside the cache, run nothing from it, and compare its files with the
  commit. If they match, clear the row's `archive_sha256` and run the
  check with `--record`, which never overwrites a hash already in a row.
- A model file is pinned by hashes that Hugging Face publishes: the
  SHA-256 of each large file, and the git blob SHA-1 of each small one.
  The URL names one revision of one repository. Any other mirror is fine
  when the hash matches.
- Nothing runs from inside the cache.
  [deploy/aws/bootstrap.sh](../deploy/aws/bootstrap.sh) builds each
  engine from its pinned source, unpacked into a folder of its own
  outside the cache.
- MLX comes as wheels. engines.tsv pins the sources of MLX and mlx-lm,
  and the tags there decide the versions. mlx-lm is copied from its
  source archive. MLX's own wheels, `mlx` and `mlx-metal`, and mlx-lm's
  other dependencies are in mlx.tsv, each wheel by its URL, SHA-256,
  size and license, from `scripts/pin_mlx.py`. Its Python is
  binaries.tsv's `python-darwin-arm64`, whose SHA-256 matched the
  `SHA256SUMS` of its release.
- IPFS CIDs are in `ipfs.tsv`. Each file was streamed from its pinned URL
  into 6529's IPFS origin and pinned only when its SHA-256 and size
  matched (`deploy/ipfs/pin-from-urls.sh`). Anyone can reproduce the CIDs
  with any Kubo and these settings: CIDv1, raw leaves, SHA-256, fixed
  1 MiB chunks, and a balanced DAG with Kubo's default of 174 links a
  node. That is `cidProfile` 2 in the specification's section 3.2. Its
  profile 1, `unixfs-v1-2025`, uses 1,024 links a node and needs Kubo
  0.38 or later, which the origin's Kubo predates. On AWS, Kubo 0.43.1
  gave `Qwen3-4B-Q4_K_M.gguf` the CID listed here with
  `ipfs add --cid-version 1 --raw-leaves --chunker size-1048576 --max-file-links 174`.
  Directory CIDs are the same directories in CIDv1 form.
- The service's own Kubo takes profile 1 for what it adds through the
  IPFS offer, such as a checkpoint, so such a file gets a different CID
  from the one profile 2 gives it. A registry file the service fetched
  is added with the profile the index's `cidProfile` names, 2 for every
  entry in [registry/](registry/), so its Kubo holds it under the CID in
  ipfs.tsv.
- ipfs.tsv has a row for every file the pin runs recorded as pinned,
  for every file the conversion job below made, and for the two files of
  DeepSeek V4.1 Flash's engram table below. A model gets its
  `(directory)` row only once all its files are pinned. The registry
  lists only such models, except those `registry/left-out.tsv` names.
  The folder CID is the one the pin run recorded when it ended, or, for
  a model whose run was still going, the folder's CID on the origin on
  14 November 2026. The origin pins that folder's own block, and each of
  its files under its own CID. Three models come from gated Hugging Face
  repositories, which refused their weights with HTTP 401: their rows
  are the model cards and licenses that came anyway, and they have no
  `(directory)` row.
- A conversion job on the origin,
  [deploy/ipfs/convert/](../deploy/ipfs/convert/), made 60 files from
  the safetensors files of 26 models: GGUF files with llama.cpp b12110,
  and for the two Whisper models whisper.cpp files. It added each to the
  node with the settings above and copied it into the model's folder as
  `gguf__<name>`, which gave those folders new CIDs. ipfs.tsv lists the
  converted files, and those folders' `(directory)` rows have the CIDs
  with them.
- DeepSeek V4.1 Flash's eighth shard has a second form, made on the
  origin. unsloth's own eighth shard of `UD-Q4_K_XL` holds one tensor,
  the engram table `per_layer_token_embd.weight`, in ggml type 43. Its
  fork of llama.cpp stores that type in 33 bytes for each 32 values, and
  llama.cpp b12110 in 1 byte a value. unsloth publishes the same table
  in Q6_K at the same revision, as
  `engram/DeepSeek-V4.1-Flash-1017-engram-Q6_K.gguf_file`, a GGUF of its
  own with `split.no` 0 and `split.count` 1.
  [deploy/ipfs/convert/pin-set-split.sh](../deploy/ipfs/convert/pin-set-split.sh)
  streamed that file from its URL through `set-split.py`, which wrote 7
  and 9 over those two u16 values in place and copied every other byte.
  It added the copy and the unchanged file to the origin's Kubo, pinned,
  with nothing written to disk, and kept both only after the file's size
  and SHA-256 matched Hugging Face's. The folder
  `deepseek-v4.1-flash-q6k-engram` holds the copy as
  `DeepSeek-V4.1-Flash-1017-UD-Q4_K_XL-00008-of-00009.gguf` and the other
  eight shards of `deepseek-v4.1-flash` under their own CIDs.
  `deepseek-v4.1-flash-engram-input` holds the unchanged file. The two
  files differ only in their first 1 MiB block, so the origin stores the
  rest once.
- Each SHA-256 in ipfs.tsv is the one Hugging Face publishes for the
  file, or for a file of at most 1 MiB the one its raw-block CID holds.
  For 89 larger files that Hugging Face publishes only a git blob SHA-1
  for, the SHA-256 was computed from the origin's copy with `ipfs cat`,
  once its size and git blob SHA-1 matched the pin list. A converted
  file's SHA-256 is the one the conversion job computed from its output
  before it added the file. DeepSeek's patched eighth shard has the one
  `set-split.py` computed from the bytes it sent into Kubo.
- A program in binaries.tsv is pinned by its release archive. A row's
  `status` is `checked` when the archive's hash matched the one its
  project publishes: the SHA-512, or the SHA-256 for Firecracker and
  NVIDIA, and for `openvmm-vendor` the SHA-256 GitHub lists for that
  release's file. protobuf's 27.1 release lists no hash, so
  `protoc-win64` is `recorded`: its SHA-256 comes from the first
  download, and proves only that later downloads are the same bytes. The SHA-256 and size come from that same file.
  deploy/aws/bootstrap.sh, bootstrap-mac.sh and deploy/release/build.sh
  check both before they unpack anything. The mirror serves the same
  release, and either URL is fine when the hash matches.

## The registry

`6529-ai-cli registry build` joins ipfs.tsv with the metadata files under
`registry/meta/`, one per registry entry, and writes a manifest per entry
and the index, in canonical JSON. Each metadata file gives what ipfs.tsv
lacks. It names the model as its publisher does, and says what it reads
and makes, its format, and its license with the license's conditions,
their limits, territories and the name to show. It names the Hugging
Face repository and revision its files came from, and each file's role,
for the manifest and for the engine. The build prints the CID of each
manifest and of the index:

```bash
cargo run -p ai-cli -- registry build --tsv pins/ipfs.tsv --meta pins/registry/meta --out pins/registry
```

A metadata file takes its files from the ipfs.tsv model of its own name,
or from the one its `folder` names. A folder that holds a model in two
quantizations, or in GGUF beside safetensors, makes one entry for each,
named after the folder with the quantization or `safetensors` added,
such as `gemma-4-31b-heretic-q4_k_m` and `gemma-4-31b-heretic-q8_0`.
Each entry lists its own weights and the files they share, such as the
license. The build fails when a file of such a folder is in no entry.

A file from another repository than the model's `[source]` names its own
with `source_repo` and `source_revision`. A file from no repository at a
revision, such as the Apache-2.0 text from apache.org that the pin lists
added to models whose repositories lack it, has `no_source`, and its
manifest entry has no `source`. Its role is one of the specification's,
or `extra` for a file of none of them, such as a signature or a logo.

The rest of each metadata file comes from the model's repository, its
license text, its `config.json` or its GGUF header. `architecture` is
the GGUF header's `general.architecture`. What a llama.cpp model with a
projector reads comes from the projector's header, which says whether it
encodes images, audio or both. `requires_model_code` is set where the
config names the publisher's own code (`auto_map`), where the model has
no config or one with no `model_type`, and for GR00T, which needs
NVIDIA's Isaac GR00T code. Nobody checked whether transformers knows
every other `model_type`, such as VibeVoice's. The metadata leaves out
what none of these sources say, such as parameter counts and context
lengths, and `timesfm-2.5-200m`'s inputs and outputs, a time series
that none of the specification's names fit.

An entry of files the conversion job made has `[conversion]`: the tool,
its commit, the command, and the SHA-256 of each input, which its
manifest gives as `conversion`. The build fails when an input is the
SHA-256 of no file in ipfs.tsv, so each input is a file the origin pins.
The converted files have `no_source`. `deepseek-v4.1-flash-q6k-engram`
has `[conversion]` for its eighth shard, the one file of it with
`no_source`. It names `set-split.py` at the commit that added it, and
its input is the engram file in `deepseek-v4.1-flash-engram-input`.
The inputs of the other converted entries are beside them. Each of the 26
converted folders makes one entry for each converted quantization, such
as `whisper-tiny-f16` or `t5-small-q8_0`, and its safetensors entry is
named `<folder>-safetensors`. `acestep-v1.5` holds two converted parts,
whose entries add `lm-1.7b` and `qwen3-embedding-0.6b` to the folder's
name.

18 models in the registry, in 35 entries, had their refusals removed by
whoever published them. A comment in each one's metadata file says so
and names the model it was made from. Most names say so too, as
`abliterated`, `Uncensored` or `heretic`, but those of
`cyber-tiel-coder-35b-a3b`, `glm-5.3-cybersecurity`,
`glm-5.3-flash-cybersecurity` and `qwen3.8-flash-next-cybersecurity-nvfp4`
don't. The manifest format has no field for it.

Each GGUF file an entry lists has passed `6529-ai-cli gguf check`, the
layout check the service runs before it starts llama.cpp. The build
reads no weights, so the check ran by hand on 15 November 2026, on each
file's header, fetched from the origin's gateway with a range request,
and the file's size from ipfs.tsv:

```bash
cargo run -p ai-cli -- gguf check HEADER --size BYTES
```

It ran on the 362 GGUF files of the folders with a `(directory)` row,
and one failed. The eighth shard of DeepSeek V4.1 Flash's `UD-Q4_K_XL`
ends with a tensor of ggml type 43, and 6,144,182,800 bytes follow it
past the size llama.cpp b12110 gives that type. `left-out.tsv` keeps
`deepseek-v4.1-flash` out of the index with the check's message. Its
rows stay in ipfs.tsv.

On 16 November 2026 the check ran the same way on the nine shards of
`deepseek-v4.1-flash-q6k-engram`, each header fetched by its CID through
the origin's HTTPS gateway, and all nine passed. The eighth is GGUF
version 3, with one tensor of type 14, Q6_K, that fills its
161,284,798,692 bytes, and says it is shard 8 of 9. `left-out.tsv` also
names `deepseek-v4.1-flash-engram-input`, the engram file it was made
from, which is no model on its own.

A unit test fails when `registry/` differs from what the build makes,
and when a model with a `(directory)` row in ipfs.tsv has neither a
metadata file nor a row in `left-out.tsv`. Each manifest and the index is
one raw IPFS block, so adding the file to any IPFS node with CIDv1 and
raw leaves gives the CID the build printed. 6529's IPFS origin holds the
index and every manifest, each pinned, and a copy of them in its files
under `/6529-ai/registry/`. That index's CID is
`bafkreihfslqulryjjhbk6krjfmfglsumssnyao3gw6bz5n6m6pkdpfumwy`. When Kubo
added them there, each got the CID the build printed. The origin's
gateway on loopback served the index back with the same SHA-256, and its
HTTPS gateway served the index and all 297 manifests with the same
bytes. The index before it, which lacked
`deepseek-v4.1-flash-q6k-engram`, stays pinned there too.

A newer index, `bafkreig2yufqgy3wepjto76f4ayoicncma5suncuen55fsezrc6ejkkohi`,
followed on 29 November. In it two entries run on vLLM:
`foundation-sec-8b-reasoning-safetensors` and
`qwen3.8-27b-uncensored-cyber-safetensors`. In the origin's index above
they run on PyTorch, which the service doesn't run. Only their manifests
and the index changed. Before the origin held them, the test instances
of the two `registry-vllm-*.toml` configs read them from a stand-in
gateway that served this folder. The models' files came from Hugging
Face at the manifests' revisions, each kept only when its SHA-256
matched. Since 30 November the origin has held that index and both manifests,
pinned.

`registry/` now holds
`bafkreid73rkfjtrh7bwhxhc6zg4ls3gvglqkjqexvgm2clv4r4kkh6r6wa`, which the
configs under [deploy/aws/](../deploy/aws/) name. It differs from the
index before it only in the plain words of conditions bit 0, in the 269
manifests that use them: every copy carries the license and the model's
notices. On 11 December 2026 Kubo on the origin added the index and
those manifests, each pinned under the CID the build printed, and its
gateway on loopback served the index back with the same SHA-256.

## The cache

Each model and each engine has its own folder in the cache, made new when
it is first downloaded:

| Kind | Path |
| --- | --- |
| Model file | `CACHE_DIR/<model>/<file>`, with `<model>` and `<file>` from models.tsv |
| Engine source | `CACHE_DIR/<name>/<name>-<commit>.tar.gz`, with `<name>` and `<commit>` from engines.tsv |

## The status column

| Status | Meaning |
| --- | --- |
| `approved` | 6529 approved the download. The file is not in the cache yet, or it was and differed |
| `recorded` | The row took its SHA-256 from the downloaded file. For a small model file, its git blob SHA-1 matched first. For an engine archive, its header named the pinned commit |
| `checked` | The file matched hashes that were already in the row, at least one of them published by Hugging Face, or for the Linux source by kernel.org |
| `built` | In guest.tsv only: a file deploy/guest/build.sh makes from the other rows |

## Checking the cache

The check reads engines.tsv and models.tsv. bootstrap.sh checks the
archives in binaries.tsv when it installs them, and no script checks
ipfs.tsv.

```bash
python -I scripts/check_pins.py CACHE_DIR
```

It prints one line per file:

| Line | Meaning |
| --- | --- |
| `ok` | The file matches its row |
| `missing` | The file is not in the cache |
| `MISMATCH` | The size, a hash or the archive's commit differs. Both values are printed |
| `unpinned` | An engine archive whose row has no SHA-256 yet |
| `recorded` | With `--record` only: the row now holds the file's SHA-256 |

`--record` writes the SHA-256 of new files and each row's status back to
the tables. Without it, the script changes nothing.

It exits 0 when every file passes, 1 when a file is missing, unpinned or
differs, and 2 for a usage error or a malformed table.
