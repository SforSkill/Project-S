//! Skinned GLB characters (Quaternius Universal Base Characters) animated with
//! the Universal Animation Library clips through one shared `AnimationGraph`.
//! Purely cosmetic: hitboxes (`ps-hitreg`), movement and the network never see
//! this module, and no animation can slow a player down (nothing here writes
//! to the simulation).
//!
//! * Look: opaque glossy team paint (palette of the procedural character), eyes
//!   kept as abstract dark ovals, hair and eyebrows hidden.
//! * Body split: the lower body (root, pelvis, legs) follows the locomotion
//!   clips, the upper body (`spine_01` and below) the pistol / knife / reload /
//!   hit overlays. Both are blended with per-node weights smoothed every frame.
//! * Cadence = real speed: walk clips play at `speed / REF_SPEED` (reference
//!   speeds measured on the clips, see `docs/client.md`), reversed when moving
//!   backwards, with the legs turned towards the direction of travel and the
//!   torso counter-rotated (only a forward walk exists in the library).
//! * The procedural character stays the fallback: it is hidden for a player
//!   only while that player's GLB body is loaded and ready.
//!
//! Missing clips are not invented. Eight directions = the forward walk turned
//! towards the travel direction (torso counter-rotated); a silent walk is the
//! same walk at its lower cadence; turning on the spot plays short steps.
//! Rifle / sniper grip, grenade throw, bomb plant / defuse, weapon switch and
//! respawn are computed on top of the clips by `ik` (procedural, no clip).

use super::runtime::{Character, CharacterAssets, Characters};
use crate::dressing::{ContentDir, SOURCE};
use crate::world::SCALE;
use bevy::animation::graph::{AnimationGraph, AnimationGraphHandle, AnimationNodeIndex};
use bevy::animation::{AnimatedBy, AnimationPlayer, AnimationTargetId};
use bevy::app::AnimationSystems;
use bevy::asset::{AssetPath, LoadState};
use bevy::gltf::{Gltf, GltfAssetLabel, GltfMaterialName};
use bevy::prelude::*;
use ps_engine_character::anim::Hold;
use ps_engine_character::style::PaletteId;
use std::collections::HashMap;

use super::ik::{self, ArmBones};
use super::ragdoll;
use super::runtime::{BodyPart, CharEvent, CharacterFeed, WeaponPart};

/// Walk-cycle ground speed of the clips (u/s): speed of the stance foot relative
/// to the pelvis, computed by forward kinematics on `walk_fwd` and
/// `crouch_walk_fwd` (median of the stance phase).
const WALK_REF: f32 = 71.0;
const CROUCH_REF: f32 = 42.0;
/// Highest playback factor. 250 u/s / 71 = 3.5: at the top speed the feet do not slide.
const MAX_RATE: f32 = 3.6;

const GROUP_UPPER: u32 = 0;
const GROUP_LOWER: u32 = 1;

const LOCO: [&str; 7] = [
    "idle",
    "walk_fwd",
    "crouch_idle",
    "crouch_walk_fwd",
    "jump_start",
    "jump_air",
    "jump_land",
];
const IDLE: usize = 0;
const WALK: usize = 1;
const CIDLE: usize = 2;
const CWALK: usize = 3;
const START: usize = 4;
const AIR: usize = 5;
const LAND: usize = 6;

/// Extra upper-body (and death) clips.
const EXTRA: [&str; 10] = [
    "pistol_aim_neutral",
    "pistol_aim_up",
    "pistol_aim_down",
    "melee_idle",
    "melee_attack",
    "pistol_shoot",
    "pistol_reload",
    "hit_chest",
    "hit_head",
    "death",
];
const P_NEUTRAL: usize = 14;
const P_UP: usize = 15;
const P_DOWN: usize = 16;
const M_IDLE: usize = 17;
const M_ATTACK: usize = 18;
const SHOOT: usize = 19;
const RELOAD: usize = 20;
const HIT_C: usize = 21;
const HIT_H: usize = 22;
const DEATH: usize = 23;
const SLOTS: usize = 24;
/// Slot of the upper copy of a locomotion clip.
const fn upper(i: usize) -> usize {
    7 + i
}

/// Whether the GLB characters are used (off with `--procedural-characters`).
#[derive(Resource)]
pub struct GlbEnabled(pub bool);

#[derive(Resource)]
pub struct GlbAssets {
    male: Handle<WorldAsset>,
    female: Handle<WorldAsset>,
    loco: Handle<Gltf>,
    combat: Handle<Gltf>,
    graph: Option<(Handle<AnimationGraph>, [AnimationNodeIndex; SLOTS])>,
    /// A file failed to load: the procedural characters stay.
    pub failed: bool,
    materials: HashMap<PaletteId, Handle<StandardMaterial>>,
    /// Material of the liquid body as loaded, and its per-team tints.
    liquid_src: Option<Handle<StandardMaterial>>,
    liquid: HashMap<PaletteId, Handle<StandardMaterial>>,
    eyes: Option<Handle<StandardMaterial>>,
}

impl GlbAssets {
    /// Scene handle of the male or female body.
    pub fn scene(&self, male: bool) -> Handle<WorldAsset> {
        if male {
            self.male.clone()
        } else {
            self.female.clone()
        }
    }
}

/// Events copied from the feed before `drive` consumes them.
#[derive(Resource, Default)]
pub struct PendingEvents(Vec<(u8, CharEvent)>);

