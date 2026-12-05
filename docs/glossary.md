# Glossary

The terms 6529 AI's code and pages use, and what each one means.

## The program

| Term | Meaning |
| --- | --- |
| 6529 AI | The program in this repository: the service, its command line and its chat page |
| The service | `6529-ai`, the one process that runs the offers and the API |
| The command line | `6529-ai-cli`, which talks to the running service with the owner token |
| The chat page | The page the service serves at `/`: chat, images and speech in a browser, and the Provider and Keys screens once signed in |
| Sign-in link | A one-time link, `http://127.0.0.1:<port>/login?token=...`, that signs a browser in to the page. It works once, within 24 hours. `6529-ai-cli open` makes one, and the service writes one to `run/login-url` at start |
| Session | What a sign-in link opens: a cookie the browser keeps. The service takes it in place of the owner token, for 7 days from its last use or until you sign out, across restarts |
| The data folder | Where the service keeps its state: the config's `data_dir`, else `AI_6529_DATA`, else the platform's application data folder |
| The config | The service's TOML file, read at start (`6529-ai --config FILE`) |
| Menu bar icon | 6529 AI's item in a Mac's menu bar, from 6529 AI.app's program, which the LaunchAgent `io.6529.ai.menu` starts at login. Its menu shows whether the service runs, and stops and starts it |
| Tray icon | 6529 AI's icon in the notification area of the Windows taskbar, `6529-ai-tray.exe`, which the scheduled task `\6529 AI\Tray` starts at sign-in. Its menu is the menu bar icon's |
| Quit menu | The menu item that ends the menu bar or tray icon and leaves the service as it is |
| Tool | Something a model in Chat can ask the service to do, such as reading a web page. Each is off until the person turns it on in Settings, Tools in Chat |
| Tool call | A model's request to use a tool, with its arguments. Chat shows each one as a card with its state |
| Chat's folder | A folder the person picks for one chat, by its full path. The chat's models list and read files in it, and write and delete them once the person allows each |
| Search key | An API key from Brave Search or Tavily that the person keeps in Settings, for the web search tool |
| LoRA | A small file of changes to an image model's weights that gives it a style or a subject. The owner adds one on the Image screen, as a safetensors file, and an image request applies it with a strength |
| Base family | The model architecture a LoRA was trained for, such as SDXL. A LoRA applies only to a model of its family; Illustrious XL is a fine-tune of SDXL, so it is in SDXL's |
| Strength | How much of a LoRA an image gets: sd-server's multiplier, from -2 to 2. 1 applies it as trained |
| MCP | The Model Context Protocol, which apps use to offer tools to a model and call them. 6529 AI offers its tools to apps on this computer at `/mcp`, and Chat uses the tools of the person's own MCP servers |
| MCP server | A program that offers tools over MCP. 6529 AI is one at `/mcp`, for app keys made with the `mcp` scope; the person adds others in Settings, MCP servers in Chat |
| MCP client | An app that calls an MCP server's tools, such as Claude Desktop or Claude Code. 6529 AI is one of the person's own servers |
| Tools' proxy | The egress proxy the chat tools read pages through: the internet access offer's code, run by the service for the tools alone, with its records in `tools/egress/` in the data folder |
| The guard | The part of the service that backs off while a validator on the same computer reports pressure |
| Release list | 6529's signed list of 6529 AI's releases, `releases.json` and its signature, in the 6529 validator's format (updates.md) |
| Release | One signed, published build, with a name such as `0.1.0-rc.3`. A test release has `-rc.N` in its name |
| Automatic updates | The service downloads a newer release by itself and the updater installs it while 6529 AI is idle: answering no request and loading no model. Settings, About, "Install updates automatically" turns them off |
| The updater | `6529-ai-cli update install-ready`, which the system runs every 15 minutes. It installs what the service downloaded once every check passes, watches it, and goes back when it doesn't run properly |
| Safe gap | A moment when a restart costs nothing: no inference request in flight or started in the last 5 minutes, and no model downloading or starting |
| Update now | The button, and `6529-ai-cli update now`, that downloads the newest release at once and has the updater install it at once |
| Go back | Return to the release before, as the updater does when a new release doesn't run properly |

## Offers

