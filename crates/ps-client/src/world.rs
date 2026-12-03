//! Map presentation: brushes merged into one mesh per material, lights, sky.
//!
//! Game space is Y-up in Source units (inches); the renderer works in metres:
//! every position is multiplied by [`SCALE`].

use bevy::asset::RenderAssetUsages;
use bevy::light::CascadeShadowConfigBuilder;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use ps_physics::map::{BrushDef, MapDef, RampDir};
use ps_physics::material::MaterialTable;
use std::collections::BTreeMap;

use crate::textures::{DEFAULT_TILE, SurfaceTextures};

pub const SCALE: f32 = 0.0254;

/// Where the sun light comes from (offset from the map centre, metres); the
/// sky (`sky.rs`, `tools/sky.py`) puts its sun in the same direction.
/// Default ambient light (cd/m²): lifts shadows so no corner turns black.
pub const AMBIENT_BRIGHTNESS: f32 = 600.0;

pub const SUN_OFFSET: Vec3 = Vec3::new(20.0, 60.0, 30.0);

/// Marker for entities that belong to the loaded map (despawned on map change).
#[derive(Component)]
pub struct MapEntity;

struct MeshBuilder {
    /// World size of one texture repetition, in game units.
    tile: f32,
    /// Light 64-unit checker in the vertex colours, for untextured materials.
    checker: bool,
    pos: Vec<[f32; 3]>,
    normal: Vec<[f32; 3]>,
    /// Tangent along +U, w = handedness of +V (what MikkTSpace gives a planar face).
    tangent: Vec<[f32; 4]>,
    color: Vec<[f32; 4]>,
    uv: Vec<[f32; 2]>,
    idx: Vec<u32>,
}

impl MeshBuilder {
    fn new(tile: f32, checker: bool) -> Self {
        Self {
            tile,
            checker,
            pos: Vec::new(),
            normal: Vec::new(),
            tangent: Vec::new(),
            color: Vec::new(),
            uv: Vec::new(),
            idx: Vec::new(),
        }
    }

    /// Adds a planar polygon (convex, any winding): the winding is fixed so the
    /// face points away from `inside`.
    fn poly(&mut self, pts: &[Vec3], inside: Vec3, shade: f32) {
        if pts.len() < 3 {
            return;
        }
        let mut n = (pts[1] - pts[0]).cross(pts[2] - pts[0]).normalize_or_zero();
        let c = pts.iter().copied().sum::<Vec3>() / pts.len() as f32;
        let flip = n.dot(c - inside) < 0.0;
        if flip {
            n = -n;
        }
        // Planar projection of the UVs: (U axis, V axis) of the face.
        let (du, dv) = if n.y.abs() > 0.7 {
            (Vec3::X, Vec3::Z)
        } else if n.x.abs() > 0.7 {
            (Vec3::Z, Vec3::NEG_Y)
        } else {
            (Vec3::X, Vec3::NEG_Y)
        };
        let t = (du - n * n.dot(du)).normalize_or_zero();
        let w = if n.cross(t).dot(dv) < 0.0 { -1.0 } else { 1.0 };
        // Light per-face shading; the texture (or the checker) makes distances read.
        let base = self.pos.len() as u32;
        for p in pts {
            let (u, v) = (p.dot(du), p.dot(dv));
            let checker =
                if !self.checker || ((u / 64.0).floor() + (v / 64.0).floor()) as i64 % 2 == 0 {
                    1.0
                } else {
                    0.93
                };
            // Walls fade slightly towards the floor (stylised contact shadow), which
            // keeps floors and walls apart at a glance.
            let grad = if n.y.abs() > 0.7 {
                1.0
            } else {
                0.8 + 0.2 * (p.y / 128.0).clamp(0.0, 1.0)
            };
            let s = shade * checker * grad;
            self.pos.push((*p * SCALE).to_array());
            self.normal.push(n.to_array());
            self.tangent.push([t.x, t.y, t.z, w]);
            self.color.push([s, s, s, 1.0]);
            self.uv.push([u / self.tile, v / self.tile]);
        }
        for i in 1..pts.len() as u32 - 1 {
            if flip {
                self.idx.extend_from_slice(&[base, base + i + 1, base + i]);
            } else {
                self.idx.extend_from_slice(&[base, base + i, base + i + 1]);
            }
        }
    }

