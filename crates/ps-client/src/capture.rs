//! `--capture-map <carte>`: loads a map (structure, GLB dressing, lighting) with
//! no server or session, puts the camera at the given points, writes one PNG per
//! point and quits. Meant for map thumbnails and for checking the render under
//! Xvfb (software rendering). See `docs/client.md`, « Capture de carte ».

use crate::character::glb::{GlbChar, GlbInput};
use crate::dressing::{ContentDir, Dressings};
use crate::game::MainCam;
use crate::net::GameDataRes;
use crate::textures::SurfaceTextures;
use crate::world::{MapEntity, spawn_map};
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};
use ps_engine_character::anim::Hold;
use ps_engine_character::style::PaletteId;
use std::path::PathBuf;

/// Frames to let pipelines compile and scenes instantiate after loading ends.
const SETTLE_FRAMES: u32 = 90;
/// Frames between placing the camera and the screenshot.
const SHOT_FRAMES: u32 = 8;
/// Give up waiting for assets after this many frames (reported on stderr).
const LOAD_TIMEOUT_FRAMES: u32 = 3000;

#[derive(Resource)]
pub struct MapShot {
    pub map: String,
    /// Camera points: x, y, z in game units, yaw and pitch in degrees (game convention).
    pub cams: Vec<[f32; 5]>,
    pub out: PathBuf,
    pub size: (u32, u32),
    /// Demo characters (`--char x,y,z,yaw,vfwd,vright,hold,team[,flags[,weapon]]`).
    pub chars: Vec<DemoChar>,
    phase: Phase,
    frames: u32,
    next: usize,
}

/// A GLB character placed by hand: game units, degrees, velocity in its own frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DemoChar {
    pub pos: Vec3,
    pub yaw: f32,
    pub vel: Vec3,
    pub hold: Hold,
    pub palette: PaletteId,
    /// `c` crouched, `a` airborne, `d` dead, `f` firing, `w` planting, `t` throw, `s` switch.
    pub flags: String,
    /// Weapon id of `configs/weapons.toml` (e.g. `rifle`), to show its own model.
    pub weapon: Option<String>,
}

#[derive(PartialEq)]
enum Phase {
    Spawn,
    Load,
    Shoot,
    Flush,
}

impl MapShot {
    pub fn from_args(args: &[String]) -> Option<MapShot> {
        let map = value(args, "--capture-map")?;
        let cams = args
            .windows(2)
            .filter(|w| w[0] == "--cam")
            .filter_map(|w| parse_cam(&w[1]))
            .collect();
        let size = value(args, "--size")
            .and_then(|s| {
                let (w, h) = s.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?))
            })
            .unwrap_or((1280, 720));
        Some(MapShot {
            map,
            cams,
            out: value(args, "--out").map_or_else(|| PathBuf::from("mapshots"), PathBuf::from),
            size,
            chars: args
                .windows(2)
                .filter(|w| w[0] == "--char")
                .filter_map(|w| parse_char(&w[1]))
                .collect(),
            phase: Phase::Spawn,
            frames: 0,
            next: 0,
        })
    }
}

fn value(args: &[String], key: &str) -> Option<String> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// `x,y,z,yaw,vfwd,vright,hold,team[,flags[,weapon]]`; hold: empty|pistol|rifle|sniper|knife|grenade|bomb,
/// flags: `c` crouched, `a` airborne, `d` dead, `f` firing, `w` planting, `t` throw, `s` switch, `i` inspect;
/// team: red|blue; weapon: id of `configs/weapons.toml` (`rifle`, `flash`…) for its own model.
fn parse_char(s: &str) -> Option<DemoChar> {
    let p: Vec<&str> = s.split(',').map(str::trim).collect();
    if p.len() < 8 {
        return None;
    }
    let f = |i: usize| p[i].parse::<f32>().ok().filter(|v| v.is_finite());
    let hold = match p[6] {
        "empty" => Hold::Empty,
        "pistol" => Hold::Pistol,
        "rifle" => Hold::Rifle,
        "sniper" => Hold::Sniper,
        "knife" => Hold::Knife,
        "grenade" => Hold::Grenade,
        "bomb" => Hold::Bomb,
        _ => return None,
    };
    let palette = match p[7] {
        "red" => PaletteId::Red,
        "blue" => PaletteId::Blue,
        _ => return None,
    };
    Some(DemoChar {
        pos: Vec3::new(f(0)?, f(1)?, f(2)?),
        yaw: f(3)?,
        vel: Vec3::new(f(5)?, 0.0, f(4)?),
        hold,
        palette,
        flags: p.get(8).unwrap_or(&"").to_string(),
        weapon: p.get(9).filter(|w| !w.is_empty()).map(|w| w.to_string()),
    })
}

/// `x,y,z,yaw,pitch`.
fn parse_cam(s: &str) -> Option<[f32; 5]> {
    let v: Vec<f32> = s
        .split(',')
        .map(|p| p.trim().parse().ok())
        .collect::<Option<_>>()?;
    <[f32; 5]>::try_from(v)
        .ok()
        .filter(|c| c.iter().all(|x| x.is_finite()))
}

