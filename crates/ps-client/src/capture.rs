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

/// `--capture-lineup <record.json>`: renders the frames of a lineup video
/// with the real map, textures, models and lighting, the camera following
/// `ps_lineup::video::plan` (route, placement, landmark, aim, throw, outside
/// view of the trajectory, result) and the grenade at its **simulated**
/// position on every frame. Writes `frame-NNNNN.png`, `plan.json` and
/// `manifest.json`; `tools/render-lineup.sh` encodes them with ffmpeg.
#[derive(Resource)]
pub struct LineupShot {
    pub record: ps_lineup::export::LineupRecord,
    pub plan: ps_lineup::video::VideoPlan,
    world: ps_lineup::LineupWorld,
    eye: f32,
    fps: u32,
    cut: ps_lineup::video::Cut,
    pub out: PathBuf,
    pub size: (u32, u32),
    /// Only frames in this range (resume, partial renders).
    pub range: (usize, usize),
    phase: Phase,
    frames: u32,
    next: usize,
    /// The screenshot of `next` was taken: move on at the next frame (the
    /// overlay of the frame being captured must stay the one of `next`).
    advance: bool,
    started: Option<std::time::Instant>,
    /// `--clean`: the scene only, without overlay, trail or highlight (for
    /// the image analysis of landmarks, `ps-lineup vision`).
    clean: bool,
}

/// What the outside cameras must see past: the map's collision and the
/// rendered boxes of everything drawn (dressing props have no collision of
/// their own when they are only decoration).
struct RenderedSight<'a> {
    world: &'a ps_lineup::LineupWorld,
    boxes: Vec<(Vec3, Vec3)>,
}

/// The segment `a`–`b` crosses the box (slab test), ends excluded a little
/// so a point resting on a surface is still seen.
fn segment_hits(a: Vec3, b: Vec3, (lo, hi): (Vec3, Vec3)) -> bool {
    let d = b - a;
    let (mut t0, mut t1) = (0.02f32, 0.98f32);
    for i in 0..3 {
        if d[i].abs() < 1e-6 {
            if a[i] < lo[i] || a[i] > hi[i] {
                return false;
            }
            continue;
        }
        let (mut u, mut v) = ((lo[i] - a[i]) / d[i], (hi[i] - a[i]) / d[i]);
        if u > v {
            std::mem::swap(&mut u, &mut v);
        }
        t0 = t0.max(u);
        t1 = t1.min(v);
        if t0 > t1 {
            return false;
        }
    }
    true
}

impl ps_lineup::video::Sight for RenderedSight<'_> {
    fn clear(&self, a: Vec3, b: Vec3) -> bool {
        self.world.level.world.line_of_sight(a, b)
            && !self.boxes.iter().any(|&bx| segment_hits(a, b, bx))
    }
}

/// Frames between placing the scene and the screenshot of a video frame
/// (transform propagation, character pose).
const VIDEO_SHOT_FRAMES: u32 = 3;

#[derive(Component, Clone, Copy, PartialEq, Eq)]
pub enum LineupActor {
    Grenade,
    Smoke,
    Thrower,
}

impl LineupShot {
    pub fn from_args(
        args: &[String],
        data: &ps_sim::GameData,
    ) -> Result<Option<LineupShot>, String> {
        let Some(file) = value(args, "--capture-lineup") else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
        let record: ps_lineup::export::LineupRecord =
            serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
        crate::lineup::check_record(&record)?;
        if !data.maps.contains_key(&record.deps.map) {
            return Err(format!("carte absente du jeu : {}", record.deps.map));
        }
        let fps = value(args, "--fps")
            .and_then(|f| f.parse().ok())
            .unwrap_or(24);
        let cut = match value(args, "--cut").as_deref() {
            Some("short") => ps_lineup::video::Cut::Short,
            _ => ps_lineup::video::Cut::Full,
        };
        let eye = match record.spec.stance {
            ps_lineup::Stance::Standing => data.movement.eye_height,
            ps_lineup::Stance::Crouched => data.movement.duck_eye_height,
        };
        // Outside cameras are chosen with the map's collision (clear view).
        let def = data.maps[&record.deps.map].clone();
        let level = std::sync::Arc::new(
            ps_sim::Level::build(def, &data.materials, &data.movement)
                .map_err(|e| e.to_string())?,
        );
        let world = ps_lineup::LineupWorld::new(level, data, &ps_sim::SimConfig::default());
        let plan = ps_lineup::video::plan_in(&world, &record, eye, fps, cut);
        let range = value(args, "--frames")
            .and_then(|r| {
                let (a, b) = r.split_once("..")?;
                Some((a.parse().ok()?, b.parse().ok()?))
            })
            .unwrap_or((0, plan.frames.len()));
        let size = value(args, "--size")
            .and_then(|s| {
                let (w, h) = s.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?))
            })
            .unwrap_or((960, 540));
        Ok(Some(LineupShot {
            world,
            eye,
            fps,
            cut,
            out: value(args, "--out").map_or_else(|| PathBuf::from("lineup-video"), PathBuf::from),
            record,
            next: range.0,
            range,
            plan,
            size,
            phase: Phase::Spawn,
            frames: 0,
            advance: false,
            started: None,
            clean: args.iter().any(|a| a == "--clean"),
        }))
    }

    fn current(&self) -> Option<&ps_lineup::video::Frame> {
        self.plan.frames.get(self.next.min(self.range.1))
    }
}

