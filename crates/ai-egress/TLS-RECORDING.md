# Recording inside HTTPS

TLS recording lets the egress proxy read what a session sends and
receives over HTTPS, and record each request as it records plain HTTP.
A record holds the method, host, path, status, sizes and the SHA-256 of
each body. With `record_bodies` on, the bodies are kept under their
hashes. An audit can then check a session's work against the HTTPS
answers it read, as it can for plain HTTP. Replaying a session from its
records is not built.

The mode is off unless the requester's policy turns it on for a session
or for issued proxy credentials, and the provider's config can forbid
it. With it on, the provider sees the session's HTTPS in plain text, API
keys and passwords included. [SECURITY.md](../../SECURITY.md) lists who
can read that traffic, and what the mode's key would let a thief do.

## Turning it on

The requester's policy, `ClientPolicy` in `src/policy.rs`, has three
fields for the mode:

| Field | Default | What it does |
| --- | --- | --- |
| `record_tls` | `false` | Ends the client's TLS at the proxy and records each HTTPS request |
| `tls_passthrough` | `[]` | Host patterns whose HTTPS goes through a plain tunnel, as with the mode off |
| `tls_unrecordable` | `"refuse"` | `"refuse"` or `"tunnel"`: what the proxy does with HTTPS it finds it can't read |

The proxy reads `record_tls` when the client registers: when a VM or
hosting session starts, or when `POST /ai/v1/egress/sessions` issues
credentials. Changing a registered client's policy changes neither the
mode nor its certificate authority. Registering the same ID again makes
a new authority.

The provider's `allow_tls_recording`, in `[offers.internet_access.policy]`
in the config, is `true` unless set. With `false`, the proxy refuses to
register a client whose policy has `record_tls`. Issuing such credentials
answers HTTP 403 with the code `tls_recording_forbidden`, and starting
such a session answers HTTP 400.

## The certificate authority

When a client with `record_tls` registers, the proxy makes a certificate
authority for that client alone, in `src/ca.rs`:

- an ECDSA P-256 key, and a self-signed certificate named "TLS recording
  for `<id>`", with `CA:true`, a path length of 0 and the key usage
  `keyCertSign` only;
- a random 16-byte serial number;
- valid from an hour before it is made, for clients whose clock runs
  behind, until 30 days after. A client that lasts longer gets
  certificates its tools refuse as expired, and needs registering again.

When the client's allowlist names hosts, and not `*`, the certificate
carries name constraints for those hosts. A DNS constraint covers a name
and every name under it, so `*.example.com` permits `example.com` too.
With no DNS name in the list, the constraints permit only `invalid`, and
with no IP address they exclude every address, since a kind of name left
out would be unconstrained. A client that checks name constraints, as
rustls, OpenSSL, Go and browsers do, refuses a certificate the key signs
for any other name. The constraints come from the allowlist at
registration: a host a wider allowlist lets through later can't be read,
and goes as `tls_unrecordable` says.

The key lives in the proxy's memory only. Nothing writes it to the data
folder, a log or an answer of the API; only the certificate leaves.
Ending the client's access drops the key: stopping or suspending the
session, `DELETE /ai/v1/egress/sessions/<id>`, or turning internet access
off. A TLS handshake that started before then holds the key until it has
its host's certificate. A service that stops loses every key with every
client's access.

For each host the client reaches, the proxy signs a certificate whose
only name is the host, as a DNS name or an IP address. It has the
extended key usage `serverAuth`, a random serial, and the authority's
end date. Every host's certificate has the same key, made with the
authority and kept in memory as its key is. Each host's certificate is
made at its first use and kept for the client's life, up to 4,096 hosts.
Past that the proxy forgets them all and makes each again.

## Getting the authority to the client

A gVisor session whose policy has `record_tls` gets the authority when
it starts, in `ai-host`'s `gvisor.rs`:

- `/etc/6529-ai/session-ca.crt` holds the authority's certificate, and
  `/etc/6529-ai/ca-bundle.crt` the roots the proxy checks sites against
  followed by the authority. The folder is mounted read-only.
- The bundle is also mounted read-only over the system's bundles, each
  one the image has as a regular file reached without a symlink:
  - `/etc/ssl/certs/ca-certificates.crt`, on Debian, Ubuntu and Alpine;
  - `/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem`, on Fedora and
    RHEL;
  - `/etc/ca-certificates/extracted/tls-ca-bundle.pem`, on Arch;
  - `/etc/ssl/ca-bundle.pem`, on openSUSE.

  The host would follow a symlink on its own filesystem, so a path with
  one is left alone. The image's own roots in those files are hidden
  while the session runs.
