# HopSquad

A tiny **party platformer** for **1–4 players, online or local** —
built in Rust to run everywhere: **Windows, macOS, Linux, Android,
iOS and Web** from one codebase.

Collect every gem to open the door, race your friends to it, first
to 5 points wins. If the host's connection dies mid-game, another
player automatically takes over hosting — nobody has to restart.

> HopSquad is an original game. The neighbouring `pico-park` repo
> (a C++ reverse-engineering reference) only informed the
> engineering (fixed-timestep sim, data formats, pitfall list) —
> see `ARCHITECTURE.md`.

## Play

**Offline (same device):** choose *Play Offline*, pick 1–4 players.
- P1: `A`/`D` move, `W`/`Space` jump (or touch buttons)
- P2: `←`/`→`, `↑`  ·  P3: `J`/`L`, `I`  ·  P4: keypad `4`/`6`/`8`

**Online (friends together):**
1. One person picks **Host Online** — the screen shows an address
   like `192.168.1.20:7777` (use your LAN IP, or your public IP with
   port `7777` forwarded, or a VPN like Tailscale).
2. Everyone else picks **Join Online** and types that address.
3. Play! Esc leaves. If the host crashes/quits, the game elects a new
   host automatically (see `ARCHITECTURE.md` → Host migration).

**Mobile:** touch buttons appear automatically on touchscreens.

## Build & run (developers)

Requires Rust (`rustup`). One command per platform:

```bash
# Desktop (Linux/Windows/macOS) — play it now
cargo run --release

# Tests: simulation, election logic, real-UDP loopback netcode
cargo test

# Web (compile-check; browser netplay needs WebRTC, see ARCHITECTURE)
rustup target add wasm32-unknown-unknown
cargo check --target wasm32-unknown-unknown

# Android (needs the Android NDK + cargo-apk, see below)
rustup target add aarch64-linux-android
cargo install cargo-apk
cargo apk build --release      # produces an .apk you can sideload/share
```

**iOS** uses the same code but must be built on a Mac with Xcode
(free Apple ID signing works for personal installs). The
cross-platform GitHub Actions workflow (`.github/workflows/`) builds
and tests on Linux/Windows/macOS for every push and uploads release
binaries — players on those systems never need Rust installed.

## Project layout

- `src/game.rs` — 60 Hz fixed-timestep simulation (pure, headless-testable)
- `src/level.rs` + `levels/` — original ASCII level format (`# . P o D ^ ~`)
- `src/net.rs` — wire protocol + renet UDP host/client transports
- `src/session.rs` — host-migration election (lowest remaining peer id)
- `src/main.rs` — macroquad frontend: menus, touch controls, interpolation

See [`ARCHITECTURE.md`](ARCHITECTURE.md) for the engine rationale,
netcode design, host-migration mechanics and roadmap.
