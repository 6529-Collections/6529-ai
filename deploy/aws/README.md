# The demo on AWS

One AWS instance runs 6529-ai, which starts the engines and puts one
OpenAI-compatible API and the chat page on the instance's loopback
address, port 8000. You reach it through AWS Systems Manager (SSM), which
needs no inbound port and no SSH key. Any AWS identity with the right to
start an SSM session on the instance gets a shell on it, and SSM's
default user can use sudo.

Every config here turns the 6529 AI network on, so several instances,
GPU, CPU and Mac, serve each other's requests. "A network of instances"
below sets one up. "The network run" has the results of seven instances
in two regions on 14 November 2026.

[cpu-test.toml](cpu-test.toml), [firecracker-test.toml](firecracker-test.toml),
[h100x8-test.toml](h100x8-test.toml) and
[registry-deepseek-h100x8.toml](registry-deepseek-h100x8.toml) have run
on AWS on their own, and their smoke tests passed. The other four
`registry-*.toml` configs,
firecracker-test.toml and `mac-test.toml` ran in the network run. [6529-ai.toml](6529-ai.toml),
[a100-test.toml](a100-test.toml) and [h100-test.toml](h100-test.toml)
haven't run.

On 13 November 2026, h100x8-test.toml ran on a p5.48xlarge, 8 H100 GPUs
of 80 GB:

- Qwen3.8 27B answered at 64 tokens a second, and described an image
  correctly.
- Qwen3 Coder Next wrote code at 38 tokens a second.
- Z-Image Turbo made a 1024 by 1024 image in 7 seconds.
- Whisper transcribed 11 seconds of speech in 0.6 seconds.
- DeepSeek V4.1 Flash downloaded its 501 GB in about 14 minutes and
  loaded, but answered with nonsense. Its eighth shard stores the engram
  table in a format that mainline llama.cpp reads wrong, and the service
  now refuses that shard. "DeepSeek V4.1 Flash from the registry" below
  has the run with a shard llama.cpp reads.

## The GPU demo

[6529-ai.toml](6529-ai.toml), the config launch.sh uses unless `CONFIG`
names another, lays out these models on an 8-GPU H200 instance
(p5en.48xlarge, 141 GB per GPU). It hasn't run.

| Model, as the API names it | Engine | Size | GPUs |
| --- | --- | --- | --- |
| `deepseek-v4.1-flash` | llama.cpp | 501 GB, 4-bit | 0 to 4 |
| `mimo-v2.6-flash` | llama.cpp | 167 GB, MXFP4 | 5 and 6 |
| `qwen3.8-27b`, with vision | llama.cpp | 30 GB, 8-bit | 7 |
| `qwen3-coder-next` | llama.cpp | 48 GB, 4-bit | 7 |
| `z-image-turbo` | stable-diffusion.cpp | 21 GB | 7 |
| `whisper-large-v3-turbo` | whisper.cpp | 0.6 GB | 7 |

[demo-catalog.toml](demo-catalog.toml) pins the files. Every model is MIT
or Apache-2.0. [demo-models.tsv](demo-models.tsv) pins each file by
revision and SHA-256, and a unit test checks that it matches the catalog.
[docs/models.md](../../docs/models.md) lists the models of every config
here. The engines build from the commits in
[pins/engines.tsv](../../pins/engines.tsv).

The models download while the engines and 6529-ai build. 6529-ai starts
once the first 267 GB is in and serves those models. It fetches
DeepSeek's 501 GB itself and serves it when it lands. The log is
`/var/log/6529-ai-bootstrap.log` on the instance.

## Files

| File | Runs on | Does |
| --- | --- | --- |
| [launch.sh](launch.sh) | Your computer, with the AWS CLI | Uploads the committed source to the S3 bucket you name, makes a VPC, a security group with no inbound rules, one for the 6529 AI network's port and Kubo's, and an instance role for SSM, then starts the instance |
| [bootstrap.sh](bootstrap.sh) | The instance, at first boot | Stripes the local NVMe drives, builds the engines and 6529-ai from source, installs the pinned programs the offers need, fetches and checks the models, and runs 6529-ai as a systemd service |
| [bootstrap-mac.sh](bootstrap-mac.sh) | An EC2 Mac, at first boot | Builds the engines with Metal and 6529-ai from source, and runs 6529-ai as a launchd daemon |
| [run-config.py](run-config.py) | The instance | Writes the config the service runs: the committed one with the launch's peers, addresses and registry |
| [smoke-test.sh](smoke-test.sh) | The instance | Sends real requests through the API, checks each offer the config turns on, and sends a request on each route to models other instances serve |
| [bench.sh](bench.sh) | A fresh Ubuntu machine, as root | Installs a published release from 6529.io once the release list's signature and the package's SHA-256 check out, turns on the sandbox helper and the VM offer, and runs the benchmark of [docs/benchmarks.md](../../docs/benchmarks.md) |
| [gpu-test.sh](gpu-test.sh) | An instance with an NVIDIA GPU, as root | Runs a 6529-ai of its own with GPU grants on, and tests sessions with and without a GPU through the API, with and without the sandbox helper |
| [gpuleak.cu](gpuleak.cu) | The same instance, built with `nvcc` | Fills GPU memory with one byte value, or reads back what a new allocation holds, for gpu-test.sh's memory check |
| [channels-rehearsal.sh](channels-rehearsal.sh) | Two fresh Ubuntu machines, as root | Runs one side of a paid exchange on the 6529 chain's channels, the provider or the buyer, from a throwaway wallet |
| [sleep-test.sh](sleep-test.sh) | A bare-metal instance, as root | Runs a 6529-ai of its own with Firecracker sessions, puts them to sleep and wakes them through the API, across a restart of the service and, with `HELPER=1`, of the sandbox helper |
| [mac-test.toml](mac-test.toml) | | A small chat model from the registry on an EC2 Mac, with Metal |
| [registry-cpu.toml](registry-cpu.toml) | | All five offers on an instance with no GPU, x86_64 or Graviton, with the registry models `REGISTRY_SERVE` names |
| [registry-h100x8.toml](registry-h100x8.toml) | | GLM-5.3 Flash from the registry on 8 H100 GPUs, and IPFS, which passes its files on |
| [registry-deepseek-h100x8.toml](registry-deepseek-h100x8.toml) | | DeepSeek V4.1 Flash from the registry on 8 H100 GPUs, its files from the gateway alone |
| [registry-a100x8.toml](registry-a100x8.toml) | | gpt-oss-120b from the registry on 8 A100 GPUs, and IPFS, which passes its files on |
| [registry-one-gpu.toml](registry-one-gpu.toml) | | Qwen3-VL 8B, Z-Image Turbo and Whisper from the registry on one GPU of 48 GB or more, and IPFS, which passes their files on |
| [registry-vllm-one-gpu.toml](registry-vllm-one-gpu.toml) | | Foundation-Sec-8B-Reasoning from the registry through vLLM on one GPU of 48 GB, with vLLM installed from pins/vllm.tsv |
| [registry-vllm-4gpu.toml](registry-vllm-4gpu.toml) | | Qwen3.8-27B-Uncensored-Cyber from the registry through vLLM over 4 GPUs of 24 GB or more, with tool calls and images |
| [vllm-test.sh](vllm-test.sh) | The instance | Serves each model it is given alone, runs smoke-test.sh, checks a vLLM engine's key on its own port, and runs bench-chat.py |
| [bench-chat.py](bench-chat.py) | The instance | Measures one chat model through the API: time to first token and tokens a second at 1, 8 and 32 streaming requests at once |
| [registry-standin.py](registry-standin.py) | The instance | A gateway on loopback for the index and manifests of pins/registry/ before 6529's IPFS origin holds them |
| [6529-ai.toml](6529-ai.toml) | | The GPU demo's config, for 8 H200 GPUs |
| [demo-catalog.toml](demo-catalog.toml), [demo-models.tsv](demo-models.tsv) | | The demo's models, pinned |
| [cpu-test.toml](cpu-test.toml), [cpu-catalog.toml](cpu-catalog.toml) | | A test on an instance with no GPU: small models, and the other four offers too |
| [firecracker-test.toml](firecracker-test.toml) | | A test on a bare-metal instance: VM and hosting sessions in Firecracker microVMs, one small model from the registry, IPFS and internet access, all offered on the network |
| [a100-test.toml](a100-test.toml) | | The demo's models but DeepSeek, on 8 A100 GPUs of 40 GB |
| [h100-test.toml](h100-test.toml) | | Qwen3.8 27B, Qwen3 Coder Next, Z-Image Turbo and Whisper on one H100 of 80 GB |
| [h100x8-test.toml](h100x8-test.toml) | | DeepSeek on seven H100s of 80 GB, and the same four smaller models on the eighth. MiMo stays out |

