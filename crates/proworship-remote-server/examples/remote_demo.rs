//! Task #21 demo: binds the real "REMOTE" port (5510, matching this machine's actual
//! `settings.json` `ports.remote` value) on `0.0.0.0` - genuinely LAN-reachable, not just
//! localhost - serving a minimal real Remote control page with live WebSocket push.

#[tokio::main]
async fn main() {
    let pin = proworship_remote_server::generate_pin();
    let hub = proworship_remote_server::Hub::demo(5, &pin);
    let addr: std::net::SocketAddr = "0.0.0.0:5510".parse().unwrap();
    println!("FreeShow Remote demo listening on http://{addr} (and any LAN address on this machine) - PIN {pin}");
    proworship_remote_server::serve(addr, hub)
        .await
        .expect("serve");
}