pub fn run_lineup(
    mut commands: Commands,
    shot: Option<ResMut<LineupShot>>,
    data: Res<GameDataRes>,
    content: Res<ContentDir>,
    mut dressings: ResMut<Dressings>,
    assets: Res<AssetServer>,
    (mut meshes, mut materials): (ResMut<Assets<Mesh>>, ResMut<Assets<StandardMaterial>>),
    textures: Res<SurfaceTextures>,
    mut ambient: ResMut<bevy::light::GlobalAmbientLight>,
    mut cam: Query<&mut Transform, (With<MainCam>, Without<LineupActor>)>,
    mut actors: Query<(&LineupActor, &mut Transform, &mut Visibility), Without<MainCam>>,
    mut chars: Query<&mut GlbChar>,
    glb: Option<Res<crate::character::glb::GlbAssets>>,
    (drawn, parents, prop_roots): (
        Query<
            (
                Entity,
                &bevy::camera::primitives::Aabb,
                &GlobalTransform,
                &InheritedVisibility,
            ),
            With<Mesh3d>,
        >,
        Query<&ChildOf>,
        Query<(), With<crate::dressing::DressingProp>>,
    ),
    mut gizmos: Gizmos,
    mut exit: MessageWriter<AppExit>,
) {
    use crate::world::SCALE;
    let Some(mut s) = shot else { return };
    s.frames += 1;
    match s.phase {
        Phase::Spawn => {
            let map = s.record.deps.map.clone();
            let Some(def) = data.0.maps.get(&map) else {
                exit.write(AppExit::error());
                s.phase = Phase::Flush;
                return;
            };
            if let Err(e) = std::fs::create_dir_all(&s.out) {
                eprintln!("capture : {}: {e}", s.out.display());
                exit.write(AppExit::error());
                s.phase = Phase::Flush;
                return;
            }
            let _ = std::fs::write(
                s.out.join("plan.json"),
                serde_json::to_string(&s.plan).unwrap_or_default(),
            );
            let dressed = crate::dressing::spawn_props(
                &mut commands,
                &mut dressings,
                &content.0,
                &assets,
                &map,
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
            // The grenade: a small bright body of the real one's radius (2 u).
            let grenade = materials.add(StandardMaterial {
                base_color: Color::srgb(0.25, 0.3, 0.25),
                emissive: LinearRgba::rgb(2.0, 1.6, 0.4),
                ..default()
            });
            commands.spawn((
                Mesh3d(meshes.add(Sphere::new(2.0 * SCALE))),
                MeshMaterial3d(grenade),
                Transform::default(),
                Visibility::Hidden,
                LineupActor::Grenade,
                MapEntity,
            ));
            let smoke = materials.add(StandardMaterial {
                base_color: Color::srgba(0.78, 0.78, 0.8, 0.85),
                alpha_mode: AlphaMode::Blend,
                perceptual_roughness: 1.0,
                ..default()
            });
            commands.spawn((
                Mesh3d(meshes.add(Sphere::new(ps_sim::SmokeConfig::default().radius * SCALE))),
                MeshMaterial3d(smoke),
                Transform::default(),
                Visibility::Hidden,
                LineupActor::Smoke,
                MapEntity,
            ));
            if let Some(g) = &glb {
                let mut ch = GlbChar::new(PaletteId::Red);
                ch.input = GlbInput {
                    hold: Hold::Grenade,
                    weapon_key: data
                        .0
                        .catalog
                        .grenade(s.record.spec.kind)
                        .map_or(u16::MAX, |w| w.0 as u16),
                    on_ground: true,
                    alive: true,
                    ..default()
                };
                commands.spawn((
                    WorldAssetRoot(g.scene(true)),
                    ch,
                    Transform::from_scale(Vec3::splat(SCALE)),
                    Visibility::Hidden,
                    LineupActor::Thrower,
                    MapEntity,
                ));
            }
            s.phase = Phase::Load;
            s.frames = 0;
        }
        Phase::Load => {
            let props = dressings.all_loaded(&assets);
            let bodies = chars.iter().all(|c| c.shown());
            if (props && bodies && s.frames > SETTLE_FRAMES) || s.frames > LOAD_TIMEOUT_FRAMES {
                if !(props && bodies) {
                    eprintln!("capture : assets non chargés après {} images", s.frames);
                }
                // Outside cameras again, now that every model is loaded: the
                // view must also be clear of decoration without collision.
                // One box per dressing prop (the union of its meshes): the map's
                // brushes are already in the collision world, and the thrower,
                // grenade and smoke must not hide themselves.
                let prop_of = |mut e: Entity| loop {
                    if prop_roots.contains(e) {
                        return Some(e);
                    }
                    e = parents.get(e).ok()?.parent();
                };
                let mut per_prop: std::collections::HashMap<Entity, (Vec3, Vec3)> =
                    std::collections::HashMap::new();
                for (lo, hi, root) in drawn
                    .iter()
                    .filter(|(_, _, _, v)| v.get())
                    .filter_map(|(e, bb, g, _)| prop_of(e).map(|r| (bb, g, r)))
                    .map(|(bb, g, root)| {
                        let c = Vec3::from(bb.center);
                        let h = Vec3::from(bb.half_extents);
                        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                        for k in 0..8 {
                            let corner = c + h * Vec3::new(
                                if k & 1 == 0 { -1.0 } else { 1.0 },
                                if k & 2 == 0 { -1.0 } else { 1.0 },
                                if k & 4 == 0 { -1.0 } else { 1.0 },
                            );
                            let w = g.transform_point(corner) / SCALE;
                            lo = lo.min(w);
                            hi = hi.max(w);
                        }
                        (lo, hi, root)
                    })
                {
                    let b = per_prop.entry(root).or_insert((lo, hi));
                    *b = (b.0.min(lo), b.1.max(hi));
                }
                // Huge boxes (terrain, skyline dressing) never block.
                let boxes: Vec<(Vec3, Vec3)> = per_prop
                    .into_values()
                    .filter(|(lo, hi)| (*hi - *lo).max_element() < 1500.0)
                    .collect();
                let n = boxes.len();
                let sight = RenderedSight {
                    world: &s.world,
                    boxes,
                };
                let plan = ps_lineup::video::plan_in(&sight, &s.record, s.eye, s.fps, s.cut);
                eprintln!("capture : plan recalculé avec {n} boîtes rendues");
                if plan.frames.len() == s.plan.frames.len() {
                    s.plan = plan;
                    let _ = std::fs::write(
                        s.out.join("plan.json"),
                        serde_json::to_string(&s.plan).unwrap_or_default(),
                    );
                }
                s.phase = Phase::Shoot;
                s.frames = 0;
                s.started = Some(std::time::Instant::now());
            }
        }
        Phase::Shoot => {
            if s.advance {
                s.advance = false;
                s.next += 1;
                s.frames = 1;
            }
            if s.next >= s.range.1 || s.next >= s.plan.frames.len() {
                s.phase = Phase::Flush;
                s.frames = 0;
                return;
            }
            let f = s.plan.frames[s.next].clone();
            if let Ok(mut t) = cam.single_mut() {
                t.translation = f.eye * SCALE;
                t.rotation = Quat::from_euler(
                    EulerRot::YXZ,
                    f.view.yaw.to_radians(),
                    f.view.pitch.to_radians(),
                    0.0,
                );
            }
            let kind = s.record.spec.kind;
            let result = f.segment == ps_lineup::video::Segment::Result;
            for (a, mut t, mut v) in &mut actors {
                match a {
                    LineupActor::Grenade => match f.grenade {
                        Some(g) if !(result && kind == ps_weapons::GrenadeKind::Smoke) => {
                            t.translation = g * SCALE;
                            *v = Visibility::Visible;
                        }
                        _ => *v = Visibility::Hidden,
                    },
                    LineupActor::Smoke => {
                        if result && kind == ps_weapons::GrenadeKind::Smoke {
                            t.translation = s.record.end * SCALE;
                            *v = Visibility::Visible;
                        } else {
                            *v = Visibility::Hidden;
                        }
                    }
                    LineupActor::Thrower => {
                        // Outside shots only: in first person the camera is
                        // inside the body.
                        if f.first_person {
                            *v = Visibility::Hidden;
                        } else {
                            t.translation = f.player * SCALE;
                            t.rotation = Quat::from_rotation_y(s.record.spec.view.yaw.to_radians());
                            *v = Visibility::Visible;
                        }
                    }
                }
            }
            for mut ch in &mut chars {
                ch.input.duck = if f.crouched { 1.0 } else { 0.0 };
                ch.freeze = (f.segment == ps_lineup::video::Segment::Throw)
                    .then_some((crate::character::glb::PoseAct::Throw, 0.3));
            }
            if !f.first_person && !s.clean {
                let mut rec = s.record.clone();
                rec.path = s.plan.path.clone();
                crate::lineup::draw_record(&mut gizmos, &rec, f.trail);
            }
            if let Some(h) = f.highlight.filter(|_| !s.clean) {
                gizmos.sphere(
                    Isometry3d::from_translation(h * SCALE),
                    5.0 * SCALE,
                    Color::srgb(0.2, 0.9, 1.0),
                );
            }
            if s.frames >= VIDEO_SHOT_FRAMES {
                let path = s.out.join(format!("frame-{:05}.png", s.next));
                commands
                    .spawn(Screenshot::primary_window())
                    .observe(save_to_disk(path));
                s.advance = true;
                if (s.next + 1) % 50 == 0 {
                    eprintln!(
                        "capture : {}/{} images ({:.1} s)",
                        s.next + 1,
                        s.range.1,
                        s.started.map_or(0.0, |t| t.elapsed().as_secs_f32())
                    );
                }
            }
        }
        Phase::Flush => {
            if s.frames > 90 {
                let secs = s.started.map_or(0.0, |t| t.elapsed().as_secs_f32());
                let manifest = serde_json::json!({
                    "id": s.record.id,
                    "map": s.record.deps.map,
                    "cut": s.plan.cut,
                    "fps": s.plan.fps,
                    "size": [s.size.0, s.size.1],
                    "frames": [s.range.0, s.next],
                    "client": env!("CARGO_PKG_VERSION"),
                    "data_fingerprint": format!("{:016x}", data.0.fingerprint()),
                    "render_seconds": secs,
                    "chapters": s.plan.chapters,
                });
                let _ = std::fs::write(
                    s.out.join("manifest.json"),
                    serde_json::to_string_pretty(&manifest).unwrap_or_default(),
                );
                println!(
                    "capture : {} image(s) dans {} en {secs:.0} s",
                    s.next - s.range.0,
                    s.out.display()
                );
                exit.write(AppExit::Success);
            }
        }
    }
}

/// Crosshair, information and captions drawn over the video frames.
pub fn lineup_overlay(
    mut contexts: bevy_egui::EguiContexts,
    shot: Option<Res<LineupShot>>,
) -> Result {
    use bevy_egui::egui;
    let Some(s) = shot else { return Ok(()) };
    let Some(f) = s.current() else { return Ok(()) };
    if s.phase != Phase::Shoot || s.clean {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let screen = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("lineup-overlay"),
    ));
    let white = egui::Color32::from_rgb(240, 240, 240);
    let shadow = egui::Color32::from_black_alpha(170);
    let text = |p: egui::Pos2, align: egui::Align2, t: &str, size: f32, c: egui::Color32| {
        let font = egui::FontId::proportional(size);
        painter.text(p + egui::vec2(1.0, 1.0), align, t, font.clone(), shadow);
        painter.text(p, align, t, font, c);
    };
    if f.first_person {
        let c = screen.center();
        let g = egui::Color32::from_rgb(80, 255, 120);
        let st = egui::Stroke::new(2.0, g);
        for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            painter.line_segment(
                [
                    c + egui::vec2(dx * 3.0, dy * 3.0),
                    c + egui::vec2(dx * 10.0, dy * 10.0),
                ],
                st,
            );
        }
    }
    // Chapter title.
    let title = f.segment.title_fr();
    text(
        egui::pos2(screen.center().x, 18.0),
        egui::Align2::CENTER_TOP,
        title,
        22.0,
        white,
    );
    // Reproduction data, top left.
    for (i, l) in s.plan.overlay.iter().enumerate() {
        text(
            egui::pos2(14.0, 14.0 + i as f32 * 17.0),
            egui::Align2::LEFT_TOP,
            l,
            14.0,
            egui::Color32::from_rgb(255, 230, 140),
        );
    }
    // Caption of the segment, bottom.
    if let Some((_, c)) = s.plan.captions.iter().find(|(seg, _)| *seg == f.segment) {
        text(
            egui::pos2(screen.center().x, screen.max.y - 24.0),
            egui::Align2::CENTER_BOTTOM,
            c,
            17.0,
            white,
        );
    }
    text(
        egui::pos2(screen.max.x - 12.0, screen.max.y - 10.0),
        egui::Align2::RIGHT_BOTTOM,
        &format!("Projet S · {} · {}", s.record.deps.map, s.record.id),
        12.0,
        egui::Color32::from_white_alpha(160),
    );
    Ok(())
}