launch.sh packs `HEAD` with `git archive`, so uncommitted changes don't
reach the instance. The instance fetches the source through a link that
expires in 12 hours. The instance requires IMDSv2 tokens for its metadata
service. A Linux instance shuts itself down, and so terminates,
`MAX_MINUTES` after it boots: 24 hours unless you set it when you launch.
An EC2 Mac stops at that time instead ("An EC2 Mac" below).

## Launch

You need the AWS CLI, signed in to an AWS account, and an S3 bucket in
that account for the source. These commands are for a Linux, macOS or
Git Bash shell:

```bash
AWS_PROFILE=PROFILE BUCKET=name deploy/aws/launch.sh
AWS_PROFILE=PROFILE BUCKET=name MARKET=spot MAX_MINUTES=120 deploy/aws/launch.sh
```

The first starts the H200 demo on demand. The second asks for a spot
instance that terminates after two hours. `TYPE` sets the instance type,
`CONFIG` the config, and `GPU=none` builds without CUDA on the plain
Ubuntu image, arm64 for a Graviton type such as c8g.4xlarge. `ROOT_GB`
sets the root volume's size, 300 GB unless set, and `AZ` the zone. The
region comes from `AWS_REGION`, or from the profile. launch.sh prints
the instance's ID.

## The CPU test and the other offers

```bash
GPU=none TYPE=INSTANCE_TYPE CONFIG=deploy/aws/cpu-test.toml BUCKET=name deploy/aws/launch.sh
```

With a CPU instance type in `TYPE`, this runs small models without a GPU
and turns on the four offers beside inference: IPFS, VMs and hosting in
gVisor, and internet access. Its models are a chat model, an image model,
Whisper, and `qwen3-4b-embeddings`: the chat model's file served for
`/v1/embeddings` with mean pooling, so the network has an embeddings
route to test. bootstrap.sh then also installs the Kubo and
gVisor releases pinned in [pins/binaries.tsv](../../pins/binaries.tsv),
checked by SHA-256, and the host tools sessions need (iproute2, nftables,
e2fsprogs). It also makes a busybox image for the smoke test. It fetches
Kubo from its GitHub release first, and from dist.ipfs.tech only when
that fails: on 14 November 2026 dist.ipfs.tech timed out from AWS, about
2 minutes before the GitHub release was tried.

[registry-cpu.toml](registry-cpu.toml) turns on the same offers, with
the registry models `REGISTRY_SERVE` names in place of a catalog's, and
offers all five on the network. On a Graviton type bootstrap.sh installs
the `kubo-aarch64` and `gvisor-aarch64` releases:

```bash
GPU=none TYPE=c8g.4xlarge CONFIG=deploy/aws/registry-cpu.toml REGISTRY_SERVE="qwen3-4b-gguf qwen3-embedding-0.6b" \
  REGISTRY_GATEWAYS=URL BUCKET=name deploy/aws/launch.sh
```

Sessions need network namespaces, a firewall and loop mounts, so with the
VM or hosting offer on, the service runs as root. The engines and Kubo,
which the service starts, then run as root too. Kubo listens on port 4001
on every address. With `[network]` on, launch.sh lets port 4001 in from
`NETWORK_CIDR`, as it does the network's port 4529, so the other
instances' Kubo can fetch registry files from this one. No other
connection from outside the instance reaches Kubo.

## A network of instances

