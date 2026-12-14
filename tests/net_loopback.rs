//! End-to-end loopback test over real UDP sockets (127.0.0.1):
//! client connects, HELLO/WELCOME/PEERLIST reliable exchange,
//! input client->host, snapshot host->client.

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use hop_squad::game::{Input, Phase, PlayerSnap, Snapshot};
use hop_squad::net::{
    decode_hello, decode_input, decode_peerlist, decode_snapshot, decode_welcome,
    encode_hello, encode_input, encode_peerlist, encode_snapshot, encode_welcome, ClientTransport,
    HostTransport, PeerInfo, MSG_HELLO,
};

#[test]
fn renet_loopback_input_and_snapshot() {
    let mut host = HostTransport::new("127.0.0.1:0".parse().unwrap()).unwrap();
    let host_addr = host.addr;
    assert_ne!(host_addr.port(), 0, "ephemeral port assigned");

    let client_id = 424242u64;
    let mut client = ClientTransport::connect(host_addr, client_id).unwrap();

    // The client's pre-bound listener, as advertised for host migration.
    let listen_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let listen_addr = listen_sock.local_addr().unwrap();

    let dt = Duration::from_millis(16);
    let deadline = Instant::now() + Duration::from_secs(15);

    let mut got_welcome = false;
    let mut got_peerlist = false;
    let mut got_hello_at_host = false;
    let mut got_input_at_host = false;
    let mut got_snapshot_at_client = false;
    let mut hello_sent = false;
    let mut input_sent = false;

    while Instant::now() < deadline {
        host.update(dt);
        client.update(dt);

        let (up, _down) = host.drain_events();
        for id in &up {
            assert_eq!(*id, client_id);
        }
        for cid in host.clients() {
            for msg in host.drain_reliable(cid) {
                if msg.first() == Some(&MSG_HELLO) {
                    let (id, addr, prev_slot) = decode_hello(&msg).expect("hello decodes");
                    assert_eq!(prev_slot, -1);
                    assert_eq!(id, client_id);
                    assert_eq!(addr, listen_addr);
                    got_hello_at_host = true;
                    host.send_reliable(cid, encode_welcome(0, 777));
                    host.broadcast_reliable(encode_peerlist(
                        777,
                        &[PeerInfo {
                            client_id,
                            addr: listen_addr,
                        }],
                    ));
                }
            }
            for msg in host.drain_unreliable(cid) {
                if let Some((seq, inp)) = decode_input(&msg) {
                    assert_eq!(seq, 7);
                    assert!(inp.right && inp.jump && !inp.left);
                    got_input_at_host = true;
                }
            }
        }

        if client.is_connected() && !hello_sent {
            client.send_reliable(encode_hello(client_id, listen_addr, -1));
            hello_sent = true;
        }
        if client.is_connected() && !input_sent && got_hello_at_host {
            client.send_unreliable(encode_input(
                7,
                Input {
                    left: false,
                    right: true,
                    jump: true,
                },
            ));
            input_sent = true;
        }

        for msg in client.drain_reliable() {
            if let Some((slot, host_id)) = decode_welcome(&msg) {
                assert_eq!((slot, host_id), (0, 777));
                got_welcome = true;
            }
            if let Some((hid, peers)) = decode_peerlist(&msg) {
                assert_eq!(hid, 777);
                assert_eq!(peers.len(), 1);
                assert_eq!(peers[0].addr, listen_addr);
                got_peerlist = true;
            }
        }
        for msg in client.drain_unreliable() {
            if let Some(snap) = decode_snapshot(&msg) {
                assert_eq!(snap.tick, 99);
                assert_eq!(snap.players.len(), 1);
                assert_eq!(snap.players[0].score, 3);
                got_snapshot_at_client = true;
            }
        }

        if got_input_at_host && !got_snapshot_at_client {
            let snap = Snapshot {
                tick: 99,
                level_idx: 0,
                phase: Phase::Playing,
                phase_timer: 0,
                winner: None,
                gems_taken: 0,
                players: vec![PlayerSnap {
                    slot: 0,
                    x: 100.0,
                    y: 200.0,
                    vx: 4.3,
                    vy: 0.0,
                    facing: 1,
                    grounded: true,
                    score: 3,
                    finished: false,
                }],
            };
            host.broadcast_unreliable(encode_snapshot(&snap));
        }

        host.send_packets();
        client.send_packets();

        if got_welcome && got_peerlist && got_hello_at_host && got_input_at_host && got_snapshot_at_client {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(got_hello_at_host, "host received HELLO with listen addr");
    assert!(got_welcome, "client received WELCOME");
    assert!(got_peerlist, "client received PEERLIST");
    assert!(got_input_at_host, "host received INPUT packet");
    assert!(got_snapshot_at_client, "client received SNAPSHOT");
}
