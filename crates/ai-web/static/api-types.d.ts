// The management API's answers and request bodies, generated from
// the Rust types that write and read them. Don't edit it by hand:
// after changing one of those types, run
//
//     AI_WRITE_PAGE_TYPES=1 cargo test -p ai-api page_types
//
// 64-bit integers are `number`, since JSON.parse reads numbers.

/**
 * `GET /ai/v1/account`.
 */
export type AccountReply = { 
/**
 * This computer's serving key, `0x` hex.
 */
servingKey: string, 
/**
 * The authorization in force lists this computer's key. Online, a
 * peer can carry a list that takes precedence over the local copy.
 */
linked: boolean, 
/**
 * The authorization signed last here for this computer's network, or
 * else the one signed last for any network, which `forThisNetwork`
 * then says doesn't count here.
 */
authorization: AuthorizationReply | null, 
/**
 * Whether this computer serves on the network, with its provider
 * document carrying the authorization.
 */
published: boolean, domain: GrantDomainReply, 
/**
 * The network drafts name, and where an authorization counts.
 */
network: GrantNetworkReply, 
/**
 * The sentence every authorization carries, as wallets show it.
 */
purpose: string, maxKeys: number, };

/**
 * `POST /ai/v1/egress/routes`: a credential route and its secret. No
 * answer ever holds the secret.
 */
export type AddRouteBody = { 
/**
 * The first segment of the path a session calls.
 */
name: string, 
/**
 * `https://host[:port][/path]`.
 */
base: string, inject: Inject, secret: string, };

/**
 * `POST /ai/v1/mcp/servers`: an address, or a command.
 */
export type AddServerBody = { name: string, url?: string, token?: string, command?: string, args?: Array<string>, env?: Array<EnvVar>, };

/**
 * `POST /ai/v1/upstreams`.
 */
export type AddUpstreamBody = { kind: UpstreamKind, key: string, 
/**
 * For another OpenAI-compatible API: its name in the page.
 */
name?: string, 
/**
 * For another OpenAI-compatible API: its base URL, such as
 * `https://api.example.com/v1`.
 */
baseUrl?: string, };

/**
 * The person's answer.
 */
export type Answer = "allow" | "always" | "refuse";

/**
 * `POST /ai/v1/mcp/approvals/{id}`.
 */
export type AnswerBody = { answer: Answer, };

/**
 * The error body every API returns, in OpenAI's shape.
 */
export type ApiError = { error: ApiErrorBody, };

export type ApiErrorBody = { message: string, type: string, code: string, };

/**
 * A key as the store describes it. The key itself is never here.
 */
export type AppKey = { id: number, name: string, 
/**
 * The models the key may use; None means every model.
 */
models: Array<string> | null, 
/**
 * Browser origins allowed to send the key, such as "http://127.0.0.1:3000".
 */
origins: Array<string>, 
/**
 * Unix seconds.
 */
createdAt: number, expiresAt: number, revokedAt: number | null, 
/**
 * Whether the key may start VM and hosting sessions on this computer,
 * and use the ones it started. It never reaches another key's
 * sessions, or the owner's.
 */
sessions: boolean, 
/**
 * Whether the key may use this computer's tools over MCP, at `/mcp`.
 */
mcp: boolean, 
/**
 * Whether the key may read `GET /metrics`, the service's counters
 * for Prometheus. A key made for that alone may name no model.
 */
metrics: boolean, };

/**
 * A call waiting for the person, as the page shows it.
 */
export type ApprovalView = { id: string, keyId: number, keyName: string, tool: string, 
/**
 * The call's arguments, as the client sent them.
 */
arguments: Record<string, unknown>, 
/**
 * The folder a folder tool works in.
 */
folder: PickedFolder | null, 
/**
 * The hosts a run's session may reach.
 */
runHosts: Array<string>, 
/**
 * Unix milliseconds.
 */
askedAt: number, };

/**
 * `GET /ai/v1/mcp/approvals` and the answer to one.
 */
export type ApprovalsReply = { version: number, approvals: Array<ApprovalView>, };

/**
 * A sleeping session's sleep, as the API shows it.
 */
export type AsleepView = { 
/**
 * Why it sleeps, when the service put it to sleep of its own accord.
 */
reason?: string, 
/**
 * The sleep's generation: 1 for the session's first sleep. Each
 * generation wakes once.
 */
generation: number, 
/**
 * Unix milliseconds of the moment the VM stopped.
 */
sleptMs: number, 
/**
 * Bytes of this computer's disk the session holds while it sleeps:
 * its memory, its VM state and its workspace, without the holes left
 * where they hold zeros.
 */
diskBytes: number, 
/**
 * The guest's memory, as large as the VM was given.
 */
memoryBytes: number, 
/**
 * Of that, the bytes the memory file still holds once its zeros are
 * holes.
 */
memoryKeptBytes: number, 
/**
 * From the guest's freeze to the last file written.
 */
tookMs: number, };

/**
 * A signed authorization, as the page shows it.
 */
export type AuthorizationReply = { account: string, 
/**
 * The NETWORK_ID it names, `0x` hex; empty for one signed before
 * authorizations named a network.
 */
networkId: string, 
/**
 * Whether it names this computer's network. One that doesn't serves
 * nowhere here, and the wallet must sign a new one for this network.
 */
forThisNetwork: boolean, authVersion: number, keys: Array<AuthorizedKey>, grantHash: string, 
/**
 * Unix seconds.
 */
signedAt: number, 
/**
 * Whether the network carries it: this computer serves on the network,
 * and its provider document carries the authorization, which lists
 * this computer's key.
 */
published: boolean, };

/**
 * One key of an authorization or a draft.
 */
export type AuthorizedKey = { 
/**
 * The Ed25519 public key, `0x` hex.
 */
pubkey: string, 
/**
 * This computer's own key.
 */
local: boolean, };

/**
 * Automatic updates (`docs/updates.md`, section 6).
 */
export type AutoView = { 
/**
 * `OFF`, `IDLE`, `WAITING`, `DOWNLOADING`, `READY`, `INSTALLING` or
 * `BLOCKED`.
 */
state: string, 
/**
 * When the download starts, Unix seconds.
 */
downloadAt: number | null, 
/**
 * The download under way.
 */
progress: ProgressView | null, 
/**
 * Why a newer release doesn't install by itself, for as long as the
 * updater refuses it.
 */
refused: string | null, 
/**
 * What stops automatic updates, and what to do.
 */
blocked: string | null, 
/**
 * When the updater's probation of the release it installed ends, Unix
 * seconds.
 */
probationUntil: number | null, };

/**
 * A model in the company's list, for choosing.
 */
export type AvailableModel = { name: string, 
/**
 * The company's list says it reads images.
 */
vision: boolean, chosen: boolean, 
/**
 * Chosen, and no longer in the company's list.
 */
retired: boolean, 
/**
 * In the list, and not in it when the person last opened Choose models.
 */
newModel: boolean, };

/**
 * `POST /ai/v1/mcp/servers/{id}/call`.
 */
export type CallServerBody = { tool: string, arguments: Record<string, unknown>, };

/**
 * What a call gave: its text for the page, and for the model.
 */
export type CallServerReply = { text: string, isError: boolean, forModel: string, };

/**
 * A challenge for one pinned CID.
 */
export type Challenge = { root: string, seed: string, 
/**
 * How many blocks to return. More than [`MAX_CHALLENGE_BLOCKS`] counts
 * as that many, and a DAG with fewer blocks returns all of them.
 */
blocks: number, 
/**
 * The time the host has, from the verifier sending the challenge to
 * receiving the answer. It should cover reading the blocks from a
 * local disk and sending them over the host's uplink, with a margin,
 * and little more: the slack is what a host without a copy would use
 * to fetch the blocks from elsewhere.
 */
answerWithinMs: number, };

/**
 * `POST /ai/v1/mcp/servers/{id}`: each field left out stays as it is.
 */
export type ChangeServerBody = { on?: boolean, 
/**
 * The tools turned off.
 */
off?: Array<string>, 
/**
 * The tools that run without asking.
 */
always?: Array<string>, };

export type CheckpointRecord = { sha256: string, bytes: number, time_ms: number, stored: CheckpointStore, 
/**
 * The tar's CID, when `stored` is `ipfs`.
 */
cid: string | null, 
/**
 * Why a `local` checkpoint is not on IPFS, when the caller said.
 */
local_reason: string | null, };

/**
 * Where a checkpoint's tar is kept.
 */
export type CheckpointStore = "local" | "ipfs";

/**
 * `POST /ai/v1/upstreams/{id}/models`: the models to show, by their
 * names at the company.
 */
export type ChooseModelsBody = { models: Array<string>, };

/**
 * A session or service ID. It names the session's records file, so it is
 * limited to characters that are safe in a file name on every OS.
 */
export type ClientId = string;

/**
 * The requester's policy for one session or service.
 */
export type ClientPolicy = { 
/**
 * `None` lets through any host the denylist and the provider allow.
 * `Some(list)` lets through only hosts on the list.
 */
allow: Array<HostPattern> | null, deny: Array<HostPattern>, requests_per_minute: number | null, 
/**
 * Bytes both ways, summed over a UTC day.
 */
bytes_per_day: number | null, 
/**
 * Keep the bodies of the requests the proxy reads, plain HTTP and
 * HTTPS under `record_tls`, in the content-addressed folder as well as
 * their hashes, so an audit can replay them.
 */
record_bodies: boolean, 
/**
 * End the client's TLS at the proxy, so each HTTPS request is checked,
 * sent through a credential route and recorded as a plain HTTP one
 * is. The proxy makes a certificate authority for the client, which
 * the client has to trust. Read when the client registers; the
 * provider's policy can forbid it.
 */
record_tls: boolean, 
/**
 * With `record_tls`, hosts whose HTTPS goes through a plain tunnel,
 * recorded as metadata only: sites that pin their certificate or ask
 * for a client certificate.
 */
tls_passthrough: Array<HostPattern>, 
/**
 * With `record_tls`, what the proxy does with a `CONNECT` it can't
 * read: to a site that asks for a client certificate, or from a
 * client that offers no HTTP/1.1 in its TLS. With `tunnel` it also
 * tunnels a host whose certificate from the proxy the client refused
 * before, as a client that pins the site's does; with `refuse` it goes
 * on reading that host, and records each refusal.
 */
tls_unrecordable: TlsFallback, 
/**
 * The peer ID of another provider whose internet access proxy the
 * session's connections leave through, over the network's egress
 * tunnel, so its address is the one sites see. This proxy still checks
 * and records each request first. None leaves from this machine. Only
 * a VM host's own sessions use it; the proxy that receives the tunnel
 * ignores it.
 */
egress_provider?: string, };

export type Cloud = { provider: CloudProvider, instance_type: string | null, 
/**
 * Whether the provider charges for outbound traffic, so the person sees
 * that before offering IPFS or internet access.
 */
charges_egress: boolean, };

export type CloudProvider = "aws" | "gcp" | "azure" | "other";

/**
 * One connection to a peer, and what secures it.
 */
export type ConnectionView = { 
/**
 * Whether the peer dialed this computer.
 */
inbound: boolean, 
/**
 * Unix milliseconds when it came up.
 */
since: number, 
/**
 * `hybrid`: X25519 and ML-KEM-768. `classical`: X25519 alone, with a
 * peer that offered no hybrid handshake. `quic`: QUIC's TLS, classical.
 * Null when the handshake wasn't recorded.
 */
security: Security | null, 
/**
 * Whether the session keys depend on a post-quantum secret.
 */
postQuantum: boolean, 
/**
 * The key exchange in words, such as `X25519 and ML-KEM-768 (Noise)`.
 */
keyExchange: string | null, };