Every config here has `[network]` on with `offer = ["*"]`: each
instance offers every model it serves, and sends a request for a model
it doesn't serve to an instance that does. Each has `transport =
"direct"`, so it connects with no Tor. The service listens on TCP and UDP
port 4529. launch.sh adds a second security group,
`6529-ai-demo-network`, that lets that port in from `NETWORK_CIDR`:
space-separated IPv4 ranges, the VPC's own range, 10.80.0.0/16, unless
you set it. For a config with the IPFS offer on, the group also lets
Kubo's port in from the same ranges: 4001, or the config's
`swarm_port`.

These launch-time variables go to the instance. There
[run-config.py](run-config.py) writes all but `TEST_WALLET` into
`<config>.run.toml` beside the config, which the service runs. None of
them is committed. launch.sh, and run-config.py on the instance, refuse
a value of the wrong form.

| Variable | Becomes | Left out |
| --- | --- | --- |
| `PROVIDERS` | `[network] providers`: the providers to use, one entry for each contact multiaddr, `/p2p/<peer ID>` optional, space-separated | The instance uses no other provider, and waits for others to connect |
| `ANNOUNCE` | `[network] announce`: the addresses others reach it at | Its public and private IPv4, from EC2's metadata service, on TCP and QUIC |
| `NETWORK_NAME` | `[network] name` | `6529-ai-aws-test`, from the config |
| `REGISTRY_INDEX` | `[registry] index`, the index's CID | The config's index, or no registry when it has none |
| `REGISTRY_GATEWAYS`, `REGISTRY_PEERS` | `[registry] gateways` and `peers` | None |
| `REGISTRY_SERVE` | One `[[serve]]` entry for each registry model named | Only the config's `[[serve]]` entries |
| `TEST_WALLET` | `0` leaves the serving key unlinked | bootstrap.sh links the serving key to a test account |

For the registry of every model on 6529's IPFS origin, built from
[pins/registry/](../../pins/registry/), use this `REGISTRY_INDEX`:

```text
bafkreig2yufqgy3wepjto76f4ayoicncma5suncuen55fsezrc6ejkkohi
```

[docs/models.md](../../docs/models.md) says which of its 297 entries the
service can fetch and serve. `REGISTRY_SERVE` takes their names, such as
`qwen3-0.6b` or `gemma-4-31b-heretic-q4_k_m`. The `registry-*.toml`
configs, `mac-test.toml` and `firecracker-test.toml` name this index
already, and serve no catalog model. The origin holds the index before
it, `bafkreihfslqulryjjhbk6krjfmfglsumssnyao3gw6bz5n6m6pkdpfumwy`, in which
`foundation-sec-8b-reasoning-safetensors` and
`qwen3.8-27b-uncensored-cyber-safetensors` run on PyTorch, which the
service doesn't run. The origin holds neither this index nor those
entries' new manifests yet. Until it
does, list a stand-in gateway after the origin's, as the
`registry-vllm-*.toml` configs do ("vLLM", below), or launch with the
older `REGISTRY_INDEX`, which serves every other model the same.

`REGISTRY_GATEWAYS` is how the instance reaches the files: the HTTPS
gateway of 6529's IPFS origin, whose name stays out of this repository.
On 14 November 2026, while the origin was pinning models, it sent 1 to
2 MB/s on each range request to an instance in its region. In tests of
30 seconds, 8 requests at once got 9 MB/s, 32 got 53 MB/s, and 64 got
66 MB/s. On 16 November 2026, with no pin run on the origin, 64
requests at once got about 590 MB/s to a p5en.48xlarge in its region.
The four GPU registry configs set `download_connections = 64`.
`REGISTRY_PEERS` names the
origin's Kubo, which instances with the IPFS offer on dial. Their Kubo
connected to it, but no block came back: a 7 KB block the origin holds
got no answer in 90 seconds. Each such fetch tried Kubo for 30
seconds, then took the gateway.

An instance with the IPFS offer on passes what it fetched on to the next
one, so each doesn't go back to the origin. Once a model's files
come from the gateway, its Kubo adds each file whose CID matches the
manifest, and pins it within `storage_gb`. The filestore is on unless a
config sets `filestore = false`, and none here does, so each file goes
in by reference and stays on disk once. The instance's provider document
gives its Kubo's address. Before the next instance takes the gateway, its
Kubo dials the Kubo of every instance whose document names `ipfs`, and
fetches the files from whichever holds them. `registry-cpu.toml`,
`firecracker-test.toml` and the three GPU registry configs turn the IPFS
offer on and offer it on the network. `cpu-test.toml` and `mac-test.toml`
turn it on without offering it there. launch.sh opens Kubo's port for
each config with the IPFS offer and `[network]` on. The GPU configs' `storage_gb` is 40, 250 and 80 GB for
`registry-one-gpu.toml`, `registry-h100x8.toml` and
`registry-a100x8.toml`, whose models take 31.1, 182.0 and 63.4 GB. Each
limit leaves more than a tenth free, since Kubo's garbage collection
starts at 90% of it and a model fetched through Kubo is pinned only once
all its files are in. None of this has run on AWS yet.

The service's calls to Kubo's RPC API carry the secret it keeps in
`/opt/6529-ai/keys/kubo-api.secret`, and Kubo refuses any other call.
The smoke test reads the secret there. None of these configs sets
`territory`, so a registry model whose license excludes territories,
such as `hunyuanocr`, is pinned and offered with a warning in the log
and on the page. To have the service check it, add the countries the
instance runs in to the config, such as `territory = ["US"]`.

A provider serves only once an authorization lists its serving key. No
one signs at a wallet on a test machine, so bootstrap.sh makes a random
secret in `/opt/6529-ai/secrets/test-wallet.key`, readable by root only,
and runs `6529-ai-cli account link-test-wallet` with it once the
service is up. bootstrap.sh builds the CLI with its `test-wallet`
feature for that; release packages leave the command out. Each instance is then a test account of its own. Use
`TEST_WALLET=0` and the Keys screen to serve for your own account
instead.

1. Launch the first instance with no `PROVIDERS`, such as a CPU test:

   ```bash
   GPU=none TYPE=INSTANCE_TYPE CONFIG=deploy/aws/cpu-test.toml BUCKET=name deploy/aws/launch.sh
   ```

2. Once its bootstrap log says `6529-ai started`, print the entry other
   instances list it with, in a shell on it:

   ```bash
   sudo /opt/6529-ai/bin/6529-ai-cli --data /opt/6529-ai network
   ```

   Under `other computers use this one with this entry under [network]
   in their config:` it prints a `[[network.providers]]` table. Its
   `contact` holds up to 3 of the instance's addresses, such as
   `/ip4/<address>/tcp/4529`, and the line after it names the others.
   They are its public and private addresses, on TCP and on QUIC. Every config
   here sets `dial_private_addrs = true` in `[network]`, so instances give
   their Kubo the private addresses in each other's provider documents.
   Without it, Kubo gets only public ones. A listed provider is dialed
   at its contact either way.

3. Launch the others with one of those addresses in `PROVIDERS`: the
   private address for an instance in the same VPC, the public one for
   another region. An instance uses only the providers it lists, so name
   each earlier instance whose models it uses, space-separated. To serve
   one registry model on two of them, give both the same
   `REGISTRY_INDEX` and `REGISTRY_SERVE`:

   ```bash
   PROVIDERS=/ip4/ADDRESS/tcp/4529 TYPE=p5.4xlarge CONFIG=deploy/aws/h100-test.toml BUCKET=name deploy/aws/launch.sh
   ```

4. On each instance, once its models are ready, run the smoke test. Its
   network section waits up to `WAIT_NETWORK` minutes, 5 unless set, for
   models other instances serve, and sends each route to them:

   ```bash
   sudo WAIT_READY=60 WAIT_NETWORK=10 /opt/6529-ai-repo/deploy/aws/smoke-test.sh
   ```

Instances in another region are in another VPC: set `NETWORK_CIDR` to
the other instances' public addresses, as /32 ranges, when you launch
each one. An address known only after a launch goes into the other
region's `6529-ai-demo-network` group, for TCP and for UDP, and for port
4001 too where the IPFS offer is on:

```bash
aws ec2 authorize-security-group-ingress --region REGION --group-id GROUP_ID \
  --ip-permissions 'IpProtocol=tcp,FromPort=4529,ToPort=4529,IpRanges=[{CidrIp=ADDRESS/32}]'
