//! HopSquad frontend (macroquad).
//!
//! Screens: Title (offline / host online / join online), local play
//! (1-4 players, keyboard + touch), online host (authoritative sim +
//! renet server), online client (input sender + snapshot interpolation,
//! with host-migration takeover — see `net.rs` and `session.rs`).

use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use macroquad::prelude::*;
use renet::ClientId;

use hop_squad::game::{
    Input, Phase, Sim, Snapshot, MAX_PLAYERS, PLAYER_H, PLAYER_W,
};
use hop_squad::level::{builtin_levels, Level, Tile, TILE};
use hop_squad::net::{
    decode_hello, decode_hostchanged, decode_input, decode_peerlist, decode_snapshot,
    decode_welcome, encode_hello, encode_input, encode_peerlist, encode_snapshot,
    encode_welcome, new_client_id, ClientTransport, HostTransport, PeerInfo,
    MSG_HELLO, MSG_HOSTCHANGED, MSG_PEERLIST, MSG_WELCOME,
};
use hop_squad::session;

const VIEW_W: f32 = 1280.0;
const HOST_PORT: u16 = 7777;
const SNAPSHOT_EVERY_TICKS: u64 = 3; // 20 Hz at 60 Hz sim
const HOST_LOSS_SECS: f64 = 2.5;
const INTERP_DELAY: f64 = 0.06;

const SLOT_COLORS: [Color; 4] = [
    Color::new(0.92, 0.35, 0.35, 1.0),
    Color::new(0.35, 0.55, 0.95, 1.0),
    Color::new(0.35, 0.80, 0.45, 1.0),
    Color::new(0.96, 0.78, 0.30, 1.0),
];

fn window_conf() -> Conf {
    Conf {
        window_title: "HopSquad".to_owned(),
        window_width: VIEW_W as i32,
        window_height: 720,
        window_resizable: true,
        ..Default::default()
    }
}

/// LAN-reachable IPv4 for a server port (UDP connect trick; sends nothing).
fn advertised_addr(port: u16) -> SocketAddr {
    let fallback: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let sock = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(_) => return SocketAddr::new(fallback.ip(), port),
    };
    if sock.connect("8.8.8.8:80").is_err() {
        return SocketAddr::new(fallback.ip(), port);
    }
    match sock.local_addr() {
        Ok(mut a) => {
            a.set_port(port);
            a
        }
        Err(_) => SocketAddr::new(fallback.ip(), port),
    }
}

#[derive(Clone, Copy)]
struct PView {
    slot: usize,
    x: f32,
    y: f32,
    facing: i8,
    #[allow(dead_code)]
    grounded: bool,
    score: u32,
    finished: bool,
}

fn sim_views(sim: &Sim) -> Vec<PView> {
    sim.players
        .iter()
        .map(|p| PView {
            slot: p.slot,
            x: p.x,
            y: p.y,
            facing: p.facing,
            grounded: p.grounded,
            score: p.score,
            finished: p.finished,
        })
        .collect()
}

fn snap_views(a: &Snapshot, b: &Snapshot, t: f64, t0: f64, t1: f64) -> Vec<PView> {
    let alpha = if t1 > t0 {
        ((t - t0) / (t1 - t0)).clamp(0.0, 1.0) as f32
    } else {
        1.0
    };
    let mut out = Vec::new();
    for pb in &b.players {
        let pa = a.players.iter().find(|p| p.slot == pb.slot);
        let lerp = |va: f32, vb: f32| va + (vb - va) * alpha;
        out.push(PView {
            slot: pb.slot,
            x: pa.map(|p| lerp(p.x, pb.x)).unwrap_or(pb.x),
            y: pa.map(|p| lerp(p.y, pb.y)).unwrap_or(pb.y),
            facing: pb.facing,
            grounded: pb.grounded,
            score: pb.score,
            finished: pb.finished,
        });
    }
    out
}


fn merge_known(known: &mut Vec<PeerInfo>, my_id: u64, my_addr: SocketAddr, peers: &[PeerInfo]) {
    for p in peers {
        if let Some(old) = known.iter_mut().find(|k| k.client_id == p.client_id) {
            *old = p.clone();
        } else {
            known.push(p.clone());
        }
    }
    if !known.iter().any(|k| k.client_id == my_id) {
        known.push(PeerInfo {
            client_id: my_id,
            addr: my_addr,
        });
    }
}

struct TitleState {
    sel: usize, // 0 offline, 1 host, 2 join
    local_players: usize,
    join_addr: String,
}

struct LocalState {
    sim: Sim,
    acc: f32,
}

