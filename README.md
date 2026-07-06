# kdf-libp2p-minimal-wasm

Browser (WebAssembly) version of [`kdf-libp2p-minimal`](../kdf-libp2p-minimal):
a minimal libp2p node compatible with the Komodo DeFi Framework (KDF) P2P
network. It connects to KDF seed nodes over **secure WebSockets (WSS)**,
subscribes to its own `hcheck/<PeerId>` gossipsub topic and answers incoming
healthcheck requests exactly like a real KDF wasm node.

The page shows:

- our PeerId (derived from `ED25519_SEED_HEX`, or random),
- live connection state / list of connected peers with ping RTT,
- an event log with incoming `hcheck/*` requests and the signed replies we
  publish back.

## How it mirrors KDF

Everything network-facing is copied from the KDF sources
(`mm2src/mm2_p2p`), so the node is wire-compatible with real peers:

| Aspect | Source in KDF |
|---|---|
| libp2p fork/tag | `KomodoPlatform/rust-libp2p`, tag `k-0.52.12` (same as KDF's workspace `Cargo.toml`) |
| wasm transport | `wasm_ext::ffi::websocket_transport()` → noise → yamux (V1 upgrade, 20 s timeout, 256 streams) — the wasm32 branch of `build_dns_ws_transport` + `upgrade_transport` in `behaviours/atomicdex.rs` |
| gossipsub config | same `message_id_fn`, `mesh_n_low/n/n_high = 2/4/6` (light node values), `ValidationMode::Permissive`, `validate_messages`, `max_transmit_size = 1 MB − 100` |
| identity | Ed25519 keypair from a 32-byte seed, as `generate_ed25519_keypair` |
| healthcheck | `HealthcheckMessage` / `HealthcheckData` msgpack layout from `lp_healthcheck.rs`, incl. the `deserialize_bytes` 1..=512 byte rule and signed replies with 10 s expiration |
| addresses | `/dns/<host>/tcp/<wss_port>/wss`, as `relay_address.rs` builds them for wasm |

Network: **netid 6133**. Port formula (`lp_ports` in `lp_network.rs`):
`other = (netid/10)*40 + 7783 + netid%10` → for 6133: TCP `32326`,
**WSS `32336`**. The default bootstrap list is the same four seed hosts the
native version uses, on the WSS port (all four have valid Let's Encrypt
certificates, so a browser can connect directly).

A browser cannot open raw TCP connections, so only `/ws` and `/wss`
multiaddrs work (that is also the only transport a real KDF wasm node has).
Plain `/ws` is possible toward `localhost`; remote peers need `/wss` with a
valid TLS certificate.

## Prerequisites

- Rust with the wasm target:

  ```sh
  rustup target add wasm32-unknown-unknown
  ```

- [`wasm-pack`](https://rustwasm.github.io/wasm-pack/):

  ```sh
  cargo install wasm-pack
  # or: curl https://rustwasm.github.io/wasm-pack/installer/init.sh -sSf | sh
  ```

- Any static HTTP server for `www/` (`python3 -m http.server` is enough).
  Opening `index.html` via `file://` will **not** work — ES modules and wasm
  require HTTP.

## Build

```sh
cd kdf-libp2p-minimal-wasm
./build.sh            # release build (recommended)
./build.sh --dev      # faster compile, bigger .wasm
```

or manually:

```sh
wasm-pack build --release --target web --out-dir www/pkg
```

This compiles the crate to `wasm32-unknown-unknown`, runs `wasm-bindgen`
(including the `websockets.js` transport shim that ships inside the libp2p
fork) and puts the JS/wasm bundle into `www/pkg/`. After that `www/` is a
self-contained static application, ready to deploy to any web server.

> **Note:** `Cargo.lock` is committed on purpose: it pins `yamux` to `0.13.1`
> (the version KDF itself locks). Newer `yamux 0.13.x` pulls `rand 0.9` /
> `getrandom 0.3`, which does not build for `wasm32-unknown-unknown` without
> extra RUSTFLAGS. If you ever regenerate the lockfile, re-pin with:
>
> ```sh
> cargo update -p yamux@0.13.10 --precise 0.13.1
> ```

## Run

```sh
cd www
python3 -m http.server 8000
```

Open <http://localhost:8000> in a browser, then:

1. Optionally paste a 32-byte hex seed into **ED25519_SEED_HEX** (the PeerId
   preview updates as you type), or press **Random seed**, or leave the field
   empty for an in-memory random identity.
2. Adjust the bootstrap multiaddr list if needed.
3. Press **Start node**.

Within a few seconds the status badge should turn green
(`connected (N peers)`) and the peers table fills with seed nodes and ping
RTTs. The browser devtools console additionally shows libp2p `log` output.

## Test KDP button

The **Test KDP** button (bottom-right of the setup panel) sends
`GET https://quicknode.gleec.com/gasfree/tron/api/v1/config/provider/all`
through komodo-defi-proxy with a signed `X-Auth-Payload` header, built
exactly like KDF's `proxy_signature` crate (`ProxySign::sign` /
`RawMessage::encode`) and the `gasfree_real_test.py` reference script:
`"Encoded Message for KDP\n" + protobuf public key + uri + body_size (u64 LE)
+ expires_at (i64 LE)`, Ed25519-signed, 10 s expiry.

Signing identity: once the node is started, the button **always signs with
the running node's keypair**, so the request carries the same PeerId the node
connected with (even when the seed was generated randomly at start; the
generated seed is also echoed back into the form). Before the node is
started, it signs with the seed from the form (empty = fresh random key).

On HTTP 200 it shows the first provider address from the response
(`data.providers[0].address`); otherwise the HTTP status code. A 401 usually
means the PeerId is not registered as Trusted on the proxy — the payload
crypto was verified byte-identical to the Python script, so registering the
seed's PeerId is enough to get 200.

## GitHub Pages

`.github/workflows/deploy-pages.yml` builds the app on every push to `main`
and publishes `www/` to GitHub Pages (project site,
`https://<user>.github.io/kdf-libp2p-minimal-wasm/`). One-time setup in the
repository: **Settings → Pages → Source: GitHub Actions**. The page is served
over HTTPS and all default bootstrap addresses are `wss://`, so no
mixed-content issues.

## Testing the healthcheck

From any machine with a running KDF node on netid 6133, ask it to healthcheck
the browser peer (use the PeerId shown on the page):

```sh
curl -s http://127.0.0.1:7783 -d '{
  "userpass": "<RPC password>",
  "method": "peer_connection_healthcheck",
  "mmrpc": "2.0",
  "params": { "peer_address": "<PeerId from the page>" }
}'
```

Expected result: `{"mmrpc":"2.0","result":true,...}` on the KDF side, and in
the browser log:

```
HEALTHCHECK REQUEST on hcheck/<our peer id> from <sender> (via <relay>)
HEALTHCHECK REPLY sent to <sender> on hcheck/<sender>
```

The reply is msgpack-encoded and Ed25519-signed exactly like
`HealthcheckMessage::generate_or_use_cached_reply` output in KDF, so the
requesting node accepts it and its RPC returns `true`.

## Files

- `src/lib.rs` — wasm entry points (`start_node`, `dial_addr`,
  `peer_id_from_seed`), behaviour (gossipsub + ping + keep_alive), swarm event
  loop mirroring the native `main.rs`.
- `src/transport.rs` — browser WebSocket transport (KDF wasm32 transport
  branch).
- `src/healthcheck.rs` — `HealthcheckMessage` copy from the native version
  (browser clock via `js_sys::Date` instead of `chrono`).
- `www/index.html` — self-contained UI (form, peer table, event log).
- `www/autotest.html` — headless-test page: auto-starts a node with a random
  seed and reports every event back to the HTTP server as `GET /evt?d=...`
  (so they can be read from the server's access log; used for automated
  verification, harmless to deploy).
- `www/pkg/` — build output (generated by `build.sh` / `wasm-pack`).
- `build.sh` — one-shot build script producing a deploy-ready `www/`.

## Troubleshooting

- **`start failed` / nothing connects** — check the devtools console. A WSS
  handshake that fails TLS or is blocked by an extension shows up there, not
  in the page log.
- **`dial ... failed: Address not supported`** — the multiaddr has no
  `/ws`/`/wss` suffix; a browser cannot dial plain `/tcp`.
- **Mixed-content errors** — if you serve the page over HTTPS, all `/ws`
  (non-TLS) dials except to `localhost` are forbidden by the browser.
- **Seeds connect but healthcheck never arrives** — in the KDF gossipsub fork
  relays only forward messages to peers that added them to their *relay mesh*,
  and that mesh is maintained on a 10 s ticker (one relay added per tick).
  Give both sides ~10–30 s after connecting before the first healthcheck.

## FAQ

See [FAQ.md](FAQ.md) — e.g. what `from X (via Y)` in the healthcheck log
means and which fields the gossipsub `Message` event carries.

## License

[MIT](LICENSE)

## Verified

This exact setup was verified end-to-end on 2026-07-06: the wasm node running
in headless Chrome connected to all four netid 6133 seeds over WSS
(ping RTT 25–95 ms), received a healthcheck request published by a native
KDF-compatible peer and its signed reply was accepted by the requester.
