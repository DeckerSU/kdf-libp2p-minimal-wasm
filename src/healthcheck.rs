use libp2p::identity::{self, PublicKey};
use libp2p::PeerId;
use serde::{Deserialize, Serialize};

const HEALTHCHECK_EXP_SECS: u64 = 10;

/// Mirrors `HealthcheckMessage` from KDF's `lp_healthcheck.rs`.
/// Fields are serialized as a msgpack array in declaration order.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthcheckMessage {
    #[serde(deserialize_with = "deserialize_bytes")]
    pub signature: Vec<u8>,
    pub data: HealthcheckData,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthcheckData {
    #[serde(deserialize_with = "deserialize_bytes")]
    pub sender_public_key: Vec<u8>,
    pub expires_at_secs: u64,
    pub is_a_reply: bool,
}

/// Current unix time in seconds, via the browser clock
/// (KDF wasm uses js Date through `common::get_utc_timestamp` as well).
fn now_secs() -> u64 {
    (js_sys::Date::now() / 1000.0) as u64
}

impl HealthcheckMessage {
    pub fn decode(bytes: &[u8]) -> Result<Self, rmp_serde::decode::Error> {
        rmp_serde::from_slice(bytes)
    }

    pub fn encode(&self) -> Result<Vec<u8>, rmp_serde::encode::Error> {
        rmp_serde::to_vec(self)
    }

    /// Build a signed healthcheck reply (`is_a_reply = true`).
    pub fn generate_reply(
        keypair: &identity::Keypair,
    ) -> Result<Self, String> {
        let sender_public_key = keypair.public().encode_protobuf();
        let data = HealthcheckData {
            sender_public_key,
            expires_at_secs: now_secs() + HEALTHCHECK_EXP_SECS,
            is_a_reply: true,
        };

        let encoded_data =
            rmp_serde::to_vec(&data).map_err(|e| e.to_string())?;
        let signature = keypair
            .sign(&encoded_data)
            .map_err(|e| e.to_string())?;

        Ok(Self { signature, data })
    }

    /// Return true when the incoming message is a request (not a reply)
    /// and therefore we should answer it.
    pub fn should_reply(&self) -> bool {
        !self.data.is_a_reply
    }

    /// Derive the sender's PeerId from the embedded public key.
    pub fn sender_peer_id(&self) -> Option<PeerId> {
        PublicKey::try_decode_protobuf(&self.data.sender_public_key)
            .ok()
            .map(|pk| pk.to_peer_id())
    }
}

/// Construct the gossipsub topic string for a peer's healthcheck channel.
pub fn peer_healthcheck_topic(peer_id: &PeerId) -> String {
    format!("hcheck/{}", peer_id)
}

/// Custom deserializer matching KDF's `deserialize_bytes`:
/// accepts a msgpack sequence of u8 values, 1..=512 bytes.
fn deserialize_bytes<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct ByteVisitor;

    impl<'de> serde::de::Visitor<'de> for ByteVisitor {
        type Value = Vec<u8>;

        fn expecting(
            &self,
            f: &mut std::fmt::Formatter,
        ) -> std::fmt::Result {
            f.write_str("a non-empty byte array up to 512 bytes")
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Vec<u8>, A::Error>
        where
            A: serde::de::SeqAccess<'de>,
        {
            let mut buf = Vec::new();
            while let Some(byte) = seq.next_element()? {
                if buf.len() >= 512 {
                    return Err(serde::de::Error::invalid_length(
                        buf.len(),
                        &"max 512 bytes",
                    ));
                }
                buf.push(byte);
            }
            if buf.is_empty() {
                return Err(serde::de::Error::custom("empty bytes"));
            }
            Ok(buf)
        }
    }

    deserializer.deserialize_seq(ByteVisitor)
}
