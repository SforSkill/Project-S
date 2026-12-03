//! Death ragdolls of the GLB characters: the body goes limp, is thrown by the
//! killing hit and settles on the map geometry.
//!
//! Purely cosmetic, like the rest of `glb`: hitboxes, movement and the network
//! never see it (a dead player has no hitbox anyway). Each body is a small
//! Verlet particle system in game units (one particle per main joint, bone
//! lengths and a rigid torso as distance constraints) collided with the map's
//! `CollisionWorld`, the one the client already loads for prediction. The
//! skeleton is then posed from the particles after the clips and `ik`, before
//! transform propagation.
//!
//! Impulse: direction from the attacker to the hit joint (head or chest), speed
//! from the damage of the killing hit, so a sniper throws further than a pistol
//! and a grenade pushes away from the blast.

use super::glb::GlbChar;
use super::ik::model_xf;
use crate::world::SCALE;
use bevy::prelude::*;
use ps_physics::CollisionWorld;
use ps_physics::world::TraceMask;
use ps_sim::Level;
use std::sync::Arc;

/// Joints driven by the ragdoll (UBC bone names), particle order.
pub const BONES: [&str; N] = [
    "pelvis",
    "spine_03",
    "Head",
    "upperarm_l",
    "lowerarm_l",
    "hand_l",
    "upperarm_r",
    "lowerarm_r",
    "hand_r",
    "thigh_l",
    "calf_l",
    "foot_l",
    "thigh_r",
    "calf_r",
    "foot_r",
];
pub const N: usize = 15;

pub const PELVIS: usize = 0;
pub const CHEST: usize = 1;
pub const HEAD: usize = 2;
const UA_L: usize = 3;
const LA_L: usize = 4;
const HAND_L: usize = 5;
const UA_R: usize = 6;
const LA_R: usize = 7;
const HAND_R: usize = 8;
const TH_L: usize = 9;
const CA_L: usize = 10;
const FOOT_L: usize = 11;
const TH_R: usize = 12;
const CA_R: usize = 13;
const FOOT_R: usize = 14;

/// Bones: (parent particle, child particle).
const LINKS: [(usize, usize); 14] = [
    (PELVIS, CHEST),
    (CHEST, HEAD),
    (CHEST, UA_L),
    (CHEST, UA_R),
    (UA_L, LA_L),
    (LA_L, HAND_L),
    (UA_R, LA_R),
    (LA_R, HAND_R),
    (PELVIS, TH_L),
    (PELVIS, TH_R),
    (TH_L, CA_L),
    (CA_L, FOOT_L),
    (TH_R, CA_R),
    (CA_R, FOOT_R),
];

/// Braces that keep the torso (pelvis, chest, head, shoulders, hips) rigid.
const BRACES: [(usize, usize); 13] = [
    (UA_L, UA_R),
    (TH_L, TH_R),
    (UA_L, TH_L),
    (UA_R, TH_R),
    (UA_L, TH_R),
    (UA_R, TH_L),
    (HEAD, UA_L),
    (HEAD, UA_R),
    (HEAD, PELVIS),
    (PELVIS, UA_L),
    (PELVIS, UA_R),
    (CHEST, TH_L),
    (CHEST, TH_R),
];

/// Limbs that may bend but not fold flat: (root, end, minimum share of the
/// straight length).
const FOLDS: [(usize, usize, usize, f32); 4] = [
    (UA_L, LA_L, HAND_L, 0.35),
    (UA_R, LA_R, HAND_R, 0.35),
    (TH_L, CA_L, FOOT_L, 0.6),
    (TH_R, CA_R, FOOT_R, 0.6),
];

/// Gravity (u/s²), the game's.
const GRAVITY: f32 = 800.0;
/// Fixed physics step (s) and the most steps per frame.
const STEP: f32 = 1.0 / 120.0;
const MAX_STEPS: u32 = 6;
const ITERATIONS: usize = 8;
/// Air drag per step, ground friction (kept tangential speed), bounce.
const DRAG: f32 = 0.998;
const FRICTION: f32 = 0.55;
const BOUNCE: f32 = 0.1;
/// Gap kept between a particle and the surface it rests on (u).
const SKIN: f32 = 0.05;
/// Body stops simulating after this long without moving (s).
const SLEEP_AFTER: f32 = 0.6;
const SLEEP_SPEED: f32 = 4.0;
const REST_WINDOW: f32 = 0.25;
/// Share of the relative velocity across a joint removed per step.
const JOINT_FRICTION: f32 = 0.04;
/// A killing hit reaching the client this long after the death still throws
/// the body (s).
const LATE_HIT: f32 = 0.25;
/// Knee slack: sideways (share of the hip-foot length) and backwards (u).
const KNEE_SLACK: f32 = 0.3;
/// Seconds a corpse stays visible.
pub const CORPSE_TIME: f32 = 10.0;
/// A hit older than this when the death arrives does not throw the body (s).
pub const HIT_WINDOW: f32 = 0.5;

