//! HopSquad core library: simulation, levels, netcode session logic.
//! Everything here is window-independent so it can be unit-tested headless.
//! The macroquad frontend lives in main.rs.
pub mod game;
pub mod level;
pub mod net;
pub mod session;