/**
 * Counts since the service started.
 */
export type CountsView = { 
/**
 * Requests this computer served to the end, refused, and failed.
 */
served: number, refused: number, failed: number, 
/**
 * Requests this computer sent to the network, how many times one moved
 * to another provider, and how many no provider served.
 */
sent: number, failovers: number, sendFailed: number, 
/**
 * Connections closed because they settled on X25519 alone with a peer
 * whose identify lists the hybrid handshake: someone between may have
 * taken the offer out.
 */
downgraded: number, };

export type Cpu = { model: string, physical_cores: number, logical_cores: number, 
/**
 * The instructions 6529 AI's engines are built for that this CPU
 * lacks, by the names Linux gives them in /proc/cpuinfo: "asimddp",
 * "fphp" and "asimdhp" on 64-bit ARM, "avx2", "fma", "f16c" and
 * "bmi2" on x86-64. Empty when it has them all, and when the probe
 * can't tell. While it isn't empty, the service starts no engine.
 */
missing_features: Array<string>, };

/**
 * `POST /ai/v1/keys`. No models means every model.
 */
export type CreateKey = { name: string, models?: Array<string>, origins?: Array<string>, expiresAt?: number, expiresInDays?: number, 
/**
 * Whether the key may start VM and hosting sessions here and use
 * them; it reaches only the sessions it started.
 */
sessions?: boolean, 
/**
 * Whether the key may use this computer's tools over MCP, at `/mcp`.
 */
mcp?: boolean, 
/**
 * Whether the key may read `GET /metrics`. A key for that alone may
 * give an empty model list, which allows no model.
 */
metrics?: boolean, };

/**
 * A request to start a session.
 */
export type CreateSession = { 
/**
 * Left out, one is made. The ID of a suspended session resumes it,
 * and then `restoreFrom` must name its checkpoint.
 */
id?: SessionId, 
/**
 * `work` or `decision` for the VM offer, `service` for hosting.
 */
kind?: SessionKind, 
/**
 * The image's digest, and its path inside the images folder.
 */
image: ImageSpec, process: ProcessSpec, 
/**
 * Left out, the most the offer allows.
 */
limits?: Limits, 
/**
 * The requester's internet policy, applied by this machine's proxy.
 */
policy?: ClientPolicy, 
/**
 * A checkpoint to start the workspace from.
 */
restoreFrom?: RestoreFrom, 
/**
 * The credential routes the session may call through this machine's
 * proxy. Only this computer's owner gives them: an app key or another
 * computer can't.
 */
routes?: Array<RouteName>, 
/**
 * How long the session runs before the service suspends it, in
 * seconds, from 60 to 30 days. Left out, it runs until it is stopped.
 * With `sleep`, the service puts it to sleep then instead, where its
 * backend can.
 */
timeLimitSecs?: number, 
/**
 * When the service may put the session to sleep of its own accord.
 * Left out, only a sleep call does.
 */
sleep?: SleepPolicy, 
/**
 * A whole NVIDIA GPU for the session, which it holds until it ends.
 * Left out, none. The offer's `gpu` table must give GPUs to the
 * caller, and a session with one can't sleep.
 */
gpu?: GpuAsk, };

/**
 * `POST /ai/v1/keys`: the key's record and the key itself, shown this once.
 */
export type CreatedKeyReply = { key: string, id: number, name: string, 
/**
 * The models the key may use; None means every model.
 */
models: Array<string> | null, 
/**
 * Browser origins allowed to send the key, such as "http://127.0.0.1:3000".
 */
origins: Array<string>, 
/**
 * Unix seconds.
 */
createdAt: number, expiresAt: number, revokedAt: number | null, 
/**
 * Whether the key may start VM and hosting sessions on this computer,
 * and use the ones it started. It never reaches another key's
 * sessions, or the owner's.
 */
sessions: boolean, 
/**
 * Whether the key may use this computer's tools over MCP, at `/mcp`.
 */
mcp: boolean, 
/**
 * Whether the key may read `GET /metrics`, the service's counters
 * for Prometheus. A key made for that alone may name no model.
 */
metrics: boolean, };

export type Disk = { mount: string, total_bytes: number, free_bytes: number, 
/**
 * True for storage that is erased when the machine stops, such as a
 * cloud instance's local NVMe drives.
 */
ephemeral: boolean, };

/**
 * `POST /ai/v1/account/draft`.
 */
export type DraftBody = { account: string, 
/**
 * Each key: a public key (`0x` and 64 hex digits) of this computer or
 * of the account's latest authorization here, or a join code's JSON.
 */
keys?: Array<string>, 
/**
 * An authorization with no keys: every key stops.
 */
revoke?: boolean, };

/**
 * `POST /ai/v1/account/draft`.
 */
export type DraftReply = { account: string, 
/**
 * The network the draft names.
 */
network: GrantNetworkReply, authVersion: number, 
/**
 * The `eth_signTypedData_v4` payload, as the text the wallet gets.
 */
typedData: string, 
/**
 * The EIP-712 digest the wallet signs.
 */
digest: string, keys: Array<AuthorizedKey>, };

/**
 * The head of the session's egress records when its access ended: how
 * many records, and the SHA-256 of the last line.
 */
export type EgressCommitment = { records: number, sha256: string, };

/**
 * `DELETE /ai/v1/egress/sessions/{id}`: the head of the closed records.
 */
export type EgressEndedReply = { id: ClientId, active: boolean, head: RecordsHead, };

/**
 * Another provider whose internet access proxy a session's connections
 * left through, over the network's egress tunnel, as that provider
 * reported it. This host's own proxy recorded each request first, in
 * `egress`.
 */
export type EgressProvider = { 
/**
 * The provider's peer ID.
 */
peer: string, 
/**
 * That proxy's ID for the session, which names its records file there.
 */
client: string, 
/**
 * The head of that proxy's records for the session when its access
 * ended, as that provider answered. Null when it didn't answer.
 */
records: EgressCommitment | null, 
/**
 * Why the head is missing.
 */
error: string | null, };

/**
 * One request through the proxy, as the session's file holds it.
 */
export type EgressRecord = { 
/**
 * Position in the session's file, from 0.
 */
seq: number, 
/**
 * SHA-256 of the previous line, hex.
 */
prev: string, session: string, 
/**
 * When the request reached the proxy, Unix milliseconds.
 */
time_ms: number, method: string, host: string, port: number, 
/**
 * Path and query for plain HTTP, and for HTTPS the proxy read under
 * TLS recording; a replay needs them. Absent for CONNECT.
 */
path?: string | null, 
/**
 * The credential route the request named, if it named one. Its `path`
 * is the path the API got, without the secret when the route puts it
 * in the query.
 */
route?: string | null, 
/**
 * SHA-256 of the header value, or of the `name=value` query pair, that
 * carried the route's secret, once the proxy sent it. The secret
 * itself is never recorded.
 */
credential_sha256?: string | null, 
/**
 * What the proxy did with TLS, for a client with TLS recording on.
 * Absent for plain HTTP, and for every record of a client with it off.
 */
tls?: TlsHandling | null, 
/**
 * Why a CONNECT under TLS recording went through unread, or was
 * refused or cut unread.
 */
tls_reason?: string | null, 
/**
 * The internet access provider whose proxy the connection left
 * through, by peer ID, when the session's policy names one. That
 * proxy keeps its own record of the connection.
 */
egress_provider?: string | null, 
/**
 * The status the proxy gave the client: the upstream's for a request
 * it read, 200 for an opened tunnel, or the proxy's own refusal or
 * failure.
 */
status: number, 
/**
 * Body or tunnel bytes from the client to the upstream. For a CONNECT
 * the proxy read, the TLS bytes between the client and the proxy.
 */
bytes_up: number, 
/**
 * Body or tunnel bytes from the upstream to the client.
 */
bytes_down: number, duration_ms: number, 
/**
 * SHA-256 of the request body bytes that passed, for a request the
 * proxy read.
 */
request_sha256?: string | null, response_sha256?: string | null, 
/**
 * True when both bodies are in the content-addressed folder under
 * their hashes.
 */
bodies_kept: boolean, 
/**
 * Why the proxy refused the request, if it did.
 */
refused?: string | null, 
/**
 * Why a transfer stopped before its end, if it did.
 */
cut?: string | null, };

/**
 * `GET /ai/v1/egress/sessions/{id}`: the records' head and the last 50
 * records, oldest first.
 */
export type EgressRecordsReply = { id: ClientId, 
/**
 * Whether the session may still use the proxy.
 */
active: boolean, head: RecordsHead, records: Array<EgressRecord>, };

/**
 * How the session reaches the internet access proxy. The proxy's address
 * comes from the session's network; these are the credentials, when the
 * proxy identifies sessions by them rather than by source address.
 */
export type EgressRoute = { username: string | null, password: string | null, };

/**
 * The engines 6529 AI runs as separate programs.
 */
export type Engine = "llama-cpp" | "whisper-cpp" | "stable-diffusion-cpp" | "mlx" | "vllm" | "upstream" | "pytorch";

/**
 * One served model's engine, in the status.
 */
export type EngineReply = { model: string, modality: Modality, engine: Engine, owned_by: "local" | "upstream", state: EngineState, detail: string | null, 
/**
 * The engine's loopback address, or the upstream's base URL.
 */
url: string | null, pid: number | null, restarts: number, 
/**
 * Unix seconds when the state last changed.
 */
since: number, };

/**
 * Serialized as `as_str` spells it, for the API's status.
 */
export type EngineState = "preparing" | "starting" | "ready" | "unhealthy" | "restarting" | "failed" | "stopped";

/**
 * An environment variable for a command.
 */
export type EnvVar = { name: string, value: string, };

/**
 * A family a LoRA can be for.
 */
export type FamilyView = { id: string, name: string, };

/**
 * How a fetch stands.
 */
export type FetchState = "fetching" | "fetched" | "failed";

/**
 * The last fetch of one model since the service started.
 */
export type FetchStatus = { state: FetchState, 
/**
 * The file under way.
 */
file: string | null, 
/**
 * Bytes on disk of the model's files, checked or under way.
 */
doneBytes: number, totalBytes: number, via: FetchVia | null, 
/**
 * Why it failed, or a step it took, such as why nothing was pinned.
 * After a fetch through the gateways, "adding its files to Kubo"
 * while they are added, then why a file stayed out, if one did.
 */
detail: string | null, 
/**
 * After a fetch through Kubo, the files that came through it are
 * pinned; after one through the gateways, or of files on disk
 * already, every file was added to Kubo and pinned.
 */
pinned: boolean, };

/**
 * Where a fetch gets its files.
 */
export type FetchVia = "kubo" | "gateway";

/**
 * A file of a release.
 */
export type FileView = { 
/**
 * Its name.
 */
name: string, 
/**
 * Bytes.
 */
size: number, 
/**
 * SHA-256, lowercase hex.
 */
sha256: string, };

/**
 * One entry of a listing.
 */
export type FolderEntry = { name: string, 
/**
 * `file`, `folder` or `link`.
 */
kind: string, bytes: number, };

/**
 * `POST /ai/v1/tools/folder/list`, `.../read`, `.../peek` and
 * `.../delete`: the folder by its ID, and a path in it.
 */
export type FolderPathBody = { folder: string, 
/**
 * Relative to the folder; the folder itself when left out.
 */
path?: string, 
/**
 * Where in a file's text to start reading, in characters.
 */
start?: number, };