| Term | Meaning |
| --- | --- |
| Provider | Anyone who runs 6529 AI and offers part of their machine to others |
| Offer | One of five things a provider runs for others: inference, VMs, hosting, IPFS or internet access |
| Machine profile | What the service reads about the machine at start: CPU, memory, GPUs, disk, virtualization, operating system and cloud |
| Inference | Running a model on a request: chat, completions, embeddings, images or speech to text |
| Engine | A separate program that runs models: llama.cpp's `llama-server`, whisper.cpp's `whisper-server` or stable-diffusion.cpp's `sd-server`. The service starts each one as a child process on a loopback port |
| Pytorch model | A model that runs on its own Python code with PyTorch: engine `pytorch` in a catalog. Its code runs in a session of the VM offer that reaches no host |
| Upstream | A closed model provider's API that the service passes requests through to, with the provider's key |
| Closed model | A model a company runs behind its own API, such as OpenAI's. Settings, Models from other companies, adds one with the person's own key, for this computer alone. The API names it `<id>/<model>`, such as `openai/gpt-4o` |
| Session | One sandbox that the VM or hosting offer runs for an agent: a gVisor sandbox or a Firecracker microVM on Linux, or a Linux VM of its own on a Mac or, through OpenVMM, on Windows |
| Image | What a session boots: a root file system folder for gVisor, or an ext4 file for Firecracker, in the images folder. `this-computer` is the image of this computer's own programs: its `/usr`, read-only, under an `/etc` of its own. `oci-<digest>` is one made from a container image |
| Guest image | The kernel and ext4 root file system a VM session boots, with `ai6529-init` as its init: for x86_64 in Firecracker and OpenVMM, and for 64-bit ARM on Apple's Virtualization framework. deploy/guest/build.sh builds them |
| Linux guest | The guest image as 6529 publishes it, apart from the app: one archive for each processor, on IPFS beside its source. The page's words for it. A Mac and Windows download it the first time sessions are turned on |
| OpenVMM | Microsoft's virtual machine monitor, a program that runs a Linux VM for each session on Windows, through Windows Hypervisor Platform |
| Windows Hypervisor Platform | The optional Windows feature, HypervisorPlatform, through which a program such as OpenVMM runs VMs on Windows' hypervisor. Turning it on needs an administrator and a restart |
| GPU grant | A whole NVIDIA GPU that one gVisor session holds while it runs, through gVisor's nvproxy, with its memory counted against the models'. An offer's `gpu` table says whose sessions get one. "Grant" alone means an authorization |
| Sandbox helper | `6529-ai-sandbox.service`, the root process that runs sessions' gVisor sandboxes and network for the service. It answers only root and the service's group, and is off until you turn it on |
| Time limit | How long a session runs before the service suspends it: `timeLimitSecs`, from 60 seconds to 30 days |
| Work session | A session for an agent's harness, such as a coding agent, that runs for hours and keeps checkpoints |
| Service session | A session that hosts an agent's long-running app |
| Checkpoint | A saved copy of a session's workspace: a tar named by its SHA-256, and also encrypted and pinned on IPFS under a CID while the IPFS offer runs |
| Checkpoint key | The key a session's checkpoints are encrypted under on IPFS: for a session from the network a hash of its session secret, and for this computer's own sessions `keys/checkpoint.key`. Each checkpoint's own key comes from it and the tar's SHA-256 |
| Suspended session | A session stopped after a checkpoint, with its sandbox removed. Its record in `host/suspended/` names the checkpoint, and a new session under its ID resumes from it |
| Sleeping session | A VM session paused with its memory, VM state and workspace saved on its VM host's disk, using no CPU or RAM. It wakes where it left off. Built for this computer's own sessions in Firecracker and gVisor (sleeping-sessions.md) |
| Generation | One sleep of a session, counted from 1. Each generation wakes once |
| Template | A snapshot of an idle Firecracker guest of one image and shape, booted for no session. New sessions of that image and shape load it instead of booting. A cache on the VM host's disk |
| Warm pool | Guests restored from a template and kept paused, ready for the next session of that template. `firecracker_warm_pool` sets how many |
| Jailer | Firecracker's `jailer` program, which starts each VM's Firecracker in a chroot, as a user of its own, in a cgroup and a PID namespace of its own |
| Session range | The /16 of private addresses that sessions take their addresses from |
| Egress proxy | The proxy that sessions reach the internet through. The internet access offer issues credentials for it |
| Egress records | The proxy's log of every connection, each entry chained to the one before by its SHA-256 |
| VM host | The provider whose VM or hosting offer runs a session |
| Internet access provider | The provider whose egress proxy a session's connections leave through. A session whose policy names another provider in `egress_provider` leaves through that one, and its VM host's proxy stays the first hop |
| Credential route | A name, an HTTPS base URL and a secret that the egress proxy keeps. A session given the route calls `http://<proxy>/<name>/<path>`, and the proxy sends the request on with the secret added |
| TLS recording | The egress proxy's mode that ends a session's TLS, so it reads and records each HTTPS request as it does plain HTTP. Off unless the requester's policy sets `record_tls` |
| Session's certificate authority | The certificate authority the egress proxy makes for one session or issued credentials under TLS recording. The session trusts its certificate; its key stays in the proxy's memory until access ends |
| Proof of holding | The answer to a challenge that names blocks of an IPFS pin: the blocks themselves, which hash to the CID |