fn radius(i: usize) -> f32 {
    match i {
        PELVIS | CHEST => 6.0,
        HEAD => 5.0,
        _ => 2.5,
    }
}

/// Inverse mass: the torso is heavier than the limbs.
fn inv_mass(i: usize) -> f32 {
    match i {
        PELVIS | CHEST => 0.35,
        HEAD => 0.8,
        _ => 1.0,
    }
}

/// Killing hit, as seen by the client.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    /// Attacker (or blast) position, game units.
    pub from: Vec3,
    pub head: bool,
    pub damage: f32,
}

impl Impact {
    /// Speed given to the hit joint (u/s).
    pub fn speed(&self) -> f32 {
        (150.0 + self.damage * 6.0).clamp(200.0, 1000.0)
    }
}

#[derive(Clone, Debug)]
pub struct Ragdoll {
    pub p: [Vec3; N],
    prev: [Vec3; N],
    rest: Vec<(usize, usize, f32)>,
    folds: [(usize, usize, usize, f32); 4],
    /// Floor height used when there is no collision world (u).
    floor: f32,
    acc: f32,
    still: f32,
    /// Positions at the start of the current rest window, and its age (s).
    anchor: [Vec3; N],
    window: f32,
    pub age: f32,
    /// Pairs kept apart (self-collision): (a, b, minimum distance).
    apart: Vec<(usize, usize, f32)>,
    /// Sign giving the body's forward from its up and right axes.
    handed: f32,
    /// The killing hit has been applied.
    pub kicked: bool,
}

impl Ragdoll {
    /// Starts from the joint positions at death (game units), the body
    /// velocity and the killing hit.
    pub fn new(p: [Vec3; N], velocity: Vec3, impact: Option<Impact>, facing: Vec3) -> Ragdoll {
        // The hit decides where the body goes: the run it was in only half.
        let carried = if impact.is_some() { 0.5 } else { 1.0 };
        let mut v = [velocity * carried; N];
        if let Some(imp) = impact {
            for (vi, dv) in v.iter_mut().zip(impulse(&p, imp)) {
                *vi += dv;
            }
        }
        let mut prev = p;
        for i in 0..N {
            prev[i] = p[i] - v[i] * STEP;
        }
        let rest = LINKS
            .iter()
            .chain(BRACES.iter())
            .map(|&(a, b)| (a, b, p[a].distance(p[b])))
            .collect();
        let mut folds = FOLDS;
        for f in &mut folds {
            let straight = p[f.0].distance(p[f.1]) + p[f.1].distance(p[f.2]);
            f.3 *= straight;
        }
        let floor = p.iter().map(|x| x.y).fold(f32::MAX, f32::min);
        let joined = |a: usize, b: usize| {
            LINKS
                .iter()
                .chain(BRACES.iter())
                .any(|&(x, y)| (x, y) == (a, b) || (x, y) == (b, a))
                || FOLDS
                    .iter()
                    .any(|f| (f.0, f.2) == (a, b) || (f.0, f.2) == (b, a))
        };
        let mut apart = Vec::new();
        for a in 0..N {
            for b in a + 1..N {
                if !joined(a, b) {
                    let min = (radius(a) + radius(b)).min(p[a].distance(p[b]) * 0.9);
                    apart.push((a, b, min));
                }
            }
        }
        let (up, right) = axes(&p);
        let handed = if up.cross(right).dot(facing) >= 0.0 {
            1.0
        } else {
            -1.0
        };
        Ragdoll {
            apart,
            handed,
            kicked: impact.is_some(),
            p,
            prev,
            rest,
            folds,
            floor,
            acc: 0.0,
            still: 0.0,
            anchor: p,
            window: 0.0,
            age: 0.0,
        }
    }

    pub fn asleep(&self) -> bool {
        self.still >= SLEEP_AFTER
    }