/// Turn from the game frame (yaw 0 looks toward -z, like `ps-hitreg` and
/// `ps-engine-character`) to the GLB frame (Quaternius / UAL models face +z,
/// see `Project-s-content/docs/animations.md`). Without it the bodies are drawn
/// back to front over their hitboxes.
const GLB_FACING: f32 = std::f32::consts::PI;

/// World rotation of a GLB body for a game yaw (degrees) and a leg turn
/// (radians, GLB frame).
fn glb_rotation(yaw: f32, leg: f32) -> Quat {
    Quat::from_rotation_y(yaw.to_radians() + GLB_FACING + leg)
}

/// World velocity seen from a GLB body (+z forward) for a game yaw (degrees).
fn glb_local_vel(yaw: f32, velocity: Vec3) -> Vec3 {
    glb_rotation(yaw, 0.0).inverse() * velocity
}

/// What a GLB character needs to know, local to its own facing.
#[derive(Clone, Copy, Debug)]
pub struct GlbInput {
    /// u/s, +z forward, +x right of the character.
    pub local_vel: Vec3,
    pub duck: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub alive: bool,
    pub hold: Hold,
    pub reloading: bool,
    pub reload_time: f32,
    /// Planting or defusing.
    pub working: bool,
    /// Changes when the player switches weapon.
    pub weapon_key: u16,
    /// Body rotation rate (degrees per second), for the steps when turning on the spot.
    pub turn_rate: f32,
    /// Inspecting the weapon (networked flag).
    pub inspecting: bool,
}

/// Timed procedural pose (see `ik`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PoseAct {
    Throw,
    Switch,
    Inspect,
}

impl Default for GlbInput {
    fn default() -> Self {
        GlbInput {
            local_vel: Vec3::ZERO,
            duck: 0.0,
            pitch: 0.0,
            on_ground: true,
            alive: true,
            hold: Hold::Empty,
            reloading: false,
            reload_time: 1.667,
            working: false,
            weapon_key: u16::MAX,
            turn_rate: 0.0,
            inspecting: false,
        }
    }
}

struct Ready {
    player: Entity,
    spine: Entity,
    meshes: Vec<(Entity, Mat)>,
    weapon: Entity,
    bones: Option<ArmBones>,
    shown: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Mat {
    /// Untextured body (UBC mannequins): flat team paint.
    Body,
    /// Liquid body (`MI_Liquid_*`): keeps its baked maps, tinted by the team colour.
    Liquid,
    Eyes,
    Hidden,
}

#[derive(Component)]
pub struct GlbChar {
    pub input: GlbInput,
    pub palette: PaletteId,
    /// Fire / hit triggers queued for the next animation update.
    pub fire: bool,
    pub hit: Option<bool>,
    ready: Option<Ready>,
    w: [f32; SLOTS],
    shoot_t: f32,
    hit_t: f32,
    hit_slot: usize,
    prev_ground: bool,
    prev_alive: bool,
    prev_reload: bool,
    prev_inspect: bool,
    land_t: f32,
    leg: f32,
    twist: f32,
    reverse: bool,
    hold: Hold,
    rigged: bool,
    pub(super) spawn_t: f32,
    pub(super) spawn_scaled: bool,
    throw_t: f32,
    switch_t: f32,
    inspect_t: f32,
    prev_key: u16,
    /// GLB model spawned under the weapon entity: weapon key and root.
    glb_weapon: Option<(u16, Entity)>,
    prev_yaw: Option<f32>,
    /// Holds a timed pose at a fixed phase (capture mode).
    pub freeze: Option<(PoseAct, f32)>,
    /// Death ragdoll (see `ragdoll`).
    pub(super) rag: ragdoll::RagState,
}

impl GlbChar {
    pub fn new(palette: PaletteId) -> Self {
        GlbChar {
            input: GlbInput::default(),
            palette,
            fire: false,
            hit: None,
            ready: None,
            w: [0.0; SLOTS],
            shoot_t: 0.0,
            hit_t: 0.0,
            hit_slot: HIT_C,
            prev_ground: true,
            prev_alive: true,
            prev_reload: false,
            prev_inspect: false,
            land_t: 0.0,
            leg: 0.0,
            twist: 0.0,
            reverse: false,
            hold: Hold::Empty,
            rigged: false,
            spawn_t: 0.0,
            spawn_scaled: false,
            throw_t: 0.0,
            switch_t: 0.0,
            inspect_t: 0.0,
            prev_key: u16::MAX,
            glb_weapon: None,
            prev_yaw: None,
            freeze: None,
            rag: ragdoll::RagState::default(),
        }
    }

    /// Timed procedural pose in progress and its phase (0..1).
    pub fn act(&self) -> Option<(PoseAct, f32)> {
        if self.freeze.is_some() {
            return self.freeze;
        }
        if self.throw_t > 0.0 {
            return Some((PoseAct::Throw, 1.0 - self.throw_t / ik::THROW_TIME));
        }
        if self.switch_t > 0.0 {
            return Some((PoseAct::Switch, 1.0 - self.switch_t / ik::SWITCH_TIME));
        }
        if self.inspect_t > 0.0 {
            return Some((PoseAct::Inspect, 1.0 - self.inspect_t / ik::INSPECT_TIME));
        }
        None
    }

    pub(super) fn bones(&self) -> Option<ArmBones> {
        self.ready.as_ref().and_then(|r| r.bones)
    }

    /// Death ragdoll of this body, if one is running.
    pub fn ragdoll(&self) -> Option<ragdoll::Probe> {
        self.rag.probe()
    }

