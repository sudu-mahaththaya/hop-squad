//! Wire protocol + renet (UDP) transports.
//!
//! Host-authoritative design:
//! * clients send only tiny input packets (unreliable, seq-numbered);
//! * the host simulates at 60 Hz and broadcasts state snapshots (~20 Hz);
//! * reliable channel carries join/welcome/peer-list/host-changed events.
//!
//! Host migration: every peer also keeps a UDP listener bound at join
//! time and advertises that address in its HELLO. The host distributes
//! a PeerList (reliable, ~1 Hz). If snapshots stop arriving, the
//! lowest-id remaining peer is elected (see `session::elect_host`),
//! starts a server on its pre-bound listener, and resumes the
//! simulation from the last snapshot it holds. Other clients drop
//! their connection and reconnect to the new host's advertised
//! address. Works seamlessly on LANs; over the internet the new host
//! must be reachable at its advertised address (port-forward / VPN /
//! public IP) — see ARCHITECTURE.md.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use renet::{ClientId, ConnectionConfig, DefaultChannel, RenetClient, RenetServer, ServerEvent};
use renet_netcode::{
    ClientAuthentication, NetcodeClientTransport, NetcodeServerTransport, ServerAuthentication,
    ServerConfig,
};

use crate::game::{Input, Phase, PlayerSnap, Snapshot};

pub const PROTOCOL_ID: u64 = 0x484F5053_4851_5541; // "HOPSQUA"
pub const MAX_CLIENTS: usize = 8;

// ---- message kinds (first byte) ----
pub const MSG_INPUT: u8 = 0x01; // unreliable, client -> host
pub const MSG_SNAPSHOT: u8 = 0x02; // unreliable, host -> client
pub const MSG_HELLO: u8 = 0x10; // reliable, client -> host
pub const MSG_WELCOME: u8 = 0x11; // reliable, host -> client
pub const MSG_PEERLIST: u8 = 0x12; // reliable, host -> all
pub const MSG_HOSTCHANGED: u8 = 0x13; // reliable, host -> all

/// A peer as advertised in PeerList messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerInfo {
    pub client_id: u64,
    pub addr: SocketAddr,
}

fn now_duration() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Fresh random-ish client id (time + pid), unique enough for a lobby.
pub fn new_client_id() -> u64 {
    let nanos = now_duration().as_nanos() as u64;
    nanos ^ ((std::process::id() as u64) << 32) ^ 0x9E37_79B9_7F4A_7C15
}

// ---- encode helpers ----

fn put_u8(v: &mut Vec<u8>, x: u8) {
    v.push(x);
}
fn put_u16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn put_u32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn put_u64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn put_f32(v: &mut Vec<u8>, x: f32) {
    v.extend_from_slice(&x.to_le_bytes());
}
fn put_addr(v: &mut Vec<u8>, a: &SocketAddr) {
    match a.ip() {
        std::net::IpAddr::V4(ip) => put_u32(v, u32::from(ip)),
        _ => put_u32(v, 0), // IPv6 unsupported in v1 protocol (see ARCH)
    }
    put_u16(v, a.port());
}

struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Reader { b, pos: 0 }
    }
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.pos)?;
        self.pos += 1;
        Some(v)
    }
    fn u16(&mut self) -> Option<u16> {
        let s = self.b.get(self.pos..self.pos + 2)?;
        self.pos += 2;
        Some(u16::from_le_bytes(s.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        let s = self.b.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes(s.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        let s = self.b.get(self.pos..self.pos + 8)?;
        self.pos += 8;
        Some(u64::from_le_bytes(s.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.u32()?.to_le_bytes()))
    }
    fn i8(&mut self) -> Option<i8> {
        Some(self.u8()? as i8)
    }
    fn addr(&mut self) -> Option<SocketAddr> {
        let ip = Ipv4Addr::from(self.u32()?);
        let port = self.u16()?;
        Some(SocketAddr::new(std::net::IpAddr::V4(ip), port))
    }
    fn done(&self) -> bool {
        self.pos >= self.b.len()
    }
}

// ---- messages ----

pub fn encode_input(seq: u32, input: Input) -> Vec<u8> {
    let mut v = vec![MSG_INPUT];
    put_u32(&mut v, seq);
    put_u8(&mut v, input.pack());
    v
}

pub fn decode_input(bytes: &[u8]) -> Option<(u32, Input)> {
    let mut r = Reader::new(bytes);
    if r.u8()? != MSG_INPUT {
        return None;
    }
    Some((r.u32()?, Input::unpack(r.u8()?)))
}

pub fn encode_snapshot(s: &Snapshot) -> Vec<u8> {
    let mut v = vec![MSG_SNAPSHOT];
    put_u64(&mut v, s.tick);
    put_u32(&mut v, s.level_idx as u32);
    put_u8(&mut v, s.phase.as_u8());
    put_u32(&mut v, s.phase_timer);
    match s.winner {
        Some(w) => {
            put_u8(&mut v, 1);
            put_u32(&mut v, w as u32);
        }
        None => put_u8(&mut v, 0),
    }
    put_u64(&mut v, s.gems_taken);
    put_u8(&mut v, s.players.len() as u8);
    for p in &s.players {
        put_u8(&mut v, p.slot as u8);
        put_f32(&mut v, p.x);
        put_f32(&mut v, p.y);
        put_f32(&mut v, p.vx);
        put_f32(&mut v, p.vy);
        put_u8(&mut v, p.facing as u8);
        put_u8(&mut v, p.grounded as u8);
        put_u32(&mut v, p.score);
        put_u8(&mut v, p.finished as u8);
    }
    v
}

pub fn decode_snapshot(bytes: &[u8]) -> Option<Snapshot> {
    let mut r = Reader::new(bytes);
    if r.u8()? != MSG_SNAPSHOT {
        return None;
    }
    let tick = r.u64()?;
    let level_idx = r.u32()? as usize;
    let phase = Phase::from_u8(r.u8()?);
    let phase_timer = r.u32()?;
    let winner = if r.u8()? != 0 {
        Some(r.u32()? as usize)
    } else {
        None
    };
    let gems_taken = r.u64()?;
    let n = r.u8()? as usize;
    let mut players = Vec::with_capacity(n);
    for _ in 0..n {
        players.push(PlayerSnap {
            slot: r.u8()? as usize,
            x: r.f32()?,
            y: r.f32()?,
            vx: r.f32()?,
            vy: r.f32()?,
            facing: r.i8()?,
            grounded: r.u8()? != 0,
            score: r.u32()?,
            finished: r.u8()? != 0,
        });
    }
    if !r.done() {
        return None;
    }
    Some(Snapshot {
        tick,
        level_idx,
        phase,
        phase_timer,
        winner,
        gems_taken,
        players,
    })
}

/// HELLO carries the caller's pre-bound listener address (for host
/// migration) and its previous slot (-1 = new), so a successor host
/// can restore the same slot assignment from its snapshot.
pub fn encode_hello(client_id: u64, listen_addr: SocketAddr, prev_slot: i8) -> Vec<u8> {
    let mut v = vec![MSG_HELLO];
    put_u64(&mut v, client_id);
    put_addr(&mut v, &listen_addr);
    put_u8(&mut v, prev_slot as u8);
    v
}

pub fn decode_hello(bytes: &[u8]) -> Option<(u64, SocketAddr, i8)> {
    let mut r = Reader::new(bytes);
    if r.u8()? != MSG_HELLO {
        return None;
    }
    let id = r.u64()?;
    let addr = r.addr()?;
    let slot = r.i8()?;
    Some((id, addr, slot))
}

pub fn encode_welcome(slot: u8, host_id: u64) -> Vec<u8> {
    let mut v = vec![MSG_WELCOME];
    put_u8(&mut v, slot);
    put_u64(&mut v, host_id);
    v
}

pub fn decode_welcome(bytes: &[u8]) -> Option<(u8, u64)> {
    let mut r = Reader::new(bytes);
    if r.u8()? != MSG_WELCOME {
        return None;
    }
    Some((r.u8()?, r.u64()?))
}

pub fn encode_peerlist(host_id: u64, peers: &[PeerInfo]) -> Vec<u8> {
    let mut v = vec![MSG_PEERLIST];
    put_u64(&mut v, host_id);
    put_u8(&mut v, peers.len() as u8);
    for p in peers {
        put_u64(&mut v, p.client_id);
        put_addr(&mut v, &p.addr);
    }
    v
}

pub fn decode_peerlist(bytes: &[u8]) -> Option<(u64, Vec<PeerInfo>)> {
    let mut r = Reader::new(bytes);
    if r.u8()? != MSG_PEERLIST {
        return None;
    }
    let host_id = r.u64()?;
    let n = r.u8()? as usize;
    let mut peers = Vec::with_capacity(n);
    for _ in 0..n {
        peers.push(PeerInfo {
            client_id: r.u64()?,
            addr: r.addr()?,
        });
    }
    if !r.done() {
        return None;
    }
    Some((host_id, peers))
}

pub fn encode_hostchanged(new_host: &PeerInfo) -> Vec<u8> {
    let mut v = vec![MSG_HOSTCHANGED];
    put_u64(&mut v, new_host.client_id);
    put_addr(&mut v, &new_host.addr);
    v
}

pub fn decode_hostchanged(bytes: &[u8]) -> Option<PeerInfo> {
    let mut r = Reader::new(bytes);
    if r.u8()? != MSG_HOSTCHANGED {
        return None;
    }
    Some(PeerInfo {
        client_id: r.u64()?,
        addr: r.addr()?,
    })
}

// ---- transports ----

pub struct HostTransport {
    server: RenetServer,
    transport: NetcodeServerTransport,
    pub addr: SocketAddr,
}

impl HostTransport {
    pub fn new(addr: SocketAddr) -> std::io::Result<Self> {
        Self::bind(UdpSocket::bind(addr)?)
    }

    /// Host from an already-bound socket (used for migration takeover on
    /// the peer's pre-bound listener, so the advertised address stays
    /// valid).
    pub fn bind(socket: UdpSocket) -> std::io::Result<Self> {
        let addr = socket.local_addr()?;
        let server = RenetServer::new(ConnectionConfig::default());
        let config = ServerConfig {
            current_time: now_duration(),
            max_clients: MAX_CLIENTS,
            protocol_id: PROTOCOL_ID,
            public_addresses: vec![addr],
            authentication: ServerAuthentication::Unsecure,
        };
        let transport = NetcodeServerTransport::new(config, socket)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
        Ok(HostTransport {
            server,
            transport,
            addr,
        })
    }

    pub fn update(&mut self, dt: Duration) {
        let _ = self.server.update(dt);
        let _ = self.transport.update(dt, &mut self.server);
    }

    pub fn send_packets(&mut self) {
        self.transport.send_packets(&mut self.server);
    }

    pub fn clients(&self) -> Vec<ClientId> {
        self.server.clients_id()
    }

    /// Drain connection events: (connected, disconnected-not-yet-handled ids).
    pub fn drain_events(&mut self) -> (Vec<ClientId>, Vec<ClientId>) {
        let mut up = Vec::new();
        let mut down = Vec::new();
        while let Some(ev) = self.server.get_event() {
            match ev {
                ServerEvent::ClientConnected { client_id } => up.push(client_id),
                ServerEvent::ClientDisconnected { client_id, .. } => down.push(client_id),
            }
        }
        (up, down)
    }

    pub fn send_reliable(&mut self, to: ClientId, bytes: Vec<u8>) {
        self.server
            .send_message(to, DefaultChannel::ReliableOrdered, bytes);
    }

    pub fn broadcast_reliable(&mut self, bytes: Vec<u8>) {
        self.server
            .broadcast_message(DefaultChannel::ReliableOrdered, bytes);
    }

    pub fn broadcast_unreliable(&mut self, bytes: Vec<u8>) {
        self.server
            .broadcast_message(DefaultChannel::Unreliable, bytes);
    }

    /// All pending reliable messages from a client.
    pub fn drain_reliable(&mut self, from: ClientId) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(m) = self.server.receive_message(from, DefaultChannel::ReliableOrdered) {
            out.push(m.to_vec());
        }
        out
    }

    /// All pending unreliable messages from a client.
    pub fn drain_unreliable(&mut self, from: ClientId) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(m) = self.server.receive_message(from, DefaultChannel::Unreliable) {
            out.push(m.to_vec());
        }
        out
    }
}

