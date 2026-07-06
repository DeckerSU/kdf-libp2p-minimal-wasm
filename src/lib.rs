mod healthcheck;
mod transport;

use futures::channel::mpsc;
use futures::StreamExt;
use libp2p::gossipsub::{self, IdentTopic, MessageId, TopicHash, ValidationMode};
use libp2p::ping;
use libp2p::swarm::{keep_alive, NetworkBehaviour, SwarmEvent};
use libp2p::{identity, Multiaddr, PeerId};
use log::{info, warn};
use serde_json::json;
use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use wasm_bindgen::prelude::*;

use healthcheck::{peer_healthcheck_topic, HealthcheckMessage};

/// Same value as KDF's `MAX_BUFFER_SIZE` (mm2_p2p) and the native
/// kdf-libp2p-minimal.
const MAX_BUFFER_SIZE: usize = 1024 * 1024 - 100;

#[derive(NetworkBehaviour)]
struct Behaviour {
    gossipsub: gossipsub::Behaviour,
    ping: ping::Behaviour,
    keep_alive: keep_alive::Behaviour,
}

enum Cmd {
    Dial(String),
}

thread_local! {
    static CMD_TX: RefCell<Option<mpsc::UnboundedSender<Cmd>>> = RefCell::new(None);
    // Identity of the running node; Test KDP must sign with exactly this key.
    static NODE_KEYPAIR: RefCell<Option<identity::Keypair>> = RefCell::new(None);
}

#[wasm_bindgen(start)]
pub fn init() {
    console_error_panic_hook::set_once();
    let _ = console_log::init_with_level(log::Level::Info);
}

/// Parse the hex seed from the form, or generate a random one when empty.
fn resolve_seed(seed_hex: Option<&str>) -> Result<[u8; 32], String> {
    match seed_hex.filter(|s| !s.trim().is_empty()) {
        Some(h) => {
            let bytes = hex::decode(h.trim())
                .map_err(|e| format!("invalid hex in seed: {e}"))?;
            bytes
                .try_into()
                .map_err(|_| "seed must be exactly 32 bytes (64 hex chars)".to_string())
        }
        None => {
            let mut buf = [0u8; 32];
            getrandom::getrandom(&mut buf)
                .map_err(|e| format!("getrandom failed: {e}"))?;
            info!("Generated random seed: {}", hex::encode(buf));
            Ok(buf)
        }
    }
}

fn keypair_from_seed(seed: [u8; 32]) -> Result<identity::Keypair, String> {
    let secret = identity::ed25519::SecretKey::try_from_bytes(&mut seed.clone())
        .map_err(|e| format!("invalid ed25519 seed: {e}"))?;
    let ed_kp = identity::ed25519::Keypair::from(secret);
    Ok(identity::Keypair::from(ed_kp))
}

fn build_keypair(seed_hex: Option<&str>) -> Result<identity::Keypair, String> {
    keypair_from_seed(resolve_seed(seed_hex)?)
}

fn build_gossipsub(local_peer_id: PeerId) -> gossipsub::Behaviour {
    let message_id_fn = |message: &gossipsub::Message| {
        let mut s = DefaultHasher::new();
        message.data.hash(&mut s);
        message.sequence_number.hash(&mut s);
        MessageId(s.finish().to_be_bytes().to_vec())
    };

    let config = gossipsub::ConfigBuilder::default()
        .message_id_fn(message_id_fn)
        .mesh_n_low(2)
        .mesh_n(4)
        .mesh_n_high(6)
        .validate_messages()
        .validation_mode(ValidationMode::Permissive)
        .max_transmit_size(MAX_BUFFER_SIZE)
        .build()
        .expect("valid gossipsub config");

    gossipsub::Behaviour::new(
        gossipsub::MessageAuthenticity::Author(local_peer_id),
        config,
    )
    .expect("gossipsub behaviour")
}

/// Send a JSON event to the JS callback (the UI parses and renders it).
fn emit(cb: &js_sys::Function, event: serde_json::Value) {
    let _ = cb.call1(&JsValue::NULL, &JsValue::from_str(&event.to_string()));
}

