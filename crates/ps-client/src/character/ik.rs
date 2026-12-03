//! Procedural layer over the GLB clips, for the poses the Universal Animation
//! Library does not have (they are computed, not invented clips):
//!
//! * rifle / sniper: shouldered (right hand pulled back to the shoulder
//!   pocket, weapon kept on the clip's aim), support hand on the fore-end;
//! * weapon inspection: weapon brought in front of the chest and turned;
//! * grenade: wind-up and throw of the right arm;
//! * bomb plant / defuse: both hands down in front (the legs crouch);
//! * weapon switch: weapon lowered then raised;
//! * respawn: the body rises from a puddle (scale of the root).
//!
//! Runs after the clips and the torso twist, before transform propagation.
//! Purely cosmetic like the rest of `glb`: hitboxes never see it.

use super::glb::{GlbChar, PoseAct, WEAPON_GRIP};
use crate::world::SCALE;
use bevy::prelude::*;
use ps_engine_character::anim::Hold;
use ps_engine_character::rig::two_bone;

/// clavicle, upper arm, lower arm, hand.
#[derive(Clone, Copy, Debug)]
pub struct ArmBones {
    pub l: [Entity; 4],
    pub r: [Entity; 4],
}

impl ArmBones {
    /// Bone entities by UBC name; `None` if one is missing.
    pub fn find(mut get: impl FnMut(&str) -> Option<Entity>) -> Option<ArmBones> {
        let mut side = |s: &str| -> Option<[Entity; 4]> {
            Some([
                get(&format!("clavicle_{s}"))?,
                get(&format!("upperarm_{s}"))?,
                get(&format!("lowerarm_{s}"))?,
                get(&format!("hand_{s}"))?,
            ])
        };
        Some(ArmBones {
            l: side("l")?,
            r: side("r")?,
        })
    }
}

/// Seconds of the respawn rise.
pub const SPAWN_TIME: f32 = 0.4;
pub const THROW_TIME: f32 = 0.6;
pub const SWITCH_TIME: f32 = 0.5;
/// Same length as the first-person inspection (engine `INSPECT_TIME`).
pub const INSPECT_TIME: f32 = 2.2;

fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn bump(s: f32, a: f32, b: f32) -> f32 {
    let m = (a + b) * 0.5;
    smooth(a, m, s) * (1.0 - smooth(m, b, s))
}

/// Transform of `e` relative to `root` (exclusive), from the local transforms
/// of this frame.
pub(super) fn model_xf(
    e: Entity,
    root: Entity,
    tf: &Query<&mut Transform>,
    parents: &Query<&ChildOf>,
) -> Option<Transform> {
    let mut chain = Vec::new();
    let mut cur = e;
    while cur != root {
        chain.push(cur);
        cur = parents.get(cur).ok()?.parent();
        if chain.len() > 32 {
            return None;
        }
    }
    let mut x = Transform::IDENTITY;
    for c in chain.iter().rev() {
        x = x.mul_transform(*tf.get(*c).ok()?);
    }
    Some(x)
}

/// Current arm in model space: clavicle transform, shoulder, elbow, wrist.
struct Arm {
    bones: [Entity; 4],
    clav: Transform,
    up: Transform,
    lo: Transform,
    s: Vec3,
    e: Vec3,
    w: Vec3,
}

impl Arm {
    fn read(
        bones: [Entity; 4],
        root: Entity,
        tf: &Query<&mut Transform>,
        parents: &Query<&ChildOf>,
    ) -> Option<Arm> {
        let clav = model_xf(bones[0], root, tf, parents)?;
        let up = clav.mul_transform(*tf.get(bones[1]).ok()?);
        let lo = up.mul_transform(*tf.get(bones[2]).ok()?);
        let hand = lo.mul_transform(*tf.get(bones[3]).ok()?);
        Some(Arm {
            bones,
            clav,
            up,
            lo,
            s: up.translation,
            e: lo.translation,
            w: hand.translation,
        })
    }

    fn reach(&self) -> f32 {
        (self.e - self.s).length() + (self.w - self.e).length()
    }

    /// Two-bone IK towards `target` (model space), blended by `k`; returns the
    /// wrist reached. With `weapon`, the hand turns so that the weapon it carries
    /// gets that model-space orientation (-z barrel, +y top).
    fn solve(
        &self,
        target: Vec3,
        k: f32,
        weapon: Option<Quat>,
        tf: &mut Query<&mut Transform>,
    ) -> Vec3 {
        if k <= 0.001 {
            return self.w;
        }
        let (s, e, w) = (self.s, self.e, self.w);
        let l1 = (e - s).length();
        let l2 = (w - e).length();
        if l1 < 1e-5 || l2 < 1e-5 {
            return w;
        }
        let axis = (w - s).normalize_or(Vec3::NEG_Y);
        let pole = (e - s) - axis * (e - s).dot(axis);
        let (e2, w2) = two_bone(s, target, l1, l2, pole);
        let d1 = Quat::from_rotation_arc((e - s).normalize(), (e2 - s).normalize_or(e - s));
        let fore = (d1 * (w - e)).normalize();
        let d2 = Quat::from_rotation_arc(fore, (w2 - e2).normalize_or(fore));
        let up_rot = d1 * self.up.rotation;
        let lo_rot = d2 * d1 * self.lo.rotation;
        let up_local = self.clav.rotation.inverse() * up_rot;
        let lo_local = up_rot.inverse() * lo_rot;
        if let Ok(mut t) = tf.get_mut(self.bones[1]) {
            t.rotation = t.rotation.slerp(up_local, k).normalize();
        }
        if let Ok(mut t) = tf.get_mut(self.bones[2]) {
            t.rotation = t.rotation.slerp(lo_local, k).normalize();
        }
        if let Some(wq) = weapon
            && let Ok(mut t) = tf.get_mut(self.bones[3])
        {
            let local = lo_rot.inverse() * (wq * WEAPON_GRIP.1.inverse());
            t.rotation = t.rotation.slerp(local, k).normalize();
        }
        w.lerp(w2, k)
    }
}