    /// Advances by a frame (fixed sub-steps).
    pub fn update(&mut self, dt: f32, world: Option<&CollisionWorld>) {
        self.age += dt;
        if self.asleep() {
            return;
        }
        self.acc = (self.acc + dt).min(STEP * MAX_STEPS as f32);
        while self.acc >= STEP {
            self.acc -= STEP;
            self.step(world);
        }
    }

    fn step(&mut self, world: Option<&CollisionWorld>) {
        // Integrate, stopping at surfaces.
        for i in 0..N {
            let v = (self.p[i] - self.prev[i]) * DRAG;
            let from = self.p[i];
            let to = from + v + Vec3::NEG_Y * GRAVITY * STEP * STEP;
            self.prev[i] = from;
            let (at, n) = self.sweep(world, i, from, to);
            self.p[i] = at;
            if let Some(n) = n {
                let vel = to - from;
                let vn = n * vel.dot(n);
                let vt = vel - vn;
                self.prev[i] = at - (vt * FRICTION - vn * BOUNCE);
            }
        }
        // Constraints, each correction swept as well (never through a wall).
        for _ in 0..ITERATIONS {
            for k in 0..self.rest.len() {
                let (a, b, len) = self.rest[k];
                self.distance(world, a, b, len, len);
            }
            for k in 0..self.folds.len() {
                let (a, _, c, min) = self.folds[k];
                self.distance(world, a, c, min, f32::MAX);
            }
            self.joints(world);
            for k in 0..self.apart.len() {
                let (a, b, min) = self.apart[k];
                self.distance(world, a, b, min, f32::MAX);
            }
        }
        self.damp();
        // Rest is judged over a window: contacts jitter a little every step.
        self.window += STEP;
        if self.window >= REST_WINDOW {
            let moved = (0..N)
                .map(|i| self.p[i].distance(self.anchor[i]))
                .fold(0.0, f32::max);
            if moved < SLEEP_SPEED * self.window {
                self.still += self.window;
            } else {
                self.still = 0.0;
            }
            self.anchor = self.p;
            self.window = 0.0;
        }
    }

    /// Late killing hit (it reached the client after the death): thrown now.
    pub fn kick(&mut self, imp: Impact) {
        self.kicked = true;
        let dv = impulse(&self.p, imp);
        for i in 0..N {
            let v = (self.p[i] - self.prev[i]) * 0.5 + dv[i] * STEP;
            self.prev[i] = self.p[i] - v;
        }
        self.still = 0.0;
    }

