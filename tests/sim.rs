use hop_squad::game::{Input, Phase, Sim, WIN_SCORE};
use hop_squad::level::builtin_levels;

#[test]
fn builtin_levels_are_valid() {
    let levels = builtin_levels();
    assert_eq!(levels.len(), 3);
    for lv in &levels {
        assert_eq!(lv.spawns.len(), 4, "{} spawns", lv.name);
        assert!(!lv.gems.is_empty(), "{} gems", lv.name);
        assert!(lv.w >= 20 && lv.h >= 10);
    }
}

#[test]
fn player_falls_and_lands() {
    let levels = builtin_levels();
    let mut sim = Sim::new(levels[0].clone(), 0, 2);
    for _ in 0..180 {
        sim.step(&[]);
    }
    assert!(sim.players[0].grounded, "player should land on the ground");
    assert!(sim.players[0].y > 0.0);
}

#[test]
fn run_right_and_jump() {
    let levels = builtin_levels();
    let mut sim = Sim::new(levels[0].clone(), 0, 1);
    let x0 = sim.players[0].x;
    let mut jumped = false;
    for f in 0..300 {
        let inp = Input {
            left: false,
            right: true,
            jump: f % 60 < 10,
        };
        if sim.players[0].vy < -5.0 {
            jumped = true;
        }
        sim.step(&[inp]);
    }
    assert!(sim.players[0].x > x0 + 100.0, "ran right: {}", sim.players[0].x);
    assert!(jumped, "jump velocity observed");
}

#[test]
fn gems_open_the_door_and_goal_scores() {
    let levels = builtin_levels();
    let mut sim = Sim::new(levels[0].clone(), 0, 1);
    // Collect every gem by teleporting onto it.
    let gems = sim.level.gems.clone();
    for &(gx, gy) in &gems {
        sim.players[0].x = gx - 13.0;
        sim.players[0].y = gy - 19.0;
        sim.players[0].vx = 0.0;
        sim.players[0].vy = 0.0;
        sim.step(&[]);
    }
    assert!(sim.door_open(), "all gems collected opens the door");
    // Enter the door.
    let (dx, dy) = sim.level.door;
    sim.players[0].x = dx + 3.0;
    sim.players[0].y = dy;
    sim.players[0].vy = 0.0;
    sim.step(&[]);
    assert_eq!(sim.winner, Some(0));
    assert_eq!(sim.players[0].score, 1);
    assert!(matches!(sim.phase, Phase::RoundEnd | Phase::MatchEnd));
}

#[test]
fn spring_launches() {
    let levels = builtin_levels();
    let mut sim = Sim::new(levels[0].clone(), 0, 1);
    let (sx, sy) = sim.level.springs[0];
    sim.players[0].x = sx + 3.0;
    sim.players[0].y = sy - 40.0;
    sim.players[0].vy = 4.0;
    let mut launched = false;
    for _ in 0..30 {
        sim.step(&[]);
        if sim.players[0].vy < -15.0 {
            launched = true;
            break;
        }
    }
    assert!(launched, "spring should launch the player upward");
}

#[test]
fn spikes_respawn_at_spawn() {
    let levels = builtin_levels();
    let mut sim = Sim::new(levels[2].clone(), 2, 1);
    let (sx, sy) = sim.level.spikes[0];
    sim.players[0].x = sx + 3.0;
    sim.players[0].y = sy;
    sim.step(&[]);
    let (spawn_x, spawn_y) = sim.players[0].spawn;
    assert!(
        (sim.players[0].x - (spawn_x - 13.0)).abs() < 1.0
            && (sim.players[0].y - (spawn_y - 38.0)).abs() < 1.0,
        "player respawned at spawn"
    );
}

#[test]
fn snapshot_restore_continues_identically() {
    let levels = builtin_levels();
    let mut sim = Sim::new(levels[0].clone(), 0, 2);
    let inputs: Vec<Input> = (0..200)
        .map(|f| Input {
            left: false,
            right: f % 3 != 0,
            jump: f % 50 < 8,
        })
        .collect();
    for inp in &inputs[..120] {
        sim.step(&[*inp, *inp]);
    }
    let snap = sim.snapshot();
    let mut restored = Sim::restore(&levels, &snap);
    assert_eq!(restored.tick, 120);
    for inp in &inputs[120..] {
        sim.step(&[*inp, *inp]);
        restored.step(&[*inp, *inp]);
    }
    for i in 0..2 {
        let (a, b) = (&sim.players[i], &restored.players[i]);
        assert!((a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01, "player {i} diverged");
        assert_eq!(a.score, b.score);
    }
    assert_eq!(sim.tick, restored.tick);
}

#[test]
fn match_end_at_win_score() {
    let levels = builtin_levels();
    let mut sim = Sim::new(levels[0].clone(), 0, 1);
    sim.players[0].score = WIN_SCORE - 1;
    for &(gx, gy) in &sim.level.gems.clone() {
        sim.players[0].x = gx - 13.0;
        sim.players[0].y = gy - 19.0;
        sim.players[0].vy = 0.0;
        sim.step(&[]);
    }
    let (dx, dy) = sim.level.door;
    sim.players[0].x = dx + 3.0;
    sim.players[0].y = dy;
    sim.players[0].vy = 0.0;
    sim.step(&[]);
    assert_eq!(sim.phase, Phase::MatchEnd);
}