```

`NETWORK_CIDR=0.0.0.0/0` lets the whole internet reach the port.
Requests are free, so then anyone who knows the network's name can use
the instance's models.

## The network run

On 14 November 2026 seven instances, six in one region and one in
another, joined one network of a throwaway name.
Each linked its serving key to a test account of its own. The first,
the c8i.4xlarge, had no `BOOTSTRAP`, the variable `PROVIDERS` took the
place of. The others named its private address, or its public one from
the other region, and learned of each other through the documents peers
passed on, which no build does now. Each fetched its
models by name from the registry, through the origin's gateway, and
checked each file against its manifest.

| Instance | Platform | Config | Registry models | Smoke test |
| --- | --- | --- | --- | --- |
| c8i.4xlarge | Intel Xeon, 16 vCPUs, no GPU | `registry-cpu.toml` | `qwen3-0.6b`, `nomic-embed-text-v1.5` | 34 passed |
| c8g.4xlarge | Graviton4, 16 vCPUs, arm64 | `registry-cpu.toml` | `qwen3-4b-gguf`, `qwen3-embedding-0.6b` | 29 passed |
| c7i.metal-24xl | Intel Xeon, 96 vCPUs, KVM | `firecracker-test.toml` | `qwen3-4b-gguf` | 28 passed |
| g6e.4xlarge | 1 L40S of 48 GB | `registry-one-gpu.toml` | `qwen3-vl-8b`, `z-image-turbo`, `whisper-large-v3-turbo` | 21 passed |
| p5.48xlarge | 8 H100 of 80 GB | `registry-h100x8.toml` | `glm-5.3-flash` | 21 passed |
| p4d.24xlarge, in the other region | 8 A100 of 40 GB | `registry-a100x8.toml` | `gpt-oss-120b` | 21 passed |
| mac2-m2.metal | Apple M2, Metal | `mac-test.toml` | `qwen3-4b-gguf` | 21 passed |

Each smoke test's last run passed every check. On the c8i, the GPU
instances and the Mac, the network section sent every route to models
only other instances served. That is chat, a stream, a completion, a
tool call and its result, embeddings, an image and speech to text. Each
reply came back with the provider's signed receipt. The metal and
Graviton instances ran the smoke test before the GPU instances served,
and before it had a completion check, so theirs covered chat, a stream,
a tool call and embeddings.

The c8g.4xlarge ran its IPFS pin and proof, and a gVisor session with
its checkpoint, suspend and resume, on arm64, from the `kubo-aarch64`
and `gvisor-aarch64` rows of [pins/binaries.tsv](../../pins/binaries.tsv).

The c7i.metal-24xl, the Firecracker test, booted its sessions in 0.37
seconds. It offers its sessions, pins and proxy on the network, and the
c8i.4xlarge used each over the network:

- A hosting session there, started over the network in 0.35 seconds,
  ran Python's web server in a Firecracker microVM. A port forward on the
  c8i's loopback answered each GET in 2 to 5 ms. A work session took a
  checkpoint to IPFS and stopped.
- A gVisor session on the c8i named the metal instance in
  `egress_provider`. checkip.amazonaws.com saw the metal instance's
  public address, and each instance kept 4 records of the session's
  requests.
- The metal instance added `Qwen3-4B-Q4_K_M.gguf` to its Kubo with CIDv1,
  raw leaves, 1 MiB chunks and 174 links a node, which gave the CID
  [pins/ipfs.tsv](../../pins/ipfs.tsv) lists, and pinned it. A proof of
  holding of 16 of its 2,397 blocks came back in 107 ms, `held`. A CID it
  doesn't pin got `failed`.

The c8i also issued proxy credentials with TLS recording and a
credential route to `https://httpbin.org` that puts a dummy secret in
`X-Api-Key`. curl, trusting only the issued authority, called the route
over HTTPS, and httpbin.org saw the secret in place of the value curl
sent. Each HTTPS request was recorded with `tls: recorded`, and each
call of the route with the secret's SHA-256. Without the authority, curl
refused the proxy's certificate. The secret was in `secrets/egress-routes.json`
and in 3 kept response bodies, since httpbin.org echoes the request and
`record_bodies` was on, and nowhere in the service's log.

Throughput, for 256 tokens at temperature 0 after a warm-up, measured
from the first token:

| Model | Provider | Requester | Tokens a second | First token |
| --- | --- | --- | --- | --- |
| `glm-5.3-flash` | p5.48xlarge | itself | 59.5 | 0.20 s |
| `glm-5.3-flash` | p5.48xlarge | c8i.4xlarge, same region | 60.2 | 0.25 s |
| `glm-5.3-flash` | p5.48xlarge | p4d.24xlarge, other region | 60.2 | 0.47 s |
| `gpt-oss-120b` | p4d.24xlarge | itself | 120.6 | 0.09 s |
| `gpt-oss-120b` | p4d.24xlarge | c8i.4xlarge, other region | 123.6 | 0.35 s |
| `qwen3-4b-gguf` | c7i.metal-24xl, CPU | itself | 56.2 | 0.04 s |
| `qwen3-4b-gguf` | c7i.metal-24xl, CPU | c8i.4xlarge | 56.4 | 0.07 s |