    /// Body axes now: up (pelvis to chest), right (hips), forward.
    fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let (up, right) = axes(&self.p);
        (up, right, up.cross(right) * self.handed)
    }

    /// Human joint ranges: knees bend backwards only, hips and shoulders stay
    /// in their cone (no leg behind the back, no arm through the chest).
    fn joints(&mut self, world: Option<&CollisionWorld>) {
        let (up, right, fwd) = self.basis();
        for (th, ca, ft, out) in [(TH_L, CA_L, FOOT_L, -right), (TH_R, CA_R, FOOT_R, right)] {
            // Knee hinge: the knee sits in front of the hip-foot line, in the
            // leg's plane.
            let line = self.p[ft] - self.p[th];
            if line.length_squared() > 1.0 {
                let a = line.normalize();
                let m = self.p[th] + a * (self.p[ca] - self.p[th]).dot(a);
                let off = self.p[ca] - m;
                let bend = (fwd - a * fwd.dot(a)).normalize_or_zero();
                // Small slack both ways, or the hinge fights the floor forever.
                let along = off.dot(bend);
                let side = off - bend * along;
                let slack = KNEE_SLACK * line.length();
                let mut corr = -side * ((side.length() - slack).max(0.0) / side.length().max(1e-4));
                if along < -KNEE_SLACK {
                    corr -= bend * (along + KNEE_SLACK);
                }
                // A knee pinned by the floor: hip and foot move instead.
                let before = self.p[ca];
                self.nudge(world, ca, corr * 0.7);
                let blocked = corr * 0.7 - (self.p[ca] - before);
                let back = -(corr * 0.15 + blocked * 0.5);
                self.nudge(world, th, back);
                self.nudge(world, ft, back);
            }
            // Hip: little extension behind, limited spread.
            self.cone(
                world,
                th,
                ca,
                ft,
                fwd,
                out,
                up,
                (-0.35, 1.0),
                (-0.3, 0.75),
                0.6,
            );
        }
        for (ua, la, hand, out) in [(UA_L, LA_L, HAND_L, -right), (UA_R, LA_R, HAND_R, right)] {
            // Shoulder: arms do not swing far behind the back nor cross deep
            // through the chest.
            self.cone(
                world,
                ua,
                la,
                hand,
                fwd,
                out,
                up,
                (-0.6, 1.0),
                (-0.4, 1.0),
                0.95,
            );
        }
    }

    /// Keeps the bone `root -> mid` inside a cone of the torso frame: forward
    /// share in `f`, outward share in `s`, upward share at most `u`. `end`
    /// follows `mid`.
    #[allow(clippy::too_many_arguments)]
    fn cone(
        &mut self,
        world: Option<&CollisionWorld>,
        root: usize,
        mid: usize,
        end: usize,
        fwd: Vec3,
        out: Vec3,
        up: Vec3,
        f: (f32, f32),
        s: (f32, f32),
        u: f32,
    ) {
        let bone = self.p[mid] - self.p[root];
        let len = bone.length();
        if len < 1e-3 {
            return;
        }
        let d = bone / len;
        let (df, ds, du) = (d.dot(fwd), d.dot(out), d.dot(up));
        let (cf, cs, cu) = (df.clamp(f.0, f.1), ds.clamp(s.0, s.1), du.min(u));
        if (cf, cs, cu) == (df, ds, du) {
            return;
        }
        let want = (d + fwd * (cf - df) + out * (cs - ds) + up * (cu - du)).normalize_or(d);
        let delta = self.p[root] + want * len - self.p[mid];
        self.nudge(world, mid, delta);
        self.nudge(world, end, delta);
    }

    /// Moves particle `i` by `delta` (swept against the map).
    fn nudge(&mut self, world: Option<&CollisionWorld>, i: usize, delta: Vec3) {
        if delta.length_squared() > 1e-8 {
            self.p[i] = self.sweep(world, i, self.p[i], self.p[i] + delta).0;
        }
    }

    /// Joint friction: each bone's child drifts towards its parent's velocity,
    /// so limbs follow the body instead of whipping around.
    fn damp(&mut self) {
        for &(a, b) in &LINKS {
            let (va, vb) = (self.p[a] - self.prev[a], self.p[b] - self.prev[b]);
            let (ma, mb) = (1.0 / inv_mass(a), 1.0 / inv_mass(b));
            let avg = (va * ma + vb * mb) / (ma + mb);
            self.prev[a] -= (avg - va) * JOINT_FRICTION;
            self.prev[b] -= (avg - vb) * JOINT_FRICTION;
        }
    }

    /// Keeps `|p[a] - p[b]|` within `[min, max]`.
    fn distance(&mut self, world: Option<&CollisionWorld>, a: usize, b: usize, min: f32, max: f32) {
        let d = self.p[b] - self.p[a];
        let l = d.length();
        if l < 1e-4 {
            return;
        }
        let target = l.clamp(min, max);
        if (target - l).abs() < 1e-4 {
            return;
        }
        let (wa, wb) = (inv_mass(a), inv_mass(b));
        let corr = d / l * (l - target) / (wa + wb);
        let (na, nb) = (self.p[a] + corr * wa, self.p[b] - corr * wb);
        self.p[a] = self.sweep(world, a, self.p[a], na).0;
        self.p[b] = self.sweep(world, b, self.p[b], nb).0;
    }

    /// Moves particle `i` from `from` towards `to`; returns where it stops and
    /// the surface normal if it hit one.
    fn sweep(
        &self,
        world: Option<&CollisionWorld>,
        i: usize,
        from: Vec3,
        to: Vec3,
    ) -> (Vec3, Option<Vec3>) {
        let r = radius(i);
        match world {
            Some(w) => {
                let tr = w.trace_box(
                    from,
                    to,
                    Vec3::splat(-r),
                    Vec3::splat(r),
                    TraceMask::Players,
                );
                if tr.start_solid {
                    (from, None)
                } else if tr.fraction < 1.0 {
                    (tr.end + tr.normal * SKIN, Some(tr.normal))
                } else {
                    (to, None)
                }
            }
            None => {
                let floor = self.floor;
                if to.y < floor {
                    (Vec3::new(to.x, floor, to.z), Some(Vec3::Y))
                } else {
                    (to, None)
                }
            }
        }
    }
}

/// Up (pelvis to chest) and right (left hip to right hip) axes of a body.
fn axes(p: &[Vec3; N]) -> (Vec3, Vec3) {
    let up = (p[CHEST] - p[PELVIS]).normalize_or(Vec3::Y);
    let side = p[TH_R] - p[TH_L];
    let right = (side - up * side.dot(up)).normalize_or(Vec3::X);
    (up, right)
}