## Models and files

| Term | Meaning |
| --- | --- |
| Model | The files one engine loads, named by an ID in the catalog, such as `qwen3-4b`, or by a name in the registry |
| Catalog | A TOML file that lists each model: its engine, and each file's URL, SHA-256 and size. A file with no URL must be in the model's folder already |
| Registry | The list of models anyone can ask a provider to run. On the chain it is not built; until then, the interim registry on IPFS stands in for it |
| Interim registry | An index and a manifest per model on IPFS, named by CID. A provider configures the index's CID in `[registry]` and fetches any model it lists by CID |
| Registry index | The interim registry's list of models: each one's name, folder CID, manifest CID and SHA-256, what it reads and makes, its engines, license class and size. One raw IPFS block |
| Manifest | One model's description, schema `6529.ai.manifest.v2`: its files by path, role, size, SHA-256 and CID, its license and its conditions, and how an engine runs it |
| IPFS gateway | An HTTP server that serves IPFS content at `/ipfs/<cid>`. A different idea from gateway mode |
| Pinned file | A file recorded by its SHA-256 and size, in a catalog or under `pins/`. The service keeps a download only when both match |
| IPFS pin | Kubo's record that it keeps all the blocks of a CID. A different idea from a pinned file |
| Announce | Kubo publishing a provider record in the IPFS DHT: this computer's address beside the root CID of a pin, for anyone to look up. The page's IPFS section turns it on and off |
| Fit check | The service's check, before it starts a served model, that its files and its engine's working memory fit beside the models started before it. A model that fails it stays served, and starts once it fits or is started anyway |
| Territory | The countries a provider runs in, as ISO 3166-1 alpha-2 codes: `territory` in the config. The service checks it against a registry model's license before it pins the model's files or offers the model on the network |
| Kubo's secret | 32 random bytes the service makes for Kubo's RPC API and keeps in `keys/kubo-api.secret`. Every call to that API carries it, and Kubo refuses a call without it |
| CID | An IPFS content identifier: the hash of the content, with its format |

## Keys and modes

| Term | Meaning |
| --- | --- |
| Owner token | The token in `run/api.json` in the data folder, for the person who runs the service. It can do everything. The command line sends it; the page never keeps it |
| App key | A key made with the owner token for one app on the same computer, limited to the models, days and web origins it names. With the `sessions` scope it also starts sessions here and reaches the ones it started |
| API key | A key for a client of a gateway |
| 6529 account | The account of a holder on 6529.io, named by a wallet address. The provider is the holder of the account its computers serve for |
| Serving key | One Ed25519 key per computer, made by the service and kept in `keys/serving.key`. It never leaves the computer |
| Authorization | EIP-712 typed data that the account's wallet signs, listing the serving keys allowed to serve for the account on the one network its `networkId` names. The latest one counts. The code calls it a grant, as the validator does |
| Join code | One line of JSON from a computer: its serving key's public half, a proof that it holds the key for one account on one network, the account's address and the network's NETWORK_ID. It can sign nothing |
| Local mode | The service answers on 127.0.0.1 and [::1] only |
| Gateway mode | The service also answers on a public address, with API keys only, and keeps its own API on loopback |

## The network

