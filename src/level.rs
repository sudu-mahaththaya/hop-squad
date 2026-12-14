//! ASCII level format (original to HopSquad):
//!   line 1: `name <display name>`
//!   then equal-length rows using:
//!     '#' solid   '.' empty   'P' player spawn (scan order = slot order)
//!     'o' gem     'D' goal door   '^' spring   '~' spikes (hazard)
use std::fmt;

pub const TILE: f32 = 32.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Tile {
    Empty,
    Solid,
    Spawn(usize),
    Gem(usize),
    Door,
    Spring,
    Spikes,
}

#[derive(Debug, Clone)]
pub struct Level {
    pub name: String,
    pub w: usize,
    pub h: usize,
    pub tiles: Vec<Tile>, // row-major
    pub spawns: Vec<(f32, f32)>, // feet-centre spawn points, slot order
    pub gems: Vec<(f32, f32)>,   // gem centres
    pub door: (f32, f32),        // door tile top-left (world px)
    pub springs: Vec<(f32, f32)>, // spring tile top-left
    pub spikes: Vec<(f32, f32)>, // spike tile top-left
}

impl Level {
    pub fn tile_at(&self, tx: i32, ty: i32) -> &Tile {
        if ty >= self.h as i32 {
            return &Tile::Empty; // open bottom: falling out respawns (sim)
        }
        if tx < 0 || ty < 0 || tx as usize >= self.w {
            return &Tile::Solid; // walls at the world edges
        }
        &self.tiles[ty as usize * self.w + tx as usize]
    }
    pub fn solid_at_px(&self, px: f32, py: f32) -> bool {
        let tx = (px / TILE).floor() as i32;
        let ty = (py / TILE).floor() as i32;
        matches!(self.tile_at(tx, ty), Tile::Solid)
    }
    pub fn width_px(&self) -> f32 {
        self.w as f32 * TILE
    }
    pub fn height_px(&self) -> f32 {
        self.h as f32 * TILE
    }
}

#[derive(Debug)]
pub struct LevelError(pub String);
impl fmt::Display for LevelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "level error: {}", self.0)
    }
}
impl std::error::Error for LevelError {}

pub fn parse_level(text: &str) -> Result<Level, LevelError> {
    let mut lines = text.lines();
    let header = lines.next().ok_or_else(|| LevelError("empty level".into()))?;
    let name = header
        .strip_prefix("name ")
        .ok_or_else(|| LevelError(format!("first line must start with 'name ': {header:?}")))?
        .trim()
        .to_string();
    let rows: Vec<&str> = lines.filter(|l| !l.is_empty()).collect();
    if rows.is_empty() {
        return Err(LevelError("no tile rows".into()));
    }
    let w = rows[0].chars().count();
    let h = rows.len();
    if w == 0 {
        return Err(LevelError("zero-width level".into()));
    }
    let mut tiles = Vec::with_capacity(w * h);
    let mut spawns = Vec::new();
    let mut gems = Vec::new();
    let mut springs = Vec::new();
    let mut spikes = Vec::new();
    let mut door: Option<(f32, f32)> = None;
    for (y, row) in rows.iter().enumerate() {
        if row.chars().count() != w {
            return Err(LevelError(format!(
                "row {y} has width {} != {w}",
                row.chars().count()
            )));
        }
        for (x, ch) in row.chars().enumerate() {
            let px = x as f32 * TILE;
            let py = y as f32 * TILE;
            let t = match ch {
                '#' => Tile::Solid,
                '.' => Tile::Empty,
                'P' => {
                    spawns.push((px + TILE / 2.0, py + TILE)); // feet centre
                    Tile::Spawn(spawns.len() - 1)
                }
                'o' => {
                    gems.push((px + TILE / 2.0, py + TILE / 2.0));
                    Tile::Gem(gems.len() - 1)
                }
                'D' => {
                    if door.is_some() {
                        return Err(LevelError("multiple doors".into()));
                    }
                    door = Some((px, py));
                    Tile::Door
                }
                '^' => {
                    springs.push((px, py));
                    Tile::Spring
                }
                '~' => {
                    spikes.push((px, py));
                    Tile::Spikes
                }
                other => return Err(LevelError(format!("unknown char {other:?} at {x},{y}"))),
            };
            tiles.push(t);
        }
    }
    if spawns.is_empty() {
        return Err(LevelError("no player spawns".into()));
    }
    if gems.is_empty() {
        return Err(LevelError("no gems".into()));
    }
    let door = door.ok_or_else(|| LevelError("no door".into()))?;
    Ok(Level {
        name,
        w,
        h,
        tiles,
        spawns,
        gems,
        door,
        springs,
        spikes,
    })
}

/// The three built-in levels, in round order.
pub fn builtin_levels() -> Vec<Level> {
    const L1: &str = include_str!("../levels/level1.txt");
    const L2: &str = include_str!("../levels/level2.txt");
    const L3: &str = include_str!("../levels/level3.txt");
    [L1, L2, L3]
        .iter()
        .map(|t| parse_level(t).expect("built-in level must parse"))
        .collect()
}
