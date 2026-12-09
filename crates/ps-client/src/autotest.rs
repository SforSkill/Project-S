//! `--autotest`: plays a local match with scripted input, takes screenshots and
//! writes a JSON report, then quits. Used to check a build end to end on a real
//! GPU and window (`docs/client.md`, « Autotest »).

use crate::character::glb::{GlbChar, GlbChars};
use crate::game::{Hud, Screen};
use crate::net::{Clock, GameDataRes, LocalGame, Net};
use crate::settings::Settings;
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use ps_sim_core::cmd::Buttons;
use std::path::PathBuf;

#[derive(Resource)]
pub struct AutoTest {
    pub game: LocalGame,
    /// `--connect ADDR`: join that server instead of hosting a local game.
    pub connect: Option<String>,
    pub seconds: f64,
    pub out: PathBuf,
    /// `--turn DEG`: scripted view rotation, degrees per second (0: keep the spawn view).
    pub turn: f32,
    started: Option<f64>,
    shots_taken: usize,
    frames: u64,
    frame_ms: Vec<f32>,
    max_remote: usize,
    events: u64,
    done: bool,
    /// When the client entered the match: the timed shots count from there, so
    /// a slow load (software renderer) does not photograph the loading screen.
    in_game_at: Option<f64>,
    /// Quit requested (success?, when): the app stays up until the requested
    /// screenshots are on disk, or `SHOT_GRACE` seconds have passed.
    exit_pending: Option<(bool, f64)>,
    /// `--scenario ragdoll`: kill one bot and film its fall.
    ragdoll: Option<RagdollRun>,
}

/// Ragdoll scenario state: the target, when it died, and what was recorded.
#[derive(Default)]
struct RagdollRun {
    target: Option<u8>,
    alive_shot: bool,
    killed_at: Option<f64>,
    /// Where the shooter's eye was when the target died (game units).
    shooter: Vec3,
    /// Body facing at the alive shot: dot(body forward, direction to the shooter).
    facing: Option<f32>,
    shots: usize,
    /// The dead body (it stays on the ground after the respawn).
    corpse: Option<Entity>,
    samples: Vec<serde_json::Value>,
}

/// Seconds after the death: screenshots of the fall.
const RAG_SHOTS: [(f64, &str); 4] = [
    (0.1, "ragdoll-1-impact.png"),
    (0.5, "ragdoll-2-vol.png"),
    (1.5, "ragdoll-3-chute.png"),
    (4.0, "ragdoll-4-au-sol.png"),
];

/// Seconds the app waits for pending screenshots before quitting anyway.
const SHOT_GRACE: f64 = 15.0;

const SHOTS: [(f64, &str); 3] = [
    (5.0, "autotest-1-jeu.png"),
    (10.0, "autotest-2-graphe-reseau.png"),
    (14.0, "autotest-3-scores.png"),
];

impl AutoTest {
    pub fn from_args(args: &[String]) -> Option<AutoTest> {
        let i = args.iter().position(|a| a == "--autotest")?;
        let get = |k: &str| {
            args.iter()
                .position(|a| a == k)
                .and_then(|j| args.get(j + 1))
                .cloned()
        };
        let _ = i;
        Some(AutoTest {
            game: LocalGame {
                map: get("--map").unwrap_or_else(|| "ps_citadel".into()),
                profile: get("--mode").unwrap_or_else(|| "deathmatch".into()),
                bots: get("--bots").and_then(|b| b.parse().ok()).unwrap_or(5),
                fill_bots: false,
                difficulty: 0.5,
            },
            connect: get("--connect"),
            seconds: get("--seconds")
                .and_then(|s| s.parse().ok())
                .unwrap_or(20.0),
            out: get("--out")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("autotest")),
            turn: get("--turn")
                .and_then(|t| t.parse().ok())
                .filter(|t: &f32| t.is_finite())
                .unwrap_or(25.0),
            started: None,
            shots_taken: 0,
            frames: 0,
            frame_ms: Vec::new(),
            max_remote: 0,
            events: 0,
            done: false,
            in_game_at: None,
            exit_pending: None,
            ragdoll: (get("--scenario").as_deref() == Some("ragdoll")).then(RagdollRun::default),
        })
    }
}

