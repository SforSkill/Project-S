//! Lineups in the game: `lineup_load`, `lineup_preview`, `lineup_test`,
//! `lineup_reset`, `lineup_capture`, and the `projet-s://lineup/<id>` links
//! the website opens.
//!
//! A lineup is a `ps_lineup::export::LineupRecord` (JSON written by the
//! website or `ps-lineup search --records`), read from a file or from the
//! `lineups` folder beside the configuration (`<id>.json`). Placing the
//! player always goes through the training commands the server checks
//! (`setpos`, `setang`, `setstance`, `give`): the client never moves itself,
//! and nothing here runs outside a training session.
//!
//! Links are a closed format, never commands: `projet-s://lineup/<id>` with
//! `id` 16 hexadecimal digits and at most `?mode=train|preview`. Anything
//! else is refused. The record must already be in the `lineups` folder (the
//! website downloads it there); the link only names it.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use ps_lineup::export::LineupRecord;
use ps_sim::GameData;
use ps_sim_net::scenario::{Actor, Scenario, Success};
use ps_weapons::GrenadeKind;

use crate::world::SCALE;

/// Lineups folder: `<configuration>/../lineups` like `scenarios` and `replays`.
pub fn lineups_dir() -> PathBuf {
    crate::settings::config_dir().join("lineups")
}

/// The lineup loaded in the game and what the commands asked for.
#[derive(Resource, Default)]
pub struct LineupState {
    pub record: Option<LineupRecord>,
    /// Draw the native trajectory, bounces and landing point.
    pub preview: bool,
    /// `lineup_test`: the next detonation of this kind is compared with
    /// the expected landing point.
    pub test: Option<(GrenadeKind, Vec3)>,
    /// `lineup_capture`: screenshot path asked for.
    pub capture: Option<PathBuf>,
    pub captures: u32,
}

impl LineupState {
    /// A detonation seen by the client: the verdict of a running test.
    pub fn detonated(&mut self, kind: GrenadeKind, pos: Vec3) -> Option<String> {
        let (k, expected) = self.test?;
        if k != kind {
            return None;
        }
        self.test = None;
        let d = pos.distance(expected);
        let radius = self
            .record
            .as_ref()
            .map_or(0.0, |r| target_radius(&r.target));
        Some(if d <= radius.max(1.0) {
            format!("lineup réussi : arrivée à {d:.1} u du point prévu")
        } else {
            format!("lineup manqué : arrivée à {d:.0} u du point prévu (tolérance {radius:.0} u)")
        })
    }
}

fn target_radius(t: &ps_lineup::Target) -> f32 {
    match *t {
        ps_lineup::Target::Point { radius, .. } => radius,
        ps_lineup::Target::Area { min, max, .. } => {
            ((max - min) * Vec3::new(1.0, 0.0, 1.0)).length() * 0.5
        }
    }
}

/// Catalogue id of a grenade (`give`), as in `configs/weapons.toml`.
pub fn grenade_name(kind: GrenadeKind) -> &'static str {
    match kind {
        GrenadeKind::Flash => "flash",
        GrenadeKind::Smoke => "smoke",
        GrenadeKind::Molotov => "molotov",
        GrenadeKind::He => "he",
    }
}

/// A lineup id: 16 hexadecimal digits (FNV-1a 64 of the record).
pub fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads a record from `name`: a file path, or an id / file name in the
/// lineups folder.
pub fn read_record(name: &str, dir: &Path) -> Result<LineupRecord, String> {
    let direct = PathBuf::from(name);
    let path = if direct.is_file() {
        direct
    } else if valid_id(name) {
        dir.join(format!("{}.json", name.to_ascii_lowercase()))
    } else if name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && !name.starts_with('.')
    {
        dir.join(name)
    } else {
        return Err(format!("nom de lineup invalide : {name}"));
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("lineup introuvable : {} ({e})", path.display()))?;
    if text.len() > 4 << 20 {
        return Err("fichier de lineup trop gros".into());
    }
    let rec: LineupRecord =
        serde_json::from_str(&text).map_err(|e| format!("lineup illisible : {e}"))?;
    check_record(&rec)?;
    Ok(rec)
}