/**
 * A listing, a file's text, a write or a delete, with what the model
 * gets.
 */
export type FolderReply = { 
/**
 * The path, relative to the folder, with `/` between its parts.
 */
path: string, 
/**
 * The listing's entries, for a listing.
 */
entries?: Array<FolderEntry>, 
/**
 * This part of the file's text, for a read.
 */
text?: string, 
/**
 * For a read with more text: where the next part starts.
 */
nextStart?: number, 
/**
 * The file's size in bytes, before a write or delete or as read.
 */
bytes: number, 
/**
 * For a write: whether the file is new.
 */
created?: boolean, forModel: string, };

/**
 * `POST /ai/v1/tools/folder/write`.
 */
export type FolderWriteBody = { folder: string, path: string, content: string, };

export type ForwardBody = { port: number, };

/**
 * A port of a session on another provider, forwarded to this computer's
 * loopback. Any program on this computer can connect to it while it is
 * open.
 */
export type ForwardView = { 
/**
 * Where it listens: `127.0.0.1:<port>`.
 */
listen: string, provider: string, session: string, 
/**
 * The port on the session.
 */
port: number, 
/**
 * Connections it carried since it opened.
 */
connections: number, };

export type Gpu = { vendor: GpuVendor, name: string, 
/**
 * Dedicated memory. On unified-memory Macs this is the share the GPU
 * may use, not the whole memory.
 */
memory_bytes: number, };

/**
 * A session's ask for a GPU.
 */
export type GpuAsk = { 
/**
 * The GPU's index or UUID, as nvidia-smi gives them. Left out, the
 * first free GPU the offer gives sessions.
 */
device?: string, };

export type GpuDeviceView = { index: number, uuid: string, name: string, 
/**
 * All of its memory, which a session holding it takes from the models.
 */
memoryBytes: number, 
/**
 * The session that holds it.
 */
heldBy?: string | null, };

/**
 * A GPU failure an engine reports in its own output, after which it can't
 * compute anything until it starts again.
 *
 * ggml's Metal backend, in llama.cpp, whisper.cpp and stable-diffusion.cpp
 * alike, marks itself broken when a command buffer fails, and from then on
 * refuses every computation with "backend is in error state from a
 * previous command buffer failure - recreate the backend to recover". The
 * engines don't recreate it, so only a new process serves again.
 *
 * The lines are read from the engine's output. At the engines' default
 * log level that output holds no request text; an engine started with a
 * verbose flag prints prompts, and a prompt holding these words then
 * restarts it.
 */
export type GpuFault = "out_of_memory" | "gpu_failed";

/**
 * A session's GPU: which device it holds, and the memory that takes from
 * the models served here.
 */
export type GpuGrant = { index: number, uuid: string, name: string, 
/**
 * The GPU memory the session holds: the whole device's, since every
 * grant is a whole device.
 */
memory_bytes: number, 
/**
 * The driver's version when it was granted.
 */
driver: string, };

export type GpuOfferView = { offer: Offer, 
/**
 * This computer's own sessions may have one.
 */
local: boolean, 
/**
 * Sessions from the network may have one.
 */
network: boolean, 
/**
 * The GPUs it gives, by index.
 */
devices: Array<number>, };

/**
 * The GPUs the host offers give sessions, as the page shows them.
 */
export type GpuReply = { 
/**
 * The NVIDIA driver's version, which runsc's nvproxy supports.
 */
driver: string, 
/**
 * Which offers' sessions may have a GPU, and from where.
 */
offers: Array<GpuOfferView>, 
/**
 * Every GPU an offer gives sessions, and the session that holds it.
 */
devices: Array<GpuDeviceView>, };

export type GpuVendor = "nvidia" | "amd" | "apple" | "intel" | "other";

/**
 * The authorization's EIP-712 domain.
 */
export type GrantDomainReply = { name: string, version: string, 
/**
 * `registryDomain("6529-ai")`, `0x` hex.
 */
salt: string, };

/**
 * The network an authorization names in its `networkId`: the one drafts
 * are for, and the only one where an authorization counts.
 */
export type GrantNetworkReply = { 
/**
 * `name` in the config's `[network]`.
 */
name: string, 
/**
 * Its NETWORK_ID, `0x` hex.
 */
id: string, };

/**
 * What the guard is doing, for status pages.
 */
export type GuardStatus = { 
/**
 * Whether the service runs below normal priority.
 */
lowPriority: boolean, 
/**
 * The pressure URL polled, if any.
 */
polling: string | null, 
/**
 * True while engines run on half their threads and downloads wait.
 */
backingOff: boolean, 
/**
 * The last reason pressure was seen.
 */
reason: string | null, 
/**
 * Unix seconds when backing off last started or ended.
 */
since: number | null, lastReading: Reading | null, 
/**
 * Why the last poll failed, if it did. A validator that doesn't
 * answer gives no signal, so the guard doesn't back off for that.
 */
lastError: string | null, };

/**
 * Where a guest stands.
 */
export type GuestState = "missing" | "fetching" | "unpacking" | "ready" | "failed";

/**
 * `GET` and `POST /ai/v1/guest`, and `guest` in `GET /ai/v1/offers`: the
 * guest this build accepts, and where it stands.
 */
export type GuestView = { state: GuestState, 
/**
 * Whether the person agreed to download it, on the page or with
 * `POST /ai/v1/guest`. Once they have, a build that pins another
 * guest fetches it the next time sessions start.
 */
accepted: boolean, 
/**
 * The kernel's Linux release, such as "6.18.63".
 */
linux: string, 
/**
 * The archive: its name, size, SHA-256 and CID.
 */
archive: string, archiveBytes: number, sha256: string, cid: string, 
/**
 * What it takes on disk, unpacked.
 */
unpackedBytes: number, 
/**
 * How much of the archive is on disk, while it downloads.
 */
doneBytes: number, 
/**
 * Where it comes from, while it downloads.
 */
via: FetchVia | null, 
/**
 * Why the last fetch failed, while `state` is failed.
 */
reason: string | null, 
/**
 * The folder 6529 publishes it in, with its source and licenses.
 */
folderCid: string, 
/**
 * That folder through the first of `[registry]`'s gateways; null with
 * none.
 */
folderUrl: string | null, 
/**
 * The size of its source in that folder.
 */
sourceBytes: number, };

/**
 * `GET /ai/v1/network/receipts/{digest}`: a typed receipt this computer
 * keeps, as the chain takes it, and what checking its path found.
 */
export type HeldReceiptReply = { 
/**
 * The receipt's digest, `0x` hex.
 */
digest: string, 
/**
 * Its canonical encoding, 435 bytes, and the serving key's signature,
 * `0x` hex.
 */
ce: string, sig: string, 
/**
 * The serving key that signed it, and the provider's peer ID.
 */
key: string, peer: string, 
/**
 * Unix milliseconds when this computer took it.
 */
received: number, 
/**
 * `held`, `included`, `missing`, `conflict`, `refused` or `expired`.
 */
status: string, note: string, 
/**
 * When its path was last checked, or 0.
 */
checked: number, 
/**
 * The hourly leaf the provider answered with, its CE and signature,
 * when it gave one.
 */
leaf: LeafView | null, 
/**
 * The serving key's ML-DSA-65 signature over the receipt, when it came
 * with one: `null` for a receipt signed with Ed25519 alone.
 */
pq: PqSigView | null, };

/**
 * `POST /ai/v1/network/hold`.
 */
export type HoldBody = { 
/**
 * The provider's peer ID.
 */
provider: string, cid: string, 
/**
 * 8 unless set; at most 64.
 */
blocks?: number, 
/**
 * 30 seconds unless set; at most 5 minutes.
 */
answerWithinMs?: number, };

/**
 * One proof of holding, as the requester checked it.
 */
export type HoldReport = { 
/**
 * The provider's peer ID.
 */
provider: string, root: string, 
/**
 * The seed this computer drew, 64 hex digits.
 */
seed: string, 
/**
 * Blocks asked for, and blocks the provider sent.
 */
asked: number, answered: number, 
/**
 * From sending the challenge to the end of the answer, and the
 * deadline.
 */
tookMs: number, allowedMs: number, verdict: HoldVerdict, 
/**
 * Why it failed or wasn't checked.
 */
detail?: string, orderFrom?: OrderFrom, 
/**
 * Blocks in the DAG, once its order is known.
 */
dagBlocks: number, };

/**
 * What the requester found.
 */
export type HoldVerdict = "held" | "failed" | "unchecked";

/**
 * A host pattern in an allowlist or a denylist.
 *
 * - `example.com` matches that host only.
 * - `*.example.com` matches any name under it, not `example.com` itself,
 *   so a list says outright when it means both.
 * - `*` matches every host.
 *
 * IP literals are written bare, `10.0.0.1` or `::1`, and match exactly.
 */
export type HostPattern = string;

export type HostReply = { 
/**
 * The VM and hosting offers that run.
 */
offers: Array<Offer>, 
/**
 * Where sessions reach the egress proxy.
 */
proxy: string, 
/**
 * How many VM sessions run here.
 */
vmSessions: number, 
/**
 * How many hosting sessions run here.
 */
hostingSessions: number, 
/**
 * The GPUs the offers give sessions, when either gives any.
 */
gpu?: GpuReply | null, };

/**
 * An image a session can boot.
 */
export type ImageInfo = { 
/**
 * Its name in the images folder, which a session's `image.path` gives.
 */
name: string, 
/**
 * "folder" for gVisor, "ext4" for Firecracker.
 */
kind: string, 
/**
 * `sha256:` and the SHA-256 of the image's files as a checkpoint's
 * tar lays them out, or for this computer's programs of its release
 * and package list. See [`list_images`].
 */
digest: string, 
/**
 * Bytes of the image's files: the tar's size.
 */
bytes: number, 
/**
 * Whether it is this computer's own programs, read-only.
 */
host: boolean, 
/**
 * For an image made from a container image, the reference it was
 * made from, with its digest. `digest` is then that digest, and
 * `bytes` the bytes of the files its layers wrote.
 */
oci?: string, };

/**
 * An image model this computer serves, with its family when known.
 */
export type ImageModelView = { id: string, family: string | null, };

/**
 * The image a session boots. The digest names it in the session record;
 * the path is where this host keeps it: an unpacked root filesystem
 * folder for gVisor, an ext4 image file for Firecracker.
 */
export type ImageSpec = { 
/**
 * For example "sha256:4f1c...". Left out with `oci`, which names it.
 */
digest?: string, 
/**
 * Left out with `oci`: the service finds the image it made from it.
 */
path?: string, 
/**
 * A container image by its digest, `[registry/]repository@sha256:<64
 * hex>`, in place of `path`. The service pulls it first when this
 * computer has no image made from it.
 */
oci?: string, };

/**
 * Where the proxy puts the secret.
 */
export type Inject = { "type": "bearer" } | { "type": "header", name: string, } | { "type": "query", name: string, };

export type InternetAccessReply = { 
/**
 * Where the egress proxy listens, and the address issued credentials
 * name.
 */
listen: string, 
/**
 * Where this machine's sessions reach it, when that is another
 * address.
 */
sessionsListen: string | null, 
/**
 * How many sessions may use it now: this machine's, and holders of
 * issued credentials.
 */
clients: number, };

/**
 * `POST /ai/v1/vm/sessions/{id}/internet`: a session's lists and routes,
 * changed while it runs. Each field left out stays as it is.
 */