/// Hand targets for one frame.
#[derive(Debug)]
pub(super) struct Targets {
    /// Right wrist target and blend.
    pub right: Option<(Vec3, f32)>,
    /// Left hand: absolute target, or fore-end distance along the weapon (> 0).
    pub left: Option<(Vec3, f32, f32)>,
    /// Weapon orientation imposed on the right hand (model space, -z barrel).
    pub turn: Option<Quat>,
    /// Barrel direction.
    pub weapon: Vec3,
}

/// Where the hands go for the current state. `aim` comes from the clip's own
/// pistol aim (shoulder → wrist), `up` is the model's vertical axis.
pub(super) fn hand_targets(ch: &GlbChar, r: (Vec3, Vec3, f32), l_shoulder: Vec3) -> Targets {
    let (s, w, reach) = r;
    let up = Vec3::Y;
    let aim = (w - s).normalize_or(Vec3::Z);
    let flat = Vec3::new(aim.x, 0.0, aim.z).normalize_or(Vec3::Z);
    let centre = (l_shoulder - s).normalize_or(Vec3::X);
    let hold = ch.input.hold;
    let long = matches!(hold, Hold::Rifle | Hold::Sniper);
    let act = ch.act();
    // Right hand.
    let mut right: Option<(Vec3, f32)> = None;
    // Left hand: target (absolute) or fore-end distance along the aim.
    let mut left: Option<(Vec3, f32, f32)> = None;
    let mut turn: Option<Quat> = None;
    if long {
        // Shouldered: the grip comes back to the shoulder pocket, the weapon
        // keeps the clip's orientation (still on the line of sight), and the
        // support hand holds the fore-end.
        let t = s + (aim * SHOULDER.0 - up * SHOULDER.1 + centre * SHOULDER.2) * reach;
        right = Some((t, 1.0));
        turn = Some(level(aim, up));
        let grip = if hold == Hold::Sniper { 0.42 } else { 0.36 };
        left = Some((Vec3::ZERO, grip, 1.0));
    }
    match act {
        Some((PoseAct::Throw, x)) if hold == Hold::Grenade => {
            let wind = s + (up * 0.55 - aim * 0.45 + centre * -0.1) * reach;
            let rel = s + (flat * 0.92 + up * 0.25) * reach;
            let base = right.map_or(w, |r| r.0);
            let t = base
                .lerp(wind, bump(x, 0.0, 0.6))
                .lerp(rel, bump(x, 0.4, 1.0));
            right = Some((t, 1.0));
            left = Some((l_shoulder + (flat * 0.7 - up * 0.1) * reach, 0.0, 0.8));
        }
        Some((PoseAct::Switch, x)) => {
            let lower = 1.0 - smooth(0.25, 1.0, x);
            let down = s + (aim * 0.35 - up * 0.75) * reach;
            let base = right.map_or(w, |r| r.0);
            right = Some((base.lerp(down, lower), 1.0));
        }
        Some((PoseAct::Inspect, x)) if hold != Hold::Empty => {
            // In, turned to show the left side, tilted to show the top, out.
            let k = smooth(0.0, 0.15, x) * (1.0 - smooth(0.85, 1.0, x));
            let base = right.map_or(w, |r| r.0);
            let front = s + (flat * 0.55 - up * 0.08 + centre * 0.35) * reach;
            right = Some((base.lerp(front, k), 1.0));
            if !long {
                // Free hand relaxed down by the side.
                left = Some((l_shoulder + (flat * 0.2 - up * 0.9) * reach, 0.0, k));
            }
            let roll = 70f32.to_radians() * bump(x, 0.05, 0.6);
            let tilt = 40f32.to_radians() * bump(x, 0.45, 0.95);
            let side = flat.cross(up).normalize_or(Vec3::X);
            let q = Quat::from_axis_angle(side, tilt)
                * Quat::from_axis_angle(aim, -roll)
                * Quat::from_axis_angle(up, 25f32.to_radians() * k);
            turn = Some(q * level(aim, up));
        }
        _ => {}
    }
    if ch.input.working {
        let r = s + (flat * 0.5 - up * 0.6 + centre * 0.2) * reach;
        let l = l_shoulder + (flat * 0.5 - up * 0.6 - centre * 0.2) * reach;
        right = Some((r, 1.0));
        left = Some((l, 0.0, 1.0));
        turn = None;
    }
    let weapon = turn.map_or(aim, |q| q * Vec3::NEG_Z);
    Targets {
        right,
        left,
        turn,
        weapon,
    }
}