/// Values a record carries into commands: finite, inside sane bounds.
pub fn check_record(rec: &LineupRecord) -> Result<(), String> {
    let s = &rec.spec;
    let finite = [
        s.feet.x,
        s.feet.y,
        s.feet.z,
        s.view.pitch,
        s.view.yaw,
        rec.end.x,
        rec.end.y,
        rec.end.z,
    ]
    .iter()
    .all(|v| v.is_finite() && v.abs() < 1e6);
    if !finite {
        return Err("lineup : valeurs non finies".into());
    }
    if rec.path.len() > 100_000 {
        return Err("lineup : trajectoire trop longue".into());
    }
    if rec.deps.map.is_empty()
        || !rec
            .deps
            .map
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err("lineup : nom de carte invalide".into());
    }
    Ok(())
}

/// The training lines that place the player for this lineup, grenade in
/// hand. The server checks each one.
pub fn placement_lines(rec: &LineupRecord) -> Vec<String> {
    let mut v: Vec<String> = ps_lineup::export::console_commands(&rec.spec)
        .lines()
        .map(str::to_string)
        .collect();
    v.push(format!("give {}", grenade_name(rec.spec.kind)));
    v
}

/// A training scenario that starts on the lineup's map, at its spot, with
/// its grenade: no opponent, the longest time allowed.
pub fn scenario(rec: &LineupRecord, data: &GameData) -> Result<Scenario, String> {
    let s = &rec.spec;
    let weapon = data
        .catalog
        .grenade(s.kind)
        .and_then(|w| data.catalog.try_get(w))
        .map(|w| w.id.clone())
        .ok_or("grenade absente du catalogue")?;
    let sc = Scenario {
        version: ps_sim_net::scenario::VERSION,
        id: format!("lineup-{}", rec.id),
        title: format!("Lineup {}", rec.id),
        map: rec.deps.map.clone(),
        source: None,
        player: Actor {
            feet: s.feet.to_array(),
            view: [s.view.pitch, s.view.yaw],
            crouched: s.stance == ps_lineup::Stance::Crouched,
            loadout: ps_sim::training::Loadout {
                health: 100,
                armor: 0,
                helmet: false,
                weapons: vec![weapon],
            },
        },
        opponents: Vec::new(),
        time_limit_s: ps_sim_net::scenario::MAX_TIME_S,
        success: Success {
            kill_all: false,
            survive: false,
            max_damage_taken: None,
            min_hits: None,
        },
        metrics: Vec::new(),
        difficulty: 0.0,
    };
    sc.validate(data)?;
    Ok(sc)
}

/// Writes the scenario of `rec` beside the lineups and returns its path.
pub fn write_scenario(rec: &LineupRecord, data: &GameData, dir: &Path) -> Result<PathBuf, String> {
    let sc = scenario(rec, data)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.scenario.json", rec.id));
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&sc).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// What a link asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub preview: bool,
}

pub const LINK_SCHEME: &str = "projet-s://";

/// Parses a `projet-s://lineup/<id>[?mode=train|preview]` link. Strict: one
/// path, one known query key, no fragment, no other character.
pub fn parse_link(url: &str) -> Result<Link, String> {
    if url.len() > 128 {
        return Err("lien trop long".into());
    }
    let rest = url
        .strip_prefix(LINK_SCHEME)
        .ok_or("lien : projet-s://lineup/<id> attendu")?;
    let (path, query) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };
    let id = path
        .strip_prefix("lineup/")
        .ok_or("lien : seul projet-s://lineup/<id> est accepté")?
        .trim_end_matches('/');
    if !valid_id(id) {
        return Err("lien : identifiant de lineup invalide (16 chiffres hexadécimaux)".into());
    }
    let preview = match query {
        None | Some("mode=train") => false,
        Some("mode=preview") => true,
        Some(_) => return Err("lien : paramètre inconnu (seul mode=train|preview)".into()),
    };
    Ok(Link {
        id: id.to_ascii_lowercase(),
        preview,
    })
}