struct HostState {
    net: HostTransport,
    my_id: u64,
    my_addr: SocketAddr,
    peers: HashMap<ClientId, PeerInfo>,
    slots: HashMap<ClientId, usize>, // client -> slot (255 = spectating)
    latest: HashMap<ClientId, (u32, Input)>,
    sim: Sim,
    acc: f32,
    peerlist_timer: f32,
}

struct ClientState {
    net: Option<ClientTransport>,
    my_id: u64,
    listen_sock: Option<UdpSocket>,
    listen_addr: SocketAddr,
    host_addr: SocketAddr,
    host_id: u64,
    slot: Option<usize>,
    known: Vec<PeerInfo>, // host + peers + self
    snaps: VecDeque<(f64, Snapshot)>,
    seq: u32,
    reconnect_timer: f32,
    status: String,
    level_idx_hint: usize,
}

enum Screen {
    Title(TitleState),
    Local(LocalState),
    Host(HostState),
    Client(ClientState),
}

struct App {
    levels: Vec<Level>,
    screen: Screen,
    /// Screen transition requested during a frame (applied afterwards,
    /// which keeps the borrow checker happy with the taken-out screen).
    pending: Option<Screen>,
    show_touch: bool,
}

#[macroquad::main(window_conf)]
async fn main() {
    let mut app = App {
        levels: builtin_levels(),
        screen: Screen::Title(TitleState {
            sel: 0,
            local_players: 1,
            join_addr: "127.0.0.1:7777".to_string(),
        }),
        pending: None,
        show_touch: false,
    };
    loop {
        app.frame(get_frame_time());
        next_frame().await;
    }
}

impl App {
    fn frame(&mut self, dt: f32) {
        // Touch buttons state for this frame (slot 0 / own player).
        let touch_in = self.poll_touch_buttons();
        let mut scr = std::mem::replace(
            &mut self.screen,
            Screen::Title(TitleState {
                sel: 0,
                local_players: 1,
                join_addr: String::new(),
            }),
        );
        match &mut scr {
            Screen::Title(ts) => self.frame_title(ts),
            Screen::Local(st) => {
                if is_key_pressed(KeyCode::Escape) {
                    self.to_title();
                } else {
                    self.frame_local(st, touch_in, dt);
                }
            }
            Screen::Host(hs) => {
                if is_key_pressed(KeyCode::Escape) {
                    self.to_title();
                } else {
                    self.frame_host(hs, touch_in, dt);
                }
            }
            Screen::Client(cs) => {
                if is_key_pressed(KeyCode::Escape) {
                    self.to_title();
                } else {
                    self.frame_client(cs, touch_in, dt);
                }
            }
        }
        self.screen = self.pending.take().unwrap_or(scr);
    }

    fn title_screen() -> Screen {
        Screen::Title(TitleState {
            sel: 0,
            local_players: 1,
            join_addr: "127.0.0.1:7777".to_string(),
        })
    }

    fn to_title(&mut self) {
        self.pending = Some(Self::title_screen());
    }

    // ---------- input helpers ----------

    fn poll_touch_buttons(&mut self) -> Input {
        let mut inp = Input::default();
        let sw = screen_width();
        let sh = screen_height();
        let touches = touches();
        if !touches.is_empty() {
            self.show_touch = true;
        }
        let pressed = |tx: f32, ty: f32, cx: f32, cy: f32, r: f32| {
            (tx - cx) * (tx - cx) + (ty - cy) * (ty - cy) < r * r
        };
        let mut apply = |x: f32, y: f32| {
            if pressed(x, y, 80.0, sh - 80.0, 52.0) {
                inp.left = true;
            }
            if pressed(x, y, 200.0, sh - 80.0, 52.0) {
                inp.right = true;
            }
            if pressed(x, y, sw - 80.0, sh - 80.0, 58.0) {
                inp.jump = true;
            }
        };
        for t in &touches {
            apply(t.position.x, t.position.y);
        }
        if is_mouse_button_down(MouseButton::Left) {
            let (mx, my) = mouse_position();
            apply(mx, my);
        }
        inp
    }

    fn local_inputs(&self, touch_in: Input, n: usize) -> Vec<Input> {
        let mut v = vec![Input::default(); n.max(1)];
        let set = |v: &mut Vec<Input>, i: usize, l: KeyCode, r: KeyCode, j: KeyCode, j2: Option<KeyCode>| {
            if i < v.len() {
                let mut inp = Input {
                    left: is_key_down(l),
                    right: is_key_down(r),
                    jump: is_key_down(j),
                };
                if let Some(j2k) = j2 {
                    inp.jump |= is_key_down(j2k);
                }
                v[i] = inp;
            }
        };
        set(&mut v, 0, KeyCode::A, KeyCode::D, KeyCode::W, Some(KeyCode::Space));
        set(&mut v, 1, KeyCode::Left, KeyCode::Right, KeyCode::Up, None);
        set(&mut v, 2, KeyCode::J, KeyCode::L, KeyCode::I, None);
        set(&mut v, 3, KeyCode::Kp4, KeyCode::Kp6, KeyCode::Kp8, None);
        if n > 0 {
            // Touch/mouse buttons always drive player 1.
            v[0].left |= touch_in.left;
            v[0].right |= touch_in.right;
            v[0].jump |= touch_in.jump;
        }
        v
    }

