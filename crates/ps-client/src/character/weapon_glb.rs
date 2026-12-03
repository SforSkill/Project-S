//! Textured weapon models of the content: `assets/weapons/<weapon id>.glb`
//! (ids of `configs/weapons.toml`, e.g. `rifle.glb` for the AR-7, `flash.glb`).
//! A weapon with such a file is drawn with it, in first and third person; the
//! others keep the solid meshes of `weapon_models` / `weapon_mesh`.
//!
//! The GLB follows the conventions of `weapon_mesh`: game units, -z towards the
//! muzzle, origin at the right-hand grip. Grenades are modelled upright (+y)
//! around the centre of their body: they are laid along the grip axis, fuse
//! towards +z (the fingers of the throwing hand), and moved onto the body of the procedural grenade
//! (`grenade_grip`), whose cylinder runs along z. The model is spawned as a scene under the weapon
//! entity, whose own mesh is swapped for an invisible one meanwhile.

use bevy::asset::{AssetPath, RenderAssetUsages};
use bevy::camera::visibility::RenderLayers;
use bevy::gltf::GltfAssetLabel;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Mesh, PrimitiveTopology};
use bevy::prelude::*;
use ps_engine_character::anim::Hold;
use std::collections::HashMap;
use std::path::Path;

/// Placement of an upright grenade model on the body of the procedural
/// grenade (centre at (0, 1.6, -1) u, cylinder along z).
fn grenade_grip() -> Transform {
    Transform::from_xyz(0.0, 1.6, -1.0)
        .with_rotation(Quat::from_rotation_x(std::f32::consts::FRAC_PI_2))
}

/// GLB model of one weapon of the catalogue.
pub struct GlbWeapon {
    /// Hold the model is drawn in (none while planting, for example).
    hold: Hold,
    scene: Handle<WorldAsset>,
    place: Transform,
}

/// Root of a GLB weapon spawned under a weapon entity.
#[derive(Component)]
pub struct WeaponGlbRoot;

/// GLB weapon of the first-person arms: its meshes go to the viewmodel layer.
#[derive(Component)]
pub struct FirstPersonGlb;

/// Loads the GLB of every weapon that has one in the content folder, keyed
/// like `weapon_key` (the weapon index in the catalogue).
pub fn load(
    content: &Path,
    catalog: &ps_weapons::Catalog,
    assets: &AssetServer,
) -> HashMap<u16, GlbWeapon> {
    let mut out = HashMap::new();
    for (i, def) in catalog.weapons.iter().enumerate() {
        // Ids come from the content: keep the path inside the folder.
        if def.id.is_empty()
            || !def
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            continue;
        }
        let rel = format!("assets/weapons/{}.glb", def.id);
        if !content.join(&rel).is_file() {
            continue;
        }
        let hold = super::hold_for(Some(def.kind));
        let scene = assets.load::<WorldAsset>(GltfAssetLabel::Scene(0).from_asset(
            AssetPath::from(format!("{}://{rel}", crate::dressing::SOURCE)),
        ));
        let place = if hold == Hold::Grenade {
            grenade_grip()
        } else {
            Transform::IDENTITY
        };
        info!("arme {} : modèle {rel}", def.id);
        out.insert(i as u16, GlbWeapon { hold, scene, place });
    }
    out
}

/// A mesh that draws nothing (one degenerate triangle), put on the weapon
/// entity while a GLB model stands in for it.
pub fn blank_mesh() -> Mesh {
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 3])
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; 3])
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, vec![[0.0f32; 4]; 3])
}

/// Keeps the GLB model under `weapon` in step with the held weapon (`key`,
/// `hold`); `current` remembers the spawned model. Returns whether a GLB model
/// stands in for the weapon.
pub fn sync(
    commands: &mut Commands,
    models: &HashMap<u16, GlbWeapon>,
    weapon: Entity,
    current: &mut Option<(u16, Entity)>,
    key: u16,
    hold: Hold,
    first_person: bool,
) -> bool {
    let want = models.get(&key).filter(|w| w.hold == hold);
    match (want, *current) {
        (Some(_), Some((k, _))) if k == key => return true,
        (None, None) => return false,
        _ => {}
    }
    if let Some((_, e)) = current.take() {
        commands.entity(e).try_despawn();
    }
    let Some(w) = want else { return false };
    let mut root = commands.spawn((
        WeaponGlbRoot,
        WorldAssetRoot(w.scene.clone()),
        w.place,
        Visibility::Inherited,
        ChildOf(weapon),
    ));
    if first_person {
        root.insert(FirstPersonGlb);
    }
    *current = Some((key, root.id()));
    true
}

/// Puts the meshes of the first-person GLB weapons on the viewmodel layer,
/// without shadows, as the rest of the arms (the scene spawns them later).
pub fn layer_first_person(
    mut commands: Commands,
    roots: Query<Entity, With<FirstPersonGlb>>,
    children: Query<&Children>,
    missing: Query<(), (With<Mesh3d>, Without<RenderLayers>)>,
) {
    for root in &roots {
        for e in children.iter_descendants(root) {
            if missing.contains(e) {
                commands.entity(e).insert((
                    RenderLayers::layer(crate::game::VIEWMODEL_LAYER),
                    NotShadowCaster,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upright_grenade_lies_along_the_grip_axis() {
        let t = grenade_grip();
        // The fuse (+y of the model) points to +z, the body centre sits on the
        // procedural grenade.
        assert!((t.rotation * Vec3::Y).abs_diff_eq(Vec3::Z, 1e-6));
        assert!(
            t.transform_point(Vec3::ZERO)
                .abs_diff_eq(Vec3::new(0.0, 1.6, -1.0), 1e-6)
        );
    }

    #[test]
    fn blank_mesh_has_one_degenerate_triangle() {
        let m = blank_mesh();
        assert_eq!(m.count_vertices(), 3);
    }
}
