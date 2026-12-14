//! HopSquad simulation: fixed-timestep (60 ticks/s) platformer core.
//! Pure and deterministic given the same input sequence — a migrating
//! host can resume from a snapshot (see `snapshot`/`restore`).

use crate::level::{Level, TILE};

pub const TICK_HZ: f32 = 60.0;
pub const GRAVITY: f32 = 0.85;
pub const MOVE_SPEED: f32 = 4.3;
pub const JUMP_VEL: f32 = -16.0;
pub const SPRING_VEL: f32 = -23.0;
pub const MAX_FALL: f32 = 17.0;
pub const PLAYER_W: f32 = 26.0;
pub const PLAYER_H: f32 = 38.0;
pub const MAX_PLAYERS: usize = 4;
pub const WIN_SCORE: u32 = 5;
pub const ROUND_END_TICKS: u32 = 100;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Input {
    pub left: bool,
    pub right: bool,
    pub jump: bool,
}

impl Input {
    pub fn pack(&self) -> u8 {
        (self.left as u8) | ((self.right as u8) << 1) | ((self.jump as u8) << 2)
    }
    pub fn unpack(b: u8) -> Self {
        Input {
            left: b & 1 != 0,
            right: b & 2 != 0,
            jump: b & 4 != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Playing = 0,
    RoundEnd = 1,
    MatchEnd = 2,
}

impl Phase {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Phase::RoundEnd,
            2 => Phase::MatchEnd,
            _ => Phase::Playing,
        }
    }
    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone)]
pub struct Player {
    pub slot: usize,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub facing: i8,
    pub grounded: bool,
    pub coyote: i32,
    pub jump_buf: i32,
    pub spawn: (f32, f32),
    pub score: u32,
    pub finished: bool,
}

impl Player {
    fn new(slot: usize, spawn: (f32, f32)) -> Self {
        Player {
            slot,
            x: spawn.0 - PLAYER_W / 2.0,
            y: spawn.1 - PLAYER_H,
            vx: 0.0,
            vy: 0.0,
            facing: 1,
            grounded: false,
            coyote: 0,
            jump_buf: 0,
            spawn,
            score: 0,
            finished: false,
        }
    }
    pub fn respawn(&mut self) {
        self.x = self.spawn.0 - PLAYER_W / 2.0;
        self.y = self.spawn.1 - PLAYER_H;
        self.vx = 0.0;
        self.vy = 0.0;
        self.coyote = 0;
        self.jump_buf = 0;
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + PLAYER_W / 2.0, self.y + PLAYER_H / 2.0)
    }
}

#[derive(Debug, Clone)]
pub struct Sim {
    pub level_idx: usize,
    pub level: Level,
    pub players: Vec<Player>,
    pub gems_taken: u64, // bitmask over level.gems (<= 64 gems/level)
    pub tick: u64,
    pub phase: Phase,
    pub phase_timer: u32,
    pub winner: Option<usize>,
    /// Set when a round ends; the host/frontend calls `load_level` next.
    pub pending_next_level: bool,
}

impl Sim {
    pub fn new(level: Level, level_idx: usize, num_players: usize) -> Self {
        let mut sim = Sim {
            level_idx,
            level,
            players: Vec::new(),
            gems_taken: 0,
            tick: 0,
            phase: Phase::Playing,
            phase_timer: 0,
            winner: None,
            pending_next_level: false,
        };
        for _ in 0..num_players.min(MAX_PLAYERS) {
            sim.add_player();
        }
        sim
    }

    /// Add a player at the next free spawn slot. Returns its slot index.
    pub fn add_player(&mut self) -> Option<usize> {
        if self.players.len() >= MAX_PLAYERS {
            return None;
        }
        let slot = self.players.len();
        let spawn = self.level.spawns[slot % self.level.spawns.len()];
        let mut p = Player::new(slot, spawn);
        p.score = 0;
        self.players.push(p);
        Some(slot)
    }

    pub fn door_open(&self) -> bool {
        self.gems_taken.count_ones() as usize >= self.level.gems.len()
    }