From the other region the first token came about 0.25 seconds later, and
the tokens a second stayed the same. In the smoke tests llama-server
reported 78 tokens a second for Qwen3-VL 8B on the L40S, and 33 for
Qwen3 4B on the M2. Through the network, Z-Image Turbo on the L40S made
a 1024 by 1024 image in 4 to 5 seconds, and GLM-5.3 Flash described a
512 by 512 one correctly. A 1024 by 1024 PNG in a chat request got HTTP
413: the network takes a request of at most 1 MiB of JSON.

To test failover, the c8i streamed a count from `qwen3-4b-gguf` with
`x6529.provider` naming the c8g.4xlarge, whose service was then killed
about 10 seconds in. The stream went on from the metal instance with a
chunk marked `continued: true`, after 1,035 characters, and finished the
count with no line missing or repeated.

The downloads, all from the origin's gateway:

| Model | Instance | Size | Time |
| --- | --- | --- | --- |
| `glm-5.3-flash` | p5.48xlarge | 182 GB | 45 minutes for its 181 GB shard in 64 requests at once, then 6 more for the shard's hash and its 0.7 GB projector in one stream |
| `gpt-oss-120b` | p4d.24xlarge, other region | 63 GB | 28 minutes, its hash included |
| `qwen3-embedding-0.6b` | c8g.4xlarge | 0.6 GB | 12.5 minutes in one stream |
| `whisper-large-v3-turbo` | c8g.4xlarge | 0.6 GB | 23 seconds in 8 requests |

The last row ran with the code as it is now: it fetches each registry
file of 64 MiB or more in `download_connections` range requests at
once. The rows above it ran when only files of 1 GiB or more were
split, as is still the case for a catalog's files.

Nobody opened the chat page in a browser in this run: an SSM port
forward from a Windows computer started its session but never opened
the local port. Every smoke test fetched the page from `/` on its
instance.

## The network set up from the page

On 5 December 2026 three instances in two regions ran the network. Every
setting went through the routes the page's Network section calls, with
a page session: a one-time link's token, then the session's CSRF token
and the page's Origin on each change. Two c7i.2xlarge instances,
one in each region, served `qwen3-4b` (Q4_K_M) with llama.cpp on the
CPU. A c7i.xlarge in the first region served nothing and used them. Each
config left `[network]` off and named the network; the page set the
transport to direct, chose to serve or to use, and added the providers
by their contact addresses. `6529-ai-cli account link-test-wallet`
linked each serving key to a test account of its own.

| What | Result |
| --- | --- |
| Round trips the page showed | 0 ms to the provider in the same zone, 55 ms to the other region's; the second provider reached the first at 59 ms |
| A chat to each provider | 12 tokens in 1.1 to 1.4 s, each with its provider's signed receipt |
| The first provider set to serve only accounts that prove themselves | It refused the requester's 3 requests, which the other provider served, and served the second provider, which proved its test account |
| The first provider offering no model, then every model | The requester's model list had one provider 16 s after the call, and two again 15 s after the next |
| Two such changes within a minute | The second reached the requester only after the provider signed again: a requester takes a provider's document at most once a minute |
| The other region's provider removed on the requester, then added | The removal's answer listed one provider; the addition's listed it as not reached, and it was reached within 8 s |
| A stream pinned to the first provider, whose service was killed with SIGKILL 9 s in | It went on from the other region's provider, marked `continued`, after 286 characters, and ended at 200 with that provider's receipt. The count went from 58 to 59 at the handover, with nothing missing or repeated there. Before it, the model itself had written 41 twice |

Chromium, through Playwright 1.49.1, opened the page on two of the
instances at 1440 by 900 and 390 by 844 pixels, light and dark. It
showed the Network section, the questions before adding and removing a
provider, the What it serves card, and Chat's model list with "qwen3-4b
(on another computer)" and the note under the message box. A builder in
the second region ran the workspace's checks on Linux, and each passed:
`cargo fmt`, clippy, `cargo test --workspace` and `cargo doc`.

Not covered: Tor between instances, a provider behind NAT at home, the
page on a Mac or Windows install, and the chain's provider records,
which no source reads yet.

## DeepSeek V4.1 Flash from the registry

[registry-deepseek-h100x8.toml](registry-deepseek-h100x8.toml) serves
the registry entry `deepseek-v4.1-flash-q6k-engram` on all eight GPUs:
unsloth's `UD-Q4_K_XL` shards of DeepSeek V4.1 Flash, with an eighth
shard that holds the engram table in Q6_K.
[pins/README.md](../../pins/README.md) says how that shard was made.
The IPFS offer is off, so the files come from `REGISTRY_GATEWAYS` alone.
With its context of 32,768 tokens it took 311 GB of GPU memory, so 8
GPUs of 80 GB fit it, such as p5.48xlarge's H100s. It hasn't run on
H100s. On 16 November 2026 the region had no p5.48xlarge
and no p4de.24xlarge, on demand or spot, and the test ran on a spot
p5en.48xlarge, 8 H200 GPUs of 141 GB:

```bash
TYPE=p5en.48xlarge MARKET=spot MAX_MINUTES=110 CONFIG=deploy/aws/registry-deepseek-h100x8.toml \
  REGISTRY_GATEWAYS=URL BUCKET=name deploy/aws/launch.sh
```

- The service started 9 minutes after boot. It read the index by its
  CID and fetched the entry's 459.2 GB through the origin's HTTPS
  gateway in 20 minutes, its SHA-256 checks included. Each file came in
  64 range requests at once, at about 590 MB/s. Each check took 38
  seconds for a 48 GB shard and 2 minutes for the 161 GB eighth.
- All nine shards passed the layout check, and llama-server was ready 61
  seconds after it started, with the chat template in the GGUF and no
  `args` from the manifest.
- The GPUs held 296,272 MiB in all, 30 to 44 GB on each. llama.cpp
  b12110 reads the engram table lazily from the file, so its 161 GB
  stays out of GPU memory. The machine used 35 GB of its 2 TB of RAM,
  apart from the page cache.
- Every answer was right, at temperature 0, through the service's
  `/v1/chat/completions`:

| Question | Mode | Reply | Tokens a second |
| --- | --- | --- | --- |
| What is 17 times 23? Answer with the number only. | chat | `391` | |
| What is the capital of Australia? Answer with one word. | chat | `Canberra` | |
| What is 2 to the power of 10? Answer with the number only. | chat | `1024` | |
| Translate 'good morning' into French. Answer with the translation only. | chat | `Bonjour` | |
| Write a Python function is_prime(n) that returns True when n is a prime number. Reply with the code only. | chat | A correct function, 103 tokens | 64.5 |
| Count from 1 to 60, the numbers separated by spaces, and nothing else. | chat | 1 to 60, 120 tokens | 64.6 |
| Write about 400 words on how a bicycle's gears work. | chat | 486 tokens | 64.6 |
| A train leaves at 14:35 and arrives at 17:10. How long is the trip? | thinking | `2 hours and 35 minutes`, 110 tokens with the reasoning | 64.8 |

"chat" sets `chat_template_kwargs` to `{"enable_thinking": false}`. The
template thinks first unless told not to, and the reasoning came back in
`reasoning_content`. A second turn, "What is my name?" after "My name is
Ada", got `Ada.` The smoke test passed its 10 checks, with
`WAIT_NETWORK=0` and no other instance on the network. The spot
instance ran 34 minutes, from launch to termination, at $41.72 an hour:
about $24.

## vLLM

The two `registry-vllm-*.toml` configs name `vllm` under `[engines]`, so
bootstrap.sh installs vLLM from [pins/vllm.tsv](../../pins/vllm.tsv) with
`deploy/release/linux/vllm-install.sh`, and starts
[registry-standin.py](registry-standin.py) on 127.0.0.1:47811 for the
registry's index and manifests, which 6529's origin doesn't hold yet. The
G-class spot quota of the test account is 0, so these ran on demand.

On 29 November 2026 `registry-vllm-one-gpu.toml` ran on a g6e.4xlarge,
one L40S of 46,068 MiB, with only the stand-in as gateway. The model's
files came from Hugging Face at the manifests' revisions, put in the
model's folder by a helper that isn't in this repository, and the
service hashed each one against its manifest:

```bash
TYPE=g6e.4xlarge CONFIG=deploy/aws/registry-vllm-one-gpu.toml \
  REGISTRY_GATEWAYS="http://127.0.0.1:47811" BUCKET=name deploy/aws/launch.sh
```

- vLLM installed in 2.5 minutes. The service started 23 minutes after
  boot. vLLM was ready 2 minutes 22 seconds later, at its first start.
  Restarted, it took under a minute, with its compiled graphs and
  FlashInfer's kernels in the model's working folder.
- [vllm-test.sh](vllm-test.sh) then served the model through llama.cpp,
  through vLLM, and through vLLM with `--quantization fp8`.
  smoke-test.sh passed through each engine: the chat page, HTTP 401
  without a key, a chat answer and code. Its one failure was in
  llama.cpp's turn: the network said this computer offered no model
  that was ready. It passed in both of vLLM's turns.
- On vLLM's own port, `/v1/models` without its key got HTTP 401, and
  `/metrics` and `/invocations` without it HTTP 200.
- Killed with SIGKILL, vLLM's first process left its engine process
  holding the GPU's 40,714 MiB; within 4 seconds the service had ended
  it, and it started vLLM again after its 1-second pause.
- With `--reasoning-parser deepseek_r1` the model's reasoning came back
  in `reasoning`, and its answer alone in `content`. vLLM 0.34 names
  the field `reasoning` in a reply and in each streamed `delta`, where
  llama.cpp names it `reasoning_content`; the chat page reads either.
- With the CUDA toolkit and ninja moved off the instance, vLLM logged
  that FlashInfer's kernels were off, started, and answered.
- A second run of `vllm-install.sh` kept the environment, and it added
  its line to a config under `[engines]`, added `[engines]` to one
  without it, and kept a `vllm` line already there.

[docs/models.md](../../docs/models.md) has the throughput against
llama.cpp. The instance ran 57 minutes at $3.00 an hour: about $2.90.

The same day `registry-vllm-4gpu.toml` ran on a g5.12xlarge, 4 A10G
GPUs of 23,028 MiB, in the same way. No zone of the region had a
g6e.12xlarge, and none had a p4d.24xlarge as spot.

```bash
TYPE=g5.12xlarge AZ=us-east-1a CONFIG=deploy/aws/registry-vllm-4gpu.toml \
  REGISTRY_GATEWAYS="http://127.0.0.1:47811" BUCKET=name deploy/aws/launch.sh
```

- The first start failed: the model's safetensors index names
  `model-mtp.safetensors`, which the folder of links left out. The
  service now links every file of the model's prefix. Rebuilt on the
  instance, it split the model over the four GPUs, 13.02 GiB of weights
  and 5.67 GiB of KV cache on each. vLLM was ready 4 minutes 42 seconds
  after it started, at its first start.