export type InternetChange = { 
/**
 * The hosts the session reaches. An empty list reaches none, and
 * `["*"]` every host the provider's policy allows.
 */
allow?: Array<HostPattern>, deny?: Array<HostPattern>, 
/**
 * The credential routes it may call. Only the owner changes them.
 */
routes?: Array<RouteName>, };

/**
 * One registry model's place in IPFS.
 */
export type IpfsModel = { name: string, 
/**
 * Its files pinned now, and their bytes.
 */
files: number, bytes: number, 
/**
 * When its first pin was taken, in seconds since 1970; 0 with none.
 */
sinceUnix: number, 
/**
 * False once the person took it out of IPFS.
 */
shared: boolean, 
/**
 * Its files are being added to Kubo now.
 */
adding: boolean, 
/**
 * Why it isn't in IPFS, or isn't wholly.
 */
note: string | null, };

export type IpfsReply = { 
/**
 * Kubo's gateway, on loopback.
 */
gateway: string, announce: boolean, limitBytes: number, freeBytes: number, 
/**
 * How many CIDs are pinned.
 */
pins: number, };

/**
 * `POST /ai/v1/ipfs/settings`.
 */
export type IpfsSettingsBody = { storageGb?: number | null, announce?: boolean | null, };

/**
 * `GET /ai/v1/ipfs`: the IPFS offer as the page shows it.
 */
export type IpfsView = { 
/**
 * The storage limit in GB, and whether Kubo announces the pins: the
 * page's settings, else the config's.
 */
storageGb: number, announce: boolean, 
/**
 * The page saved settings, which win over the config's.
 */
fromPage: boolean, limitBytes: number, 
/**
 * What the pins hold, each CID once, and what is left under the limit.
 */
storedBytes: number, freeBytes: number, 
/**
 * The port Kubo takes connections on, TCP and UDP, on every address.
 */
port: number, 
/**
 * Kubo as it answers now; null while IPFS is off, or Kubo doesn't
 * answer within 3 seconds.
 */
kubo: KuboView | null, 
/**
 * The registry models in IPFS, taken out of it, or kept out with a
 * reason.
 */
models: Array<IpfsModel>, 
/**
 * Every other pin: CIDs pinned by hand, and checkpoints.
 */
other: Array<PinRecord>, } & ({ "state": "off" } | { "state": "starting", detail?: string | null, } | { "state": "running", detail?: string | null, } | { "state": "stopping", detail?: string | null, } | { "state": "failed", reason: string, });

/**
 * `POST /ai/v1/egress/sessions`. Without an ID, the service makes one.
 */
export type IssueBody = { id?: ClientId, policy?: ClientPolicy, 
/**
 * Credential routes the session may call; none when left out.
 */
routes?: Array<RouteName>, };

/**
 * `POST /ai/v1/account/join-code`.
 */
export type JoinCodeBody = { account: string, };

/**
 * `POST /ai/v1/account/join-code`.
 */
export type JoinCodeReply = { 
/**
 * One line of JSON: `{pubkey, pop, account, networkId}`. Its proof
 * counts on this computer's network only.
 */
code: string, };

/**
 * A kind the page offers to add.
 */
export type KindView = { kind: UpstreamKind, 
/**
 * The company's name; null for another OpenAI-compatible API.
 */
company: string | null, baseUrl: string | null, 
/**
 * Whether the company is added already.
 */
added: boolean, };

/**
 * Kubo while it runs.
 */
export type KuboView = { version: string, peerId: string, 
/**
 * Peers connected now.
 */
peers: number, 
/**
 * The addresses Kubo gives other peers, each ending in its peer ID.
 */
addresses: Array<string>, 
/**
 * Blocks handed to peers that asked, and their bytes, since Kubo
 * started.
 */
blocksSent: number, bytesSent: number, 
/**
 * Bytes of blocks that came from peers since Kubo started.
 */
bytesReceived: number, 
/**
 * Every byte out and in over libp2p since Kubo started, the DHT's
 * included.
 */
totalOut: number, totalIn: number, };

/**
 * An hourly leaf a serving key signed.
 */
export type LeafView = { ce: string, sig: string, };

/**
 * CPU, memory, disk and process count for one session.
 */
export type Limits = { 
/**
 * Thousandths of a CPU core: 1500 is one and a half cores.
 */
cpu_millis: number, memory_bytes: number, 
/**
 * The size of the session's workspace volume.
 */
disk_bytes: number, pids: number, };

/**
 * A list, in the shape OpenAI's APIs use.
 */
export type List<T> = { object: "list", data: Array<T>, };

export type ListedState = "this" | "reached" | "connected" | "unreached";

/**
 * A provider on the providers list.
 */
export type ListedView = { 
/**
 * What the page names it by to remove it: [`crate::sources::entry_key`].
 */
key: string, 
/**
 * Where it came from.
 */
source: Source, 
/**
 * Its contact addresses: the only ones this computer dials it at.
 */
contact: Array<string>, 
/**
 * Its peer ID: the contact's, or the one that answered at the contact.
 */
peerId: string | null, 
/**
 * The account its document carries while one is held, else the one
 * the entry names.
 */
account: string | null, state: ListedState, 
/**
 * Why its document isn't held, or why the last dial or fetch failed.
 */
problem: string | null, 
/**
 * Unix milliseconds when its document last came.
 */
fetched: number | null, 
/**
 * The last round trip to it that libp2p's ping measured, in
 * milliseconds, while a connection is up: through Tor, the circuit's.
 */
rttMs: number | null, 
/**
 * The models and offers its document names, while one is held.
 */
models: Array<string>, offers: Array<string>, };

/**
 * `POST /ai/v1/session/login-url`.
 */
export type LoginUrlReply = { 
/**
 * `http://127.0.0.1:<port>/login?token=...`, usable once, for 24 hours.
 */
url: string, };

/**
 * `POST /ai/v1/loras/{id}`: the name, and the family or null for one
 * nobody knows.
 */
export type LoraChangeBody = { name: string, family: string | null, };

/**
 * One LoRA, as the page shows it.
 */
export type LoraView = { 
/**
 * The file's SHA-256: the ID a request names it by.
 */
id: string, name: string, 
/**
 * Its family's ID, such as `sdxl`, or null when unknown.
 */
family: string | null, 
/**
 * Its family's name, such as "SDXL".
 */
familyName: string | null, 
/**
 * Whether the family was read from the file.
 */
familyFromFile: boolean, bytes: number, addedAt: number, };

/**
 * `GET /ai/v1/loras`.
 */
export type LorasReply = { loras: Array<LoraView>, families: Array<FamilyView>, 
/**
 * The image models this computer serves. LoRAs apply to these alone.
 */
models: Array<ImageModelView>, maxBytes: number, minStrength: number, maxStrength: number, perRequest: number, };

/**
 * What `ai-probe` finds out about the machine.
 */
export type MachineProfile = { os: Os, 
/**
 * The CPU architecture, as Rust names it: "x86_64", "aarch64".
 */
arch: string, cpu: Cpu, memory_bytes: number, 
/**
 * True on Apple Silicon, where the GPU uses the same memory as the CPU.
 */
unified_memory: boolean, gpus: Array<Gpu>, disks: Array<Disk>, virtualization: Virtualization, cloud: Cloud | null, 
/**
 * None when the machine has no battery.
 */
on_battery: boolean | null, 
/**
 * Whether the machine has an address reachable from the internet.
 * None when it wasn't checked.
 */
public_address: boolean | null, };

/**
 * `POST /ai/v1/mcp/keys/{id}`.
 */
export type McpKeyBody = { 
/**
 * The tools this key's calls run without asking: of `write_file`,
 * `delete_file` and `run_code`.
 */
always: Array<string>, };

/**
 * An app key with the `mcp` scope.
 */
export type McpKeyView = { id: number, name: string, expiresAt: number, live: boolean, 
/**
 * The tools its calls run without asking.
 */
always: Array<string>, };

/**
 * One of a server's tools, as the page shows it.
 */
export type McpRemoteToolView = { name: string, title: string | null, description: string, on: boolean, 
/**
 * Runs in Chat without asking.
 */
always: boolean, 
/**
 * The name the model calls it by.
 */
modelName: string, 
/**
 * The server's hints, untrusted.
 */
readOnlyHint: boolean | null, destructiveHint: boolean | null, 
/**
 * What the page gives the model, in OpenAI's shape.
 */
definition: unknown, };

/**
 * `GET /ai/v1/mcp`.
 */
export type McpReply = { 
/**
 * Whether `/mcp` answers.
 */
on: boolean, 
/**
 * The endpoint, on this listener.
 */
path: string, 
/**
 * The picked folders shared with MCP clients, by ID.
 */
folders: Array<string>, 
/**
 * Whether `ask_model` is offered.
 */
models: boolean, tools: Array<McpToolView>, keys: Array<McpKeyView>, 
/**
 * The calls waiting for the person.
 */
approvals: Array<ApprovalView>, 
/**
 * Counts each change to the waiting calls.
 */
version: number, };

/**
 * A server, as the page shows it. Never its token or environment values.
 */
export type McpServerView = { id: string, name: string, url: string | null, command: string | null, args: Array<string>, envNames: Array<string>, 
/**
 * Whether a token or environment is kept for it.
 */
keyed: boolean, on: boolean, 
/**
 * `ready`, `off`, `failed`, or `waiting` until it is first reached.
 */
state: string, error: string | null, 
/**
 * The server's name and version, as it gives them.
 */
server: string, 
/**
 * The MCP version the connection speaks.
 */
version: string, tools: Array<McpRemoteToolView>, 
/**
 * Tools left out, with the reason.
 */
skipped: Array<string>, };

/**
 * `GET /ai/v1/mcp/servers`.
 */
export type McpServersReply = { servers: Array<McpServerView>, };

/**
 * `POST /ai/v1/mcp/settings`: each field left out stays as it is.
 */
export type McpSettingsBody = { on?: boolean, folders?: Array<string>, models?: boolean, };

/**
 * One tool the server offers, as the page shows it.
 */
export type McpToolView = { name: string, title: string, 
/**
 * Whether a call waits for the person's yes.
 */
asks: boolean, 
/**
 * Whether MCP clients get it now.
 */
ready: boolean, why: string | null, };

/**
 * What a model does, which decides the API routes it answers.
 */
export type Modality = "chat" | "embeddings" | "image" | "speech-to-text" | "text-to-speech";

export type Mode = "local" | "gateway";

/**
 * How much memory this computer gives the models it serves.
 */
export type ModelBudget = { 
/**
 * Bytes of model files that the models served at once may take
 * together. Past it, an engine can't load, or the computer runs out
 * of memory: on a Mac or without a GPU, the memory everything else
 * runs in.
 */
bytes: number, 
/**
 * The largest model the page suggests: `bytes`, or less on the CPU,
 * where a large model runs too slowly to be worth it.
 */
suggest_bytes: number, 
/**
 * Bytes the models served at once may take together with their
 * engines' working memory: all of the GPUs' memory, all of a Mac
 * GPU's share of the memory, or `CPU_ROOM_PERCENT` of the memory
 * without a GPU. Past it a model's work fails: on a Mac, macOS
 * refuses the GPU the memory for its next step ("Insufficient
 * Memory"), and the engine must start again.
 */
room_bytes: number, runs_on: RunsOn, };

/**
 * A model on the network.
 */
export type NetModelView = { 
/**
 * What a request names: `<name>@<8 hex>`.
 */
id: string, name: string, class: string, 
/**
 * `chat`, `embeddings`, `image` or `speech-to-text`.
 */
modality: string, providers: number, 
/**
 * The lowest prices a provider of it asks, per million input and
 * output tokens in base units of the chain's currency, as decimals;
 * null when one serves it free.
 */
priceInPerM: string | null, priceOutPerM: string | null, };

