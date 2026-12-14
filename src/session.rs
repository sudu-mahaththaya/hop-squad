//! Lobby/session logic that is pure and unit-testable: peer tables and
//! host-migration election. The live wiring (renet transports) is in
//! `net.rs` and `main.rs`.

use crate::net::PeerInfo;

/// Elect the next host after `dead_host` is lost: the lowest
/// client_id among the remaining known peers. Deterministic for every
/// peer that shares the same PeerList, so all clients agree without
/// extra coordination traffic.
pub fn elect_host<'a>(peers: impl Iterator<Item = &'a PeerInfo>, dead_host: u64) -> Option<PeerInfo> {
    peers
        .filter(|p| p.client_id != dead_host)
        .min_by_key(|p| p.client_id)
        .cloned()
}

/// Is `me` the elected successor right now?
pub fn i_am_elected(me: u64, peers: &[PeerInfo], dead_host: u64) -> bool {
    elect_host(peers.iter(), dead_host).map(|p| p.client_id == me) == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    fn peer(id: u64, port: u16) -> PeerInfo {
        PeerInfo {
            client_id: id,
            addr: SocketAddr::from(([127, 0, 0, 1], port)),
        }
    }

    #[test]
    fn elects_lowest_remaining_peer() {
        let peers = vec![peer(50, 5001), peer(10, 5002), peer(30, 5003)];
        let host = elect_host(peers.iter(), 10).unwrap();
        assert_eq!(host.client_id, 30);
        assert_eq!(host.addr.port(), 5003);
    }

    #[test]
    fn elects_nobody_when_only_dead_host_remains() {
        let peers = vec![peer(10, 5001)];
        assert!(elect_host(peers.iter(), 10).is_none());
    }

    #[test]
    fn election_agrees_for_all_peers() {
        let peers = vec![peer(9, 1), peer(4, 2), peer(7, 3), peer(1, 4)];
        let winner = elect_host(peers.iter(), 1).unwrap().client_id;
        for p in &peers {
            assert_eq!(i_am_elected(p.client_id, &peers, 1), p.client_id == winner);
        }
    }
}
