//! Plays the phone's end of the tunnel in tests: what connects to its port on
//! this PC comes out at the PC with the given id.
//! far-phone <pc id> <relay url> [relay]   ("relay": never go direct)

use iroh::endpoint::{presets, Connection};
use iroh::{Endpoint, EndpointAddr, RelayUrl};
use tokio::io::{copy, AsyncWriteExt};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut b = Endpoint::builder(presets::N0);
    if args.get(2).is_some_and(|a| a == "relay") {
        b = b.clear_ip_transports();
    }
    let ep = b.bind().await.unwrap();
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap();
    println!("{} {}", ep.id(), port.local_addr().unwrap().port());
    let pc = EndpointAddr::new(args[0].parse().unwrap()).with_relay_url(args[1].parse::<RelayUrl>().unwrap());
    let mut conn: Option<Connection> = None;
    loop {
        let (mut tcp, _) = port.accept().await.unwrap();
        let _ = tcp.set_nodelay(true);
        if conn.as_ref().is_none_or(|c| c.close_reason().is_some()) {
            conn = ep.connect(pc.clone(), b"reach/1").await.ok();
        }
        let Some(c) = conn.clone() else { continue };
        tokio::spawn(async move {
            let Ok((mut to, mut from)) = c.open_bi().await else { return };
            let (mut r, mut w) = tcp.split();
            let up = async {
                let _ = copy(&mut r, &mut to).await;
                let _ = to.shutdown().await;
            };
            let down = async {
                let _ = copy(&mut from, &mut w).await;
                let _ = w.shutdown().await;
            };
            tokio::join!(up, down);
        });
    }
}
