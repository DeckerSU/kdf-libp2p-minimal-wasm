use libp2p::{
    core::{muxing::StreamMuxerBox, transport::Boxed, upgrade},
    identity, noise, yamux, PeerId, Transport,
};
use std::time::Duration;

/// Browser WebSocket transport, mirroring the wasm32 branch of
/// `build_dns_ws_transport` + `upgrade_transport` in KDF's
/// `mm2_p2p/src/behaviours/atomicdex.rs`:
/// wasm_ext websocket -> noise -> yamux, upgrade V1, 20s timeout.
pub fn build_transport(
    keypair: &identity::Keypair,
) -> Boxed<(PeerId, StreamMuxerBox)> {
    let noise_config =
        noise::Config::new(keypair).expect("noise static DH keypair");

    let websocket = libp2p::wasm_ext::ffi::websocket_transport();
    let transport = libp2p::wasm_ext::ExtTransport::new(websocket);

    let mut yamux_cfg = yamux::Config::default();
    yamux_cfg.set_max_num_streams(256);

    transport
        .upgrade(upgrade::Version::V1)
        .authenticate(noise_config)
        .multiplex(yamux_cfg)
        .timeout(Duration::from_secs(20))
        .map(|(peer, muxer), _| (peer, StreamMuxerBox::new(muxer)))
        .boxed()
}