pub fn run(
    mut commands: Commands,
    at: Option<ResMut<AutoTest>>,
    mut net: ResMut<Net>,
    clock: Res<Clock>,
    data: Res<GameDataRes>,
    mut settings: ResMut<Settings>,
    mut screen: ResMut<Screen>,
    mut hud: ResMut<Hud>,
    time: Res<Time>,
    mut exit: MessageWriter<AppExit>,
    glb_ids: Res<GlbChars>,
    bodies: Query<(&GlbChar, &Transform)>,
) {
    let Some(mut at) = at else { return };
    let now = clock.now();
    if let Some((ok, since)) = at.exit_pending {
        // Screenshots are read back asynchronously: quitting in the frame that
        // requested them loses them ("Unknown window for screenshot").
        let saved = pending_shots(&at).iter().all(|p| p.is_file());
        if saved || now - since > SHOT_GRACE {
            at.exit_pending = None;
            exit.write(if ok {
                AppExit::Success
            } else {
                AppExit::error()
            });
        }
        return;
    }
    if at.done {
        return;
    }
    let Some(start) = at.started else {
        let _ = std::fs::create_dir_all(&at.out);
        match at.connect.clone() {
            Some(addr) => net.connect(&addr, &settings, data.0.clone(), now),
            None => {
                let g = at.game.clone();
                net.host(&g, &settings, data.0.clone(), now);
            }
        }
        *screen = Screen::Game;
        at.started = Some(now);
        return;
    };
    let t = now - start;
    at.frames += 1;
    at.frame_ms.push(time.delta_secs() * 1000.0);
    let Some(s) = &mut net.session else {
        at.done = true;
        write_report(&at, None, "session perdue");
        exit.write(AppExit::error());
        return;
    };
    if s.client.in_game() && at.ragdoll.is_some() {
        let remotes = s.client.remote_players(now);
        at.max_remote = at.max_remote.max(remotes.len());
        let me = s.client.me();
        let eye = hud.eye;
        let out = at.out.clone();
        let rag = at.ragdoll.as_mut().expect("checked");
        if rag.target.is_none() {
            rag.target = remotes
                .iter()
                .filter(|r| Some(r.id) != me && r.alive())
                .min_by(|a, b| a.origin.distance(eye).total_cmp(&b.origin.distance(eye)))
                .map(|r| r.id);
        }
        let target = rag
            .target
            .and_then(|id| remotes.iter().find(|r| r.id == id));
        let body = rag
            .corpse
            .or_else(|| rag.target.and_then(|id| glb_ids.get(id)))
            .and_then(|e| bodies.get(e).ok());
        let mut b = 0u32;
        let aim = match (target, rag.killed_at) {
            (Some(r), None) if r.alive() => {
                let ready = body.is_some_and(|(c, _)| c.shown());
                // Body facing, checked once the GLB body is drawn: it must look
                // where the bot looks (its view yaw).
                if ready && rag.facing.is_none() {
                    let fwd = body.map(|(_, t)| t.rotation * Vec3::Z).unwrap_or(Vec3::Z);
                    let view = ps_sim_core::math::angles_to_forward(0.0, r.yaw);
                    rag.facing = Some(fwd.dot(view));
                }
                if ready && !rag.alive_shot && t > 4.0 {
                    rag.alive_shot = true;
                    commands
                        .spawn(Screenshot::primary_window())
                        .observe(save_to_disk(out.join("ragdoll-0-vivant.png")));
                } else if rag.alive_shot && t > 4.5 && ((t * 6.0) as u64).is_multiple_of(2) {
                    // Taps (recoil resets between them).
                    b |= Buttons::ATTACK;
                }
                Some(r.origin + Vec3::Y * 52.0)
            }
            (Some(r), None) => {
                rag.killed_at = Some(t);
                rag.corpse = rag.target.and_then(|id| glb_ids.get(id));
                rag.shooter = eye;
                Some(r.origin + Vec3::Y * 20.0)
            }
            (_, Some(_)) => body
                .and_then(|(c, _)| c.ragdoll())
                .map(|p| p.pelvis)
                .or(target.map(|r| r.origin)),
            (None, None) => None,
        };
        if let Some(killed) = rag.killed_at {
            let since = t - killed;
            if let Some(p) = body.and_then(|(c, _)| c.ragdoll()) {
                rag.samples.push(serde_json::json!({
                    "t": since,
                    "age": p.age,
                    "pelvis": [p.pelvis.x, p.pelvis.y, p.pelvis.z],
                    "head_y": p.head.y,
                    "lowest_y": p.lowest,
                    "asleep": p.asleep,
                }));
            }
            if rag.shots < RAG_SHOTS.len() && since >= RAG_SHOTS[rag.shots].0 {
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(out.join(RAG_SHOTS[rag.shots].1)));
                rag.shots += 1;
            }
        }
        s.timeline.set_buttons(now, Buttons(b));
        if let Some(a) = aim {
            let mut v = ps_sim_core::math::forward_to_angles(a - eye);
            // Stay on target while the body falls (no recoil chase after the kill).
            v.pitch = v.pitch.clamp(-60.0, 60.0);
            s.timeline.set_view(now, v);
        }
        let finished = rag.shots == RAG_SHOTS.len() && rag.killed_at.is_some_and(|k| t - k > 4.5);
        if finished || t >= at.seconds {
            at.done = true;
            let ok = finished;
            write_report(&at, Some(&s.client), if ok { "ok" } else { "bot non tué" });
            net.disconnect(now);
            at.exit_pending = Some((ok, now));
        }
        return;
    }
    if s.client.in_game() {
        at.max_remote = at.max_remote.max(s.client.remote_players(now).len());
        // Scripted input: strafe left/right with counter-strafe stops, turn, shoot in bursts.
        let phase = (t * 1.25) as u64 % 4;
        let mut b = match phase {
            0 => Buttons::FORWARD | Buttons::LEFT,
            1 => 0,
            2 => Buttons::FORWARD | Buttons::RIGHT,
            _ => 0,
        };
        if phase % 2 == 1 && ((t * 8.0) as u64).is_multiple_of(3) {
            b |= Buttons::ATTACK;
        }
        s.timeline.set_buttons(now, Buttons(b));
        let mut v = s.timeline.view();
        v.yaw += (time.delta_secs() * at.turn)
            * if ((t / 6.0) as u64).is_multiple_of(2) {
                1.0
            } else {
                -1.0
            };
        v.pitch = -3.0;
        s.timeline.set_view(now, v);
    }
    at.events = s.client.stats.urgent_events;
    settings.net_graph = t > 8.0;
    hud.scoreboard = t > 13.0;
    hud.inspector = t > 13.0;
    if s.client.in_game() && at.in_game_at.is_none() {
        at.in_game_at = Some(now);
    }
    let played = at.in_game_at.map_or(0.0, |g| now - g);
    if at.in_game_at.is_some() && at.shots_taken < SHOTS.len() && played >= SHOTS[at.shots_taken].0
    {
        let path = at.out.join(SHOTS[at.shots_taken].1);
        commands
            .spawn(Screenshot::primary_window())
            .observe(save_to_disk(path));
        at.shots_taken += 1;
    }
    // Once in game, the run also lasts until its timed shots are taken (a slow
    // load would otherwise skip the last ones), within `SHOT_GRACE` more seconds.
    let shots_due = at.in_game_at.is_some() && at.shots_taken < SHOTS.len();
    if t >= at.seconds && (!shots_due || t >= at.seconds + SHOTS[SHOTS.len() - 1].0 + SHOT_GRACE) {
        at.done = true;
        let ok = s.client.in_game();
        write_report(&at, Some(&s.client), if ok { "ok" } else { "pas en jeu" });
        net.disconnect(now);
        at.exit_pending = Some((ok, now));
    }
}