    fn own_input(&self, touch_in: Input) -> Input {
        let mut inp = Input {
            left: is_key_down(KeyCode::A) || is_key_down(KeyCode::Left),
            right: is_key_down(KeyCode::D) || is_key_down(KeyCode::Right),
            jump: is_key_down(KeyCode::W)
                || is_key_down(KeyCode::Space)
                || is_key_down(KeyCode::Up),
        };
        inp.left |= touch_in.left;
        inp.right |= touch_in.right;
        inp.jump |= touch_in.jump;
        inp
    }

    fn clicked(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        let hit = |px: f32, py: f32| px >= x && px <= x + w && py >= y && py <= y + h;
        if is_mouse_button_pressed(MouseButton::Left) {
            let (mx, my) = mouse_position();
            if hit(mx, my) {
                return true;
            }
        }
        for t in touches() {
            if t.phase == TouchPhase::Started && hit(t.position.x, t.position.y) {
                return true;
            }
        }
        false
    }

    // ---------- title ----------

    fn frame_title(&mut self, ts: &mut TitleState) {
        clear_background(Color::new(0.09, 0.10, 0.20, 1.0));
        let sw = screen_width();
        draw_text("HOPSQUAD", sw / 2.0 - 180.0, 110.0, 72.0, Color::new(1.0, 0.85, 0.3, 1.0));
        draw_text(
            "a tiny party platformer — local + online, anyone can join",
            sw / 2.0 - 260.0,
            150.0,
            24.0,
            WHITE,
        );

        if is_key_pressed(KeyCode::Down) || is_key_pressed(KeyCode::S) {
            ts.sel = (ts.sel + 1) % 3;
        }
        if is_key_pressed(KeyCode::Up) || is_key_pressed(KeyCode::W) {
            ts.sel = (ts.sel + 2) % 3;
        }

        let labels = ["Play Offline", "Host Online", "Join Online"];
        for (i, label) in labels.iter().enumerate() {
            let y = 210.0 + i as f32 * 70.0;
            let selected = ts.sel == i;
            let col = if selected {
                Color::new(0.25, 0.45, 0.85, 1.0)
            } else {
                Color::new(0.16, 0.20, 0.35, 1.0)
            };
            draw_rectangle(sw / 2.0 - 190.0, y, 380.0, 52.0, col);
            draw_text(label, sw / 2.0 - 170.0, y + 36.0, 34.0, WHITE);
            if selected {
                draw_text(">", sw / 2.0 - 225.0, y + 38.0, 36.0, Color::new(1.0, 0.85, 0.3, 1.0));
            }
            if self.clicked(sw / 2.0 - 190.0, y, 380.0, 52.0) {
                ts.sel = i;
                self.activate_title(ts);
                return;
            }
        }

        // Offline player count.
        let y = 430.0;
        draw_text(
            &format!("Offline players: {}  (<- ->)", ts.local_players),
            sw / 2.0 - 190.0,
            y + 26.0,
            26.0,
            WHITE,
        );
        if is_key_pressed(KeyCode::Left) || self.clicked(sw / 2.0 - 190.0, y, 70.0, 40.0) {
            ts.local_players = if ts.local_players <= 1 { MAX_PLAYERS } else { ts.local_players - 1 };
        }
        if is_key_pressed(KeyCode::Right) || self.clicked(sw / 2.0 + 120.0, y, 70.0, 40.0) {
            ts.local_players = ts.local_players % MAX_PLAYERS + 1;
        }

        // Join address text field.
        let jy = 500.0;
        draw_text("Server address (for Join):", sw / 2.0 - 190.0, jy, 24.0, LIGHTGRAY);
        draw_rectangle(sw / 2.0 - 190.0, jy + 10.0, 380.0, 40.0, Color::new(0.05, 0.06, 0.12, 1.0));
        draw_text(&ts.join_addr, sw / 2.0 - 180.0, jy + 38.0, 28.0, WHITE);
        if is_key_pressed(KeyCode::Backspace) {
            ts.join_addr.pop();
        }
        while let Some(c) = get_char_pressed() {
            if !c.is_control() && ts.join_addr.chars().count() < 40 {
                ts.join_addr.push(c);
            }
        }

        draw_text(
            "Arrows/W-S + Enter select.  P1: A/D + W/Space   P2: arrows   P3: J/L + I   P4: KP4/6/8",
            sw / 2.0 - 380.0,
            screen_height() - 56.0,
            22.0,
            GRAY,
        );
        draw_text(
            "Online: the host picks the address; friends Join with ip:7777. Esc = back.",
            sw / 2.0 - 340.0,
            screen_height() - 28.0,
            22.0,
            GRAY,
        );

        if is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter) {
            self.activate_title(ts);
        }
    }

    fn activate_title(&mut self, ts: &TitleState) {
        match ts.sel {
            0 => {
                let sim = Sim::new(self.levels[0].clone(), 0, ts.local_players);
                self.pending = Some(Screen::Local(LocalState { sim, acc: 0.0 }));
            }
            1 => {
                let sock = UdpSocket::bind(("0.0.0.0", HOST_PORT)).expect("bind host socket");
                let my_addr = advertised_addr(HOST_PORT);
                let mut net = HostTransport::bind(sock).expect("host transport");
                let my_id = new_client_id();
                net.broadcast_reliable(encode_peerlist(my_id, &[]));
                let sim = Sim::new(self.levels[0].clone(), 0, 1);
                self.pending = Some(Screen::Host(HostState {
                    net,
                    my_id,
                    my_addr,
                    peers: HashMap::new(),
                    slots: HashMap::new(),
                    latest: HashMap::new(),
                    sim,
                    acc: 0.0,
                    peerlist_timer: 0.0,
                }));
            }
            _ => {
                let host_addr: SocketAddr = ts
                    .join_addr
                    .trim()
                    .parse()
                    .unwrap_or("127.0.0.1:7777".parse().unwrap());
                if let Some(cs) = self.make_client(host_addr) {
                    self.pending = Some(Screen::Client(cs));
                }
            }
        }
    }

    fn make_client(&self, host_addr: SocketAddr) -> Option<ClientState> {
        let my_id = new_client_id();
        // Pre-bound listener advertised to the host for host migration.
        let listen_sock = UdpSocket::bind("0.0.0.0:0").ok()?;
        let port = listen_sock.local_addr().ok()?.port();
        let listen_addr = advertised_addr(port);
        let net = ClientTransport::connect(host_addr, my_id).ok();
        Some(ClientState {
            net,
            my_id,
            listen_sock: Some(listen_sock),
            listen_addr,
            host_addr,
            host_id: 0,
            slot: None,
            known: vec![PeerInfo {
                client_id: my_id,
                addr: listen_addr,
            }],
            snaps: VecDeque::new(),
            seq: 0,
            reconnect_timer: 0.0,
            status: "connecting…".to_string(),
            level_idx_hint: 0,
        })
    }

    // ---------- local ----------

    fn frame_local(&mut self, st: &mut LocalState, touch_in: Input, dt: f32) {
        let n = st.sim.players.len();
        let inputs = self.local_inputs(touch_in, n);
        if st.sim.phase == Phase::MatchEnd && is_key_pressed(KeyCode::Enter) {
            let c = st.sim.players.len();
            st.sim = Sim::new(self.levels[0].clone(), 0, c);
        }
        st.acc += dt.min(0.1);
        let step_dt = 1.0 / 60.0;
        let mut guard = 0;
        while st.acc >= step_dt && guard < 5 {
            st.sim.step(&inputs);
            st.acc -= step_dt;
            guard += 1;
            if st.sim.pending_next_level {
                let next = (st.sim.level_idx + 1) % self.levels.len();
                st.sim.load_level(&self.levels, next);
            }
        }
        let views = sim_views(&st.sim);
        self.draw_game(&st.sim.level, st.sim.gems_taken, st.sim.door_open(), &views);
        self.draw_hud(
            &st.sim.level.name,
            st.sim.phase,
            st.sim.winner,
            &views,
            "LOCAL",
        );
        self.draw_touch_buttons();
    }

    // ---------- host ----------

    fn frame_host(&mut self, hs: &mut HostState, touch_in: Input, dt: f32) {
        let step_dt = Duration::from_secs_f32(dt.min(0.1));
        hs.net.update(step_dt);
        let (_up, down) = hs.net.drain_events();
        for cid in &down {
            hs.peers.remove(cid);
        }

        // HELLO / inputs from clients.
        for cid in hs.net.clients() {
            for msg in hs.net.drain_reliable(cid) {
                if msg.first() == Some(&MSG_HELLO) {
                    if let Some((id, addr, prev_slot)) = decode_hello(&msg) {
                        hs.peers.insert(
                            id,
                            PeerInfo {
                                client_id: id,
                                addr,
                            },
                        );
                        let slot = if prev_slot >= 0
                            && (prev_slot as usize) < hs.sim.players.len()
                            && !hs.slots.values().any(|&s| s == prev_slot as usize && s != 255)
                        {
                            prev_slot as usize
                        } else if let Some(&s) = hs.slots.get(&cid) {
                            s
                        } else {
                            hs.sim.add_player().unwrap_or(255)
                        };
                        hs.slots.insert(cid, slot);
                        hs.net
                            .send_reliable(cid, encode_welcome(slot as u8, hs.my_id));
                        self.broadcast_peerlist(hs);
                    }
                }
            }
            for msg in hs.net.drain_unreliable(cid) {
                if let Some((seq, inp)) = decode_input(&msg) {
                    let cur = hs.latest.get(&cid).map(|&(s, _)| s);
                    if cur.map(|s| seq > s).unwrap_or(true) {
                        hs.latest.insert(cid, (seq, inp));
                    }
                }
            }
        }

        // Fixed-step authoritative simulation.
        hs.acc += dt.min(0.1);
        let sdt = 1.0 / 60.0;
        let mut guard = 0;
        while hs.acc >= sdt && guard < 5 {
            let mut inputs = vec![Input::default(); MAX_PLAYERS];
            inputs[0] = self.own_input(touch_in);
            for (cid, &slot) in &hs.slots {
                if slot < MAX_PLAYERS {
                    if let Some(&(_, inp)) = hs.latest.get(cid) {
                        inputs[slot] = inp;
                    }
                }
            }
            hs.sim.step(&inputs);
            hs.acc -= sdt;
            guard += 1;
            if hs.sim.pending_next_level {
                let next = (hs.sim.level_idx + 1) % self.levels.len();
                hs.sim.load_level(&self.levels, next);
            }
            if hs.sim.tick % SNAPSHOT_EVERY_TICKS == 0 {
                hs.net.broadcast_unreliable(encode_snapshot(&hs.sim.snapshot()));
            }
        }
        if hs.sim.phase == Phase::MatchEnd && is_key_pressed(KeyCode::Enter) {
            let c = hs.sim.players.len();
            hs.sim = Sim::new(self.levels[0].clone(), 0, c);
        }

        hs.peerlist_timer += dt;
        if hs.peerlist_timer >= 1.0 {
            hs.peerlist_timer = 0.0;
            self.broadcast_peerlist(hs);
        }

        hs.net.send_packets();
        let views = sim_views(&hs.sim);
        self.draw_game(&hs.sim.level, hs.sim.gems_taken, hs.sim.door_open(), &views);
        self.draw_hud(
            &hs.sim.level.name,
            hs.sim.phase,
            hs.sim.winner,
            &views,
            &format!("HOST {} — {} online", hs.my_addr, hs.peers.len()),
        );
        self.draw_touch_buttons();
    }

    fn broadcast_peerlist(&self, hs: &mut HostState) {
        let mut peers = vec![PeerInfo {
            client_id: hs.my_id,
            addr: hs.my_addr,
        }];
        peers.extend(hs.peers.values().cloned());
        hs.net.broadcast_reliable(encode_peerlist(hs.my_id, &peers));
    }

    // ---------- client ----------

    fn frame_client(&mut self, cs: &mut ClientState, touch_in: Input, dt: f32) {
        let step_dt = Duration::from_secs_f32(dt.min(0.1));
        let now = get_time();

        // (Re)connect if needed (initial connect or after host loss).
        if cs.net.is_none() {
            cs.reconnect_timer += dt;
            if cs.reconnect_timer >= 1.0 {
                cs.reconnect_timer = 0.0;
                match ClientTransport::connect(cs.host_addr, cs.my_id) {
                    Ok(net) => {
                        cs.net = Some(net);
                        cs.status = "connecting…".to_string();
                    }
                    Err(e) => cs.status = format!("reconnect failed: {e}"),
                }
            }
        }

        // Host-loss detection -> election -> takeover or reconnect.
        let last_snap_age = cs
            .snaps
            .back()
            .map(|(t, _)| now - t)
            .unwrap_or(f64::INFINITY);
        let host_silent = cs.net.is_some() && last_snap_age > HOST_LOSS_SECS && cs.slot.is_some();
        if host_silent {
            if let Some(elect) =
                session::elect_host(cs.known.iter(), cs.host_id)
            {
                if elect.client_id == cs.my_id {
                    // Become the new host on our pre-bound listener.
                    if let Some(next) = self.takeover_host(cs) {
                        self.pending = Some(Screen::Host(next));
                        return;
                    }
                } else {
                    cs.host_id = elect.client_id;
                    cs.host_addr = elect.addr;
                    cs.net = None;
                    cs.slot = None;
                    cs.reconnect_timer = 1.0; // retry immediately next frame
                    cs.status = format!("host lost — migrating to peer {}", elect.client_id);
                }
            }
        }

        let mut snapshot_now: Option<Snapshot> = None;
        let mut welcome: Option<(u8, u64)> = None;
        let mut peerlists: Vec<(u64, Vec<PeerInfo>)> = Vec::new();
        let mut hostchanged: Option<PeerInfo> = None;
        if let Some(net) = &mut cs.net {
            net.update(step_dt);
            // Reliable: welcome / peerlist / host-changed (applied below,
            // after the transport borrow ends).
            for msg in net.drain_reliable() {
                match msg.first() {
                    Some(&MSG_WELCOME) => {
                        if let Some(w) = decode_welcome(&msg) {
                            welcome = Some(w);
                        }
                    }
                    Some(&MSG_PEERLIST) => {
                        if let Some(pl) = decode_peerlist(&msg) {
                            peerlists.push(pl);
                        }
                    }
                    Some(&MSG_HOSTCHANGED) => {
                        if let Some(nh) = decode_hostchanged(&msg) {
                            hostchanged = Some(nh);
                        }
                    }
                    _ => {}
                }
            }
            // (Re)send HELLO until welcomed.
            if cs.slot.is_none() {
                let prev = cs.slot.map(|s| s as i8).unwrap_or(-1);
                net.send_reliable(encode_hello(cs.my_id, cs.listen_addr, prev));
            }
            // Inputs at frame rate.
            cs.seq = cs.seq.wrapping_add(1);
            let inp = self.own_input(touch_in);
            net.send_unreliable(encode_input(cs.seq, inp));
            // Snapshots.
            for msg in net.drain_unreliable() {
                if let Some(snap) = decode_snapshot(&msg) {
                    snapshot_now = Some(snap);
                }
            }
            net.send_packets();
        }
        if let Some((slot, host_id)) = welcome {
            cs.slot = Some(slot as usize);
            cs.host_id = host_id;
            cs.status = "connected".to_string();
        }
        for (host_id, peers) in &peerlists {
            cs.host_id = *host_id;
            merge_known(&mut cs.known, cs.my_id, cs.listen_addr, peers);
        }
        if let Some(nh) = hostchanged {
            cs.host_id = nh.client_id;
            cs.host_addr = nh.addr;
        }
        if let Some(snap) = snapshot_now {
            cs.level_idx_hint = snap.level_idx;
            cs.snaps.push_back((now, snap));
            while cs.snaps.len() > 5 {
                cs.snaps.pop_front();
            }
        }

        // Render latest level from snapshot (interpolated between last two).
        let (idx, gems, open, phase, winner, views) = self.client_meta(cs, now);
        let level = &self.levels[idx % self.levels.len()];
        self.draw_game(level, gems, open, &views);
        let hud_line = format!(
            "CLIENT p{} — {}",
            cs.slot.map(|s| s + 1).unwrap_or(0),
            cs.status
        );
        self.draw_hud(&level.name.clone(), phase, winner, &views, &hud_line);
        if cs.slot.is_none() || last_snap_age > HOST_LOSS_SECS {
            draw_text(
                "waiting for host…",
                screen_width() / 2.0 - 110.0,
                screen_height() / 2.0,
                36.0,
                WHITE,
            );
        }
        self.draw_touch_buttons();
    }

    fn takeover_host(&mut self, cs: &mut ClientState) -> Option<HostState> {
        let sock = cs.listen_sock.take()?;
        let snap = cs.snaps.back().map(|(_, s)| s.clone());
        let mut sim = match &snap {
            Some(s) => Sim::restore(&self.levels, s),
            None => Sim::new(self.levels[0].clone(), 0, 1),
        };
        let my_slot = cs.slot.unwrap_or(0);
        while sim.players.len() <= my_slot {
            sim.add_player()?;
        }
        let mut net = HostTransport::bind(sock).ok()?;
        let my_addr = cs.listen_addr;
        // Tell everyone (once they reconnect) who the host is now.
        let me = PeerInfo {
            client_id: cs.my_id,
            addr: my_addr,
        };
        net.broadcast_reliable(encode_peerlist(cs.my_id, &[me.clone()]));
        // HostChanged is broadcast properly from frame_host via peerlist;
        // send one now too for clients that reconnect fast. (encode helper
        // for MSG_HOSTCHANGED is in net.rs.)
        let mut peers: HashMap<ClientId, PeerInfo> = HashMap::new();
        for p in &cs.known {
            if p.client_id != cs.my_id && p.client_id != cs.host_id {
                peers.insert(p.client_id, p.clone());
            }
        }
        let mut slots: HashMap<ClientId, usize> = HashMap::new();
        if let Some(s) = cs.slot {
            slots.insert(cs.my_id, s);
        }
        Some(HostState {
            net,
            my_id: cs.my_id,
            my_addr,
            peers,
            slots,
            latest: HashMap::new(),
            sim,
            acc: 0.0,
            peerlist_timer: 0.0,
        })
    }

    /// (level_idx, gems_taken, door_open, phase, winner, interpolated views)
    fn client_meta(
        &self,
        cs: &ClientState,
        now: f64,
    ) -> (usize, u64, bool, Phase, Option<usize>, Vec<PView>) {
        let idx = cs
            .snaps
            .back()
            .map(|(_, s)| s.level_idx)
            .unwrap_or(cs.level_idx_hint);
        let level = &self.levels[idx % self.levels.len()];
        let (gems, phase, winner) = match cs.snaps.back() {
            Some((_, s)) => (s.gems_taken, s.phase, s.winner),
            None => (0, Phase::Playing, None),
        };
        let open = gems.count_ones() as usize >= level.gems.len();
        let views = match cs.snaps.len() {
            0 => Vec::new(),
            1 => {
                let s = &cs.snaps[0].1;
                snap_views(s, s, now, 0.0, 0.0)
            }
            n => {
                let (t1, cur) = &cs.snaps[n - 1];
                let (t0, prev) = &cs.snaps[n - 2];
                snap_views(prev, cur, now - INTERP_DELAY, *t0, *t1)
            }
        };
        (idx, gems, open, phase, winner, views)
    }

    // ---------- drawing ----------

    fn draw_game(&self, level: &Level, gems_taken: u64, door_open: bool, views: &[PView]) {
        clear_background(Color::new(0.35, 0.62, 0.78, 1.0));
        let scale = screen_width() / VIEW_W;
        let oy = ((screen_height() - level.height_px() * scale) / 2.0).max(0.0);
        let to_sx = |x: f32| x * scale;
        let to_sy = |y: f32| oy + y * scale;
        let ts = TILE * scale;

        for ty in 0..level.h {
            for tx in 0..level.w {
                if !matches!(level.tile_at(tx as i32, ty as i32), Tile::Solid) {
                    continue;
                }
                let x = to_sx(tx as f32 * TILE);
                let y = to_sy(ty as f32 * TILE);
                draw_rectangle(x, y, ts + 1.0, ts + 1.0, Color::new(0.62, 0.45, 0.28, 1.0));
                draw_rectangle(x, y, ts + 1.0, 5.0 * scale + 1.0, Color::new(0.35, 0.72, 0.35, 1.0));
            }
        }
        // Springs
        for &(sx, sy) in &level.springs {
            let x = to_sx(sx);
            let y = to_sy(sy);
            draw_rectangle(x, y + ts * 0.75, ts, ts * 0.25, Color::new(0.25, 0.25, 0.30, 1.0));
            draw_rectangle(x + ts * 0.15, y + ts * 0.35, ts * 0.7, ts * 0.45, Color::new(0.95, 0.80, 0.25, 1.0));
        }
        // Spikes
        for &(sx, sy) in &level.spikes {
            let x = to_sx(sx);
            let y = to_sy(sy);
            for i in 0..3 {
                let bx = x + ts * (i as f32) / 3.0;
                draw_triangle(
                    vec2(bx, y + ts),
                    vec2(bx + ts / 6.0, y + ts * 0.3),
                    vec2(bx + ts / 3.0, y + ts),
                    Color::new(0.85, 0.87, 0.92, 1.0),
                );
            }
        }
        // Gems
        let bob = ((get_time() * 3.0).sin() * 3.0) as f32 * scale;
        for (i, &(gx, gy)) in level.gems.iter().enumerate() {
            if gems_taken & (1u64 << i) != 0 {
                continue;
            }
            draw_circle(
                to_sx(gx),
                to_sy(gy) + bob,
                9.0 * scale + 2.0,
                Color::new(1.0, 0.85, 0.25, 1.0),
            );
            draw_circle(
                to_sx(gx) - 3.0 * scale,
                to_sy(gy) - 3.0 * scale + bob,
                3.0 * scale + 1.0,
                Color::new(1.0, 0.98, 0.80, 1.0),
            );
        }
        // Door
        let (dx, dy) = level.door;
        let door_col = if door_open {
            Color::new(0.30, 0.85, 0.45, 1.0)
        } else {
            Color::new(0.45, 0.45, 0.52, 1.0)
        };
        draw_rectangle(
            to_sx(dx - 3.0),
            to_sy(dy - 10.0),
            (TILE + 6.0) * scale,
            (TILE + 10.0) * scale,
            door_col,
        );
        draw_rectangle(
            to_sx(dx + 5.0),
            to_sy(dy - 2.0),
            (TILE - 10.0) * scale,
            TILE * scale,
            Color::new(0.16, 0.14, 0.20, 1.0),
        );
        if !door_open {
            draw_rectangle(
                to_sx(dx + TILE / 2.0 - 4.0),
                to_sy(dy + TILE / 2.0 - 6.0),
                8.0 * scale + 2.0,
                12.0 * scale + 2.0,
                Color::new(1.0, 0.85, 0.25, 1.0),
            );
        }
        // Players
        for v in views {
            self.draw_player(v, to_sx(v.x), to_sy(v.y), scale);
        }
    }

    fn draw_player(&self, v: &PView, sx: f32, sy: f32, scale: f32) {
        let col = SLOT_COLORS[v.slot % SLOT_COLORS.len()];
        let w = PLAYER_W * scale;
        let h = PLAYER_H * scale;
        if v.finished {
            draw_text(
                &format!("P{} done!", v.slot + 1),
                sx - 16.0,
                sy - 26.0 * scale,
                (20.0 * scale + 10.0) as f32,
                WHITE,
            );
        }
        draw_rectangle(sx, sy + h * 0.30, w, h * 0.70, col);
        draw_circle(sx + w / 2.0, sy + h * 0.32, w * 0.52, col);
        // ears
        draw_triangle(
            vec2(sx, sy + h * 0.08),
            vec2(sx + w * 0.30, sy + h * 0.08),
            vec2(sx + w * 0.15, sy - h * 0.18),
            col,
        );
        draw_triangle(
            vec2(sx + w * 0.70, sy + h * 0.08),
            vec2(sx + w, sy + h * 0.08),
            vec2(sx + w * 0.85, sy - h * 0.18),
            col,
        );
        // eyes (look toward facing)
        let ex = if v.facing > 0 { w * 0.08 } else { -w * 0.08 };
        draw_rectangle(sx + w * 0.28 + ex, sy + h * 0.28, w * 0.14, h * 0.16, Color::new(0.08, 0.08, 0.12, 1.0));
        draw_rectangle(sx + w * 0.58 + ex, sy + h * 0.28, w * 0.14, h * 0.16, Color::new(0.08, 0.08, 0.12, 1.0));
    }

    fn draw_hud(&self, level_name: &str, phase: Phase, winner: Option<usize>, views: &[PView], mode: &str) {
        let mut hud = format!("{level_name}  {mode}  ");
        for v in views {
            hud.push_str(&format!("  P{}:{} ", v.slot + 1, v.score));
        }
        draw_text(&hud, 14.0, 30.0, 26.0, WHITE);
        match phase {
            Phase::Playing => {}
            Phase::RoundEnd => {
                if let Some(w) = winner {
                    draw_text(
                        &format!("P{} scores!", w + 1),
                        screen_width() / 2.0 - 110.0,
                        screen_height() / 2.0 - 40.0,
                        44.0,
                        Color::new(1.0, 0.85, 0.3, 1.0),
                    );
                }
            }
            Phase::MatchEnd => {
                if let Some(w) = winner {
                    draw_text(
                        &format!("P{} wins the match!  Enter = rematch, Esc = menu", w + 1),
                        screen_width() / 2.0 - 330.0,
                        screen_height() / 2.0 - 40.0,
                        36.0,
                        Color::new(1.0, 0.85, 0.3, 1.0),
                    );
                }
            }
        }
    }

    fn draw_touch_buttons(&self) {
        if !self.show_touch {
            return;
        }
        let sw = screen_width();
        let sh = screen_height();
        let alpha = Color::new(1.0, 1.0, 1.0, 0.25);
        draw_circle(80.0, sh - 80.0, 52.0, alpha);
        draw_circle(200.0, sh - 80.0, 52.0, alpha);
        draw_circle(sw - 80.0, sh - 80.0, 58.0, Color::new(1.0, 0.85, 0.3, 0.30));
        draw_text("<", 68.0, sh - 62.0, 44.0, WHITE);
        draw_text(">", 188.0, sh - 62.0, 44.0, WHITE);
        draw_text("JUMP", sw - 118.0, sh - 68.0, 26.0, WHITE);
    }
}
