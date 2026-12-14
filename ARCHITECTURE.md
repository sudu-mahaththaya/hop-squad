# HopSquad architecture

An original, cross-platform party platformer in Rust: 1–4 players
locally on one device, or online (host + up to 3 friends) across
Windows / macOS / Linux / Android / iOS / Web. This document records
*why* the stack was chosen and how the moving parts fit, so the next
person doesn't have to re-derive it.

## Engine/language choice

**Rust + macroquad + renet**, one codebase for every platform:

| Requirement | How it's met |
|---|---|
| Windows, macOS, Linux players | `cargo build --release` — macroquad (miniquad/OpenGL) runs natively on all three |
| Android players | macroquad supports Android; build with `cargo apk` + NDK (see README) |
| iOS players | same macroquad codebase; needs a Mac + Xcode to build/sign (not possible from Linux CI alone) |
| Web players | `wasm32-unknown-unknown` target compiles today; browser *netplay* needs a WebRTC transport (UDP doesn't exist in browsers) — roadmap below |
| Performance | fixed-timestep sim is trivially cheap; rendering is a few hundred rects/circles; snapshot traffic ~20 Hz × <1 KB. 60 fps on any phone |
| "Anyone can play easy" | menu-first UI (no config files), touch buttons appear automatically on touch devices, join by typing one `ip:7777` address |

Why not Bevy? It's the serious upgrade path (official mobile/web
support, mature ECS), but compile times and API churn are heavy for a
game this size. macroquad gets a playable build in minutes, and all
game logic lives in a window-independent core (`game.rs`, `level.rs`,
`net.rs`, `session.rs`) so swapping the frontend later is contained.

Why not Godot/Unity C#? The request was Rust-first; Rust also gives
one binary per platform with no runtime installs for players.

## Layout

```
Cargo.toml            deps: macroquad (render/input), renet + renet_netcode (UDP)
levels/*.txt          original ASCII levels ('#' '.' 'P' 'o' 'D' '^' '~')
src/lib.rs            core library (testable headless)
src/level.rs          level format + parser
src/game.rs           fixed-timestep simulation + snapshots
src/net.rs            wire protocol + renet transports
src/session.rs        pure lobby logic (host election)
src/main.rs           macroquad frontend: menus, local play, host, client, migration UI
tests/                sim tests + real-UDP loopback netcode test
.github/workflows/    CI: tests + desktop release builds + wasm check
```

## Simulation (game.rs)

- Fixed 60 ticks/s, integer-friendly floats, no RNG in the sim:
  same inputs ⇒ same world. This is what makes host migration and
  client interpolation simple.
- Player: 26×38 px, gravity 0.85, move 4.3 px/tick, jump −16 (with
  coyote time + jump buffering), springs −23 launch.
- Round: collect every gem → the door opens → first player in scores
  (first to 5 wins the match); falling/spikes respawn at your spawn.
- `Snapshot`/`restore` captures the complete authoritative state
  (players, gems bitmask, phase, scores, tick) in one struct.

## Netcode (net.rs) — host-authoritative star

- **Clients** send only 5-byte input packets (seq + button bitfield)
  over an unreliable channel, every frame.
- **Host** runs the sim, broadcasts a snapshot at 20 Hz on the same
  unreliable channel; clients interpolate between the last two
  snapshots (60 ms delay).
- **Reliable channel**: `HELLO` (join, carries the client's pre-bound
  listener address + previous slot), `WELCOME` (slot assignment),
  `PEERLIST` (1 Hz: host id + everyone’s advertised address),
  `HOSTCHANGED`.
- The host also plays (slot 0). Slots are stable for the session:
  disconnecting keeps your slot reserved, rejoining with your
  previous slot reclaims it (spectators beyond 4 players).

## Host migration

Mechanics, in order:

1. Every peer, on joining, binds its own UDP listener and advertises
   `lan-ip:port` in HELLO. The host distributes these in PEERLIST.
2. Clients watch snapshot arrival. >2.5 s of silence ⇒ host assumed
   dead.
3. Election is deterministic: **lowest client_id among remaining
   peers** wins (`session::elect_host`, unit-tested). Everyone with
   the same PEERLIST agrees without extra traffic.
4. The winner starts a renet server **on its pre-bound listener** (so
   its advertised address never changes), restores the sim from its
   last snapshot, and resumes ticking/broadcasting. Everyone else
   drops their client and reconnects to the winner's advertised
   address, re-HELLOing with their previous slot.
5. Brief freeze expected (election window + reconnect); in-flight
   inputs are lost, positions continue from the last snapshot.

**Limitations (honest):** migration is seamless on a LAN. Over the
internet, the new host must be *reachable* at its advertised address
(public IP / port-forward / VPN). Behind CGNAT with no forwarding,
clients can't connect to the new host — the fix for that is a
WebRTC mesh transport (matchbox / renet-cross) where every pair of
peers already has a data channel, listed as roadmap step 1.

## Roadmap

1. **WebRTC transport** (`renet-cross` or `matchbox_socket`) behind
   the same `net.rs` protocol: browser play + NAT-traversal-free
   migration (true P2P mesh). The migration design above survives
   unchanged — election + snapshot takeover; only connection
   establishment changes.
2. **Android release signing** (`cargo apk`) and an **iOS Xcode**
   project wrapper; store metadata.
3. Sound (synthesized tones are enough; no assets needed), particles,
   more levels, gamepad support via macroquad's gamepad input.
4. Optional dedicated-server mode: the host code already runs
   headless logic-wise; a `dedicated` binary flag can host without a
   window for cheap VPS lobbies.

## Testing

`cargo test` covers: level validity, physics (land/run/jump/spring/
spikes/gems/door/match-end), snapshot-restore determinism (a migrated
host continues bit-identically), election logic, and a real loopback
UDP exchange (HELLO→WELCOME→PEERLIST, input→host, snapshot→client).
The GUI itself is smoke-tested by running the binary; there is no
screenshot harness yet.