/// Velocity change of each particle for a hit: full on the hit part, most of
/// it on the rest, so the whole body goes away from the shooter.
fn impulse(p: &[Vec3; N], imp: Impact) -> [Vec3; N] {
    let hit = if imp.head { HEAD } else { CHEST };
    let mut dir = (p[hit] - imp.from).normalize_or(Vec3::X);
    // Mostly pushed back, slightly lifted (a body is not a projectile).
    dir.y *= 0.4;
    let dir = (dir.normalize_or(Vec3::X) + Vec3::Y * 0.2).normalize();
    let s = imp.speed();
    let (own, near, rest) = (1.0, 0.75, 0.5);
    std::array::from_fn(|i| {
        let share = if i == hit {
            own
        } else if LINKS.contains(&(hit, i)) || LINKS.contains(&(i, hit)) {
            near
        } else {
            rest
        };
        dir * s * share
    })
}

/// Map collision used by the ragdolls (set by the game while a map is loaded).
#[derive(Resource, Default)]
pub struct RagdollWorld(pub Option<Arc<Level>>);

impl RagdollWorld {
    /// Identity of the loaded map (0 = none).
    fn key(&self) -> usize {
        self.0.as_ref().map_or(0, |l| Arc::as_ptr(l) as usize)
    }
}

/// A GLB body left on the ground by a player who respawned.
#[derive(Component)]
pub struct Corpse {
    map: usize,
}

impl Corpse {
    pub fn new(world: &RagdollWorld) -> Corpse {
        Corpse { map: world.key() }
    }
}

/// Removes corpses that have lain long enough, or whose map is gone.
pub(super) fn expire(
    mut commands: Commands,
    world: Res<RagdollWorld>,
    corpses: Query<(Entity, &GlbChar, &Corpse)>,
) {
    for (e, ch, c) in &corpses {
        if !ch.rag.corpse() || c.map != world.key() {
            commands.entity(e).despawn();
        }
    }
}

/// Ragdoll state of one GLB character.
#[derive(Default)]
pub struct RagState {
    /// Bone entities in [`BONES`] order, and every bone of the skeleton.
    pub bones: Option<([Entity; N], Vec<Entity>)>,
    /// The player was seen alive (no ragdoll for bodies already dead on arrival).
    pub seen_alive: bool,
    /// Last body velocity while alive (u/s).
    pub velocity: Vec3,
    /// Last hit and its age (s).
    pub hit: Option<(Impact, f32)>,
    body: Option<Body>,
}

struct Body {
    rag: Ragdoll,
    /// Local transforms of the whole skeleton at death (clips no longer apply).
    frozen: Vec<(Entity, Transform)>,
    /// World rotation of each driven bone at death, and its reference frame.
    rot0: [Quat; N],
    frame0: [Quat; N],
}

impl RagState {
    /// A corpse is on screen.
    pub fn corpse(&self) -> bool {
        self.body.as_ref().is_some_and(|b| b.rag.age < CORPSE_TIME)
    }

    pub fn active(&self) -> bool {
        self.body.is_some()
    }

    /// State of the corpse for tests and reports (game units).
    pub fn probe(&self) -> Option<Probe> {
        let b = self.body.as_ref()?;
        let p = &b.rag.p;
        Some(Probe {
            age: b.rag.age,
            pelvis: p[PELVIS],
            head: p[HEAD],
            lowest: p.iter().map(|x| x.y).fold(f32::MAX, f32::min),
            asleep: b.rag.asleep(),
        })
    }
}

/// See [`RagState::probe`].
#[derive(Clone, Copy, Debug)]
pub struct Probe {
    pub age: f32,
    pub pelvis: Vec3,
    pub head: Vec3,
    /// Lowest joint height.
    pub lowest: f32,
    pub asleep: bool,
}

/// Reference frame of a driven bone, from the particles: limbs point to their
/// child, pelvis and chest also use the hip / shoulder line.
fn frame(p: &[Vec3; N], i: usize) -> Option<Quat> {
    let (up, side) = match i {
        PELVIS => (p[CHEST] - p[PELVIS], p[TH_R] - p[TH_L]),
        CHEST => (p[HEAD] - p[CHEST], p[UA_R] - p[UA_L]),
        _ => {
            let c = LINKS.iter().find(|l| l.0 == i)?.1;
            return Some(Quat::from_rotation_arc(
                Vec3::Y,
                (p[c] - p[i]).normalize_or(Vec3::Y),
            ));
        }
    };
    let y = up.normalize_or(Vec3::Y);
    let x = (side - y * side.dot(y)).normalize_or(Vec3::X);
    Some(Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y))))
}