pub fn run(
    mut commands: Commands,
    shot: Option<ResMut<MapShot>>,
    data: Res<GameDataRes>,
    content: Res<ContentDir>,
    mut dressings: ResMut<Dressings>,
    assets: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    textures: Res<SurfaceTextures>,
    mut ambient: ResMut<bevy::light::GlobalAmbientLight>,
    mut cam: Query<&mut Transform, With<MainCam>>,
    glb: Option<Res<crate::character::glb::GlbAssets>>,
    demo: Query<&GlbChar>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(mut s) = shot else { return };
    s.frames += 1;
    match s.phase {
        Phase::Spawn => {
            let Some(def) = data.0.maps.get(&s.map) else {
                eprintln!("capture : carte inconnue : {}", s.map);
                exit.write(AppExit::error());
                s.phase = Phase::Flush;
                s.frames = 0;
                return;
            };
            let _ = std::fs::create_dir_all(&s.out);
            if s.cams.is_empty() {
                s.cams.push(overview(def));
            }
            let dressed = crate::dressing::spawn_props(
                &mut commands,
                &mut dressings,
                &content.0,
                &assets,
                &s.map,
            );
            spawn_map(
                &mut commands,
                &mut meshes,
                &mut materials,
                def,
                &data.0.materials,
                &textures,
                dressed.as_ref(),
                &mut ambient,
            );
            if let Some(g) = &glb {
                for c in &s.chars {
                    let mut ch = GlbChar::new(c.palette);
                    ch.input = GlbInput {
                        local_vel: c.vel,
                        duck: if c.flags.contains('c') { 1.0 } else { 0.0 },
                        on_ground: !c.flags.contains('a'),
                        alive: !c.flags.contains('d'),
                        hold: c.hold,
                        working: c.flags.contains('w'),
                        weapon_key: c
                            .weapon
                            .as_deref()
                            .and_then(|w| data.0.catalog.by_name(w))
                            .map_or(u16::MAX, |w| w.0 as u16),
                        ..default()
                    };
                    ch.fire = c.flags.contains('f');
                    // Timed poses held mid-way: `t` throw (wind-up), `s` switch.
                    if c.flags.contains('t') {
                        ch.freeze = Some((crate::character::glb::PoseAct::Throw, 0.3));
                    } else if c.flags.contains('s') {
                        ch.freeze = Some((crate::character::glb::PoseAct::Switch, 0.3));
                    } else if c.flags.contains('i') {
                        ch.freeze = Some((crate::character::glb::PoseAct::Inspect, 0.3));
                    }
                    commands.spawn((
                        WorldAssetRoot(g.scene(true)),
                        ch,
                        Transform {
                            translation: c.pos * crate::world::SCALE,
                            rotation: Quat::from_rotation_y(c.yaw.to_radians()),
                            scale: Vec3::splat(crate::world::SCALE),
                        },
                        Visibility::Hidden,
                        MapEntity,
                    ));
                }
            }
            s.phase = Phase::Load;
            s.frames = 0;
        }
        Phase::Load => {
            let props = dressings.all_loaded(&assets);
            let bodies = demo.iter().all(|c| c.shown());
            if s.frames % 200 == 0 {
                eprintln!(
                    "capture : image {} : props chargés {props}, personnages prêts {bodies}",
                    s.frames
                );
            }
            let loaded = props && bodies;
            if s.frames > LOAD_TIMEOUT_FRAMES && !loaded {
                eprintln!(
                    "capture : assets non chargés après {} images, on continue",
                    s.frames
                );
            }
            if (loaded && s.frames > SETTLE_FRAMES) || s.frames > LOAD_TIMEOUT_FRAMES {
                s.phase = Phase::Shoot;
                s.frames = 0;
            }
        }
        Phase::Shoot => {
            let Some(c) = s.cams.get(s.next).copied() else {
                s.phase = Phase::Flush;
                s.frames = 0;
                return;
            };
            if let Ok(mut t) = cam.single_mut() {
                t.translation = Vec3::new(c[0], c[1], c[2]) * crate::world::SCALE;
                t.rotation =
                    Quat::from_euler(EulerRot::YXZ, c[3].to_radians(), c[4].to_radians(), 0.0);
            }
            if s.frames == SHOT_FRAMES {
                let path = s.out.join(format!("{}-{}.png", s.map, s.next + 1));
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(path));
                s.next += 1;
                s.frames = 0;
            }
        }
        Phase::Flush => {
            // Let the asynchronous PNG writes finish.
            if s.frames > 60 {
                println!("capture : {} image(s) dans {}", s.next, s.out.display());
                exit.write(AppExit::Success);
            }
        }
    }
}

/// Default point of view: above one corner, looking at the centre of the map.
fn overview(def: &ps_physics::map::MapDef) -> [f32; 5] {
    let centre = (def.bounds_min + def.bounds_max) * 0.5;
    let ext = (def.bounds_max - def.bounds_min).max(Vec3::splat(256.0));
    let eye = Vec3::new(
        centre.x - ext.x * 0.25,
        (ext.x.max(ext.z) * 0.45).max(320.0),
        centre.z + ext.z * 0.55,
    );
    let d = centre - eye;
    let yaw = (-d.x).atan2(-d.z).to_degrees();
    let pitch = d.y.atan2(d.x.hypot(d.z)).to_degrees();
    [eye.x, eye.y, eye.z, yaw, pitch]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cam_parsing() {
        assert_eq!(
            parse_cam("1, 2,3,90,-10"),
            Some([1.0, 2.0, 3.0, 90.0, -10.0])
        );
        assert!(parse_cam("1,2,3").is_none());
        assert!(parse_cam("a,b,c,d,e").is_none());
    }
}