/// Files of the screenshots requested so far (timed and ragdoll ones).
fn pending_shots(at: &AutoTest) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = SHOTS
        .iter()
        .take(at.shots_taken)
        .map(|s| at.out.join(s.1))
        .collect();
    if let Some(r) = &at.ragdoll {
        if r.alive_shot {
            files.push(at.out.join("ragdoll-0-vivant.png"));
        }
        files.extend(RAG_SHOTS.iter().take(r.shots).map(|s| at.out.join(s.1)));
    }
    files
}

fn write_report(at: &AutoTest, c: Option<&ps_netclient::NetClient>, status: &str) {
    let mut ms = at.frame_ms.clone();
    ms.sort_by(|a, b| a.total_cmp(b));
    let pct = |p: f32| {
        if ms.is_empty() {
            0.0
        } else {
            ms[((ms.len() - 1) as f32 * p) as usize]
        }
    };
    let avg = if ms.is_empty() {
        0.0
    } else {
        ms.iter().sum::<f32>() / ms.len() as f32
    };
    let st = c.map(|c| c.stats.clone()).unwrap_or_default();
    let report = serde_json::json!({
        "status": status,
        "server": at.connect.clone().unwrap_or_else(|| "local (embarqué)".into()),
        // With --connect the server chooses map and mode: --map/--mode are not used.
        "map": if at.connect.is_some() { serde_json::Value::Null } else { at.game.map.clone().into() },
        "mode": if at.connect.is_some() { serde_json::Value::Null } else { at.game.profile.clone().into() },
        "bots": at.game.bots,
        "seconds": at.seconds,
        "frames": at.frames,
        "frame_ms": { "avg": avg, "p50": pct(0.5), "p95": pct(0.95), "p99": pct(0.99), "max": pct(1.0) },
        "fps_avg": if avg > 0.0 { 1000.0 / avg } else { 0.0 },
        "max_remote_players": at.max_remote,
        "net": {
            "tick_rate": c.map(|c| c.rate()).unwrap_or(0.0),
            "snapshots": st.snapshots,
            "snapshots_lost": st.snapshots_lost,
            "snapshot_bytes_avg": if st.snapshots > 0 { st.snapshot_bytes as f64 / st.snapshots as f64 } else { 0.0 },
            "corrections": st.corrections,
            "correction_p95": st.correction_p95,
            "rtt_ms": st.rtt_ms,
            "jitter_ms": st.jitter_ms,
            "interp_ticks": st.interp_ticks,
            "cmd_buffer": st.cmd_buffer,
            "urgent_events": st.urgent_events,
            "decode_errors": st.decode_errors,
            "shots_inspected": c.map(|c| c.shots.len()).unwrap_or(0),
        },
        // Timed shots count from the start of the match (tools/media/capture.py
        // of the website reads this to pick its image).
        "shots_from": "in_game",
        "screenshots": SHOTS.iter().take(at.shots_taken).map(|s| s.1).collect::<Vec<_>>(),
        "ragdoll": at.ragdoll.as_ref().map(|r| serde_json::json!({
            "target": r.target,
            "killed_at": r.killed_at,
            "shooter": [r.shooter.x, r.shooter.y, r.shooter.z],
            "facing_dot": r.facing,
            "screenshots": RAG_SHOTS.iter().take(r.shots).map(|s| s.1).collect::<Vec<_>>(),
            "samples": r.samples,
        })),
    });
    let path = at.out.join("autotest-report.json");
    match std::fs::write(
        &path,
        serde_json::to_string_pretty(&report).unwrap_or_default(),
    ) {
        Ok(()) => println!("autotest : {status}, rapport {}", path.display()),
        Err(e) => eprintln!("autotest : rapport impossible ({e})"),
    }
}
