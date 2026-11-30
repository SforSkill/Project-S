//! Map dressing: purely cosmetic GLB props and lighting read from
//! `maps/dressing/<map>.ron` and `catalog/assets.toml` of the content folder
//! (the structure is duplicated from `ps-mapgen`, which writes both files).
//!
//! Nothing here touches collisions, hitboxes, the network or the simulation:
//! the server already received the collision brushes of the props from
//! `maps/<map>.ron`. A map without a dressing file renders as before.
//!
//! Assets are read through the `content://` asset source (registered in
//! `main.rs`, rooted at the content folder). One scene handle exists per
//! asset id, however many placements use it.

use crate::world::{MapEntity, SCALE};
use bevy::asset::AssetPath;
use bevy::gltf::GltfAssetLabel;
use bevy::prelude::*;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Content folder resolved at startup (`ps_server::find_data_dir`).
#[derive(Resource, Clone, Debug)]
pub struct ContentDir(pub PathBuf);

/// Name of the asset source rooted at the content folder.
pub const SOURCE: &str = "content";

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Lighting {
    /// Direction towards the sun (a downward vector is flipped: the sun is always above).
    pub sun_dir: [f32; 3],
    pub sun_color: [f32; 3],
    pub sun_lux: f32,
    pub ambient: [f32; 3],
    pub ambient_brightness: f32,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            sun_dir: crate::world::SUN_OFFSET.normalize().to_array(),
            sun_color: [1.0, 0.96, 0.9],
            sun_lux: 9000.0,
            ambient: [0.85, 0.9, 1.0],
            ambient_brightness: crate::world::AMBIENT_BRIGHTNESS,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Prop {
    pub asset: String,
    pub pos: [f32; 3],
    #[serde(default)]
    pub yaw: f32,
    #[serde(default = "one")]
    pub scale: f32,
    /// Accepted for forward compatibility; not applied yet.
    #[serde(default)]
    #[allow(dead_code)]
    pub tint: Option<[f32; 3]>,
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub description: String,
    pub players: String,
    pub bots: bool,
    pub thumbnail: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MapDressing {
    pub map: String,
    pub version: u32,
    pub lighting: Lighting,
    pub props: Vec<Prop>,
    pub meta: Meta,
}

#[derive(Deserialize)]
struct CatalogFile {
    #[serde(default)]
    asset: Vec<CatalogEntry>,
}

#[derive(Deserialize)]
struct CatalogEntry {
    id: String,
    path: String,
}

/// Reads `maps/dressing/<map>.ron`; `None` when absent or invalid (the latter is logged).
pub fn load_dressing(dir: &Path, map: &str) -> Option<MapDressing> {
    // Map names come from the server: keep them inside the folder.
    if map.is_empty() || map.contains(['/', '\\', '.']) {
        return None;
    }
    let path = dir.join("maps").join("dressing").join(format!("{map}.ron"));
    let text = std::fs::read_to_string(&path).ok()?;
    match ron::from_str::<MapDressing>(&text) {
        Ok(d) => Some(d),
        Err(e) => {
            warn!("habillage {} ignoré : {e}", path.display());
            None
        }
    }
}

/// Reads `catalog/assets.toml`: asset id to path relative to the content folder.
pub fn load_catalog(dir: &Path) -> HashMap<String, String> {
    let Ok(text) = std::fs::read_to_string(dir.join("catalog").join("assets.toml")) else {
        return HashMap::new();
    };
    match toml::from_str::<CatalogFile>(&text) {
        Ok(c) => c
            .asset
            .into_iter()
            // Only GLB files inside the content folder.
            .filter(|a| {
                a.path.ends_with(".glb") && !a.path.contains("..") && !a.path.starts_with('/')
            })
            .map(|a| (a.id, a.path))
            .collect(),
        Err(e) => {
            warn!("catalog/assets.toml ignoré : {e}");
            HashMap::new()
        }
    }
}

/// Dressings, catalogue and one scene handle per asset.
#[derive(Resource, Default)]
pub struct Dressings {
    catalog: Option<HashMap<String, String>>,
    maps: HashMap<String, Option<MapDressing>>,
    scenes: HashMap<String, Handle<WorldAsset>>,
    /// Last map whose assets were requested by [`preload`].
    preloaded: Option<String>,
}

impl Dressings {
    pub fn dressing(&mut self, dir: &Path, map: &str) -> Option<&MapDressing> {
        self.maps
            .entry(map.to_string())
            .or_insert_with(|| load_dressing(dir, map))
            .as_ref()
    }

    /// Starts loading every asset of `map` (once per asset): the handles are kept,
    /// so the match finds them ready.
    pub fn preload(&mut self, dir: &Path, map: &str, assets: &AssetServer) {
        self.preloaded = Some(map.to_string());
        let Some(props) = self.dressing(dir, map).map(|d| d.props.clone()) else {
            return;
        };
        for p in &props {
            self.scene(dir, &p.asset, assets);
        }
    }

    fn scene(&mut self, dir: &Path, id: &str, assets: &AssetServer) -> Option<Handle<WorldAsset>> {
        if let Some(h) = self.scenes.get(id) {
            return Some(h.clone());
        }
        let catalog = self.catalog.get_or_insert_with(|| load_catalog(dir));
        let Some(path) = catalog.get(id) else {
            warn!("habillage : asset inconnu du catalogue : {id}");
            return None;
        };
        let source = AssetPath::from(format!("{SOURCE}://{path}"));
        let h = assets.load(GltfAssetLabel::Scene(0).from_asset(source));
        self.scenes.insert(id.to_string(), h.clone());
        Some(h)
    }

    /// Whether every asset requested so far (and their dependencies) is loaded.
    pub fn all_loaded(&self, assets: &AssetServer) -> bool {
        self.scenes
            .values()
            .all(|h| assets.is_loaded_with_dependencies(h.id()))
    }
}

/// Spawns the props of `map`. Returns the lighting to apply, if any.
pub fn spawn_props(
    commands: &mut Commands,
    dressings: &mut Dressings,
    dir: &Path,
    assets: &AssetServer,
    map: &str,
) -> Option<Lighting> {
    let d = dressings.dressing(dir, map)?.clone();
    for p in &d.props {
        let Some(h) = dressings.scene(dir, &p.asset, assets) else {
            continue;
        };
        // GLB files are in game units (inches), pivot at the bottom centre.
        commands.spawn((
            WorldAssetRoot(h),
            Transform {
                translation: Vec3::from_array(p.pos) * SCALE,
                rotation: Quat::from_rotation_y(p.yaw.to_radians()),
                scale: Vec3::splat(SCALE * p.scale.clamp(0.1, 10.0)),
            },
            MapEntity,
        ));
    }
    Some(d.lighting)
}

/// While the menu shows a map, loads its assets in the background.
pub fn preload_selected(
    menu: Res<crate::ui::MenuState>,
    screen: Res<crate::game::Screen>,
    content: Res<ContentDir>,
    assets: Res<AssetServer>,
    mut dressings: ResMut<Dressings>,
) {
    if *screen != crate::game::Screen::Menu
        || dressings.preloaded.as_deref() == Some(menu.game.map.as_str())
    {
        return;
    }
    dressings.preload(&content.0, &menu.game.map, &assets);
}

/// What the menu and the console show about a map.
#[derive(Debug, Clone)]
pub struct MapInfo {
    pub key: String,
    pub name: String,
    pub modes: Vec<String>,
    pub meta: Meta,
    pub thumbnail: Option<PathBuf>,
}

/// Map cards (read once at startup) and their thumbnail textures (loaded on demand).
#[derive(Resource, Default)]
pub struct MapInfos {
    pub maps: BTreeMap<String, MapInfo>,
    thumbs: HashMap<String, Option<bevy_egui::egui::TextureHandle>>,
}

impl MapInfos {
    pub fn load(dir: &Path, data: &ps_sim::GameData) -> Self {
        let maps = data
            .maps
            .iter()
            .map(|(k, m)| {
                let meta = load_dressing(dir, k).map(|d| d.meta).unwrap_or_default();
                let thumbnail = thumbnail_path(dir, &meta.thumbnail);
                (
                    k.clone(),
                    MapInfo {
                        key: k.clone(),
                        name: m.display_name.clone(),
                        modes: m.modes.clone(),
                        meta,
                        thumbnail,
                    },
                )
            })
            .collect();
        Self {
            maps,
            thumbs: HashMap::new(),
        }
    }

    /// Thumbnail texture, `None` when the map has no readable PNG (the caller
    /// then draws a neutral placeholder, never a stand-in picture).
    pub fn thumbnail(
        &mut self,
        ctx: &bevy_egui::egui::Context,
        key: &str,
    ) -> Option<bevy_egui::egui::TextureHandle> {
        let info = self.maps.get(key)?;
        let path = info.thumbnail.clone()?;
        self.thumbs
            .entry(key.to_string())
            .or_insert_with(|| {
                let img = decode_thumbnail(&path)?;
                Some(ctx.load_texture(
                    format!("thumb-{key}"),
                    img,
                    bevy_egui::egui::TextureOptions::LINEAR,
                ))
            })
            .clone()
    }

    /// One line per map for the console.
    pub fn summary(&self) -> Vec<String> {
        let mut out = Vec::new();
        for m in self.maps.values() {
            out.push(format!("{} : {}", m.key, m.name));
            out.push(format!("  modes : {}", join_or(&m.modes, "?")));
            if !m.meta.players.is_empty() {
                out.push(format!("  joueurs : {}", m.meta.players));
            }
            out.push(format!(
                "  bots : {}",
                if m.meta.bots { "oui" } else { "non" }
            ));
            if !m.meta.description.is_empty() {
                out.push(format!("  {}", m.meta.description));
            }
            out.push(format!(
                "  miniature : {}",
                if m.thumbnail.is_some() {
                    "oui"
                } else {
                    "absente"
                }
            ));
        }
        out
    }
}

fn join_or(v: &[String], empty: &str) -> String {
    if v.is_empty() {
        empty.to_string()
    } else {
        v.join(", ")
    }
}

/// `meta.thumbnail` is relative to the content folder; it must stay inside it
/// and exist.
fn thumbnail_path(dir: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains("..") || rel.starts_with('/') || !rel.ends_with(".png") {
        return None;
    }
    let p = dir.join(rel);
    p.is_file().then_some(p)
}

fn decode_thumbnail(path: &Path) -> Option<bevy_egui::egui::ColorImage> {
    use bevy::image::{CompressedImageFormats, Image, ImageSampler, ImageType};
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let img = Image::from_buffer(
        &bytes,
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::linear(),
        bevy::asset::RenderAssetUsages::MAIN_WORLD,
    )
    .ok()?;
    let (w, h) = (img.width() as usize, img.height() as usize);
    let data = img.data?;
    if w == 0 || h == 0 || w > 4096 || h > 4096 || data.len() != w * h * 4 {
        return None;
    }
    Some(bevy_egui::egui::ColorImage::from_rgba_unmultiplied(
        [w, h],
        &data,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
(map: "aim_redline_ps", version: 1,
 lighting: (sun_dir: (0.3, 0.8, 0.5), sun_color: (1.0, 0.95, 0.9), sun_lux: 10000.0, ambient: (0.8, 0.85, 1.0), ambient_brightness: 500.0),
 props: [(asset: "kenney.industrial.container_red", pos: (96.0, 0.0, -64.0), yaw: 90.0, scale: 1.0, tint: None)],
 meta: (description: "Arène", players: "1v1 – 5v5", bots: true, thumbnail: "maps/thumbs/aim_redline_ps.png"))
"#;

    #[test]
    fn parses_the_contract_sample() {
        let d: MapDressing = ron::from_str(SAMPLE).unwrap();
        assert_eq!(d.props.len(), 1);
        assert_eq!(d.props[0].yaw, 90.0);
        assert_eq!(d.lighting.sun_lux, 10000.0);
        assert!(d.meta.bots);
    }

    #[test]
    fn minimal_file_uses_defaults() {
        let d: MapDressing = ron::from_str("(map: \"m\", version: 1)").unwrap();
        assert!(d.props.is_empty());
        assert!(d.lighting.sun_lux > 0.0);
    }

    #[test]
    fn missing_dressing_is_none_and_names_stay_inside() {
        let dir = std::env::temp_dir();
        assert!(load_dressing(&dir, "no_such_map").is_none());
        assert!(load_dressing(&dir, "../etc").is_none());
        assert!(thumbnail_path(&dir, "../x.png").is_none());
        assert!(thumbnail_path(&dir, "").is_none());
    }

    #[test]
    fn catalog_keeps_only_safe_glb_paths() {
        let dir = std::env::temp_dir().join(format!("ps-cat-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("catalog")).unwrap();
        std::fs::write(
            dir.join("catalog/assets.toml"),
            "[[asset]]\nid=\"a\"\npath=\"assets/a.glb\"\n[[asset]]\nid=\"b\"\npath=\"../b.glb\"\n[[asset]]\nid=\"c\"\npath=\"assets/c.exe\"\n",
        )
        .unwrap();
        let c = load_catalog(&dir);
        assert_eq!(c.len(), 1);
        assert!(c.contains_key("a"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