/// Weapon orientation with the barrel along `fwd` and the top towards `up`.
fn level(fwd: Vec3, up: Vec3) -> Quat {
    Transform::IDENTITY.looking_to(fwd, up).rotation
}

/// Shouldered long gun: grip forward along the aim, down, towards the centre
/// (fractions of the arm reach).
const SHOULDER: (f32, f32, f32) = (0.42, 0.06, 0.1);

pub(super) fn apply(
    mut chars: Query<(Entity, &mut GlbChar)>,
    mut tf: Query<&mut Transform>,
    parents: Query<&ChildOf>,
    time: Res<Time>,
) {
    let dt = time.delta_secs().min(0.1);
    for (root, mut ch) in &mut chars {
        // Respawn rise (also resets the scale once done).
        if ch.spawn_t > 0.0 || ch.spawn_scaled {
            ch.spawn_t = (ch.spawn_t - dt).max(0.0);
            let e = smooth(0.0, 1.0, 1.0 - ch.spawn_t / SPAWN_TIME);
            let spread = 1.0 + 0.35 * (1.0 - e);
            if let Ok(mut t) = tf.get_mut(root) {
                t.scale = Vec3::new(spread, e.max(0.05), spread) * SCALE;
            }
            ch.spawn_scaled = ch.spawn_t > 0.0;
        }
        let Some(bones) = ch.bones() else { continue };
        if !ch.input.alive {
            continue;
        }
        let (Some(ra), Some(la)) = (
            Arm::read(bones.r, root, &tf, &parents),
            Arm::read(bones.l, root, &tf, &parents),
        ) else {
            continue;
        };
        let tg = hand_targets(&ch, (ra.s, ra.w, ra.reach()), la.s);
        let rw = match tg.right {
            Some((t, k)) => ra.solve(t, k, tg.turn, &mut tf),
            None => ra.w,
        };
        if let Some((t, grip, k)) = tg.left {
            let target = if grip > 0.0 {
                rw + tg.weapon * grip * la.reach() - Vec3::Y * 0.04 * la.reach()
            } else {
                t
            };
            la.solve(target, k, None, &mut tf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(hold: Hold) -> GlbChar {
        let mut c = GlbChar::new(ps_engine_character::style::PaletteId::Red);
        c.input.hold = hold;
        c
    }

    const R: (Vec3, Vec3, f32) = (Vec3::new(0.2, 1.4, 0.0), Vec3::new(0.2, 1.4, 0.6), 0.6);
    const LS: Vec3 = Vec3::new(-0.2, 1.4, 0.0);

    #[test]
    fn pistol_keeps_the_clip_pose() {
        let t = hand_targets(&ch(Hold::Pistol), R, LS);
        assert!(t.right.is_none() && t.left.is_none());
    }

    #[test]
    fn rifle_is_shouldered_on_the_aim_and_holds_the_fore_end() {
        let t = hand_targets(&ch(Hold::Rifle), R, LS);
        let (rt, _) = t.right.unwrap();
        // Pulled back towards the shoulder, still in front of it.
        assert!(rt.z > 0.1 && rt.z < R.1.z - 0.2);
        assert!((t.turn.unwrap() * Vec3::Y).y > 0.99);
        assert!(t.weapon.abs_diff_eq(Vec3::Z, 1e-5));
        let (_, grip, _) = t.left.unwrap();
        assert!(grip > 0.3);
    }

    #[test]
    fn planting_puts_both_hands_low_in_front() {
        let mut c = ch(Hold::Bomb);
        c.input.working = true;
        let t = hand_targets(&c, R, LS);
        let (rt, _) = t.right.unwrap();
        let (lt, _, _) = t.left.unwrap();
        assert!(rt.y < R.0.y - 0.2 && lt.y < LS.y - 0.2);
        assert!(rt.z > 0.1 && lt.z > 0.1);
    }

    #[test]
    fn throw_winds_up_above_the_shoulder() {
        let mut c = ch(Hold::Grenade);
        c.freeze = Some((PoseAct::Throw, 0.3));
        let (t, _) = hand_targets(&c, R, LS).right.unwrap();
        assert!(t.y > R.0.y + 0.1 && t.z < R.1.z);
    }

    #[test]
    fn inspection_brings_the_weapon_in_and_turns_it() {
        let mut c = ch(Hold::Pistol);
        c.freeze = Some((PoseAct::Inspect, 0.3));
        let t = hand_targets(&c, R, LS);
        let (rt, _) = t.right.unwrap();
        assert!(rt.z < R.1.z - 0.1 && rt.y < R.0.y && rt.x < R.0.x);
        assert!(t.weapon.angle_between(Vec3::Z) > 0.3);
    }
}