- Through the service's API it called `get_weather` with `{"city":
  "Oslo"}`, used the tool's answer in its reply, streamed the same call
  in 7 chunks, and named the colours of a red and blue image.
- vllm-test.sh served the model through llama.cpp, then through vLLM.
  smoke-test.sh passed 10 of 10 through each, and vLLM's port answered
  as on one GPU. [docs/models.md](../../docs/models.md) has the
  throughput. The instance ran 60 minutes at $5.67 an hour: about
  $5.60.

## An EC2 Mac

An EC2 Mac, such as mac-m4pro.metal with Apple silicon, runs on a
dedicated host. AWS bills the host for at least 24 hours from its
allocation, whether or not an instance runs on it. Allocate one in a zone
that offers the type, and keep its ID:

```bash
aws ec2 allocate-hosts --instance-type mac-m4pro.metal --availability-zone ZONE --quantity 1
```

Then launch on it. launch.sh takes AWS's macOS 15 image from SSM, or the
one `AMI_PARAM_MAC` names, runs [bootstrap-mac.sh](bootstrap-mac.sh), and
uses [mac-test.toml](mac-test.toml) unless `CONFIG` names another:

```bash
TYPE=mac-m4pro.metal HOST_ID=HOST_ID PROVIDERS=/ip4/ADDRESS/tcp/4529 REGISTRY_GATEWAYS=URL BUCKET=name deploy/aws/launch.sh
```

bootstrap-mac.sh grows the disk's APFS container to the whole volume,
installs CMake, Ninja, pkg-config, OpenSSL and ffmpeg with the image's
Homebrew, and builds llama.cpp, whisper.cpp and stable-diffusion.cpp
with Metal from the commits in [pins/engines.tsv](../../pins/engines.tsv).
It builds 6529-ai, and runs it as the launchd daemon `6529-ai`, as
`ec2-user`, with its log in `/opt/6529-ai/logs/6529-ai.log`. The service
fetches `qwen3-4b-gguf` from the registry through `REGISTRY_GATEWAYS`.
mac-test.toml turns the IPFS offer on, so bootstrap-mac.sh also installs
Kubo from the `kubo-darwin-arm64` row of
[pins/binaries.tsv](../../pins/binaries.tsv), and the service fetches
the model's files through Kubo before it tries the gateway. That hasn't
run on AWS yet: the Mac in the network run above ran before it.
bootstrap-mac.sh doesn't set up MLX; `deploy/release/build.sh
macos-arm64` does, for the app. The Mac stops after
`MAX_MINUTES`. Terminate it and release the host when the test is done:

```bash
aws ec2 terminate-instances --instance-ids INSTANCE_ID
aws ec2 release-hosts --host-ids HOST_ID
```

On 14 November 2026 no zone of the region had a host free for
mac-m4pro.metal, mac-m4max.metal, mac-m4.metal or mac2-m2pro.metal. The
test ran on a mac2-m2.metal: an Apple M2 with 8 cores and 24 GB, on
macOS 15.8.2.
bootstrap-mac.sh built the three engines with Metal in 3 minutes, and
6529-ai in 1 minute 27 seconds. The model's 2.5 GB came through the
gateway in 10 minutes, while two GPU instances drew on it too. Qwen3 4B
then answered at 33 tokens a second on the M2's GPU. The smoke test
passed its 21 checks, and sent every `/v1` route to models on the other
instances, gpt-oss-120b in the other region among them.

## The Firecracker test

Firecracker needs KVM, which an EC2 instance offers only on a bare-metal
type, such as c7i.metal-24xl or m7i.metal-24xl:

```bash
GPU=none TYPE=c7i.metal-24xl MARKET=spot MAX_MINUTES=150 CONFIG=deploy/aws/firecracker-test.toml REGISTRY_GATEWAYS=URL BUCKET=name deploy/aws/launch.sh
```

With this config, bootstrap.sh installs the Firecracker release pinned in
[pins/binaries.tsv](../../pins/binaries.tsv). It also runs
[deploy/guest/build.sh](../guest/build.sh), which builds the guest
kernel and image from [pins/guest.tsv](../../pins/guest.tsv). Its log is
`/opt/6529-ai/guest-build.log`, and bootstrap.sh copies the two hashes
it ends with into its own log. The kernel goes to
`/opt/6529-ai/host/kernels/vmlinux`, and the image to
`/opt/6529-ai/host/images/ai6529-guest.ext4`, where the config looks.
The service then runs VM and hosting sessions in Firecracker, serves
Qwen3 4B from the registry on the CPU, and runs IPFS and internet
access. It offers all of them on the network, and "The network run"
above has what another instance did with them.

The smoke test boots a session from the guest image, fetches a page
through the egress proxy, and checks that a direct connection fails
within 4 seconds. Then it takes a checkpoint, suspends the session to
IPFS, resumes it from its CID and checks that the workspace kept its
file.

On 14 November 2026, before the network run, this ran on a
c7i.metal-24xl spot instance, 96 vCPUs, for $1.00 an hour. AWS's list
price on demand was $4.284 an hour. The guest's build took 111 seconds,
and the smoke test passed 22 checks:

- A session started in 0.37 seconds through the API, and its checkpoint
  took 57 ms. The suspend, which stops the VM and boots it again to
  write the checkpoint, took 443 ms, and the resume 352 ms.
- Inside the session were Linux 6.18.63, Debian 13.7, Python 3.13.5,
  git 2.47.3 and curl 8.14.1, as user 1000 with no capabilities and no
  new privileges, and no setuid file on the image.
- In a session held to 256 processes, Python forked 254 children before
  `fork` failed, and the agent outside that limit still ran the next
  command and stopped the session.
- A hosting session ran Python's web server on port 80 as user 1000.

## A rehearsal of the payment channels

[channels-rehearsal.sh](channels-rehearsal.sh) runs one side of a paid
exchange through the 6529 chain's payment channels on each of two
Ubuntu 24.04 x86_64 machines, with no GPU, against one validator's chain
API. The chain must run rule version 15, the first with the channels,
and the script stops on one that doesn't run them. Start the provider
first:

```bash
sudo ROLE=provider CHAIN_API=URL NETWORK_ID=0x... REGISTRY_GATEWAYS=URL deploy/aws/channels-rehearsal.sh
```

It prints the wallet it made. Once the chain's currency reaches that
wallet, it serves qwen3-0.6b, registers the computer as a provider with
its serving key, and registers the model. It then prints `PROVIDER
READY` and its address. Start the buyer with that address:

```bash
sudo ROLE=buyer PROVIDER=0x... CHAIN_API=URL NETWORK_ID=0x... deploy/aws/channels-rehearsal.sh
```

Fund the buyer's wallet once it prints it. Each step prints `PASS`,
`FAIL` or `SKIP` with what it found, and the logs to send back are
`rehearsal.log` and `service.log` in the data folder,
`/opt/6529-ai-rehearsal` unless `DATA` sets another. The script's header
lists every setting.

- The chain API must be HTTPS, or plain HTTP to the machine's loopback.
  For a plain-HTTP API on another machine, `CHAIN_FORWARD=host:port`
  forwards loopback port 57800 to it. That connection is plain TCP, and
  the client takes the API's word for every record, so use it only on a
  network you trust, or through an authenticated tunnel.
- Each wallet's passphrase is `wallet.pass` in the data folder, beside
  the sealed wallet, so whoever reads the folder or a copy of it can
  spend what the wallet holds. Keep the folder to the rehearsal, and
  delete it and its copies afterwards.
- Both sides can run on one machine, each with its own data folder and
  API port, the provider on loopback:

  ```bash
  sudo ROLE=provider DATA=/opt/rehearsal-provider CHAIN_API=URL NETWORK_ID=0x... \
    REGISTRY_GATEWAYS=URL TRANSPORT=direct \
    LISTEN=/ip4/127.0.0.1/tcp/4529 ANNOUNCE=/ip4/127.0.0.1/tcp/4529 deploy/aws/channels-rehearsal.sh
  sudo ROLE=buyer DATA=/opt/rehearsal-buyer API_PORT=8001 PROVIDER=0x... CHAIN_API=URL \
    NETWORK_ID=0x... TRANSPORT=direct deploy/aws/channels-rehearsal.sh
  ```

  Start the buyer once the provider prints `PASS build`, so the two
  don't install the same packages at once. With `CHAIN_FORWARD`, give it
  to the provider only, and the buyer `CHAIN_API=http://127.0.0.1:57800`.
  6529 AI lists only the oldest of the active providers that give one
  contact address, so on a chain where another rehearsal provider is
  registered, give this one another port in `LISTEN` and `ANNOUNCE`.