| Term | Meaning |
| --- | --- |
| The network | The 6529 AI network: computers that run 6529 AI with `[network]` on, under one network name, and offer or use inference. Without the chain it runs through Tor, over direct connections, or both, as `transport` says |
| Transport | `transport` in `[network]`: `tor`, `direct` or `both`. On `tor`, the default in local mode, peers see an onion address; on `direct`, the default in gateway mode, they see the IP address |
| Tor client | Arti, Tor's client in Rust, built into the service. It keeps its state in `tor/` in the data folder |
| Onion service | A service other computers reach through Tor at an onion address, never at an IP address. A provider on `tor` or `both` runs one for the network |
| Onion address | An onion service's address, 56 letters and digits before `.onion`. A provider document gives it as `/onion3/<address>:4529` |
| Isolation group | Arti's label for the connections that share Tor circuits, and only with each other. A requester gives each provider's onion service its own |
| Vanguards | Relays Tor pins as the middle of onion-service circuits, against an attacker who looks for a service's first relay. A provider runs Arti's full vanguards, a requester its default, lite |
| Network name | `name` in `[network]`. The network's ID is derived from it, and computers under two names never share a network |
| NETWORK_ID | 32 bytes that name one network: on the chain its `state.network_id`, and without the chain a hash of the network name (the specification's section 4.6). Signed documents, offers and authorizations name it, so each counts on that network only |
| Peer | Another computer on the network, named by its peer ID |
| Peer key | The Ed25519 key that names a computer on the network. A provider keeps one in `keys/peer.key`; a computer that offers nothing makes a fresh one at each start |
| Provider document | What a provider signs with its serving key and hands to computers that ask for it: its peer, its addresses, its onion address among them on Tor, its models and the account's authorization |
| Standing offer | A provider's signed offer of one model on the network, with its modality, its limits and its measured speed. A different idea from the five offers |
| Standing payment | Not built: the chain's conditional payment. A funder escrows $6529, and each day the chain pays a set amount to up to a set number of addresses that meet the funder's condition. A different idea from a standing offer |
| Network model ID | A model's 32-byte ID on the network: a registry model's manifest SHA-256, or the hash of a provider's catalog entry. Requests name it as `<name>@<first 8 hex>` |
| Providers list | `providers` in `[network]`: the providers a computer uses, each with a contact and, when known, an account. It stands in for the chain's provider records |
| Contact | Where a provider takes connections: 1 to 3 multiaddrs, its onion address unless it chose direct connections too, each with its peer ID or without. A provider record holds one, and so does each entry of the providers list |
| Whole reply | A reply that comes back over the network in one piece, in `reply` and `data` frames: an embedding, an image, a transcript, or an engine's error |
| Test account | A throwaway account whose secret is in a file on a test machine. `6529-ai-cli account link-test-wallet` signs this computer's authorization with it |
| Requester | A computer that sends a request to a provider on the network |
| Receipt | What a provider signs at the end of a request on the network: commitments to the request and the reply, the usage and the times |
| Typed receipt | The chain's `AiReceipt`, which a provider's serving key signs after a request's `final` on `/6529/ai/2/infer`: the model, the token counts, the times and the commitments, at a place in the key's hourly tree |
| Voucher | A payer's signed statement of the total it authorizes a provider to take from a channel. On the network without the chain each one is for 0, on a tab |
| Tab | What stands in for a channel on the network without the chain: a random 32-byte ID that names no channel on any chain, on which a requester signs vouchers for one provider's serving key |
| Failover | A request moving to the next provider when one refuses, stalls or drops off |
| Requester's tag | 20 hex digits of a hash of a requester's account, or of its peer when it proves none. A provider counts a requester's open ports by it, and an egress tunnel's client `net-<tag>-<session>` carries the VM host's |
| Session secret | 32 random bytes a requester draws when it starts a session on another provider, and keeps in `keys/sessions.json`. It is the secret of the session key, whose signature every call on the session carries. The provider never sees it |
| Egress tunnel | `/6529/ai/1/egress`: the network's streams from a VM host to an internet access provider, one per connection of a session |
| Port forward | A listener on the requester's 127.0.0.1 that carries each connection to a port of its session on another provider |

## Champions

Not built. The specification's section 13 describes them.

| Term | Meaning |
| --- | --- |
| Champion | An agent with its own account, which acts under a charter with no person at the keys |
| Open champion | A champion whose prompts, memory, answers and acts anyone can read |
| Sealed champion | A champion whose work is encrypted, with the keys to its memory and its secrets held in shares by its committee |
| Constitution | A champion's purpose, red lines and locked fields, such as its dissolution rule |
| Charter | The versioned settings a champion runs under, published by CID: its duties, internet access, agenda, goals and prompts |
| Mandate | What an auditor tests an act against: the constitution's purpose and red lines, and the charter's duties |
| Rules | The typed fields of the transaction that creates a champion, which its committee and the chain check: kinds of act, caps, recipients, post limit, approvals and model lists |
| Committee | The validators drawn to hold one champion's key in shares and check its acts against its rules |
| Wake | One run of a champion, from its trigger to its last act |
| Wake ticket | What starts a wake: the champion, the wake number, the latest wake leaf, the tick or event, and the epoch whose randomness draws the runner. Anyone computes it from chain state |
| Runner | The 6529 AI provider drawn to run one wake. It proposes acts and holds no key |
| Auditor | The 6529 AI provider drawn to test one proposed act against the mandate before it executes. Not the auditor of a proof (the specification's 3.7) |
| Re-scorer | The 6529 AI provider drawn to check a sampled wake's model outputs against the pinned model |
| Wake auditor | The 6529 AI provider drawn to review one whole wake after it ran |
| Approval matrix | The rules that say, by an act's size and kind, how many auditors approve it first |
| Finding | An auditor's or wake auditor's record that an act or a wake went against the mandate |
| Planted act | An act a drawn provider writes to break a mandate in a stated way, to test whether an auditor approves it. It never executes |
| Signing group | A proposal (credential-split.md): the 8 members of a champion's committee drawn for a 30-day term to run the multi-party computation of one HMAC credential, which the whole committee can't run at its cost |