    /// True once the body is skinned, painted and animated (the procedural one then hides).
    pub fn shown(&self) -> bool {
        self.ready.as_ref().is_some_and(|r| r.shown)
    }
}

/// Game characters by player id.
#[derive(Resource, Default)]
pub struct GlbChars(HashMap<u8, Entity>);

impl GlbChars {
    /// GLB body entity of a player.
    pub fn get(&self, id: u8) -> Option<Entity> {
        self.0.get(&id).copied()
    }
}

pub fn plugin(app: &mut App) {
    app.insert_resource(GlbEnabled(
        !std::env::args().any(|a| a == "--procedural-characters"),
    ))
    .init_resource::<PendingEvents>()
    .init_resource::<GlbChars>()
    .init_resource::<ragdoll::RagdollWorld>()
    .add_systems(Startup, setup)
    .add_systems(Update, ragdoll::expire)
    .add_systems(
        PostUpdate,
        (twist_torso, ik::apply, ragdoll::apply)
            .chain()
            .after(AnimationSystems)
            .before(TransformSystems::Propagate),
    );
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, enabled: Res<GlbEnabled>) {
    if !enabled.0 {
        return;
    }
    let scene = |p: &str| {
        assets.load::<WorldAsset>(
            GltfAssetLabel::Scene(0).from_asset(AssetPath::from(format!("{SOURCE}://{p}"))),
        )
    };
    let gltf = |p: &str| assets.load::<Gltf>(AssetPath::from(format!("{SOURCE}://{p}")));
    commands.insert_resource(GlbAssets {
        male: scene("assets/characters/liquid_male.glb"),
        female: scene("assets/characters/ubc_superhero_female.glb"),
        loco: gltf("assets/animations/ual_locomotion.glb"),
        combat: gltf("assets/animations/ual_combat.glb"),
        graph: None,
        failed: false,
        materials: HashMap::new(),
        liquid_src: None,
        liquid: HashMap::new(),
        eyes: None,
    });
}

/// Copies the feed events so `drive` can consume the originals.
pub fn collect_events(feed: Res<CharacterFeed>, mut pending: ResMut<PendingEvents>) {
    pending.0.clear();
    pending.0.extend(feed.events.iter().copied());
}

/// Creates, updates and removes the GLB characters of the players in the feed.
pub fn sync_players(
    mut commands: Commands,
    time: Res<Time>,
    feed: Res<CharacterFeed>,
    pending: Res<PendingEvents>,
    chars: Res<Characters>,
    content: Res<ContentDir>,
    enabled: Res<GlbEnabled>,
    assets: Option<ResMut<GlbAssets>>,
    server: Res<AssetServer>,
    settings: Res<crate::settings::Settings>,
    mut glb: ResMut<GlbChars>,
    rag_world: Res<ragdoll::RagdollWorld>,
    mut q: Query<(&mut GlbChar, &mut Transform, &mut Visibility), Without<Character>>,
    roots: Query<(&Character, &Visibility), Without<GlbChar>>,
    mut parts: Query<
        &mut Visibility,
        (
            Or<(With<BodyPart>, With<WeaponPart>)>,
            Without<Character>,
            Without<GlbChar>,
        ),
    >,
) {
    let Some(mut assets) = assets else { return };
    if !enabled.0 || content.0.as_os_str().is_empty() {
        return;
    }
    if !assets.failed {
        for h in [
            assets.loco.clone().untyped(),
            assets.combat.clone().untyped(),
        ] {
            if matches!(server.load_state(h.id()), LoadState::Failed(_)) {
                assets.failed = true;
            }
        }
        for h in [
            assets.male.clone().untyped(),
            assets.female.clone().untyped(),
        ] {
            if matches!(server.load_state(h.id()), LoadState::Failed(_)) {
                assets.failed = true;
            }
        }
        if assets.failed {
            warn!("personnages GLB indisponibles : personnages procéduraux conservés");
        }
    }
    if assets.failed {
        return;
    }
    // A body still lying when its player respawns or leaves the feed stays as a
    // corpse (its ragdoll keeps running, `ragdoll::expire` removes it); the
    // player gets a new body.
    let lying = |e: Entity| q.get(e).is_ok_and(|(c, _, _)| c.rag.corpse());
    let released: Vec<u8> = glb
        .0
        .iter()
        .filter(|(id, e)| {
            feed.players
                .iter()
                .find(|p| p.id == **id)
                .is_none_or(|p| p.alive && lying(**e))
        })
        .map(|(id, _)| *id)
        .collect();
    for id in released {
        if let Some(e) = glb.0.remove(&id) {
            if lying(e) {
                commands.entity(e).insert(ragdoll::Corpse::new(&rag_world));
            } else {
                commands.entity(e).despawn();
            }
        }
    }
    for p in &feed.players {
        let proc_root = chars.map.get(&p.id).and_then(|e| roots.get(*e).ok());
        let palette = proc_root.map_or(PaletteId::Blue, |(c, _)| c.palette);
        let e = *glb.0.entry(p.id).or_insert_with(|| {
            let scene = if p.id % 2 == 0 {
                assets.male.clone()
            } else {
                assets.female.clone()
            };
            commands
                .spawn((
                    WorldAssetRoot(scene),
                    GlbChar::new(palette),
                    Transform::from_scale(Vec3::splat(SCALE)),
                    Visibility::Hidden,
                ))
                .id()
        });
        let Ok((mut ch, mut t, mut v)) = q.get_mut(e) else {
            continue;
        };
        ch.palette = palette;
        ch.input = GlbInput {
            local_vel: glb_local_vel(p.yaw, p.velocity),
            duck: p.duck,
            pitch: p.pitch,
            on_ground: p.on_ground,
            alive: p.alive,
            hold: p.hold,
            reloading: p.reloading,
            reload_time: p.reload_time,
            working: p.working,
            weapon_key: p.weapon_key,
            inspecting: p.inspecting,
            turn_rate: {
                let dt = time.delta_secs().max(1e-3);
                let r = ch.prev_yaw.map_or(0.0, |y| {
                    ((p.yaw - y + 540.0).rem_euclid(360.0) - 180.0) / dt
                });
                ch.prev_yaw = Some(p.yaw);
                ch.input.turn_rate + (r - ch.input.turn_rate) * (1.0 - (-dt * 10.0).exp())
            },
        };
        for (id, ev) in &pending.0 {
            if *id == p.id {
                match ev {
                    CharEvent::Fire => ch.fire = true,
                    CharEvent::Hit { from, head, damage } => {
                        ch.hit = Some(*head);
                        let impact = ragdoll::Impact {
                            from: *from,
                            head: *head,
                            damage: *damage,
                        };
                        ch.rag.hit = Some((impact, 0.0));
                    }
                    _ => {}
                }
            }
        }
        if p.alive {
            ch.rag.velocity = p.velocity;
        }
        // A ragdoll poses its bones in world space: the root may keep following.
        t.translation = p.origin * SCALE;
        t.rotation = glb_rotation(p.yaw, ch.leg);
        // Same visibility as the procedural body (melted bodies disappear),
        // except a ragdoll corpse, which stays on the ground a while.
        let show = ch.shown()
            && if ch.rag.active() {
                ch.rag.corpse() && p.visible
            } else {
                proc_root.is_none_or(|(_, pv)| *pv != Visibility::Hidden)
            };
        let want = if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *v != want {
            *v = want;
        }
    }
    // The procedural body (and its weapon) only shows while no GLB body covers it.
    let _ = &settings;
    for (id, e) in &chars.map {
        let covered = glb
            .0
            .get(id)
            .and_then(|g| q.get(*g).ok())
            .is_some_and(|(c, _, _)| c.shown());
        if !covered {
            continue;
        }
        if let Ok((c, _)) = roots.get(*e) {
            for part in c.parts() {
                if let Ok(mut v) = parts.get_mut(part)
                    && *v != Visibility::Hidden
                {
                    *v = Visibility::Hidden;
                }
            }
        }
    }
}

fn team_material(
    assets: &mut GlbAssets,
    mats: &mut Assets<StandardMaterial>,
    p: PaletteId,
) -> Handle<StandardMaterial> {
    assets
        .materials
        .entry(p)
        .or_insert_with(|| {
            let c = p.palette().primary;
            // Opaque glossy paint: flat colour, a clear coat for the liquid look.
            mats.add(StandardMaterial {
                base_color: Color::Srgba(c),
                perceptual_roughness: 0.38,
                metallic: 0.0,
                reflectance: 0.35,
                clearcoat: 0.5,
                clearcoat_perceptual_roughness: 0.2,
                ..default()
            })
        })
        .clone()
}

/// Team tint of the liquid body: same baked colour, roughness and normal maps (the colour
/// map is a near-white swirl, multiplied by the team colour), clear coat kept glossy.
fn liquid_material(
    assets: &mut GlbAssets,
    mats: &mut Assets<StandardMaterial>,
    p: PaletteId,
) -> Option<Handle<StandardMaterial>> {
    if let Some(h) = assets.liquid.get(&p) {
        return Some(h.clone());
    }
    let mut m = mats.get(assets.liquid_src.as_ref()?)?.clone();
    m.base_color = Color::Srgba(p.palette().primary);
    m.metallic = 0.0;
    m.clearcoat = 0.6;
    m.clearcoat_perceptual_roughness = 0.08;
    let h = mats.add(m);
    assets.liquid.insert(p, h.clone());
    Some(h)
}

/// Once the scene is instantiated: finds the skeleton, paints the meshes, builds
/// the shared animation graph (first character) and starts the clips.
pub fn finish_setup(
    mut commands: Commands,
    mut chars: Query<(Entity, &mut GlbChar)>,
    children: Query<&Children>,
    names: Query<&Name>,
    players: Query<(), With<AnimationPlayer>>,
    targets: Query<&AnimationTargetId>,
    mat_names: Query<&GltfMaterialName>,
    mesh_q: Query<&MeshMaterial3d<StandardMaterial>>,
    assets: Option<ResMut<GlbAssets>>,
    gltfs: Res<Assets<Gltf>>,
    mut graphs: ResMut<Assets<AnimationGraph>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    char_assets: Option<Res<CharacterAssets>>,
    mut players_mut: Query<&mut AnimationPlayer>,
    mut diag: Local<u32>,
) {
    let Some(mut assets) = assets else { return };
    if assets.failed {
        return;
    }
    for (root, mut ch) in &mut chars {
        if ch.ready.is_some() {
            continue;
        }
        let mut player = None;
        let mut spine = None;
        let mut hand = None;
        let mut armature = None;
        let mut meshes = Vec::new();
        let mut named: HashMap<String, Entity> = HashMap::new();
        for d in children.iter_descendants(root) {
            if players.contains(d) {
                player = Some(d);
            }
            if let Ok(n) = names.get(d) {
                if n.starts_with("clavicle_")
                    || n.starts_with("upperarm_")
                    || n.starts_with("lowerarm_")
                    || n.starts_with("hand_")
                    || ragdoll::BONES.contains(&n.as_str())
                {
                    named.insert(n.as_str().to_owned(), d);
                }
                match n.as_str() {
                    "spine_01" => spine = Some(d),
                    "hand_r" => hand = Some(d),
                    "Armature" => armature = Some(d),
                    _ => {}
                }
            }
            if let Ok(loaded) = mesh_q.get(d) {
                let kind = match mat_names.get(d).map(|m| m.0.as_str()) {
                    Ok(n) if n.contains("Liquid") => {
                        if assets.liquid_src.is_none() {
                            assets.liquid_src = Some(loaded.0.clone());
                        }
                        Mat::Liquid
                    }
                    Ok(n) if n.contains("Eyes") => Mat::Eyes,
                    Ok(n) if n.contains("Hair") => Mat::Hidden,
                    _ => Mat::Body,
                };
                meshes.push((d, kind));
            }
        }
        // The body file carries no animation, so Bevy adds neither the player nor the
        // targets: add them the way the loader does for the clip files (path of node
        // names from the `Armature` root, which is the animation root in all files).
        if player.is_none()
            && !ch.rigged
            && let Some(arm) = armature
        {
            ch.rigged = true;
            commands.entity(arm).insert(AnimationPlayer::default());
            let mut path: Vec<Name> = Vec::new();
            let mut stack = vec![(arm, 0usize)];
            while let Some((e, depth)) = stack.pop() {
                let Ok(n) = names.get(e) else { continue };
                path.truncate(depth);
                path.push(n.clone());
                if !mesh_q.contains(e) {
                    commands
                        .entity(e)
                        .insert((AnimationTargetId::from_names(path.iter()), AnimatedBy(arm)));
                }
                if let Ok(c) = children.get(e) {
                    for k in c.iter().rev() {
                        stack.push((k, depth + 1));
                    }
                }
            }
            continue;
        }
        let (Some(player), Some(spine), Some(hand)) = (player, spine, hand) else {
            *diag += 1;
            if *diag % 300 == 1 {
                info!(
                    "glb : squelette incomplet (lecteur {} / spine {} / main {}, {} maillages)",
                    player.is_some(),
                    spine.is_some(),
                    hand.is_some(),
                    meshes.len()
                );
            }
            continue;
        };
        if meshes.is_empty() {
            continue;
        }
        // The shared graph is built from the first skeleton and both clip files.
        if assets.graph.is_none() {
            let (Some(loco), Some(combat)) = (gltfs.get(&assets.loco), gltfs.get(&assets.combat))
            else {
                *diag += 1;
                if *diag % 300 == 1 {
                    info!("glb : fichiers d'animation pas encore chargés");
                }
                continue;
            };
            let clip = |g: &Gltf, n: &str| g.named_animations.get(n).cloned();
            let mut nodes = Vec::new();
            let mut graph = AnimationGraph::new();
            for &e in std::iter::once(&spine)
                .chain(children.iter_descendants(spine).collect::<Vec<_>>().iter())
            {
                if let Ok(id) = targets.get(e) {
                    graph.add_target_to_mask_group(*id, GROUP_UPPER);
                }
            }
            for e in children.iter_descendants(root) {
                if let Ok(id) = targets.get(e)
                    && !graph.mask_groups.contains_key(id)
                {
                    graph.add_target_to_mask_group(*id, GROUP_LOWER);
                }
            }
            let (m_up, m_low) = (1u64 << GROUP_UPPER, 1u64 << GROUP_LOWER);
            let mut ok = true;
            let mut add = |graph: &mut AnimationGraph, c: Option<Handle<_>>, mask: u64| match c {
                Some(c) => Some(graph.add_clip_with_mask(c, mask, 1.0, graph.root)),
                None => {
                    ok = false;
                    None
                }
            };
            for n in LOCO {
                nodes.push(add(&mut graph, clip(loco, n), m_up));
            }
            for n in LOCO {
                nodes.push(add(&mut graph, clip(loco, n), m_low));
            }
            for n in EXTRA {
                let mask = if n == "death" { 0 } else { m_low };
                nodes.push(add(&mut graph, clip(combat, n), mask));
            }
            if !ok {
                warn!("clips d'animation manquants : personnages procéduraux conservés");
                assets.failed = true;
                return;
            }
            let nodes: Vec<AnimationNodeIndex> = nodes.into_iter().flatten().collect();
            let Ok(nodes) = <[AnimationNodeIndex; SLOTS]>::try_from(nodes) else {
                assets.failed = true;
                return;
            };
            assets.graph = Some((graphs.add(graph), nodes));
        }
        let Some((graph, nodes)) = assets.graph.clone() else {
            continue;
        };
        commands.entity(player).insert(AnimationGraphHandle(graph));
        if let Ok(mut p) = players_mut.get_mut(player) {
            for (i, n) in nodes.iter().enumerate() {
                let a = p.play(*n);
                let looping = matches!(i, IDLE | WALK | CIDLE | CWALK | AIR)
                    || matches!(i.wrapping_sub(7), IDLE | WALK | CIDLE | CWALK | AIR)
                    || matches!(i, P_NEUTRAL | P_UP | P_DOWN | M_IDLE);
                if looping {
                    a.repeat();
                }
                a.set_weight(0.0);
            }
        }
        // Weapon in the right hand.
        let weapon = commands
            .spawn((
                Transform::from_translation(WEAPON_GRIP.0).with_rotation(WEAPON_GRIP.1),
                Visibility::Hidden,
                ChildOf(hand),
            ))
            .id();
        let _ = &char_assets;
        // Paint.
        let team = team_material(&mut assets, &mut mats, ch.palette);
        let eyes = assets
            .eyes
            .get_or_insert_with(|| {
                mats.add(StandardMaterial {
                    base_color: Color::srgb(0.04, 0.04, 0.06),
                    perceptual_roughness: 0.25,
                    ..default()
                })
            })
            .clone();
        let liquid = liquid_material(&mut assets, &mut mats, ch.palette);
        for (e, kind) in &meshes {
            match kind {
                Mat::Body => commands.entity(*e).insert(MeshMaterial3d(team.clone())),
                Mat::Liquid => commands.entity(*e).insert(MeshMaterial3d(
                    liquid.clone().unwrap_or_else(|| team.clone()),
                )),
                Mat::Eyes => commands.entity(*e).insert(MeshMaterial3d(eyes.clone())),
                Mat::Hidden => commands.entity(*e).insert(Visibility::Hidden),
            };
        }
        // Ragdoll: its joints, and every bone it freezes at death.
        let rag_bones: Option<Vec<Entity>> = ragdoll::BONES
            .iter()
            .map(|n| named.get(*n).copied())
            .collect();
        ch.rag.bones = rag_bones.zip(armature).and_then(|(b, arm)| {
            let skeleton = std::iter::once(arm)
                .chain(children.iter_descendants(arm))
                .filter(|e| !mesh_q.contains(*e) && *e != weapon)
                .collect();
            Some((b.try_into().ok()?, skeleton))
        });
        if ch.rag.bones.is_none() {
            info!("glb : os du ragdoll introuvables, corps sans ragdoll");
        }
        ch.ready = Some(Ready {
            player,
            spine,
            meshes,
            weapon,
            bones: ArmBones::find(|n| named.get(n).copied()),
            shown: false,
        });
    }
}

/// Orientation of the weapon in the hand bone (tuned on captures, see `docs/client.md`).
pub(super) const WEAPON_GRIP: (Vec3, Quat) = (
    Vec3::new(0.0, 0.0, 0.0),
    Quat::from_xyzw(
        -std::f32::consts::FRAC_1_SQRT_2,
        0.0,
        0.0,
        std::f32::consts::FRAC_1_SQRT_2,
    ),
);

fn approach(cur: &mut f32, target: f32, rate: f32, dt: f32) {
    *cur += (target - *cur) * (1.0 - (-rate * dt).exp());
}

fn smooth_step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Ground speed driving the gait: the real one, or short steps (as if at
/// `SHUFFLE_SPEED`) when the body turns on the spot.
fn gait_speed(i: &GlbInput) -> f32 {
    let speed = Vec2::new(i.local_vel.x, i.local_vel.z).length();
    if speed < 20.0 && i.on_ground {
        speed.max(SHUFFLE_SPEED * smooth_step(60.0, 180.0, i.turn_rate.abs()))
    } else {
        speed
    }
}

const SHUFFLE_SPEED: f32 = 30.0;

/// Target weight of every slot for the current state (before smoothing).
fn targets(ch: &GlbChar) -> [f32; SLOTS] {
    let i = &ch.input;
    let mut t = [0.0f32; SLOTS];
    if !i.alive {
        t[DEATH] = 1.0;
        return t;
    }
    let speed = gait_speed(i);
    let moving = smooth_step(6.0, 40.0, speed);
    let d = if i.working {
        1.0
    } else {
        i.duck.clamp(0.0, 1.0)
    };
    // Lower body.
    if ch.land_t > 0.0 {
        t[LAND] = 1.0;
    } else if !i.on_ground {
        if i.local_vel.y > 10.0 {
            t[START] = 1.0;
        } else {
            t[AIR] = 1.0;
        }
    } else {
        t[IDLE] = (1.0 - moving) * (1.0 - d);
        t[WALK] = moving * (1.0 - d);
        t[CIDLE] = (1.0 - moving) * d;
        t[CWALK] = moving * d;
    }
    // Upper body: base pose.
    let pose = match i.hold {
        Hold::Pistol | Hold::Rifle | Hold::Sniper => 1,
        Hold::Knife => 2,
        _ => 0,
    };
    // Overlays replace the base for their duration.
    let reload = i.reloading;
    let overlay = if reload {
        t[RELOAD] = 1.0;
        1.0
    } else if ch.hit_t > 0.0 {
        t[ch.hit_slot] = 1.0;
        1.0
    } else if ch.shoot_t > 0.0 {
        t[if pose == 2 { M_ATTACK } else { SHOOT }] = 1.0;
        1.0
    } else {
        0.0
    };
    let base = 1.0 - overlay;
    match pose {
        1 => {
            let p = (i.pitch / 60.0).clamp(-1.0, 1.0);
            t[P_DOWN] = base * p.max(0.0);
            t[P_UP] = base * (-p).max(0.0);
            t[P_NEUTRAL] = base * (1.0 - p.abs());
        }
        2 => t[M_IDLE] = base,
        _ => {
            for k in [IDLE, WALK, CIDLE, CWALK, START, AIR, LAND] {
                t[upper(k)] = t[k] * base;
            }
        }
    }
    t
}

/// Advances the animation state of every GLB character and applies the weights.
pub fn animate(
    time: Res<Time>,
    assets: Option<Res<GlbAssets>>,
    char_assets: Option<Res<CharacterAssets>>,
    mut chars: Query<(Entity, &mut GlbChar)>,
    mut players: Query<&mut AnimationPlayer>,
    mut commands: Commands,
) {
    let Some(assets) = assets else { return };
    let Some((_, nodes)) = assets.graph.as_ref() else {
        return;
    };
    let dt = time.delta_secs().min(0.1);
    for (root_e, mut ch) in &mut chars {
        let Some(r) = ch.ready.as_ref() else { continue };
        let (player_e, weapon_e) = (r.player, r.weapon);
        let Ok(mut player) = players.get_mut(player_e) else {
            continue;
        };
        let i = ch.input;
        // Triggers.
        let restart = |slot: usize, speed: f32, p: &mut AnimationPlayer| {
            if let Some(a) = p.animation_mut(nodes[slot]) {
                a.seek_to(0.0);
                a.set_speed(speed);
            }
        };
        if ch.prev_alive && !i.alive {
            restart(DEATH, 1.0, &mut player);
        }
        if !ch.prev_alive && i.alive {
            if let Some(a) = player.animation_mut(nodes[DEATH]) {
                a.seek_to(0.0);
            }
            ch.w = [0.0; SLOTS];
            ch.spawn_t = ik::SPAWN_TIME;
            ch.spawn_scaled = true;
        }
        if i.weapon_key != ch.prev_key {
            if ch.prev_key != u16::MAX && i.alive {
                ch.switch_t = ik::SWITCH_TIME;
            }
            ch.prev_key = i.weapon_key;
        }
        if i.on_ground && !ch.prev_ground && i.alive {
            ch.land_t = 0.4;
            restart(upper(LAND), 3.0, &mut player);
            restart(LAND, 3.0, &mut player);
        }
        if !i.on_ground && ch.prev_ground {
            restart(START, 2.2, &mut player);
            restart(upper(START), 2.2, &mut player);
        }
        if ch.fire && i.hold == Hold::Grenade {
            ch.fire = false;
            ch.throw_t = ik::THROW_TIME;
        }
        if ch.fire {
            ch.fire = false;
            ch.shoot_t = 0.22;
            let slot = if matches!(i.hold, Hold::Knife) {
                M_ATTACK
            } else {
                SHOOT
            };
            restart(slot, 2.4, &mut player);
        }
        if let Some(head) = ch.hit.take() {
            ch.hit_t = 0.3;
            ch.hit_slot = if head { HIT_H } else { HIT_C };
            restart(ch.hit_slot, 1.6, &mut player);
        }
        if !i.inspecting || !i.alive {
            ch.inspect_t = 0.0;
        } else if ch.inspect_t <= 0.0 && !ch.prev_inspect {
            ch.inspect_t = ik::INSPECT_TIME;
        }
        ch.prev_inspect = i.inspecting;
        if i.reloading && !ch.prev_reload {
            let speed = (1.667 / i.reload_time.max(0.3)).clamp(0.4, 3.0);
            restart(RELOAD, speed, &mut player);
        }
        ch.prev_ground = i.on_ground;
        ch.prev_alive = i.alive;
        ch.prev_reload = i.reloading;
        ch.shoot_t = (ch.shoot_t - dt).max(0.0);
        ch.hit_t = (ch.hit_t - dt).max(0.0);
        ch.land_t = (ch.land_t - dt).max(0.0);
        ch.throw_t = (ch.throw_t - dt).max(0.0);
        ch.switch_t = (ch.switch_t - dt).max(0.0);
        ch.inspect_t = (ch.inspect_t - dt).max(0.0);

        // Cadence follows the real speed, legs turn towards the direction of travel.
        let speed = gait_speed(&i);
        let heading = i.local_vel.x.atan2(i.local_vel.z);
        let (offset, reverse) = if speed > 20.0 {
            if heading.abs() > std::f32::consts::FRAC_PI_2 {
                (heading - std::f32::consts::PI.copysign(heading), true)
            } else {
                (heading, false)
            }
        } else {
            (0.0, ch.reverse)
        };
        ch.reverse = reverse;
        let rate = 10.0;
        let diff = (offset - ch.leg + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        ch.leg += diff * (1.0 - (-rate * dt).exp());
        ch.twist = ch.leg;
        let sign = if reverse { -1.0 } else { 1.0 };
        let stand = (speed / WALK_REF).clamp(0.25, MAX_RATE) * sign;
        let crouch = (speed / CROUCH_REF).clamp(0.25, MAX_RATE) * sign;
        for (slot, s) in [
            (WALK, stand),
            (upper(WALK), stand),
            (CWALK, crouch),
            (upper(CWALK), crouch),
        ] {
            if let Some(a) = player.animation_mut(nodes[slot]) {
                a.set_speed(s);
            }
        }

        // Weights.
        let tg = targets(&ch);
        for (k, &node) in nodes.iter().enumerate() {
            let fast = k == DEATH || !i.alive;
            let rate = if fast { 25.0 } else { 14.0 };
            let mut w = ch.w[k];
            approach(&mut w, tg[k], rate, dt);
            ch.w[k] = w;
            if let Some(a) = player.animation_mut(node) {
                a.set_weight(if w < 0.002 { 0.0 } else { w });
            }
        }

        // Held weapon, drawn with the shared solid meshes.
        let want = if i.alive { i.hold } else { Hold::Empty };
        let before = ch.glb_weapon.map(|(k, _)| k);
        let glb = char_assets.as_ref().is_some_and(|ca| {
            ca.sync_glb_weapon(
                &mut commands,
                weapon_e,
                &mut ch.glb_weapon,
                i.weapon_key,
                want,
                false,
            )
        });
        let glb_changed = before != ch.glb_weapon.map(|(k, _)| k);
        if ch.hold != want || glb_changed || ch.ready.as_ref().is_some_and(|r| !r.shown) {
            ch.hold = want;
            if let Some(ca) = &char_assets {
                let solid = if glb {
                    Some((
                        ca.blank(),
                        ca.weapon(Hold::Rifle).map(|(_, m)| m).unwrap_or_default(),
                    ))
                } else {
                    ca.weapon(want)
                };
                match solid {
                    Some((m, mat)) => {
                        commands.entity(weapon_e).insert((
                            Mesh3d(m),
                            MeshMaterial3d(mat),
                            Visibility::Inherited,
                        ));
                    }
                    None => {
                        commands.entity(weapon_e).insert(Visibility::Hidden);
                    }
                }
            }
        }
        // Show the body once the first weights are applied.
        if let Some(r) = ch.ready.as_mut()
            && !r.shown
        {
            r.shown = true;
            // Hand-placed characters (capture mode) have nobody else to reveal them;
            // for players `sync_players` rewrites the visibility every frame.
            commands.entity(root_e).insert(Visibility::Inherited);
        }
    }
}

/// Repaints bodies whose palette changed.
pub fn repaint(
    mut commands: Commands,
    assets: Option<ResMut<GlbAssets>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut chars: Query<&mut GlbChar, Changed<GlbChar>>,
    mut last: Local<HashMap<Entity, PaletteId>>,
) {
    let Some(mut assets) = assets else { return };
    for ch in &mut chars {
        let Some(r) = &ch.ready else { continue };
        let key = r.player;
        if last.get(&key) == Some(&ch.palette) {
            continue;
        }
        let had = last.insert(key, ch.palette).is_some();
        if !had {
            continue; // painted at setup
        }
        let m = team_material(&mut assets, &mut mats, ch.palette);
        let liquid = liquid_material(&mut assets, &mut mats, ch.palette);
        for (e, kind) in &r.meshes {
            let paint = match kind {
                Mat::Body => m.clone(),
                Mat::Liquid => liquid.clone().unwrap_or_else(|| m.clone()),
                Mat::Eyes | Mat::Hidden => continue,
            };
            commands.entity(*e).insert(MeshMaterial3d(paint));
        }
    }
}

/// Turns the torso back against the legs' offset so the upper body keeps facing the aim.
fn twist_torso(
    chars: Query<&GlbChar>,
    mut tf: Query<&mut Transform>,
    gt: Query<&GlobalTransform>,
    parents: Query<&ChildOf>,
) {
    for ch in &chars {
        let Some(r) = &ch.ready else { continue };
        if ch.twist.abs() < 0.01 {
            continue;
        }
        let Ok(parent) = parents.get(r.spine).map(|p| p.parent()) else {
            continue;
        };
        let Ok(pg) = gt.get(parent) else { continue };
        let pq = pg.to_scale_rotation_translation().1;
        let world = Quat::from_rotation_y(-ch.twist);
        if let Ok(mut t) = tf.get_mut(r.spine) {
            t.rotation = pq.inverse() * world * pq * t.rotation;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lower(t: &[f32; SLOTS]) -> f32 {
        t[..7].iter().sum()
    }

    /// The GLB body (+z forward) must face where the player looks, i.e. where
    /// the `ps-hitreg` arms point, or shots land behind what is drawn.
    #[test]
    fn glb_body_faces_the_view_and_the_hitboxes() {
        for yaw in [-170.0f32, -90.0, -30.0, 0.0, 45.0, 90.0, 180.0] {
            let look = ps_sim_core::math::angles_to_forward(0.0, yaw);
            let body = glb_rotation(yaw, 0.0) * Vec3::Z;
            assert!(body.abs_diff_eq(look, 1e-5), "yaw {yaw}: {body} != {look}");
            // Hitbox arms reach forward (-z local in ps-hitreg).
            let hb = ps_hitreg::hitboxes(&ps_hitreg::Pose {
                origin: Vec3::ZERO,
                yaw,
                duck: 0.0,
            });
            let hands = hb.capsules[HITBOX_HANDS].b;
            assert!(
                Vec3::new(hands.x, 0.0, hands.z).dot(body) > 15.0,
                "yaw {yaw}"
            );
            // Running forward plays the forward walk, not the reversed one.
            let v = glb_local_vel(yaw, look * 250.0);
            assert!(
                v.abs_diff_eq(Vec3::new(0.0, 0.0, 250.0), 1e-2),
                "yaw {yaw}: {v}"
            );
        }
    }

    const HITBOX_HANDS: usize = ps_hitreg::HITBOX_COUNT - 1;

    #[test]
    fn walking_blends_the_lower_body_to_one() {
        let mut c = GlbChar::new(PaletteId::Red);
        c.input.local_vel = Vec3::new(0.0, 0.0, 250.0);
        c.input.hold = Hold::Rifle;
        let t = targets(&c);
        assert!((lower(&t) - 1.0).abs() < 1e-5);
        assert!(t[WALK] > 0.99);
        // Armed: the upper body shows the aim pose, not the locomotion copy.
        assert!(t[P_NEUTRAL] > 0.99 && t[upper(WALK)] == 0.0);
    }

    #[test]
    fn overlays_replace_the_base_and_death_wins() {
        let mut c = GlbChar::new(PaletteId::Blue);
        c.input.hold = Hold::Pistol;
        c.shoot_t = 0.1;
        let t = targets(&c);
        assert_eq!(t[SHOOT], 1.0);
        assert_eq!(t[P_NEUTRAL], 0.0);
        c.input.alive = false;
        let t = targets(&c);
        assert_eq!(t[DEATH], 1.0);
        assert_eq!(t.iter().sum::<f32>(), 1.0);
    }

    #[test]
    fn cadence_reaches_top_speed_without_sliding() {
        // 250 u/s (max_speed) must stay within the playback cap.
        const { assert!(250.0 / WALK_REF <= MAX_RATE) };
    }
}