/**
 * The network as this computer sees it.
 */
export type NetStatus = { 
/**
 * The network's name, and the first 8 hex digits of its ID.
 */
network: string, tag: string, 
/**
 * This computer's peer ID.
 */
peerId: string, 
/**
 * The addresses it listens on, and those its document gives.
 */
listening: Array<string>, announce: Array<string>, peers: Array<PeerView>, 
/**
 * The providers this computer uses, from every source in turn, and
 * what it got from each.
 */
listed: Array<ListedView>, 
/**
 * Where the list comes from: the config, the page and the chain, each
 * with its count and any problem. Empty while nothing follows the
 * sources, and the config's list is the whole list.
 */
sources: Array<SourceView>, 
/**
 * The provider documents this computer holds: its own, and those of
 * the listed providers.
 */
providers: Array<ProviderView>, models: Array<NetModelView>, serving: ServingView, counts: CountsView, 
/**
 * What this computer serves for others beside inference.
 */
services: ServicesView, 
/**
 * How it connects, and what peers can see of it.
 */
transport: TransportView, 
/**
 * Typed receipts and vouchers, as requester and as provider.
 */
receipts: ReceiptsView, };

/**
 * How this computer takes part in the 6529 AI network.
 */
export type NetworkChoice = { 
/**
 * Send requests for models this computer doesn't serve to providers
 * on the network.
 */
use: boolean, 
/**
 * Offer the models served here, and the offers beside inference that
 * run here, to others on the network. Serving uses the network too.
 */
serve: boolean, };

/**
 * The network choice in force, as `GET /ai/v1/network` shows it.
 */
export type NetworkChoiceView = { use: boolean, serve: boolean, 
/**
 * True when the page made the choice, kept in network.json; false
 * when the config's `[network]` decides.
 */
fromPage: boolean, 
/**
 * The network's name, `name` in `[network]`.
 */
name: string, 
/**
 * How many providers `providers` in `[network]` lists.
 */
providers: number, 
/**
 * How many providers the page added.
 */
added: number, 
/**
 * How the network connects: `tor`, `direct` or `both`, as the page,
 * else `transport` in `[network]`, sets it, or the mode's default.
 */
transport: string, transportFromPage: boolean, 
/**
 * On `tor`: whether it dials a provider's direct addresses when the
 * provider gives no onion address, `allow_direct` in `[network]`.
 */
allowDirect: boolean, 
/**
 * The models it offers while serving, by name; null offers every
 * model served here.
 */
offer: Array<string> | null, offerFromPage: boolean, 
/**
 * The models served here now, which it can offer.
 */
models: Array<string>, 
/**
 * Whom it serves while serving.
 */
whom: Whom, whomFromPage: boolean, 
/**
 * The providers list, from every source, while the network runs or
 * not: GET /ai/v1/network's `status.listed` adds each one's state.
 */
list: Array<SourcedProvider>, 
/**
 * The providers from the config or the chain that the page removed.
 */
removed: Array<SourcedProvider>, 
/**
 * Why the network last failed to start from the page, until it
 * starts again.
 */
failed: string | null, };

/**
 * `GET /ai/v1/network`: the network's state, or `enabled: false` with no
 * status when the config's `[network]` is off.
 */
export type NetworkReply = { enabled: boolean, status: NetStatus | null, 
/**
 * The choice in force, and whether the page made it. Null when the
 * page can't change the network.
 */
choice: NetworkChoiceView | null, };

/**
 * `POST /ai/v1/network/settings`: each field given replaces the one in
 * force, and a field left out keeps it.
 */
export type NetworkSettings = { 
/**
 * `tor`, `direct` or `both`.
 */
transport?: string | null, 
/**
 * The models to offer while serving, each by its name here; `["*"]`
 * offers every model served here.
 */
offer?: Array<string> | null, whom?: Whom | null, };

/**
 * The five things a provider can offer. What a provider offers is its own
 * choice; `ai-probe` only suggests.
 */
export type Offer = "inference" | "vm" | "hosting" | "ipfs" | "internet-access";

/**
 * One offer and its state, as `GET /ai/v1/offers` lists them.
 */
export type OfferStatus = { offer: Offer, } & ({ "state": "off" } | { "state": "starting", detail?: string | null, } | { "state": "running", detail?: string | null, } | { "state": "stopping", detail?: string | null, } | { "state": "failed", reason: string, });

/**
 * A suggestion for one offer on this machine, with the reason a person reads.
 */
export type OfferSuggestion = { offer: Offer, suggested: boolean, 
/**
 * Plain words, for example "2 GPUs with 141 GB each".
 */
reason: string, 
/**
 * Limits that apply if the person turns the offer on, for example
 * "cache only: the local drives are erased when the instance stops".
 */
limits: Array<string>, };

/**
 * `POST /ai/v1/offers/{offer}`.
 */
export type OfferSwitchBody = { enabled: boolean, };

/**
 * `GET /ai/v1/offers`. The three running pieces are null while their
 * offer doesn't run.
 */
export type OffersReply = { machine: MachineProfile, 
/**
 * How much memory this computer gives the models it serves, which
 * the service checks before it starts one. Null when the probe read
 * no memory, and nothing is checked then.
 */
modelBudget: ModelBudget | null, suggestions: Array<OfferSuggestion>, offers: Array<OfferStatus>, ipfs: IpfsReply | null, host: HostReply | null, internetAccess: InternetAccessReply | null, 
/**
 * Null until the service has started the guard.
 */
guard: GuardStatus | null, 
/**
 * The countries this computer runs in, which registry models'
 * licenses are checked against. Null without `[registry]`.
 */
territory: Array<string> | null, 
/**
 * The Linux guest sessions boot here, and where it stands. Null where
 * sessions need none, as with gVisor on Linux.
 */
guest: GuestView | null, };

/**
 * Where the requester's order of the DAG's blocks came from.
 */
export type OrderFrom = "provider" | "earlier";

export type Os = "linux" | "macos" | "windows" | "other";

/**
 * A page's text, or a part of it.
 */
export type PageReply = { 
/**
 * The address asked for.
 */
url: string, 
/**
 * The address the text came from, after any redirects.
 */
finalUrl: string, status: number, contentType: string, title: string | null, 
/**
 * This part of the page's text.
 */
text: string, start: number, 
/**
 * Where the next part starts, when there is one.
 */
nextStart: number | null, totalChars: number, 
/**
 * The page was over 2 MiB, and only that much was read.
 */
cut: boolean, 
/**
 * The text as the model gets it, quoted and tagged with its source.
 */
forModel: string, };

/**
 * `POST /ai/v1/tools/folder/peek`: a file whole, for the page to show a
 * change before the person allows it. The model never gets it.
 */
export type PeekReply = { path: string, exists: boolean, 
/**
 * The file's text, up to 1 MiB, or null for a file that isn't text.
 */
text: string | null, bytes: number, };

export type PeerNetwork = "this" | "other" | "unknown";

/**
 * A peer this computer is connected to.
 */
export type PeerView = { peerId: string, address: string | null, 
/**
 * Whether identify named this network.
 */
network: PeerNetwork, 
/**
 * The program it says it runs, from identify.
 */
agent: string, 
/**
 * Unix milliseconds when the connection came up.
 */
since: number, 
/**
 * The last round trip to it that libp2p's ping measured, in
 * milliseconds: a peer reached through Tor takes the circuit's.
 */
rttMs: number | null, 
/**
 * Each connection up with it, oldest first.
 */
connections: Array<ConnectionView>, };

/**
 * `POST /ai/v1/tools/folders`.
 */
export type PickFolderBody = { path: string, 
/**
 * Make the folder when it is missing: only inside the place for
 * chats' folders.
 */
create?: boolean, };

/**
 * A folder the person picked, as `tools.json` keeps it.
 */
export type PickedFolder = { id: string, 
/**
 * The folder as the person gave it, made absolute and resolved.
 */
path: string, addedAt: number, };

/**
 * `POST /ai/v1/ipfs/pins`.
 */
export type PinBody = { cid: string, 
/**
 * Whoever the pin is for, in the caller's own words; "owner" when left
 * out.
 */
requestedBy?: string, };

/**
 * One requester's pin of one CID.
 */
export type PinRecord = { cid: string, 
/**
 * The DAG's size as Kubo measured it once pinned, each block once.
 */
bytes: number, 
/**
 * Whoever asked, as the caller names them; the API takes any name of 1
 * to 256 characters.
 */
requestedBy: string, 
/**
 * When the pin was taken, in seconds since 1970.
 */
sinceUnix: number, };

/**
 * `GET /ai/v1/ipfs/pins`.
 */
export type PinsReply = { object: "list", data: Array<PinRecord>, storedBytes: number, limitBytes: number, freeBytes: number, };

/**
 * A held receipt's ML-DSA-65 signature.
 */
export type PqSigView = { 
/**
 * `ml-dsa-65`.
 */
alg: string, 
/**
 * The ML-DSA key's ID, `keccak256` of its public key, `0x` hex.
 */
key: string, 
/**
 * Standard base64.
 */
sig: string, };

/**
 * The session's main process.
 */
export type ProcessSpec = { argv: Array<string>, env: { [key in string]: string }, cwd: string, uid: number, gid: number, };

/**
 * An automatic download under way.
 */
export type ProgressView = { 
/**
 * Bytes on disk.
 */
done: number, 
/**
 * The file's size.
 */
size: number, 
/**
 * Bytes a second over about the last minute.
 */
rate: number, 
/**
 * When it should end, Unix seconds, once known.
 */
etaUnix: number | null, };

/**
 * One block of an answer.
 */
export type ProvenBlock = { cid: string, data: string, };

/**
 * A provider to use, as the page adds one: `POST /ai/v1/network/providers`.
 */
export type ProviderBody = { 
/**
 * 1 to 3 multiaddrs: an onion address, or direct ones, each of which
 * may end in `/p2p/<peer ID>`.
 */
contact: Array<string>, 
/**
 * The wallet address its documents must carry, when known.
 */
account?: string | null, };

/**
 * A provider document this computer holds.
 */
export type ProviderView = { account: string, 
/**
 * The serving key's code: its last 8 hex digits.
 */
key: string, peerId: string, addresses: Array<string>, 
/**
 * The offers its document names: `inference`, `vm`, `hosting`, `ipfs`
 * and `internet-access`.
 */
offers: Array<string>, 
/**
 * The sandbox its `vm` and `hosting` offers run sessions in, by offer
 * name, numbered as an offer's `isolation` (specification, section
 * 3.4). Empty when its document gives none.
 */
isolation: { [key in string]: number }, models: Array<string>, authVersion: number, 
/**
 * Unix milliseconds when it was signed, and when it expires.
 */
signed: number, expires: number, thisComputer: boolean, connected: boolean, };

/**
 * Proxy credentials for one session, shown once.
 */
export type ProxyCredentials = { id: ClientId, 
/**
 * The proxy's address, `host:port`.
 */
proxy: string, username: string, password: string, 
/**
 * The credential routes the session may call, each at
 * `http://<proxy>/<name>/<path>`.
 */
routes: Array<RouteName>, 
/**
 * With `record_tls` in the policy: the certificate, PEM, of the
 * authority the proxy made for these credentials. The session's tools
 * must trust it for HTTPS through the proxy. Shown once, as the
 * password is; credentials issued again come with a new one.
 */
tlsCa?: string, };

/**
 * `POST /ai/v1/tools/read-page`.
 */