/// Derive the PeerId for a given hex seed without starting the node
/// (used by the UI to preview identity).
#[wasm_bindgen]
pub fn peer_id_from_seed(seed_hex: &str) -> Result<String, JsValue> {
    let kp = build_keypair(Some(seed_hex)).map_err(|e| JsValue::from_str(&e))?;
    Ok(PeerId::from(kp.public()).to_string())
}

/// Build a komodo-defi-proxy `X-Auth-Payload` header value, reproducing
/// `ProxySign::sign` / `RawMessage::encode` from KDF's `proxy_signature`
/// crate (and gasfree_real_test.py):
///   "Encoded Message for KDP\n"
///   + protobuf-encoded public key + uri + body_size (u64 LE) + expires_at (i64 LE),
/// Ed25519-signed, expires in 10 seconds.
#[wasm_bindgen]
pub fn gasfree_auth_payload(
    seed_hex: Option<String>,
    uri: String,
    body_size: u32,
) -> Result<String, JsValue> {
    const PREFIX: &[u8] = b"Encoded Message for KDP\n";
    const EXPIRES_IN_SECONDS: i64 = 10;

    // Prefer the running node's keypair so the request carries the same
    // PeerId the node started with; fall back to the form seed (or a fresh
    // random key) when the node has not been started yet.
    let node_keypair = NODE_KEYPAIR.with(|kp| kp.borrow().clone());
    let keypair = match node_keypair {
        Some(kp) => kp,
        None => build_keypair(seed_hex.as_deref()).map_err(|e| JsValue::from_str(&e))?,
    };
    let public_key_encoded = keypair.public().encode_protobuf();
    let peer_id = PeerId::from(keypair.public()).to_string();
    let body_size = body_size as u64;
    let expires_at = (js_sys::Date::now() / 1000.0) as i64 + EXPIRES_IN_SECONDS;

    let mut raw = PREFIX.to_vec();
    raw.extend_from_slice(&public_key_encoded);
    raw.extend_from_slice(uri.as_bytes());
    raw.extend_from_slice(&body_size.to_le_bytes());
    raw.extend_from_slice(&expires_at.to_le_bytes());

    let signature = keypair
        .sign(&raw)
        .map_err(|e| JsValue::from_str(&format!("signing failed: {e}")))?;

    Ok(json!({
        "signature_bytes": signature,
        "address": peer_id,
        "raw_message": {
            "uri": uri,
            "body_size": body_size,
            "public_key_encoded": public_key_encoded,
            "expires_at": expires_at,
        },
    })
    .to_string())
}

/// Dial an extra multiaddr (or redial a seed) while the node is running.
#[wasm_bindgen]
pub fn dial_addr(addr: String) -> Result<(), JsValue> {
    CMD_TX.with(|tx| {
        let tx = tx.borrow();
        let tx = tx
            .as_ref()
            .ok_or_else(|| JsValue::from_str("node is not running"))?;
        tx.unbounded_send(Cmd::Dial(addr))
            .map_err(|e| JsValue::from_str(&e.to_string()))
    })
}