- A serving key counts from the second hour boundary after its grant,
  so the buyer waits up to 3 hours to find the provider.
- Channel B settles a grace after its end date. The stage 1 draft's
  grace is 24 hours. The buyer waits for the settling, and `SETTLE_WAIT`
  minutes past it, 120 unless set, only when the two come within
  `SETTLE_MAX` minutes, 300 unless set; otherwise it says when B
  settles.
- On a test chain whose clock runs faster than real time, `CHAIN_CLOCK=1`
  sets `[chain] clock = "chain"` on both sides, so the service takes
  "now" for the chain's times from the newest block. Size the channels
  in the chain's time then: on a clock 180 times real time,
  `HOURS_A=168` lasts about 56 real minutes and `HOURS_B=24` about 8.
- On a chain without channels, `REQUIRE_CHANNELS=0` and `FUND_WAIT=0`
  run the steps before them as a dry run. The provider then serves, and
  the buyer ends with `FAIL open`, since the chain refuses the channel.

## Smaller GPU instances

p5en.48xlarge needs 192 vCPUs of the account's quota for P instances.
With less, p4d.24xlarge needs 96: 8 A100 GPUs of 40 GB, 320 GB in all,
and 1.1 TB of RAM. [a100-test.toml](a100-test.toml) serves every demo
model but DeepSeek there. MiMo takes five GPUs, and llama.cpp keeps
whatever does not fit in RAM.

```bash
TYPE=p4d.24xlarge MARKET=spot MAX_MINUTES=120 CONFIG=deploy/aws/a100-test.toml BUCKET=name deploy/aws/launch.sh
```

With 16 vCPUs, p5.4xlarge has one H100 of 80 GB and 256 GB of RAM.
[h100-test.toml](h100-test.toml) serves the demo's smaller models there,
with Qwen3 Coder Next's experts in RAM.

```bash
TYPE=p5.4xlarge MARKET=spot MAX_MINUTES=120 CONFIG=deploy/aws/h100-test.toml BUCKET=name deploy/aws/launch.sh
```

p5.48xlarge has 8 H100 GPUs of 80 GB and needs the same 192 vCPUs as the
H200 instance. [h100x8-test.toml](h100x8-test.toml) puts DeepSeek on
seven of them and the smaller models on the eighth.

```bash
TYPE=p5.48xlarge CONFIG=deploy/aws/h100x8-test.toml BUCKET=name deploy/aws/launch.sh
```

## Connect

You need the AWS CLI as above, and AWS's Session Manager plugin.

1. Find the instance:

   ```bash
   aws ec2 describe-instances --filters Name=tag:Name,Values=6529-ai-demo Name=instance-state-name,Values=running --query 'Reservations[].Instances[].InstanceId' --output text
   ```

2. Forward the API's port:

   ```bash
   aws ssm start-session --target INSTANCE_ID --document-name AWS-StartPortForwardingSession --parameters portNumber=8000,localPortNumber=8000
   ```

3. Get a key. In a shell on the instance, which
   `aws ssm start-session --target INSTANCE_ID` opens, make an app key:

   ```bash
   sudo /opt/6529-ai/bin/6529-ai-cli --data /opt/6529-ai keys create NAME
   ```

   An OpenAI client also takes the owner token in
   `/opt/6529-ai/run/api.json`, which can do everything and changes each
   time the service restarts. The page refuses it and keeps app keys only.

4. Open `http://127.0.0.1:8000` for the chat page, and paste the app key.
   Use `127.0.0.1`, not `localhost`: the service refuses any other Host
   header. Any OpenAI client works with `http://127.0.0.1:8000/v1` and the
   key.

5. For the Provider and Keys screens, print a one-time sign-in link in
   the shell on the instance, and open it in your browser while the port
   forward runs:

   ```bash
   sudo /opt/6529-ai/bin/6529-ai-cli --data /opt/6529-ai open --print
   ```

Nobody has opened the page through an SSM port forward yet ("The network
run" above says why).

## Run the smoke test

The smoke test does not run on its own. In a shell on the instance:

```bash
sudo /opt/6529-ai-repo/deploy/aws/smoke-test.sh
sudo WAIT_READY=60 /opt/6529-ai-repo/deploy/aws/smoke-test.sh
```

The second form first waits, up to 60 minutes, until every engine is
ready or failed, for a model 6529-ai is still downloading or loading. The
test prints one line per check, `ok` or `FAIL`, then `N passed, M failed`,
and exits 0 only when nothing failed.

It also checks each other offer the config turns on. With IPFS, it
checks that Kubo's RPC API refuses a call without the service's secret,
then pins and proves a small file through Kubo. With VMs, it runs a
session, in gVisor or Firecracker as the config says, that fetches
`http://example.com/` through the recording proxy, and finds the request
in the session's records. It checks that a direct connection from the
session fails within 4 seconds, then checkpoints the session, suspends
it and resumes it. With internet access, it issues proxy credentials,
fetches a page with them, and finds the request in their records. With
`[network]` on, it sends a request on each route to models other
computers serve. [docs/TESTING.md](../../docs/TESTING.md) lists every
check.

`6529-ai-cli offers` shows each offer's state, and why one failed.

## Stop it

The instance costs money for every hour it runs. AWS's list price for
p5en.48xlarge was $63.30 an hour on demand on 12 November 2026. Terminate
it when the demo is done:

```bash
aws ec2 terminate-instances --instance-ids INSTANCE_ID
```

The models live on the instance's local drives, or on its root volume
when it has none, and go with it. A new instance fetches them again.