    fn cuboid(&mut self, min: Vec3, max: Vec3, shade: f32) {
        let c = (min + max) * 0.5;
        let p = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
        let (a, b) = (min, max);
        self.poly(
            &[
                p(a.x, b.y, a.z),
                p(b.x, b.y, a.z),
                p(b.x, b.y, b.z),
                p(a.x, b.y, b.z),
            ],
            c,
            shade,
        );
        self.poly(
            &[
                p(a.x, a.y, a.z),
                p(b.x, a.y, a.z),
                p(b.x, a.y, b.z),
                p(a.x, a.y, b.z),
            ],
            c,
            shade * 0.7,
        );
        self.poly(
            &[
                p(a.x, a.y, a.z),
                p(a.x, b.y, a.z),
                p(a.x, b.y, b.z),
                p(a.x, a.y, b.z),
            ],
            c,
            shade * 0.85,
        );
        self.poly(
            &[
                p(b.x, a.y, a.z),
                p(b.x, b.y, a.z),
                p(b.x, b.y, b.z),
                p(b.x, a.y, b.z),
            ],
            c,
            shade * 0.85,
        );
        self.poly(
            &[
                p(a.x, a.y, a.z),
                p(b.x, a.y, a.z),
                p(b.x, b.y, a.z),
                p(a.x, b.y, a.z),
            ],
            c,
            shade * 0.92,
        );
        self.poly(
            &[
                p(a.x, a.y, b.z),
                p(b.x, a.y, b.z),
                p(b.x, b.y, b.z),
                p(a.x, b.y, b.z),
            ],
            c,
            shade * 0.92,
        );
    }

    /// Wedge rising from `min.y` (low side) to `max.y` towards `high`.
    fn ramp(&mut self, min: Vec3, max: Vec3, high: RampDir, shade: f32) {
        // Corners of the footprint, the high edge raised.
        let corners = [
            Vec3::new(min.x, 0.0, min.z),
            Vec3::new(max.x, 0.0, min.z),
            Vec3::new(max.x, 0.0, max.z),
            Vec3::new(min.x, 0.0, max.z),
        ];
        let is_high = |c: Vec3| match high {
            RampDir::PosX => c.x == max.x,
            RampDir::NegX => c.x == min.x,
            RampDir::PosZ => c.z == max.z,
            RampDir::NegZ => c.z == min.z,
        };
        let bottom: Vec<Vec3> = corners.iter().map(|c| Vec3::new(c.x, min.y, c.z)).collect();
        let top: Vec<Vec3> = corners
            .iter()
            .map(|c| Vec3::new(c.x, if is_high(*c) { max.y } else { min.y }, c.z))
            .collect();
        let inside = (min + max) * 0.5 - Vec3::Y * (max.y - min.y) * 0.25;
        self.poly(&bottom, inside, shade * 0.7);
        self.poly(&top, inside, shade);
        for i in 0..4 {
            let j = (i + 1) % 4;
            let mut face = vec![bottom[i], bottom[j]];
            if top[j].y > bottom[j].y {
                face.push(top[j]);
            }
            if top[i].y > bottom[i].y {
                face.push(top[i]);
            }
            if face.len() >= 3 {
                self.poly(&face, inside, shade * 0.85);
            }
        }
    }

    fn build(self) -> Mesh {
        Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.pos)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normal)
        .with_inserted_attribute(Mesh::ATTRIBUTE_TANGENT, self.tangent)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uv)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.color)
        .with_inserted_indices(Indices::U32(self.idx))
    }
}

/// Whether the box `min..max` is the collision brush of a placed prop (same box to 0.01 u).
fn is_covered(covered: &[(Vec3, Vec3)], min: Vec3, max: Vec3) -> bool {
    covered
        .iter()
        .any(|(a, b)| a.abs_diff_eq(min, 0.01) && b.abs_diff_eq(max, 0.01))
}