/// Start the node. `bootstrap` is a JS array of multiaddr strings, e.g.
/// "/dns/seed03.kmdefi.net/tcp/32336/wss". `on_event` receives JSON strings.
/// Returns our PeerId.
#[wasm_bindgen]
pub fn start_node(
    seed_hex: Option<String>,
    bootstrap: js_sys::Array,
    on_event: js_sys::Function,
) -> Result<String, JsValue> {
    let seed = resolve_seed(seed_hex.as_deref()).map_err(|e| JsValue::from_str(&e))?;
    let keypair = keypair_from_seed(seed).map_err(|e| JsValue::from_str(&e))?;
    let local_peer_id = PeerId::from(keypair.public());
    info!("PeerId: {local_peer_id}");
    NODE_KEYPAIR.with(|kp| *kp.borrow_mut() = Some(keypair.clone()));

    let bootstrap: Vec<String> = bootstrap
        .iter()
        .filter_map(|v| v.as_string())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    // Validate the addresses up-front so bad input fails synchronously.
    let mut dial_addrs = Vec::with_capacity(bootstrap.len());
    for addr in &bootstrap {
        let ma: Multiaddr = addr
            .parse()
            .map_err(|e| JsValue::from_str(&format!("bad multiaddr {addr}: {e}")))?;
        dial_addrs.push(ma);
    }

    let transport = transport::build_transport(&keypair);
    let behaviour = Behaviour {
        gossipsub: build_gossipsub(local_peer_id),
        ping: ping::Behaviour::new(ping::Config::new()),
        keep_alive: keep_alive::Behaviour,
    };

    // Browser tasks are spawned via wasm_bindgen_futures::spawn_local,
    // the same executor a real KDF wasm node ends up on.
    let mut swarm = libp2p::swarm::SwarmBuilder::with_wasm_executor(
        transport,
        behaviour,
        local_peer_id,
    )
    .build();

    let my_topic = peer_healthcheck_topic(&local_peer_id);
    info!("Subscribing to topic: {my_topic}");
    swarm
        .behaviour_mut()
        .gossipsub
        .subscribe(&IdentTopic::new(&my_topic))
        .map_err(|e| JsValue::from_str(&format!("subscribe failed: {e:?}")))?;

    emit(
        &on_event,
        json!({
            "type": "started",
            "peer_id": local_peer_id.to_string(),
            "topic": my_topic,
            // Echo the effective seed so the UI can show it when it was
            // randomly generated (and Test KDP visibly matches the node).
            "seed_hex": hex::encode(seed),
        }),
    );

    for addr in &dial_addrs {
        info!("Dialing {addr}");
        emit(&on_event, json!({ "type": "dialing", "addr": addr.to_string() }));
        if let Err(e) = swarm.dial(addr.clone()) {
            warn!("Dial {addr} failed: {e}");
            emit(
                &on_event,
                json!({ "type": "dial_error", "addr": addr.to_string(), "error": e.to_string() }),
            );
        }
    }

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded::<Cmd>();
    CMD_TX.with(|tx| *tx.borrow_mut() = Some(cmd_tx));

    let keypair_for_loop = keypair;
    wasm_bindgen_futures::spawn_local(async move {
        info!("Entering event loop...");
        loop {
            futures::select! {
                cmd = cmd_rx.next() => {
                    if let Some(Cmd::Dial(addr)) = cmd {
                        match addr.parse::<Multiaddr>() {
                            Ok(ma) => {
                                emit(&on_event, json!({ "type": "dialing", "addr": addr }));
                                if let Err(e) = swarm.dial(ma) {
                                    emit(&on_event, json!({ "type": "dial_error", "addr": addr, "error": e.to_string() }));
                                }
                            }
                            Err(e) => {
                                emit(&on_event, json!({ "type": "dial_error", "addr": addr, "error": e.to_string() }));
                            }
                        }
                    }
                }
                event = swarm.select_next_some() => {
                    handle_swarm_event(&mut swarm, event, &keypair_for_loop, &on_event);
                }
            }
        }
    });

    Ok(local_peer_id.to_string())
}