export type ReadPageBody = { url: string, 
/**
 * Where in the page's text to start, in characters; 0 when left out.
 */
start?: number, };

/**
 * One answer from the validator.
 */
export type Reading = { 
/**
 * Vote lateness, 95th percentile over the last 10 minutes.
 */
voteLatenessP95Ms: number | null, 
/**
 * The share of the CPU in use, from 0 to 1. Shown, not acted on.
 */
cpuBusy: number | null, freeMemoryBytes: number | null, 
/**
 * Whether the daily TDH run is under way.
 */
tdhRunning: boolean | null, };

/**
 * One request's receipt as the page lists it.
 */
export type ReceiptView = { 
/**
 * Unix milliseconds when this computer got the reply's end.
 */
at: number, peer: string, account: string, modelId: string, 
/**
 * The model's name, while a provider offers it.
 */
model: string | null, 
/**
 * The route, while this computer remembers the request: since it
 * started.
 */
route: string | null, tokensIn: number, tokensOut: number, ttftMs: number | null, durationMs: number | null, finish: string | null, 
/**
 * The typed receipt's digest, when one came.
 */
digest: string | null, 
/**
 * `held`, `included`, `missing`, `conflict`, `refused` or `expired`
 * for a receipt kept ([`ai_receipts::held`]); `without` when the
 * provider sent none; `unchecked` when one didn't check.
 */
status: string, note: string, 
/**
 * Whether the typed receipt came with the serving key's ML-DSA-65
 * signature beside its Ed25519 one, and both checked. False for a
 * receipt signed with Ed25519 alone, as 0.1.0-rc.10 providers sign.
 */
postQuantum: boolean, };

/**
 * Typed receipts and vouchers ([`crate::receipts`], [`crate::tabs`]).
 * Every voucher authorizes 0: no money moves, and nothing is redeemed.
 */
export type ReceiptsView = { 
/**
 * The Ed25519 pay key that signs this computer's vouchers, `0x` hex.
 */
payKey: string, 
/**
 * As requester: the typed receipts kept, by what checking each one's
 * path to its hourly leaf found ([`ai_receipts::held`]).
 */
held: number, included: number, missing: number, conflict: number, refused: number, expired: number, 
/**
 * As requester: of the typed receipts kept, those that came with the
 * serving key's ML-DSA-65 signature beside the Ed25519 one. The rest
 * are signed with Ed25519 alone.
 */
postQuantum: number, 
/**
 * As requester, since the service started: requests a provider served
 * with no typed receipt, as 0.1.0-rc.9.1 does, and with one that
 * didn't check.
 */
without: number, unchecked: number, 
/**
 * Paths this computer asked providers for.
 */
pathsAsked: number, 
/**
 * As provider, since the service started: typed receipts signed,
 * vouchers taken and refused, acks taken, and paths answered.
 */
signed: number, 
/**
 * As provider, since the service started: typed receipts also signed
 * with the serving key's ML-DSA-65 key, on `/6529/ai/3/infer`.
 */
pqSigned: number, vouchersTaken: number, vouchersRefused: number, acks: number, pathsAnswered: number, 
/**
 * As provider: the tabs it keeps now.
 */
tabs: number, };

/**
 * The head of a records file: how many records, and the last line's hash.
 */
export type RecordsHead = { records: number, sha256: string, };

/**
 * `GET /ai/v1/registry/{name}`: the model and what its manifest says.
 */
export type RegistryDetailReply = { 
/**
 * The model's name as its publisher gives it.
 */
title: string, publisher: string | null, format: string, quantization: string | null, 
/**
 * The SPDX identifier, or the license's name.
 */
license: string, 
/**
 * The license's conditions in plain words.
 */
licenseSummary: string, files: Array<RegistryFileReply>, name: string, 
/**
 * "model" or "agent-image".
 */
kind: string, inputs: Array<string>, outputs: Array<string>, engines: Array<string>, 
/**
 * "permissive", "conditional", "non-commercial" or "closed".
 */
licenseClass: string, 
/**
 * The license's conditions bitmask (specification section 3.2).
 */
conditions: number, totalBytes: number, filesCid: string, manifestCid: string, 
/**
 * An engine serves it here, or prepares to, or it is served but not
 * started, as `notStarted` says.
 */
served: boolean, 
/**
 * That engine's state.
 */
engineState: EngineState | null, 
/**
 * That engine's words on its state, such as "loading the model into
 * memory, 9.8 GB read from disk".
 */
engineDetail: string | null, 
/**
 * Unix seconds when that engine's state last changed.
 */
engineSince: number | null, 
/**
 * The GPU fault that stopped that engine, while it starts again; its
 * detail then says what happened and what to do.
 */
engineFault: GpuFault | null, 
/**
 * Every file is on disk and was checked.
 */
onDisk: boolean, 
/**
 * The last fetch since the service started.
 */
fetch: FetchStatus | null, 
/**
 * What its license's territories mean on this computer, when they
 * exclude something it does and the manifest was read: a refusal, or
 * a warning when the config states no territory.
 */
territory: TerritoryNote | null, 
/**
 * The engine this service starts for it, by the registry's name, such
 * as "llama.cpp". Null when it can't serve the model.
 */
engine: string | null, 
/**
 * Why this service can't serve it: it has no engine or route for the
 * model, or the config names no program for its engine. Serving it
 * is refused then.
 */
cannotServe: string | null, 
/**
 * Why the service didn't start it although it is served: it doesn't
 * fit this computer's memory beside the models started before it,
 * such as "it needs about 6.6 GB, and this Mac gives models about
 * 2.7 GB". Serving it with `force` starts it anyway.
 */
notStarted: string | null, };

/**
 * One file of a registry model.
 */
export type RegistryFileReply = { path: string, role: string, bytes: number, sha256: string, cid: string, };

/**
 * One registry model, as the index lists it, and how it stands here.
 */
export type RegistryModelReply = { name: string, 
/**
 * "model" or "agent-image".
 */
kind: string, inputs: Array<string>, outputs: Array<string>, engines: Array<string>, 
/**
 * "permissive", "conditional", "non-commercial" or "closed".
 */
licenseClass: string, 
/**
 * The license's conditions bitmask (specification section 3.2).
 */
conditions: number, totalBytes: number, filesCid: string, manifestCid: string, 
/**
 * An engine serves it here, or prepares to, or it is served but not
 * started, as `notStarted` says.
 */
served: boolean, 
/**
 * That engine's state.
 */
engineState: EngineState | null, 
/**
 * That engine's words on its state, such as "loading the model into
 * memory, 9.8 GB read from disk".
 */
engineDetail: string | null, 
/**
 * Unix seconds when that engine's state last changed.
 */
engineSince: number | null, 
/**
 * The GPU fault that stopped that engine, while it starts again; its
 * detail then says what happened and what to do.
 */
engineFault: GpuFault | null, 
/**
 * Every file is on disk and was checked.
 */
onDisk: boolean, 
/**
 * The last fetch since the service started.
 */
fetch: FetchStatus | null, 
/**
 * What its license's territories mean on this computer, when they
 * exclude something it does and the manifest was read: a refusal, or
 * a warning when the config states no territory.
 */
territory: TerritoryNote | null, 
/**
 * The engine this service starts for it, by the registry's name, such
 * as "llama.cpp". Null when it can't serve the model.
 */
engine: string | null, 
/**
 * Why this service can't serve it: it has no engine or route for the
 * model, or the config names no program for its engine. Serving it
 * is refused then.
 */
cannotServe: string | null, 
/**
 * Why the service didn't start it although it is served: it doesn't
 * fit this computer's memory beside the models started before it,
 * such as "it needs about 6.6 GB, and this Mac gives models about
 * 2.7 GB". Serving it with `force` starts it anyway.
 */
notStarted: string | null, };

/**
 * `GET /ai/v1/registry`: the registry's models, as the query filters them.
 */
export type RegistryReply = { object: "list", data: Array<RegistryModelReply>, 
/**
 * The index's CID, or the file the config names.
 */
index: string, };

/**
 * `POST /ai/v1/network/sessions`: the provider the session started on,
 * and the session as that provider shows it.
 */
export type RemoteSessionReply = { 
/**
 * The provider's peer ID.
 */
provider: string, session: SessionView, };

/**
 * This computer's sessions on one provider.
 */
export type RemoteSessionsAt = { provider: string, sessions: Array<SessionView>, suspended: Array<SuspendedSession>, 
/**
 * Why the provider didn't answer, when it didn't.
 */
error?: string, };

/**
 * `GET /ai/v1/network/sessions`: this computer's sessions on each
 * provider asked.
 */
export type RemoteSessionsReply = { object: "list", data: Array<RemoteSessionsAt>, };

/**
 * `POST /ai/v1/network/providers/remove`.
 */
export type RemoveProviderBody = { 
/**
 * The provider's `key`, as `GET /ai/v1/network` lists it.
 */
key: string, };

/**
 * The checkpoint a new session's workspace starts from. The tar must
 * match `sha256` before anything is unpacked, wherever it comes from. A
 * tar that isn't in this host's checkpoints folder is fetched through
 * IPFS by `cid`, and opened with the checkpoint's key.
 */
export type RestoreFrom = { 
/**
 * The tar's SHA-256, 64 hex digits.
 */
sha256: string, cid?: string, 
/**
 * The checkpoint's key, 64 hex digits. Left out, the key of this
 * computer's own checkpoint with that SHA-256, or of the session's
 * own for a resume on the network. A requester's service adds it from
 * its data folder.
 */
key?: string, };

/**
 * The checkpoint a session's workspace started from.
 */
export type RestoredFrom = { 
/**
 * The tar's SHA-256, which it matched before anything was unpacked.
 */
sha256: string, 
/**
 * The CID this host fetched the tar through. Null when the tar was
 * already in this host's checkpoints folder.
 */
cid: string | null, 
/**
 * The suspended session this one resumes, when this host suspended
 * it.
 */
suspended: string | null, 
/**
 * The head of that session's egress records when it was suspended.
 */
egress: EgressCommitment | null, };

/**
 * The updater's last result, until it is closed or 3 days pass.
 */
export type ResultView = { 
/**
 * `UPDATED`, `ROLLED_BACK` or `FAILED`.
 */
outcome: string, 
/**
 * The line to show.
 */
line: string, 
/**
 * When, Unix seconds: what closing it sends back.
 */
atUnix: number, 
/**
 * The release before.
 */
from: string, 
/**
 * The release it installed or tried.
 */
to: string, 
/**
 * The models served before are still starting: "Models are
 * starting." follows the line.
 */
modelsStarting: boolean, };

/**
 * A route as the API shows it: everything but the secret.
 */
export type Route = { name: RouteName, 
/**
 * `https://host[:port][/path]`, without a trailing slash. A session's
 * path goes after it.
 */
base: string, inject: Inject, 
/**
 * When the route was added, Unix milliseconds.
 */
addedMs: number, };

/**
 * A route's name, the first segment of the path a session calls. Lowercase
 * so that two names can't differ by case alone.
 */
export type RouteName = string;

/**
 * `POST /ai/v1/tools/run`.
 */
export type RunBody = { 
/**
 * The chat's ID, as the page keeps it: its session is this chat's.
 */
chat: string, 
/**
 * `python` or `shell`.
 */
language: string, code: string, 
/**
 * At most 300; 60 when left out.
 */
timeoutSecs?: number, };

/**
 * What a run gave.
 */