pub fn spawn_map(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    def: &MapDef,
    mats: &MaterialTable,
    textures: &SurfaceTextures,
    dressed: Option<&crate::dressing::Dressed>,
    ambient: &mut bevy::light::GlobalAmbientLight,
) {
    let mut per_mat: BTreeMap<String, MeshBuilder> = BTreeMap::new();
    let builder = |mat: &str| match textures.0.get(mat) {
        Some(s) => MeshBuilder::new(s.tile, false),
        None => MeshBuilder::new(DEFAULT_TILE, true),
    };
    let covered: &[(Vec3, Vec3)] = dressed.map_or(&[], |d| &d.covered);
    for b in &def.brushes {
        match b {
            // A placed prop draws itself: its collision brushes stay invisible.
            BrushDef::Box { min, max, .. } if is_covered(covered, *min, *max) => {}
            BrushDef::Box { min, max, mat, .. } => per_mat
                .entry(mat.clone())
                .or_insert_with(|| builder(mat))
                .cuboid(*min, *max, 1.0),
            BrushDef::Ramp {
                min,
                max,
                high,
                mat,
            } => per_mat
                .entry(mat.clone())
                .or_insert_with(|| builder(mat))
                .ramp(*min, *max, *high, 1.0),
            BrushDef::Clip { .. } => {}
        }
    }
    for (name, mb) in per_mat {
        if mb.idx.is_empty() || name == "clip" {
            continue;
        }
        let color = mats
            .id_of(&name)
            .map(|id| mats.get(id).color)
            .unwrap_or([0.6, 0.6, 0.6]);
        let glass = name.contains("glass");
        let surface = textures.0.get(name.as_str());
        let (tint, roughness, metallic) = surface_style(&name);
        let color = [color[0] * tint[0], color[1] * tint[1], color[2] * tint[2]];
        let material = StandardMaterial {
            base_color: if glass {
                Color::srgba(color[0], color[1], color[2], 0.35)
            } else {
                Color::linear_rgb(color[0], color[1], color[2])
            },
            base_color_texture: surface.map(|s| s.color.clone()),
            normal_map_texture: surface.map(|s| s.normal.clone()),
            perceptual_roughness: if glass { 0.1 } else { roughness },
            metallic: if glass { 0.0 } else { metallic },
            alpha_mode: if glass {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
            ..default()
        };
        commands.spawn((
            Mesh3d(meshes.add(mb.build())),
            MeshMaterial3d(materials.add(material)),
            MapEntity,
        ));
    }
    // Bomb sites and buy zones: translucent floor markers.
    let zone = |commands: &mut Commands,
                meshes: &mut Assets<Mesh>,
                materials: &mut Assets<StandardMaterial>,
                min: Vec3,
                max: Vec3,
                c: Color| {
        let size = (max - min).abs();
        let centre = Vec3::new(
            (min.x + max.x) * 0.5,
            min.y.min(max.y) + 0.6,
            (min.z + max.z) * 0.5,
        );
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(size.x * SCALE, 0.01, size.z * SCALE))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: c,
                alpha_mode: AlphaMode::Blend,
                unlit: true,
                ..default()
            })),
            Transform::from_translation(centre * SCALE),
            bevy::light::NotShadowCaster,
            MapEntity,
        ));
    };
    for s in &def.bomb_sites {
        zone(
            commands,
            meshes,
            materials,
            s.min,
            s.max,
            Color::srgba(1.0, 0.25, 0.15, 0.18),
        );
    }
    for s in &def.buy_zones {
        zone(
            commands,
            meshes,
            materials,
            s.min,
            s.max,
            Color::srgba(0.2, 0.6, 1.0, 0.08),
        );
    }
    // Lighting: a sun with readable shadows and a soft fill from the sky colour.
    let l = dressed.map(|d| d.lighting.clone()).unwrap_or_default();
    let centre = (def.bounds_min + def.bounds_max) * 0.5 * SCALE;
    let mut dir = Vec3::from_array(l.sun_dir).normalize_or(SUN_OFFSET.normalize());
    if dir.y < 0.1 {
        // A vector pointing down is the light's travel direction; keep the sun above.
        dir = Vec3::new(dir.x, dir.y.abs().max(0.1), dir.z).normalize();
    }
    commands.spawn((
        DirectionalLight {
            illuminance: l.sun_lux.clamp(0.0, 100_000.0),
            color: Color::srgb(l.sun_color[0], l.sun_color[1], l.sun_color[2]),
            shadow_maps_enabled: true,
            ..default()
        },
        CascadeShadowConfigBuilder {
            num_cascades: 4,
            first_cascade_far_bound: 10.0,
            maximum_distance: 90.0,
            ..default()
        }
        .build(),
        Transform::from_translation(centre + dir * 70.0).looking_at(centre, Vec3::Y),
        MapEntity,
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 1800.0,
            shadow_maps_enabled: false,
            color: Color::srgb(0.75, 0.82, 1.0),
            ..default()
        },
        Transform::from_translation(centre + Vec3::new(-30.0, 40.0, -20.0))
            .looking_at(centre, Vec3::Y),
        MapEntity,
    ));
    ambient.color = Color::srgb(l.ambient[0], l.ambient[1], l.ambient[2]);
    ambient.brightness = l.ambient_brightness.clamp(0.0, 5000.0);
}

