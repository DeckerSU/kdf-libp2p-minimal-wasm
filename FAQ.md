# FAQ

## When the log says `HEALTHCHECK REQUEST ... from X (via Y)` — did the request pass through two nodes?

Example log line:

```
HEALTHCHECK REQUEST on hcheck/12D3KooWPSw... from 12D3KooWLC3... (via 12D3KooWEiE...)
```

Yes — **at least** two hops, but the exact number of intermediate nodes is
unknown. The two PeerIds come from completely different sources:

- **`from` (12D3KooWLC3...)** is taken from *inside the message itself*.
  `HealthcheckMessage` carries a `sender_public_key` field (the
  protobuf-encoded Ed25519 public key of the request author) inside the
  signed `HealthcheckData` structure. The app decodes that key and derives
  the PeerId from it (`hc.sender_peer_id()` in `src/lib.rs`). Because the
  Ed25519 signature covers this data, authorship cannot be forged without
  the author's private key. This is the **originator** of the request.

- **`via` (12D3KooWEiE...)** is *not* part of the message. It is
  `propagation_source` from the gossipsub `Message` event — a purely local,
  transport-level fact: "which of my *directly connected* peers handed me
  this message". In other words, the **last hop** of the route.

### Is the route contained in the message?

No. A gossipsub message carries **no route information at all** — no hop
list, no traceroute, no TTL trail. Only two points of the path are ever
known to the receiver:

```
12D3KooWLC3... (author) → [ ??? unknown number of relay hops ??? ] → 12D3KooWEiE... (last hop) → you
```

- If `from ≠ via` (the example above), the message travelled **at least**
  two hops: author → …relay(s)… → last-hop relay → you. It may have been
  more: the author could be connected to a different seed node, which
  forwarded the message across the relay mesh before it reached the relay
  you are connected to. Those intermediate hops are invisible.
- If `from == via`, the sender is directly connected to you. For the
  browser node this practically never happens: it cannot accept inbound
  connections and only dials out to seed nodes.

Deduplication is done by `message_id` (a hash of `data` +
`sequence_number`): if the same message arrives via two different relays,
gossipsub drops the duplicate and the app only sees the first copy — with
whichever `via` peer won the race.

### Why does the healthcheck carry the sender's key inside the payload?

KDF constructs its gossipsub behaviour with `MessageAuthenticity::Author`
and `ValidationMode::Permissive`, which means messages are **not signed at
the gossipsub level**. The only cryptographically trustworthy indication of
the author is therefore the Ed25519 signature inside `HealthcheckMessage`
itself. The reply is published to `hcheck/<PeerId>` derived from that
verified embedded key — never from transport metadata.

## What fields does the gossipsub `Message` event contain besides `propagation_source`?

The event (in the KomodoPlatform rust-libp2p fork `k-0.52.12`,
`protocols/gossipsub/src/behaviour.rs`) is:

```rust
Event::Message {
    /// The peer that forwarded us this message (the last hop, "via").
    propagation_source: PeerId,
    /// The MessageId of the message. The application references it when
    /// validating the message (report_message_validation_result), since
    /// this node is built with `.validate_messages()`.
    message_id: MessageId,
    /// The decompressed message itself.
    message: Message,
}
```

and the inner `Message` struct (`protocols/gossipsub/src/types.rs`):

```rust
pub struct Message {
    /// Id of the peer that published this message (the author as claimed
    /// by the gossipsub envelope). `Option` — may be absent depending on
    /// the publisher's MessageAuthenticity/anonymity settings. NOTE: with
    /// ValidationMode::Permissive this field is NOT cryptographically
    /// verified, which is why the app derives the sender from the signed
    /// healthcheck payload instead.
    pub source: Option<PeerId>,

    /// Content of the message. For `hcheck/*` topics this is the
    /// msgpack-encoded HealthcheckMessage.
    pub data: Vec<u8>,

    /// A random sequence number chosen by the publisher. Together with
    /// `data` it feeds the custom message_id_fn (hash of data +
    /// sequence_number) used for deduplication.
    pub sequence_number: Option<u64>,

    /// The topic this message belongs to, e.g. "hcheck/12D3KooW...".
    pub topic: TopicHash,
}
```

Other variants of the gossipsub `Event` enum, for completeness:

- `Subscribed { peer_id, topic }` — a remote peer subscribed to a topic
  (shown in the app's event log as `peer ... subscribed to ...`);
- `Unsubscribed { peer_id, topic }` — a remote peer unsubscribed;
- `GossipsubNotSupported { peer_id }` — a connected peer does not speak
  the gossipsub protocol at all.