export type RunReply = { 
/**
 * The session it ran in.
 */
session: string, 
/**
 * The image the session runs.
 */
image: string, 
/**
 * The process's exit code, or null when it had none.
 */
exitCode: number | null, stdout: string, stderr: string, 
/**
 * Whether either output was over 32 KiB, and its middle left out.
 */
cut: boolean, millis: number, forModel: string, };

/**
 * `POST /ai/v1/tools/run/stop`.
 */
export type RunStopBody = { chat: string, };

/**
 * Where this computer runs models.
 */
export type RunsOn = "gpu" | "shared" | "cpu";

/**
 * `POST /ai/v1/tools/search`.
 */
export type SearchBody = { query: string, 
/**
 * 1 to 10; 5 when left out.
 */
count?: number, };

/**
 * `POST /ai/v1/tools/search/key`.
 */
export type SearchKeyBody = { provider: SearchProvider, key: string, };

/**
 * A search provider with a plain HTTP API.
 */
export type SearchProvider = "brave" | "tavily";

/**
 * A search's results, with what the model gets.
 */
export type SearchReply = { provider: SearchProvider, query: string, results: Array<SearchResult>, forModel: string, };

/**
 * One result.
 */
export type SearchResult = { title: string, url: string, 
/**
 * The provider's snippet, or the text it took from the page.
 */
text: string, };

/**
 * The search provider and its key, never the key itself.
 */
export type SearchView = { provider: SearchProvider | null, keyed: boolean, };

/**
 * What secures a connection.
 */
export type Security = "hybrid" | "classical" | "quic";

/**
 * `POST /ai/v1/registry/{name}/serve`.
 */
export type ServeBody = { 
/**
 * Serve it here, or stop.
 */
on: boolean, 
/**
 * Serve it even when it doesn't fit this computer's memory, and start
 * it so at every start from then on. Without it, such a model is
 * refused with HTTP 409 and `does_not_fit`.
 */
force?: boolean, };

/**
 * A session started here for another computer.
 */
export type ServedSessionView = { id: string, 
/**
 * Its requester: an account it proved, or its peer.
 */
requester: string, 
/**
 * Unix milliseconds when it started.
 */
started: number, suspended: boolean, };

/**
 * What this computer serves for others on the session, hold and egress
 * protocols.
 */
export type ServicesView = { 
/**
 * The offers its document names beside inference.
 */
offers: Array<string>, 
/**
 * Sessions started here for others since the service started.
 */
sessions: Array<ServedSessionView>, 
/**
 * Egress tunnels open here for sessions on other computers.
 */
tunnels: Array<TunnelView>, 
/**
 * Calls on sessions answered, challenges answered and failed here,
 * challenges this computer sent to others, connections made for
 * others' tunnels, and requests refused on these protocols.
 */
sessionCalls: number, holdsAnswered: number, holdsFailed: number, holdsChecked: number, egressConnections: number, refused: number, };

export type ServingState = "off" | "waiting" | "on";

/**
 * Whether this computer serves on the network.
 */
export type ServingView = { state: ServingState, 
/**
 * Why it waits.
 */
detail: string | null, account: string | null, models: Array<string>, running: number, maxConcurrent: number, requireAccount: boolean, 
/**
 * The offers its document names beside inference.
 */
offers: Array<string>, };

/**
 * A session or service ID. It names folders, a network namespace and a
 * cgroup, so it is limited to characters safe in all of them.
 */
export type SessionId = string;

/**
 * The three uses of the one VM kind. They differ in how long they live
 * and what they keep, not in how they are isolated.
 */
export type SessionKind = "decision" | "work" | "service";

export type SessionNet = { index: number, host_ip: string, guest_ip: string, proxy: string, };

/**
 * The facts of one session, kept as it runs. Signed receipts, which would
 * carry them, are not built.
 */
export type SessionRecord = { session: string, kind: SessionKind, backend: string, 
/**
 * The backend's isolation, numbered as the offer's `isolation` is
 * (specification, section 3.4): 1 a microVM, 2 gVisor, 3 Apple's
 * Virtualization framework.
 */
isolation: number, image_digest: string, limits: Limits, 
/**
 * Unix milliseconds of the first start.
 */
started_ms: number | null, 
/**
 * Unix milliseconds of the end: the destroy, or the last stop.
 */
ended_ms: number | null, 
/**
 * Time spent running, summed over every start and stop. Payment is
 * not built, so nothing bills it.
 */
run_ms: number, 
/**
 * The checkpoint the workspace started from.
 */
restored_from: RestoredFrom | null, checkpoints: Array<CheckpointRecord>, egress: EgressCommitment | null, 
/**
 * The name this machine's proxy keeps the session's records under,
 * which also names their file, `host/egress/sessions/<name>.jsonl`:
 * the session's ID, a dot and a tag for this run. A later session
 * under the same ID has records of its own; a wake, and a resume by
 * whoever suspended the session, go on with these. Missing from a
 * record that an earlier release wrote, whose session's records are
 * under its ID.
 */
egress_log?: string, 
/**
 * The internet access provider the session's policy named, if it named
 * one.
 */
egress_provider: EgressProvider | null, restarts: number, 
/**
 * How many times it slept, which is also the generation of its latest
 * sleep.
 */
sleeps: number, 
/**
 * Time spent asleep, summed over every sleep that ended.
 */
asleep_ms: number, 
/**
 * Unix milliseconds of the start of the sleep it is in now.
 */
asleep_since_ms: number | null, 
/**
 * The GPU it holds while it runs, when it was granted one.
 */
gpu?: GpuGrant, };

/**
 * `GET /ai/v1/session`: whether this browser is signed in, the token it
 * sends back with every change, and whether the page shows the network.
 */
export type SessionReply = { 
/**
 * A session, or the owner token, came with the request.
 */
authenticated: boolean, 
/**
 * The session's CSRF token for `X-CSRF-Token`; null without a session.
 */
csrf: string | null, 
/**
 * Whether the page shows the 6529 AI network: the first run's choice,
 * the Network and Other providers sections, and the account that
 * serving needs. False when the config's `[network] show_in_page` is
 * false. The network's routes answer either way.
 */
network: boolean, };

export type SessionSpec = { id: SessionId, kind: SessionKind, image: ImageSpec, process: ProcessSpec, limits: Limits, egress: EgressRoute, 
/**
 * The GPU the service granted the session, which the gVisor backend
 * gives it through nvproxy. The other backends refuse a spec with
 * one.
 */
gpu?: GpuGrant, };

export type SessionState = "new" | "created" | "running" | "stopped" | "asleep" | "failed" | "destroyed";

/**
 * A session as the API shows it.
 */
export type SessionView = { id: SessionId, offer: Offer, state: SessionState, net: SessionNet, 
/**
 * The proxy the session's traffic must take.
 */
proxy: string, 
/**
 * Whether this machine's internet access proxy records its traffic.
 */
egressRecorded: boolean, 
/**
 * Who it runs for, when another computer started it over the network:
 * an account that computer proved, or its peer.
 */
requester?: string, record: SessionRecord, 
/**
 * The internet policy it runs under now. `allow` lists the hosts it
 * reaches; an empty list, none.
 */
policy: ClientPolicy, 
/**
 * The credential routes it may call, as given at its start or last
 * change. A route removed since is gone from the proxy at once.
 */
routes: Array<RouteName>, 
/**
 * Its time limit in seconds, and when the service suspends it for
 * that, in Unix milliseconds.
 */
timeLimitSecs?: number, endsMs?: number, 
/**
 * The app key that started it, when one did. That key reaches this
 * session and no other.
 */
appKey?: number, 
/**
 * When the service may put it to sleep, as its start asked.
 */
sleep?: SleepPolicy, 
/**
 * Set while it sleeps.
 */
asleep?: AsleepView, 
/**
 * Its latest wake, since this run of the service.
 */
lastWake?: WakeInfo, };

/**
 * `POST /ai/v1/ipfs/models/{name}`.
 */
export type ShareBody = { shared: boolean, };

/**
 * `POST /ai/v1/session/login`: the session a sign-in link opened, which
 * the page keeps in its own storage and sends in `Authorization: Session`.
 */
export type SignInReply = { 
/**
 * The session's id: 64 hex digits.
 */
session: string, 
/**
 * The session's CSRF token for `X-CSRF-Token`.
 */
csrf: string, };

/**
 * `POST /ai/v1/account/authorization`.
 */
export type SignedBody = { account: string, authVersion: number, 
/**
 * The wallet's signature: `0x` and 130 hex digits.
 */
signature: string, };

/**
 * When the service puts a session to sleep of its own accord, and wakes
 * it. A session whose start carries one may sleep at its time limit, in
 * place of a suspend.
 */
export type SleepPolicy = { 
/**
 * Seconds with no call on the session, no open port stream, no
 * connection through the proxy and next to no CPU time, after which
 * the service puts it to sleep. Left out, idleness doesn't.
 */
idleSecs?: number, 
/**
 * Whether a call on the session or a connection to one of its ports
 * wakes it. Left out, they do. A wake call always does.
 */
wakeOnCall?: boolean, 
/**
 * Unix milliseconds at which the service wakes it.
 */
wakeAtMs?: number, 
/**
 * Days the service keeps it asleep before it ends the session. Left
 * out, or past this computer's most, the most.
 */
keepDays?: number, };

/**
 * Where an entry on the providers list came from.
 */
export type Source = "config" | "page" | "chain";

/**
 * What the page shows of one source.
 */
export type SourceView = { source: Source, 
/**
 * The entries it gives that are on the list.
 */
entries: number, 
/**
 * The entries it gives that the page removed on this computer.
 */
removed: number, 
/**
 * Why it can't be read now, or why some of its entries are left out.
 */
problem: string | null, };

/**
 * A provider from one of the sources, as the page lists it.
 */
export type SourcedProvider = { 
/**
 * What the page names it by to remove it, or to put it back.
 */
key: string, source: Source, contact: Array<string>, account: string | null, };

/**
 * `GET /ai/v1/status`.
 */
export type StatusReply = { version: string, api: number, mode: Mode, pid: number, uptimeSeconds: number, engines: Array<EngineReply>, 
/**
 * The models that take requests now.
 */
models: Array<string>, machine: MachineProfile, suggestions: Array<OfferSuggestion>, };

/**
 * A session suspended on this host: what it ran, the checkpoint that
 * holds its workspace, and its record as it ended. It is kept as
 * `suspended/<id>.json` beside the checkpoints folder until the session
 * resumes here under its ID, or the record is forgotten.
 */
export type SuspendedSession = { id: SessionId, offer: Offer, 
/**
 * What the session ran, with the image's path inside the images
 * folder. A resume sends its kind, image, process and limits back,
 * with `restoreFrom` naming the checkpoint.
 */
spec: SessionSpec, 
/**
 * The internet policy it ran under.
 */
policy: ClientPolicy, 
/**
 * Who it ran for, when another computer started it over the network.
 */
requester?: string, 
/**
 * The checkpoint taken at the suspend: its SHA-256, and its CID when
 * it went to IPFS.
 */
checkpoint: CheckpointRecord, 
/**
 * Unix milliseconds of the suspend.
 */
suspendedMs: number, 
/**
 * The session's record as it ended, with the head of its egress
 * records.
 */
record: SessionRecord, 
/**
 * The app key that started it, which alone of the keys reaches it.
 */
appKey?: number, 
/**
 * The credential routes it had, which a resume gives it again.
 */
routes: Array<RouteName>, 
/**
 * Its time limit, which a resume starts again.
 */
timeLimitSecs?: number, 
/**
 * Why the service suspended it of its own accord, such as its time
 * limit.
 */
reason?: string, };

/**
 * `POST /ai/v1/territory`.
 */