/// Colour multiplier, roughness and metalness of a structural material: stylised
/// concrete (warm, matt), painted metal (cool, slightly metallic), readable floors.
fn surface_style(name: &str) -> ([f32; 3], f32, f32) {
    if name.starts_with("metal") {
        ([0.9, 1.0, 1.12], 0.5, 0.25)
    } else if name.starts_with("concrete") {
        ([1.06, 1.03, 0.98], 0.92, 0.0)
    } else if name == "tile" {
        ([1.0, 1.02, 1.05], 0.55, 0.0)
    } else if name == "plaster" || name == "brick" {
        ([1.0, 1.0, 1.0], 0.9, 0.0)
    } else {
        ([1.0, 1.0, 1.0], 0.8, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_point_outwards() {
        let mut mb = MeshBuilder::new(DEFAULT_TILE, true);
        mb.cuboid(Vec3::ZERO, Vec3::splat(10.0), 1.0);
        mb.ramp(
            Vec3::new(20.0, 0.0, 0.0),
            Vec3::new(40.0, 10.0, 10.0),
            RampDir::PosX,
            1.0,
        );
        assert_eq!(mb.idx.len() % 3, 0);
        for t in mb.idx.chunks(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from_array(mb.pos[i as usize]));
            let n = Vec3::from_array(mb.normal[t[0] as usize]);
            // Counter-clockwise winding seen from outside = geometric normal along n.
            assert!((b - a).cross(c - a).dot(n) > 0.0, "triangle {t:?}");
        }
    }

    #[test]
    fn tangents_follow_the_uvs() {
        // Normal maps need a unit tangent in the face plane, along +U, with the
        // handedness MikkTSpace gives: cross(n, t) * w runs along +V.
        let mut mb = MeshBuilder::new(DEFAULT_TILE, false);
        mb.cuboid(Vec3::ZERO, Vec3::splat(10.0), 1.0);
        for t in mb.idx.chunks(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| i as usize);
            let n = Vec3::from_array(mb.normal[a]);
            let [tx, ty, tz, w] = mb.tangent[a];
            let tan = Vec3::new(tx, ty, tz);
            assert!((tan.length() - 1.0).abs() < 1e-5 && tan.dot(n).abs() < 1e-5);
            // Gradients of U and V over the triangle, in world space.
            let p = [a, b, c].map(|i| Vec3::from_array(mb.pos[i]));
            let uv = [a, b, c].map(|i| Vec2::from_array(mb.uv[i]));
            let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
            let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
            let r = 1.0 / (d1.x * d2.y - d2.x * d1.y);
            let du = (e1 * d2.y - e2 * d1.y) * r;
            let dv = (e2 * d1.x - e1 * d2.x) * r;
            assert!(du.normalize().dot(tan) > 0.99, "triangle {t:?}");
            assert!(n.cross(tan).dot(dv) * w > 0.0, "triangle {t:?}");
        }
    }
}