pub struct ClientTransport {
    client: RenetClient,
    transport: NetcodeClientTransport,
}

impl ClientTransport {
    pub fn connect(server_addr: SocketAddr, client_id: u64) -> Result<Self, String> {
        let socket = UdpSocket::bind("0.0.0.0:0")
            .map_err(|e| format!("bind client socket: {e}"))?;
        let client = RenetClient::new(ConnectionConfig::default());
        let auth = ClientAuthentication::Unsecure {
            server_addr,
            client_id,
            user_data: None,
            protocol_id: PROTOCOL_ID,
        };
        let transport = NetcodeClientTransport::new(now_duration(), auth, socket)
            .map_err(|e| format!("client transport: {e}"))?;
        Ok(ClientTransport { client, transport })
    }

    pub fn update(&mut self, dt: Duration) {
        let _ = self.client.update(dt);
        let _ = self.transport.update(dt, &mut self.client);
    }

    pub fn send_packets(&mut self) {
        let _ = self.transport.send_packets(&mut self.client);
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_connected()
    }

    pub fn send_reliable(&mut self, bytes: Vec<u8>) {
        self.client
            .send_message(DefaultChannel::ReliableOrdered, bytes);
    }

    pub fn send_unreliable(&mut self, bytes: Vec<u8>) {
        self.client.send_message(DefaultChannel::Unreliable, bytes);
    }

    pub fn drain_reliable(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(m) = self.client.receive_message(DefaultChannel::ReliableOrdered) {
            out.push(m.to_vec());
        }
        out
    }

    pub fn drain_unreliable(&mut self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Some(m) = self.client.receive_message(DefaultChannel::Unreliable) {
            out.push(m.to_vec());
        }
        out
    }
}