export type TerritoryBody = { 
/**
 * ISO 3166-1 alpha-2 codes, such as `["DE"]`. Empty states none.
 */
territory: Array<string>, };

/**
 * What a model's license's territories mean on this computer, as the page
 * shows it.
 */
export type TerritoryNote = { 
/**
 * True when they exclude this computer's territory: its files stay out
 * of Kubo, it isn't offered on the network, or both. False for a
 * warning: they exclude territories, and the config states none.
 */
refused: boolean, 
/**
 * What they exclude and what this computer does about it.
 */
detail: string, };

/**
 * `POST /ai/v1/territory`: the territory in force from now on.
 */
export type TerritoryReply = { 
/**
 * ISO 3166-1 alpha-2 codes in capitals, sorted. Empty states none.
 */
territory: Array<string>, 
/**
 * Whether the config has `[registry]`, whose models' licenses the
 * territory is checked against. Without one it changes nothing yet.
 */
registry: boolean, };

/**
 * What the proxy does with HTTPS it can't read under `record_tls`.
 */
export type TlsFallback = "refuse" | "tunnel";

/**
 * What the proxy did with a client's TLS under TLS recording.
 */
export type TlsHandling = "recorded" | "tunneled";

/**
 * A tool, as Settings names it.
 */
export type ToolKey = "readPage" | "folder" | "runCode" | "search";

/**
 * `GET /ai/v1/tools/records`: the head of the tools' proxy records and
 * the last 50, oldest first.
 */
export type ToolRecordsReply = { head: RecordsHead, records: Array<EgressRecord>, };

/**
 * `POST /ai/v1/tools/settings`: each field left out stays as it is.
 */
export type ToolSettingsBody = { readPage?: boolean, folder?: boolean, runCode?: boolean, 
/**
 * Host patterns, as an internet policy's `allow` takes them.
 */
runHosts?: Array<string>, search?: boolean, };

/**
 * One tool: whether the person turned it on, and whether it can run now.
 */
export type ToolView = { key: ToolKey, on: boolean, 
/**
 * On, and able to run: the model gets its definition.
 */
ready: boolean, 
/**
 * Why it can't run, when it is on and can't.
 */
why: string | null, };

/**
 * `GET /ai/v1/tools`, and the answer to a change of settings.
 */
export type ToolsReply = { tools: Array<ToolView>, 
/**
 * What the page sends the model as `tools`, in OpenAI's shape: one
 * definition for each tool that is ready.
 */
definitions: unknown[], stepLimit: number, 
/**
 * The folders picked for chats.
 */
folders: Array<PickedFolder>, 
/**
 * The hosts a chat's session may reach.
 */
runHosts: Array<string>, 
/**
 * The search provider whose key is kept, and whether its file reads.
 */
search: SearchView, 
/**
 * Where chats' folders go on this computer, when it has such a place:
 * on Linux, `/var/lib/6529-ai-folders`, the one folder outside the
 * data folder the service's unit lets it write.
 */
folderPlace: string | null, };

/**
 * The Tor client's state.
 */
export type TorView = { 
/**
 * Whether it can build circuits.
 */
ready: boolean, 
/**
 * Its bootstrap, 0 to 100.
 */
percent: number, 
/**
 * Arti's words for its bootstrap.
 */
progress: string, 
/**
 * What holds it up, in Arti's words, or the last bootstrap error.
 */
blocked: string | null, 
/**
 * How long it took to connect at start, in milliseconds, once it has.
 */
connectedMs: number | null, };

/**
 * The transport in use: direct, Tor or both, and Tor's state.
 */
export type TransportView = { 
/**
 * `direct`, `tor` or `both`.
 */
mode: "direct" | "tor" | "both", 
/**
 * On `tor`: whether it dials a provider's direct addresses when the
 * provider gives no onion address.
 */
allowDirect: boolean, 
/**
 * Whether peers can learn this computer's IP address from the
 * network: from its document or from its connections to them.
 */
showsIp: boolean, 
/**
 * Its onion service's address, `/onion3/<address>:<port>`, while it
 * runs one, and the service's state as Arti reports it: `running`,
 * `bootstrapping`, `recovering` and the like.
 */
onion: string | null, onionState: string | null, 
/**
 * Arti's words for the onion service's most severe problem.
 */
onionProblem: string | null, 
/**
 * The Tor client, on `tor` or `both`.
 */
tor: TorView | null, };

/**
 * An egress tunnel open here for a session on another computer.
 */
export type TunnelView = { 
/**
 * The proxy's client ID, which names its records file.
 */
client: string, 
/**
 * The VM host's peer, and its account when it proved one.
 */
peerId: string, requester: string, 
/**
 * The session's ID on the VM host.
 */
session: string, 
/**
 * Unix milliseconds when it opened.
 */
opened: number, 
/**
 * Connections open now, and made since it opened.
 */
openNow: number, connections: number, };

/**
 * `POST /ai/v1/ipfs/unpin`.
 */
export type UnpinBody = { cid: string, requestedBy: string, };

/**
 * `POST /ai/v1/update/seen`.
 */
export type UpdateSeenBody = { 
/**
 * The result's `atUnix`.
 */
atUnix: number, };

/**
 * `POST /ai/v1/update/settings`.
 */
export type UpdateSettingsBody = { 
/**
 * Check for new releases.
 */
check: boolean | null, 
/**
 * Install updates automatically.
 */
auto: boolean | null, };

/**
 * `GET /ai/v1/update`: the release check, automatic updates and the
 * words the page shows.
 */
export type UpdateView = { 
/**
 * `CURRENT`, `AVAILABLE`, `URGENT` or `UNKNOWN` (no list held yet).
 */
state: string, 
/**
 * This build's version.
 */
current: string, 
/**
 * The channel this computer follows.
 */
channel: string, 
/**
 * The newest release offered.
 */
latest: string | null, 
/**
 * Whether it is above this build.
 */
newer: boolean, 
/**
 * The update is urgent: an urgent release above this build, or this
 * build listed unsafe.
 */
urgent: boolean, 
/**
 * The newest urgent release's reason.
 */
reason: string | null, 
/**
 * Why this build is listed unsafe.
 */
unsafeReason: string | null, 
/**
 * When this build stops being supported, Unix seconds.
 */
deadlineUnix: number | null, 
/**
 * Why, as the list says.
 */
deadlineReason: string | null, 
/**
 * The newest release's date.
 */
date: string | null, 
/**
 * Its summary.
 */
notes: string | null, 
/**
 * Its full notes, `NOTES.md`, checked against the list.
 */
notesFull: string | null, 
/**
 * Its notes on 6529.io.
 */
notesUrl: string | null, 
/**
 * Where people download releases.
 */
downloadPage: string, 
/**
 * This computer's file of the newest release.
 */
file: FileView | null, 
/**
 * The held list's sequence.
 */
sequence: number | null, 
/**
 * When the held list was signed.
 */
published: string | null, 
/**
 * When the last check succeeded, Unix seconds.
 */
checkedUnix: number | null, 
/**
 * Why the last check failed.
 */
error: string | null, 
/**
 * Check for new releases.
 */
check: boolean, 
/**
 * Install updates automatically.
 */
autoOn: boolean, 
/**
 * How the check connects: `tor` or `direct`.
 */
transport: string, 
/**
 * `windows`, `mac` or `deb`; none for an install that updates by hand.
 */
install: string | null, 
/**
 * This build trusts the end to end tests' key.
 */
testFeed: boolean, 
/**
 * The short label of the tab bar's indicator, or none.
 */
label: string | null, 
/**
 * `quiet`, `warning` or `red`.
 */
tone: string, 
/**
 * The state's sentence.
 */
headline: string, 
/**
 * The lines under it.
 */
details: Array<string>, 
/**
 * The buttons to show, by name: `Check now`, `Update now`,
 * `Install now`, `Try again`.
 */
buttons: Array<string>, 
/**
 * A red banner for every screen, while a red state lasts.
 */
banner: string | null, 
/**
 * Automatic updates, where this install updates by itself.
 */
auto: AutoView | null, 
/**
 * The updater's last result, until it is closed or 3 days pass.
 */
result: ResultView | null, 
/**
 * What's new, once after an update.
 */
whatsNew: WhatsNewView | null, 
/**
 * What leaves this computer for updates, in a few sentences.
 */
leaves: string, };

/**
 * Which kind of API a company has.
 */
export type UpstreamKind = "openai" | "anthropic" | "google" | "openai-compatible";

/**
 * A chosen model, as the page shows it.
 */
export type UpstreamModelView = { 
/**
 * The ID in `/v1/models`, such as `openai/gpt-4o`.
 */
id: string, 
/**
 * The name at the company, such as `gpt-4o`.
 */
name: string, vision: boolean, 
/**
 * The company's list no longer holds it. It stays chosen until the
 * person unticks it.
 */
retired: boolean, };

/**
 * `POST /ai/v1/upstreams` and `GET /ai/v1/upstreams/{id}/available`: the
 * company, and the models its list holds.
 */
export type UpstreamModelsReply = { upstream: UpstreamView, available: Array<AvailableModel>, };

/**
 * One added company, as the page shows it. Never the key.
 */
export type UpstreamView = { 
/**
 * The prefix of its models' IDs, such as `openai`.
 */
id: string, kind: UpstreamKind, name: string, baseUrl: string, models: Array<UpstreamModelView>, 
/**
 * The models its list holds that weren't in it when the person last
 * opened Choose models.
 */
newModels: Array<string>, 
/**
 * Unix seconds of the list last read, null before the first read.
 */
listedAt: number | null, 
/**
 * What the last check found.
 */
key: "unchecked" | "accepted" | "refused" | "unknown" | "missing", keyDetail: string | null, 
/**
 * Unix seconds of the last check, null before one since the start.
 */
checkedAt: number | null, addedAt: number, };

/**
 * `GET /ai/v1/upstreams`.
 */
export type UpstreamsReply = { data: Array<UpstreamView>, kinds: Array<KindView>, };

export type Virtualization = { 
/**
 * Linux KVM is usable, which Firecracker needs.
 */
kvm: boolean, 
/**
 * macOS's Virtualization framework is available.
 */
apple_virtualization: boolean, 
/**
 * Windows Hyper-V is available.
 */
hyper_v: boolean, 
/**
 * Windows Hypervisor Platform is turned on, which OpenVMM runs each
 * session's VM through.
 */
hypervisor_platform: boolean, };

/**
 * `POST /ai/v1/vm/sessions/{id}/wake`. Without a generation, the one the
 * session sleeps as.
 */
export type WakeBody = { generation?: number, };

/**
 * What one wake did.
 */
export type WakeInfo = { generation: number, 
/**
 * From the call to the moment the session's processes ran again.
 */
tookMs: number, 
/**
 * What the guest said didn't take, such as a reseed its image has no
 * tool for. Empty when everything did.
 */
notes: string, };

/**
 * What's new after an update: shown once.
 */
export type WhatsNewView = { 
/**
 * The release that runs now.
 */
version: string, 
/**
 * Its full notes, checked against the list, or else the summary.
 */
notes: string, 
/**
 * Whether `notes` is the full `NOTES.md` (Markdown) or the summary.
 */
full: boolean, 
/**
 * Its notes on 6529.io.
 */
url: string, };

/**
 * Whom this computer serves on the network.
 */
export type Whom = { 
/**
 * Serve only requesters that prove their account.
 */
requireAccount: boolean, 
/**
 * Serve only these accounts, wallet addresses. A list sets
 * `requireAccount` too.
 */
allowAccounts: Array<string>, };