fn handle_swarm_event(
    swarm: &mut libp2p::Swarm<Behaviour>,
    event: SwarmEvent<BehaviourEvent, impl std::fmt::Debug>,
    keypair: &identity::Keypair,
    on_event: &js_sys::Function,
) {
    match event {
        SwarmEvent::Behaviour(BehaviourEvent::Gossipsub(gossipsub::Event::Message {
            message,
            propagation_source,
            message_id,
        })) => {
            let topic = message.topic.to_string();
            if !topic.starts_with("hcheck/") {
                return;
            }

            info!("Healthcheck message on {topic} from {propagation_source} (id={message_id})");

            let _ = swarm
                .behaviour_mut()
                .gossipsub
                .report_message_validation_result(
                    &message_id,
                    &propagation_source,
                    gossipsub::MessageAcceptance::Accept,
                );

            let hc = match HealthcheckMessage::decode(&message.data) {
                Ok(m) => m,
                Err(e) => {
                    warn!("Failed to decode healthcheck: {e}");
                    emit(
                        on_event,
                        json!({ "type": "hcheck_decode_error", "topic": topic, "error": e.to_string() }),
                    );
                    return;
                }
            };

            if !hc.should_reply() {
                info!("Received healthcheck reply (is_a_reply=true), ignoring");
                emit(
                    on_event,
                    json!({
                        "type": "hcheck_reply_received",
                        "topic": topic,
                        "from": hc.sender_peer_id().map(|p| p.to_string()),
                    }),
                );
                return;
            }

            let sender = match hc.sender_peer_id() {
                Some(p) => p,
                None => {
                    warn!("Cannot decode sender public key");
                    return;
                }
            };

            info!("Replying to healthcheck from {sender}");
            emit(
                on_event,
                json!({
                    "type": "hcheck_request",
                    "topic": topic,
                    "from": sender.to_string(),
                    "via": propagation_source.to_string(),
                    "expires_at_secs": hc.data.expires_at_secs,
                }),
            );

            let reply = match HealthcheckMessage::generate_reply(keypair) {
                Ok(r) => r,
                Err(e) => {
                    warn!("Failed to generate reply: {e}");
                    return;
                }
            };

            let reply_bytes = match reply.encode() {
                Ok(b) => b,
                Err(e) => {
                    warn!("Failed to encode reply: {e}");
                    return;
                }
            };

            let reply_topic = peer_healthcheck_topic(&sender);
            info!("Publishing reply to {reply_topic}");

            match swarm
                .behaviour_mut()
                .gossipsub
                .publish(TopicHash::from_raw(reply_topic.clone()), reply_bytes)
            {
                Ok(_) => emit(
                    on_event,
                    json!({ "type": "hcheck_reply_sent", "topic": reply_topic, "to": sender.to_string() }),
                ),
                Err(e) => {
                    warn!("Publish reply failed: {e:?}");
                    emit(
                        on_event,
                        json!({ "type": "hcheck_reply_error", "topic": reply_topic, "error": format!("{e:?}") }),
                    );
                }
            }
        }

        SwarmEvent::Behaviour(BehaviourEvent::Gossipsub(gossipsub::Event::Subscribed {
            peer_id,
            topic,
        })) => {
            info!("Peer {peer_id} subscribed to {topic}");
            emit(
                on_event,
                json!({ "type": "subscribed", "peer": peer_id.to_string(), "topic": topic.to_string() }),
            );
        }

        SwarmEvent::Behaviour(BehaviourEvent::Ping(ping::Event { peer, result, .. })) => {
            if let Ok(rtt) = result {
                emit(
                    on_event,
                    json!({ "type": "ping", "peer": peer.to_string(), "rtt_ms": rtt.as_millis() as u64 }),
                );
            }
        }

        SwarmEvent::ConnectionEstablished {
            peer_id, endpoint, ..
        } => {
            let addr = endpoint.get_remote_address().to_string();
            info!("Connected to {peer_id} via {addr}");
            emit(
                on_event,
                json!({
                    "type": "connected",
                    "peer": peer_id.to_string(),
                    "addr": addr,
                    "connected_count": swarm.connected_peers().count(),
                }),
            );
        }

        SwarmEvent::ConnectionClosed { peer_id, cause, .. } => {
            info!("Disconnected from {peer_id}: {cause:?}");
            emit(
                on_event,
                json!({
                    "type": "disconnected",
                    "peer": peer_id.to_string(),
                    "cause": format!("{cause:?}"),
                    "connected_count": swarm.connected_peers().count(),
                }),
            );
        }

        SwarmEvent::OutgoingConnectionError { error, peer_id, .. } => {
            warn!("Outgoing connection error: {error}");
            emit(
                on_event,
                json!({
                    "type": "connection_error",
                    "peer": peer_id.map(|p| p.to_string()),
                    "error": error.to_string(),
                }),
            );
        }

        SwarmEvent::Behaviour(BehaviourEvent::Gossipsub(
            gossipsub::Event::GossipsubNotSupported { peer_id },
        )) => {
            warn!("Peer {peer_id} does not support gossipsub");
            emit(
                on_event,
                json!({ "type": "gossipsub_not_supported", "peer": peer_id.to_string() }),
            );
        }

        _ => {}
    }
}