    /// One fixed tick. `inputs[slot]` per player (missing = no input).
    pub fn step(&mut self, inputs: &[Input]) {
        self.tick += 1;
        match self.phase {
            Phase::Playing => {
                for i in 0..self.players.len() {
                    let inp = inputs
                        .get(self.players[i].slot)
                        .copied()
                        .unwrap_or_default();
                    let (level, p) = (&self.level, &mut self.players[i]);
                    Self::step_player(level, p, inp);
                }
                self.check_pickups_and_goal();
            }
            Phase::RoundEnd => {
                if self.phase_timer > 0 {
                    self.phase_timer -= 1;
                }
                if self.phase_timer == 0 {
                    self.phase = Phase::Playing;
                    self.winner = None;
                    self.gems_taken = 0;
                    self.pending_next_level = true;
                    for p in &mut self.players {
                        p.finished = false;
                        p.respawn();
                    }
                }
            }
            Phase::MatchEnd => {}
        }
    }

    fn step_player(level: &Level, p: &mut Player, inp: Input) {
        if p.finished {
            return;
        }
        p.vx = (inp.right as i32 - inp.left as i32) as f32 * MOVE_SPEED;
        if p.vx != 0.0 {
            p.facing = if p.vx > 0.0 { 1 } else { -1 };
        }
        if inp.jump {
            p.jump_buf = 7;
        } else if p.jump_buf > 0 {
            p.jump_buf -= 1;
        }
        if p.grounded {
            p.coyote = 6;
        } else if p.coyote > 0 {
            p.coyote -= 1;
        }
        p.vy = (p.vy + GRAVITY).min(MAX_FALL);
        if p.jump_buf > 0 && (p.grounded || p.coyote > 0) {
            p.vy = JUMP_VEL;
            p.jump_buf = 0;
            p.coyote = 0;
            p.grounded = false;
        }
        // X axis
        let nx = p.x + p.vx;
        if !Self::hits_solid(level, nx, p.y, PLAYER_W, PLAYER_H) {
            p.x = nx;
        }
        // Y axis
        let ny = p.y + p.vy;
        p.grounded = false;
        if !Self::hits_solid(level, p.x, ny, PLAYER_W, PLAYER_H) {
            p.y = ny;
        } else if p.vy > 0.0 {
            while p.y + 1.0 < ny && !Self::hits_solid(level, p.x, p.y + 1.0, PLAYER_W, PLAYER_H) {
                p.y += 1.0;
            }
            p.grounded = true;
            p.vy = 0.0;
        } else if p.vy < 0.0 {
            while p.y - 1.0 > ny && !Self::hits_solid(level, p.x, p.y - 1.0, PLAYER_W, PLAYER_H) {
                p.y -= 1.0;
            }
            p.vy = 0.0;
        }
        // Springs: launch when falling onto a spring tile.
        if p.vy >= 0.0 {
            for &(sx, sy) in &level.springs {
                if p.x + PLAYER_W > sx && p.x < sx + TILE
                    && p.y + PLAYER_H > sy + 2.0 && p.y + PLAYER_H < sy + TILE + 6.0
                {
                    p.vy = SPRING_VEL;
                    p.grounded = false;
                    break;
                }
            }
        }
        // Hazards / falling out of the world.
        let fell = p.y > level.height_px() + 80.0;
        let on_spikes = level.spikes.iter().any(|&(sx, sy)| {
            p.x + PLAYER_W - 4.0 > sx && p.x + 4.0 < sx + TILE
                && p.y + PLAYER_H - 4.0 > sy && p.y + 4.0 < sy + TILE
        });
        if fell || on_spikes {
            p.respawn();
        }
    }

    fn hits_solid(level: &Level, x: f32, y: f32, w: f32, h: f32) -> bool {
        // Sample the rect's corners + edge midpoints (player smaller than a
        // few tiles, speeds < tile size per tick, so this is sufficient and
        // matches the reference implementation's approach).
        let pts = [
            (x, y),
            (x + w - 0.01, y),
            (x, y + h - 0.01),
            (x + w - 0.01, y + h - 0.01),
            (x + w / 2.0, y),
            (x + w / 2.0, y + h - 0.01),
            (x, y + h / 2.0),
            (x + w - 0.01, y + h / 2.0),
        ];
        pts.iter().any(|&(px, py)| level.solid_at_px(px, py))
    }