/// The training session of a link: the scenario to play, preview on or off.
pub fn launch_from_link(
    url: &str,
    data: &GameData,
    dir: &Path,
) -> Result<(PathBuf, LineupRecord, bool), String> {
    let link = parse_link(url)?;
    let rec = read_record(&link.id, dir).map_err(|e| {
        format!(
            "{e} : télécharge d'abord le lineup depuis le site (dossier {})",
            dir.display()
        )
    })?;
    if rec.id != link.id {
        return Err("le fichier ne correspond pas à l'identifiant du lien".into());
    }
    if !data.maps.contains_key(&rec.deps.map) {
        return Err(format!("carte absente du jeu : {}", rec.deps.map));
    }
    let file = write_scenario(&rec, data, dir)?;
    Ok((file, rec, link.preview))
}

/// Draws the loaded lineup (trajectory, bounces, landing, aim landmark) and
/// takes the screenshots asked for.
pub fn update(mut commands: Commands, mut state: ResMut<LineupState>, mut gizmos: Gizmos) {
    if let Some(path) = state.capture.take() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        commands
            .spawn(bevy::render::view::screenshot::Screenshot::primary_window())
            .observe(bevy::render::view::screenshot::save_to_disk(path));
    }
    if !state.preview {
        return;
    }
    let Some(rec) = &state.record else { return };
    draw_record(&mut gizmos, rec, rec.path.len());
}

/// Trajectory (up to `upto` points), bounces, landing ring, landmark.
pub fn draw_record(gizmos: &mut Gizmos, rec: &LineupRecord, upto: usize) {
    let path = &rec.path[..upto.min(rec.path.len())];
    if path.len() >= 2 {
        gizmos.linestrip(path.iter().map(|p| *p * SCALE), Color::srgb(1.0, 0.85, 0.2));
    }
    for b in &rec.bounces {
        gizmos.sphere(
            Isometry3d::from_translation(*b * SCALE),
            4.0 * SCALE,
            Color::srgb(1.0, 0.45, 0.1),
        );
    }
    if upto >= rec.path.len() {
        gizmos.circle(
            Isometry3d::new(
                rec.end * SCALE + Vec3::Y * 0.5 * SCALE,
                Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ),
            target_radius(&rec.target).max(16.0) * SCALE,
            Color::srgb(0.2, 1.0, 0.4),
        );
    }
    if let Some(x) = &rec.crosshair {
        gizmos.sphere(
            Isometry3d::from_translation(x.anchor.point * SCALE),
            6.0 * SCALE,
            Color::srgb(0.2, 0.8, 1.0),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_a_closed_format() {
        assert_eq!(
            parse_link("projet-s://lineup/0123456789abcdef"),
            Ok(Link {
                id: "0123456789abcdef".into(),
                preview: false
            })
        );
        assert!(
            parse_link("projet-s://lineup/0123456789ABCDEF?mode=preview")
                .unwrap()
                .preview
        );
        for bad in [
            "projet-s://lineup/0123",
            "projet-s://lineup/0123456789abcdeg",
            "projet-s://lineup/0123456789abcdef?cmd=quit",
            "projet-s://lineup/0123456789abcdef?mode=train&x=1",
            "projet-s://exec/autoexec",
            "projet-s://lineup/../../etc/passwd",
            "projet-s://lineup/0123456789abcdef;quit",
            "http://lineup/0123456789abcdef",
            "projet-s://connect/1.2.3.4",
        ] {
            assert!(parse_link(bad).is_err(), "{bad}");
        }
        assert!(parse_link(&format!("projet-s://lineup/{}", "a".repeat(200))).is_err());
    }

    #[test]
    fn record_names_stay_in_the_folder() {
        let dir = std::env::temp_dir().join("ps-client-lineups-test");
        assert!(read_record("../secret.json", &dir).is_err());
        assert!(read_record("a/b", &dir).is_err());
        assert!(read_record(".hidden", &dir).is_err());
    }
}