/// Bones posed from the particles, parents first (the others keep their pose
/// of the moment of death).
const DRIVEN: [usize; 10] = [
    PELVIS, CHEST, UA_L, LA_L, UA_R, LA_R, TH_L, CA_L, TH_R, CA_R,
];

/// Starts, steps and applies the ragdolls. Runs after the clips and `ik`.
pub(super) fn apply(
    time: Res<Time>,
    world: Res<RagdollWorld>,
    mut chars: Query<(Entity, &mut GlbChar)>,
    mut tf: Query<&mut Transform>,
    parents: Query<&ChildOf>,
) {
    let dt = time.delta_secs().min(0.1);
    let collision = world.0.as_ref().map(|l| &l.world);
    for (root, mut ch) in &mut chars {
        let alive = ch.input.alive;
        let rag = &mut ch.rag;
        if let Some((_, age)) = &mut rag.hit {
            *age += dt;
        }
        if alive {
            rag.seen_alive = true;
            if rag.body.take().is_some() {
                rag.hit = None;
            }
            continue;
        }
        let Some((bones, skeleton)) = rag.bones.as_ref() else {
            continue;
        };
        let Ok(root_t) = tf.get(root).copied() else {
            continue;
        };
        if rag.body.is_none() {
            if !rag.seen_alive {
                continue;
            }
            rag.seen_alive = false;
            // Joint positions at death, game units.
            let mut p = [Vec3::ZERO; N];
            let mut rot0 = [Quat::IDENTITY; N];
            let mut ok = true;
            for i in 0..N {
                match model_xf(bones[i], root, &tf, &parents) {
                    Some(m) => {
                        let w = root_t.mul_transform(m);
                        p[i] = w.translation / SCALE;
                        rot0[i] = w.rotation;
                    }
                    None => ok = false,
                }
            }
            if !ok {
                continue;
            }
            let impact = rag
                .hit
                .filter(|(_, age)| *age <= HIT_WINDOW)
                .map(|(i, _)| i);
            let frozen = skeleton
                .iter()
                .filter_map(|e| tf.get(*e).ok().map(|t| (*e, *t)))
                .collect();
            let mut frame0 = [Quat::IDENTITY; N];
            for &i in &DRIVEN {
                frame0[i] = frame(&p, i).unwrap_or(Quat::IDENTITY);
            }
            rag.body = Some(Body {
                // The GLB faces +Z in its own frame.
                rag: Ragdoll::new(p, rag.velocity, impact, root_t.rotation * Vec3::Z),
                frozen,
                rot0,
                frame0,
            });
        }
        let Some(body) = rag.body.as_mut() else {
            continue;
        };
        // The killing hit can arrive just after the death: it still throws.
        if !body.rag.kicked
            && body.rag.age < LATE_HIT
            && let Some((imp, age)) = rag.hit
            && age <= body.rag.age
        {
            body.rag.kick(imp);
        }
        let Some(body) = rag.body.as_mut() else {
            continue;
        };
        body.rag.update(dt, collision);
        // The clips keep playing underneath: restore the pose of the death...
        for (e, t) in &body.frozen {
            if let Ok(mut cur) = tf.get_mut(*e) {
                *cur = *t;
            }
        }
        // ...then turn the driven bones to follow the particles.
        for &i in &DRIVEN {
            let Some(f) = frame(&body.rag.p, i) else {
                continue;
            };
            let want = f * body.frame0[i].inverse() * body.rot0[i];
            let Ok(parent) = parents.get(bones[i]).map(|c| c.parent()) else {
                continue;
            };
            let Some(pm) = model_xf(parent, root, &tf, &parents) else {
                continue;
            };
            let pw = root_t.mul_transform(pm);
            if let Ok(mut t) = tf.get_mut(bones[i]) {
                t.rotation = pw.rotation.inverse() * want;
                if i == PELVIS {
                    let world = body.rag.p[PELVIS] * SCALE;
                    t.translation = pw.compute_affine().inverse().transform_point3(world);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ps_physics::Brush;
    use ps_physics::material::MaterialId;
    use ps_sim_core::Aabb;

    const FACING: Vec3 = Vec3::NEG_Z;

    /// Standing body, facing -z, feet at y = 0 (game units).
    fn standing() -> [Vec3; N] {
        let v = Vec3::new;
        [
            v(0.0, 37.0, 0.0),
            v(0.0, 55.0, 0.0),
            v(0.0, 64.0, 0.0),
            v(-7.0, 56.0, 0.0),
            v(-9.0, 45.0, 0.0),
            v(-10.0, 35.0, 0.0),
            v(7.0, 56.0, 0.0),
            v(9.0, 45.0, 0.0),
            v(10.0, 35.0, 0.0),
            v(-4.5, 35.0, 0.0),
            v(-4.5, 19.0, -1.0),
            v(-4.5, 3.0, 0.0),
            v(4.5, 35.0, 0.0),
            v(4.5, 19.0, -1.0),
            v(4.5, 3.0, 0.0),
        ]
    }

    fn floor() -> CollisionWorld {
        CollisionWorld::new(vec![Brush::from_box(
            Aabb::new(
                Vec3::new(-2000.0, -64.0, -2000.0),
                Vec3::new(2000.0, 0.0, 2000.0),
            ),
            MaterialId::default(),
        )])
    }

    fn run(r: &mut Ragdoll, w: Option<&CollisionWorld>, secs: f32) {
        let mut t = 0.0;
        while t < secs {
            r.update(1.0 / 60.0, w);
            t += 1.0 / 60.0;
        }
    }

    #[test]
    fn body_falls_and_rests_on_the_floor() {
        let w = floor();
        let mut r = Ragdoll::new(standing(), Vec3::ZERO, None, FACING);
        run(&mut r, Some(&w), 4.0);
        for (i, p) in r.p.iter().enumerate() {
            assert!(p.y > -0.5, "{} sous le sol : {p}", BONES[i]);
        }
        // Lying, not standing: the head ends low.
        assert!(r.p[HEAD].y < 20.0, "tête à {}", r.p[HEAD].y);
        assert!(r.asleep(), "le corps doit se poser et s'arrêter");
    }

    #[test]
    fn hit_throws_the_body_away_from_the_shooter() {
        let w = floor();
        let shooter = Vec3::new(0.0, 64.0, -500.0);
        let weak = Impact {
            from: shooter,
            head: false,
            damage: 25.0,
        };
        let strong = Impact {
            damage: 115.0,
            ..weak
        };
        let mut a = Ragdoll::new(standing(), Vec3::ZERO, Some(weak), FACING);
        let mut b = Ragdoll::new(standing(), Vec3::ZERO, Some(strong), FACING);
        run(&mut a, Some(&w), 3.0);
        run(&mut b, Some(&w), 3.0);
        // Shooter at -z: the body goes towards +z, further for the stronger hit.
        assert!(a.p[PELVIS].z > 5.0, "bassin en {}", a.p[PELVIS].z);
        assert!(b.p[PELVIS].z > a.p[PELVIS].z + 5.0);
    }

    #[test]
    fn bones_keep_their_length() {
        let w = floor();
        let start = standing();
        let imp = Impact {
            from: Vec3::new(300.0, 64.0, 0.0),
            head: true,
            damage: 100.0,
        };
        let mut r = Ragdoll::new(start, Vec3::new(0.0, 0.0, -200.0), Some(imp), FACING);
        run(&mut r, Some(&w), 3.0);
        for (a, b) in LINKS {
            let l0 = start[a].distance(start[b]);
            let l = r.p[a].distance(r.p[b]);
            assert!(
                (l - l0).abs() < l0 * 0.1,
                "{}-{} : {l0} -> {l}",
                BONES[a],
                BONES[b]
            );
        }
    }

    #[test]
    fn walls_stop_the_body() {
        let mut brushes = vec![Brush::from_box(
            Aabb::new(
                Vec3::new(-2000.0, -64.0, -2000.0),
                Vec3::new(2000.0, 0.0, 2000.0),
            ),
            MaterialId::default(),
        )];
        brushes.push(Brush::from_box(
            Aabb::new(Vec3::new(-200.0, 0.0, 20.0), Vec3::new(200.0, 200.0, 40.0)),
            MaterialId::default(),
        ));
        let w = CollisionWorld::new(brushes);
        let imp = Impact {
            from: Vec3::new(0.0, 64.0, -500.0),
            head: false,
            damage: 150.0,
        };
        let mut r = Ragdoll::new(standing(), Vec3::ZERO, Some(imp), FACING);
        run(&mut r, Some(&w), 3.0);
        for (i, p) in r.p.iter().enumerate() {
            assert!(p.z < 20.0, "{} à travers le mur : {p}", BONES[i]);
        }
    }

    /// Shots from every side, head and body, with and without running.
    fn deaths() -> Vec<Ragdoll> {
        let mut out = Vec::new();
        for k in 0..8 {
            let a = k as f32 * std::f32::consts::FRAC_PI_4;
            for head in [false, true] {
                for run in [Vec3::ZERO, Vec3::new(250.0, 0.0, 0.0)] {
                    let imp = Impact {
                        from: Vec3::new(a.sin() * 500.0, 64.0, a.cos() * 500.0),
                        head,
                        damage: 110.0,
                    };
                    out.push(Ragdoll::new(standing(), run, Some(imp), FACING));
                }
            }
        }
        out
    }

    #[test]
    fn joints_stay_in_human_ranges() {
        let w = floor();
        for (n, mut r) in deaths().into_iter().enumerate() {
            for step in 0..180 {
                r.update(1.0 / 60.0, Some(&w));
                let (up, right, fwd) = r.basis();
                for (th, ca, ft, out) in [(TH_L, CA_L, FOOT_L, -right), (TH_R, CA_R, FOOT_R, right)]
                {
                    // Knee never bent forwards.
                    let a = (r.p[ft] - r.p[th]).normalize();
                    let m = r.p[th] + a * (r.p[ca] - r.p[th]).dot(a);
                    let bend = (fwd - a * fwd.dot(a)).normalize_or_zero();
                    let k = (r.p[ca] - m).dot(bend);
                    assert!(
                        k > -1.5,
                        "mort {n}, pas {step} : genou plié à l'envers ({k})"
                    );
                    // Leg not thrown behind the back nor across the other one.
                    let d = (r.p[ca] - r.p[th]).normalize();
                    assert!(
                        d.dot(fwd) > -0.5,
                        "mort {n}, pas {step} : jambe derrière le dos"
                    );
                    // (a hip slamming into the floor can push it past the limit for a step)
                    assert!(d.dot(out) > -0.55, "mort {n}, pas {step} : jambe croisée");
                    assert!(d.dot(up) < 0.75, "mort {n}, pas {step} : cuisse repliée");
                }
            }
        }
    }

    #[test]
    fn body_does_not_fold_onto_itself() {
        let w = floor();
        for (n, mut r) in deaths().into_iter().enumerate() {
            run(&mut r, Some(&w), 3.0);
            for &(a, b, min) in &r.apart {
                let d = r.p[a].distance(r.p[b]);
                assert!(
                    d > min * 0.8,
                    "mort {n} : {} dans {} ({d} < {min})",
                    BONES[a],
                    BONES[b]
                );
            }
            // Limbs keep a natural opening, not folded in four.
            for &(a, _, c, min) in &r.folds {
                assert!(
                    r.p[a].distance(r.p[c]) > min * 0.9,
                    "mort {n} : {} replié",
                    BONES[c]
                );
            }
        }
    }

    #[test]
    fn late_hit_still_throws_the_body_away() {
        let w = floor();
        let imp = Impact {
            from: Vec3::new(0.0, 64.0, -500.0),
            head: false,
            damage: 100.0,
        };
        let mut r = Ragdoll::new(standing(), Vec3::ZERO, None, FACING);
        r.update(0.1, Some(&w));
        r.kick(imp);
        run(&mut r, Some(&w), 3.0);
        assert!(r.p[PELVIS].z > 10.0, "bassin en {}", r.p[PELVIS].z);
    }

    #[test]
    fn hit_beats_the_run() {
        // Running sideways at full speed, shot from the front: the body still
        // ends further from the shooter than it started.
        let w = floor();
        let imp = Impact {
            from: Vec3::new(0.0, 64.0, -500.0),
            head: true,
            damage: 100.0,
        };
        let mut r = Ragdoll::new(standing(), Vec3::new(250.0, 0.0, 0.0), Some(imp), FACING);
        run(&mut r, Some(&w), 3.0);
        let moved = r.p[PELVIS] - standing()[PELVIS];
        assert!(moved.z > moved.x.abs() * 0.5, "déplacement {moved}");
    }

    #[test]
    fn frames_rebuild_the_bone_rotation_at_rest() {
        let p = standing();
        for i in DRIVEN {
            let f = frame(&p, i).unwrap();
            let r0 = Quat::from_rotation_y(0.7);
            let want = f * f.inverse() * r0;
            assert!(want.abs_diff_eq(r0, 1e-5));
        }
    }
}