    fn check_pickups_and_goal(&mut self) {
        let (dx, dy) = self.level.door;
        let door_rect = (dx - 4.0, dy - 8.0, TILE + 8.0, TILE + 8.0);
        for i in 0..self.players.len() {
            let (cx, cy) = self.players[i].center();
            // Gems
            for (gi, &(gx, gy)) in self.level.gems.iter().enumerate() {
                if self.gems_taken & (1u64 << gi) == 0
                    && (cx - gx).abs() < 26.0 && (cy - gy).abs() < 30.0
                {
                    self.gems_taken |= 1u64 << gi;
                }
            }
            // Goal (only once every gem is collected)
            if self.door_open() && !self.players[i].finished {
                let p = &self.players[i];
                if p.x + PLAYER_W > door_rect.0 && p.x < door_rect.0 + door_rect.2
                    && p.y + PLAYER_H > door_rect.1 && p.y < door_rect.1 + door_rect.3
                {
                    self.players[i].finished = true;
                    self.players[i].score += 1;
                    let slot = i;
                    self.winner = Some(slot);
                    self.phase = if self.players[i].score >= WIN_SCORE {
                        Phase::MatchEnd
                    } else {
                        Phase::RoundEnd
                    };
                    self.phase_timer = ROUND_END_TICKS;
                    return;
                }
            }
        }
    }

    // ---- snapshot / restore (host migration + client state transfer) ----

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            tick: self.tick,
            level_idx: self.level_idx,
            phase: self.phase,
            phase_timer: self.phase_timer,
            winner: self.winner,
            gems_taken: self.gems_taken,
            players: self
                .players
                .iter()
                .map(|p| PlayerSnap {
                    slot: p.slot,
                    x: p.x,
                    y: p.y,
                    vx: p.vx,
                    vy: p.vy,
                    facing: p.facing,
                    grounded: p.grounded,
                    score: p.score,
                    finished: p.finished,
                })
                .collect(),
        }
    }

    /// Rebuild a runnable Sim from a snapshot (host migration takeover,
    /// or client-side state reconstruction). `levels` resolves level_idx.
    pub fn restore(levels: &[Level], snap: &Snapshot) -> Sim {
        let level = levels[snap.level_idx % levels.len()].clone();
        let mut sim = Sim {
            level_idx: snap.level_idx,
            level,
            players: Vec::new(),
            gems_taken: snap.gems_taken,
            tick: snap.tick,
            phase: snap.phase,
            phase_timer: snap.phase_timer,
            winner: snap.winner,
            pending_next_level: false,
        };
        for ps in &snap.players {
            let spawn = sim.level.spawns[ps.slot % sim.level.spawns.len()];
            let mut p = Player::new(ps.slot, spawn);
            p.x = ps.x;
            p.y = ps.y;
            p.vx = ps.vx;
            p.vy = ps.vy;
            p.facing = ps.facing;
            p.grounded = ps.grounded;
            p.score = ps.score;
            p.finished = ps.finished;
            sim.players.push(p);
        }
        sim.players.sort_by_key(|p| p.slot);
        sim
    }

    /// Advance to the next level (called by the host between rounds in
    /// the frontend flow; scores are preserved).
    pub fn load_level(&mut self, levels: &[Level], idx: usize) {
        self.level_idx = idx;
        self.level = levels[idx % levels.len()].clone();
        self.gems_taken = 0;
        self.phase = Phase::Playing;
        self.phase_timer = 0;
        self.winner = None;
        self.pending_next_level = false;
        for p in &mut self.players {
            p.spawn = self.level.spawns[p.slot % self.level.spawns.len()];
            p.finished = false;
            p.respawn();
        }
    }
}

/// Compact authoritative state view used for snapshots (host migration
/// takeover + client state transfer).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSnap {
    pub slot: usize,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub facing: i8,
    pub grounded: bool,
    pub score: u32,
    pub finished: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub tick: u64,
    pub level_idx: usize,
    pub phase: Phase,
    pub phase_timer: u32,
    pub winner: Option<usize>,
    pub gems_taken: u64,
    pub players: Vec<PlayerSnap>,
}