- `SSL_CERT_FILE`, `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE` and
  `GIT_SSL_CAINFO` point at the bundle, and `NODE_EXTRA_CA_CERTS` at the
  authority alone, unless the session's request sets them. Node adds that
  file to its roots; the others replace theirs.

A tool with a trust store of its own that reads none of these, as Java's
does, refuses the proxy's certificates. The Firecracker backend can't
install the authority, so the service refuses a Firecracker session with
`record_tls`.

Issued credentials carry the authority's certificate, PEM, in `tlsCa`,
once, as the password is. The Provider screen shows it under the
credentials, with Copy and Save, and how to install it. On Windows, curl
built with Schannel checks revocation, and the proxy's certificates name
no revocation list, so curl needs `--ssl-revoke-best-effort` beside
`--cacert`.

## A CONNECT under TLS recording

`src/tls.rs` takes a `CONNECT` once the provider's and the client's
policies have let it through:

1. A host on `tls_passthrough` goes through a plain tunnel. So does a
   host the proxy found it can't read before, or one the authority's
   name constraints don't cover, unless `tls_unrecordable` is `refuse`:
   then the proxy answers HTTP 403. A host whose certificate from the
   proxy the client refused before counts only under `tunnel`.
2. The proxy opens TLS to the site, offering HTTP/1.1 only, and checks
   the site's certificate against the operating system's roots, as for a
   credential route. A certificate that fails answers the `CONNECT` with
   HTTP 502, since the client can no longer see the site's own
   certificate. A site that asks for a client certificate gets none, and
   goes as step 1 says.
3. It answers 200 and reads the client's ClientHello without answering
   it. A server name other than the `CONNECT`'s host closes the tunnel,
   so a client can't reach one host under another's policy. A client
   that offers protocols by ALPN without HTTP/1.1, as an HTTP/2-only or
   gRPC client does, can't be read. Its ClientHello goes to the site over
   a new connection as a plain tunnel, or the tunnel closes.
4. It finishes the client's handshake with its certificate for the host,
   offering HTTP/1.1 only. A client that refuses the certificate with a
   TLS alert, as one that pins the site's certificate does, closes the
   tunnel, and the proxy remembers the host for the client's life.
5. It reads HTTP/1.1 inside, one request at a time, and sends each on
   over its connection to the site, which it opens again, checked as
   before, when the site closes it.

A request inside whose `Host` header, or absolute target, names another
host or port than the tunnel's gets HTTP 421 and a refused record. One
without a `Host` header gets the tunnel's. Each request is checked as a
plain HTTP request is: records writable, the provider's ports and hosts,
the client's allowlist and denylist, requests a minute and bytes a day.

HTTP/2 is never offered on either side. A WebSocket upgrade loses its
`Upgrade` header, as over plain HTTP through the proxy, so it fails. A
protocol other than HTTP inside TLS, such as IMAP on port 993, gets the
proxy's certificate and then fails. The tunnel closes when the client
sends something that isn't HTTP/1.1. When the server is the one that
speaks first, it closes once the proxy's `header_read_timeout` passes,
30 seconds in the service.

## What is recorded

| Record | Fields beside time, host, port, status and duration |
| --- | --- |
| Each request read inside TLS | `method`, `path` with the query, bytes each way, `request_sha256` and `response_sha256`, `bodies_kept`, and `tls: "recorded"` |
| The same, served through a credential route | Also `route` and `credential_sha256`, as for a plain route request |
| The `CONNECT` that carried them | `tls: "recorded"`, and the TLS bytes each way between the client and the proxy |
| A `CONNECT` tunneled unread | `tls: "tunneled"` and `tls_reason`, with the tunnel's bytes |
| A `CONNECT` refused unread | `refused`, and `tls_reason`, which the answer also carries in `x-6529-egress-tls-reason` |

A request's record lands when both its bodies are done, and the
`CONNECT`'s when its tunnel ends, so the requests inside come first in
the file. All of them go into the session's one chain. A `CONNECT` cut
before any request, by a bad ClientHello, a refused certificate or a
client that closed, says why in `cut`. One the client closed after TLS
without a request, or left without one until the header timeout, says
so in `tls_reason`; the host isn't marked.

The byte cap counts the bodies the proxy reads, as for plain HTTP, and
not the bytes of TLS or the headers. A record holds no header, so a
credential the session sends in a header isn't recorded. One it sends in
a body is kept with the body when `record_bodies` is on.

This is a request and its `CONNECT` from a run of the service on
Windows Server 2025, with curl through the proxy to `example.com`:

```json
{"seq":2,"prev":"16587fec591c6413915079d342f2b64f279bfe41e4b709b8f0ae353989f316d8","session":"e2e-tls","time_ms":1794669090004,"method":"GET","host":"example.com","port":443,"path":"/","tls":"recorded","status":200,"bytes_up":0,"bytes_down":577,"duration_ms":18,"request_sha256":"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855","response_sha256":"25ddf2c883e0d1958ea971d279a7e4f0fd446724ee3db7db19dadabd4a62e484","bodies_kept":true}
{"seq":3,"prev":"531df6272b1d5f9aaa74f60fb1ddd80f31d40d0aebd3a013a7376e7b09f130e2","session":"e2e-tls","time_ms":1794669089975,"method":"CONNECT","host":"example.com","port":443,"tls":"recorded","status":200,"bytes_up":659,"bytes_down":1979,"duration_ms":47,"bodies_kept":false}
```

## Credential routes over HTTPS

A credential route given to the client also serves an HTTPS request the
proxy reads. The route's base URL must have the request's host and port,
and the request's path must be the base URL's path or under it by whole
segments. The route with the longest base path wins. The proxy drops
whatever the session put where the secret goes, adds the secret, and
records the route and `credential_sha256` as for `http://<proxy>/<route>/`.
A path that would leave the base URL, `/v1/../admin` under a base of
`/v1`, gets HTTP 400 and no secret. A request outside every route's base
goes to the site as the session sent it.

## What can't be read

| Case | What the proxy does |
| --- | --- |
| A host on `tls_passthrough` | Tunnels it from the start |
| A site that asks for a client certificate | Learns it in its own handshake, marks the host, then refuses or tunnels |
| A client that refuses the proxy's certificate with an alert | Closes that tunnel. Under `tunnel`, later `CONNECT`s to the host go through unread; under `refuse`, the proxy goes on reading it |
| A client that checks the certificate after the handshake and closes | Notes it in `tls_reason`, without marking the host |
| A client that offers ALPN without HTTP/1.1 | Refuses or tunnels that `CONNECT`, without marking the host |
| A host the authority's name constraints don't cover | Refuses or tunnels it |

The proxy can't tell a client that pins a site's certificate from one
that lacks the authority: both refuse its certificate. Under `tunnel`, a
tool in the session without the authority makes the host go unread for
every tool, for the client's life; registering again starts over. Under
`refuse`, each refusal is recorded, and tools that trust the authority
go on being read. A site that asks for a client certificate it doesn't
need, as some TLS 1.2 servers do, is marked all the same.

## Tests

`tests/tls_recording.rs` runs the proxy against HTTPS servers on
loopback whose certificates rcgen makes at test time. The test's client
trusts only the session's authority, as an installed one. The tests
cover these cases:

- HTTPS recorded as plain HTTP is, bodies kept and hashed, two requests
  over one connection to the site, and the chain verified;
- the mode off, where HTTPS stays a tunnel with metadata only;
- a credential route serving HTTPS to its host, a path outside its base,
  and a path that climbs out. The test reads every file the proxy wrote
  for the secret, the proxy password and a private key;
- a client that pins the site's certificate, refused each time under
  `refuse` while a client with the authority is still read, then
  tunneled under `tunnel`, and a host on `tls_passthrough`;
- a site that wants a client certificate, refused and then tunneled with
  the client's own certificate;
- a site whose certificate fails the proxy's check;
- another host named in the ClientHello or a `Host` header, and a client
  that offers HTTP/2 only;
- a site that closes its connection between requests;
- a client that closes after TLS without a request, and one that waits
  for the server to speak first, closed after the header timeout;
- the authority dropped when access ends, a new one on registering again,
  and no private key in any file under the test's folder;
- a provider that forbids the mode, and an authority constrained to its
  allowlist.

`src/ca.rs` checks with rustls' own verifier that the name constraints
refuse a certificate for a host outside the allowlist. `ai-host` checks
the gVisor bundle's mounts and environment, and `ai-api` checks the
credentials' `tlsCa`, a session's authority reaching its backend, and
the 403.

The service has run on Windows Server 2025 with internet access on,
through issued credentials with `record_tls`, to `https://example.com/`:

- curl 8.19.0 with Schannel, trusting only `tlsCa` and with
  `--ssl-revoke-best-effort`; the records above came from that run;
- Node 24.16.0's `fetch`, with `NODE_EXTRA_CA_CERTS` naming `tlsCa`;
- Python's `urllib` with OpenSSL 3.0.16, with `SSL_CERT_FILE` naming the
  `tlsCa` of credentials whose allowlist was `example.com`, so the
  authority carried name constraints;
- the Provider screen, which issued credentials with the mode on and
  showed the certificate, at 390 pixels wide without sideways scrolling.

Each tool failed without the certificate. No gVisor session has run
with the authority installed.

## Costs

Each `CONNECT` the proxy reads makes two TLS handshakes in place of
none, and each body passes through the proxy's memory to be hashed. A
host's certificate is made once per client. Neither has been measured.
