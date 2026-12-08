//! Built-in console commands. Settings variables read and write the shared
//! [`Settings`] through small accessors; nothing here reaches the simulation
//! (training commands are only parsed, then sent to the server).

use super::{Action, ArgKind, ArgSpec, Body, Command, Ctx, LineupCmd, Permission, Persist, Value};
use crate::settings::Settings;

fn spec(name: &'static str, kind: ArgKind, optional: bool) -> ArgSpec {
    ArgSpec {
        name,
        kind,
        optional,
    }
}

fn base(
    name: &'static str,
    aliases: &'static [&'static str],
    help: &'static str,
    permission: Permission,
    args: Vec<ArgSpec>,
    body: Body,
) -> Command {
    Command {
        name,
        aliases,
        help,
        args,
        permission,
        persist: Persist::Persistent,
        body,
    }
}

fn action(
    name: &'static str,
    aliases: &'static [&'static str],
    help: &'static str,
    permission: Permission,
    args: Vec<ArgSpec>,
    run: impl Fn(&mut Ctx, &[Value]) -> Result<String, String> + Send + Sync + 'static,
) -> Command {
    base(
        name,
        aliases,
        help,
        permission,
        args,
        Body::Action(Box::new(run)),
    )
}

/// A training command: the line is checked with the simulation's parser so
/// a typo is reported at once, then sent as is.
fn training(name: &'static str, help: &'static str) -> Command {
    action(
        name,
        &[],
        help,
        Permission::Training,
        vec![spec("arguments", ArgKind::Rest, true)],
        move |c, a| {
            let rest = a.first().map(|v| v.text()).unwrap_or("");
            let line = format!("{name} {rest}").trim_end().to_string();
            ps_sim::training::TrainingCmd::parse(&line)?;
            c.actions.push(Action::Training(line));
            Ok(String::new())
        },
    )
}

fn float_var(
    name: &'static str,
    aliases: &'static [&'static str],
    help: &'static str,
    (min, max): (f64, f64),
    get: fn(&Settings) -> f32,
    set: fn(&mut Settings, f32),
) -> Command {
    base(
        name,
        aliases,
        help,
        Permission::Config,
        vec![spec("valeur", ArgKind::Float { min, max }, false)],
        Body::Var {
            get: Box::new(move |s| get(s).to_string()),
            set: Box::new(move |s, v| {
                set(s, v[0].f32());
                Ok(())
            }),
        },
    )
}

fn bool_var(
    name: &'static str,
    aliases: &'static [&'static str],
    help: &'static str,
    permission: Permission,
    get: fn(&Settings) -> bool,
    set: fn(&mut Settings, bool),
) -> Command {
    base(
        name,
        aliases,
        help,
        permission,
        vec![spec("valeur", ArgKind::Bool, false)],
        Body::Var {
            get: Box::new(move |s| u8::from(get(s)).to_string()),
            set: Box::new(move |s, v| {
                set(s, v[0].bool());
                Ok(())
            }),
        },
    )
}

fn unsupported(name: &'static str, help: &'static str, why: &'static str) -> Command {
    base(
        name,
        &[],
        help,
        Permission::Config,
        vec![],
        Body::Unsupported(why),
    )
}

fn show_help(ctx: &mut Ctx, args: &[Value]) -> Result<String, String> {
    if let Some(a) = args.first() {
        let c = ctx
            .registry
            .find(a.text())
            .ok_or_else(|| format!("commande inconnue : {}", a.text()))?;
        let al = if c.aliases.is_empty() {
            String::new()
        } else {
            format!("\nalias : {}", c.aliases.join(", "))
        };
        return Ok(format!(
            "{}\n{}{al}\npermission : {}, {}",
            c.usage(),
            c.help,
            c.permission.label(),
            if c.persist == Persist::Persistent {
                "persistant"
            } else {
                "temporaire"
            }
        ));
    }
    let mut lines = vec!["Commandes (help <commande> pour le détail) :".to_string()];
    for c in ctx.registry.commands() {
        if matches!(c.body, Body::Unsupported(_)) {
            continue;
        }
        lines.push(format!("  {:<28} {}", c.usage(), c.help));
    }
    Ok(lines.join("\n"))
}

fn status(ctx: &mut Ctx, _: &[Value]) -> Result<String, String> {
    let i = ctx.info;
    let mut l = vec![format!("version {}", env!("CARGO_PKG_VERSION"))];
    if i.connected {
        l.push(format!(
            "connecté à {}",
            i.server.as_deref().unwrap_or("serveur local")
        ));
        if let Some(p) = i.ping_ms {
            l.push(format!("ping {p:.0} ms"));
        }
        if let Some(t) = i.tick_hz {
            l.push(format!("tick {t:.0} Hz"));
        }
    } else {
        l.push("non connecté".into());
    }
    if i.fps > 0.0 {
        l.push(format!("{:.0} images/s", i.fps));
    }
    Ok(l.join("\n"))
}

fn crosshair_float(
    name: &'static str,
    help: &'static str,
    range: (f64, f64),
    get: fn(&Settings) -> f32,
    set: fn(&mut Settings, f32),
) -> Command {
    float_var(name, &[], help, range, get, set)
}

/// A replay or scenario file: as given, or in `<config>/<folder>/`.
fn practice_file(c: &Ctx, name: &str, folder: &str) -> Result<std::path::PathBuf, String> {
    let direct = std::path::PathBuf::from(name);
    if direct.is_file() {
        return Ok(direct);
    }
    let base = c
        .cfg_dir
        .parent()
        .map(|p| p.join(folder))
        .unwrap_or_default();
    let in_folder = base.join(name);
    if in_folder.is_file() {
        return Ok(in_folder);
    }
    Err(format!(
        "fichier introuvable : {name} (ni dans {})",
        base.display()
    ))
}

fn opponents_arg(v: Option<&str>) -> Result<String, String> {
    match v.unwrap_or("recorded") {
        o @ ("recorded" | "reactive") => Ok(o.to_string()),
        o => Err(format!(
            "adversaires : recorded ou reactive attendu, pas « {o} »"
        )),
    }
}

pub fn builtin() -> Vec<Command> {
    use Permission::*;
    vec![
        // Console and session.
        action(
            "help",
            &["?"],
            "liste des commandes, ou détail d'une commande",
            Client,
            vec![spec("commande", ArgKind::Word, true)],
            show_help,
        ),
        action(
            "clear",
            &["cls"],
            "efface la console",
            Client,
            vec![],
            |c, _| {
                c.actions.push(Action::Clear);
                Ok(String::new())
            },
        ),
        action(
            "quit",
            &["exit"],
            "quitte le jeu",
            Client,
            vec![],
            |c, _| {
                c.actions.push(Action::Quit);
                Ok("au revoir".into())
            },
        ),
        action(
            "disconnect",
            &[],
            "quitte la partie en cours",
            Client,
            vec![],
            |c, _| {
                if !c.info.connected {
                    return Err("pas de partie en cours".into());
                }
                c.actions.push(Action::Disconnect);
                Ok("déconnexion".into())
            },
        ),
        action(
            "connect",
            &[],
            "rejoint un serveur (hôte[:port])",
            Client,
            vec![spec("adresse", ArgKind::Word, false)],
            |c, a| {
                let addr = crate::net::normalize_address(a[0].text())?;
                c.actions.push(Action::Connect(addr.clone()));
                Ok(format!("connexion à {addr}"))
            },
        ),
        action(
            "retry",
            &["reconnect"],
            "se reconnecte au dernier serveur",
            Client,
            vec![],
            |c, _| {
                let last = c.settings.last_server.clone();
                crate::net::normalize_address(&last)?;
                c.actions.push(Action::Retry);
                Ok(format!("connexion à {last}"))
            },
        ),
        action(
            "maps",
            &[],
            "liste les cartes : nom, modes, joueurs, bots, description",
            Client,
            vec![],
            |c, _| {
                Ok(if c.info.maps.is_empty() {
                    "aucune carte".to_string()
                } else {
                    c.info.maps.join("\n")
                })
            },
        ),
        action(
            "version",
            &[],
            "version du client",
            Client,
            vec![],
            |_, _| Ok(format!("Project S {}", env!("CARGO_PKG_VERSION"))),
        ),
        action(
            "status",
            &[],
            "état de la connexion",
            Client,
            vec![],
            status,
        ),
        action(
            "host",
            &[],
            "envoie une commande au serveur (il décide et peut refuser)",
            ServerAdmin,
            vec![spec("commande", ArgKind::Rest, false)],
            |c, a| {
                c.actions.push(Action::Host(a[0].text().to_string()));
                Ok(String::new())
            },
        ),
        // Practice sessions on the local server (replays, scenarios).
        action(
            "replay_play",
            &["playdemo"],
            "regarde un replay dans le jeu : replay_play fichier.psrp [tick]",
            Client,
            vec![
                spec("fichier", ArgKind::Word, false),
                spec(
                    "tick",
                    ArgKind::Int {
                        min: 0,
                        max: u32::MAX as i64,
                    },
                    true,
                ),
            ],
            |c, a| {
                let replay = practice_file(c, a[0].text(), "replays")?;
                let tick = a.get(1).map_or(0, |v| v.int() as u32);
                c.actions
                    .push(Action::Practice(ps_server::SessionLaunch::Playback {
                        replay: replay.clone(),
                        tick,
                    }));
                Ok(format!("relecture de {} (tick {tick})", replay.display()))
            },
        ),
        action(
            "replay_retry",
            &[],
            "reprend un joueur d'un replay : replay_retry fichier.psrp tick emplacement [recorded|reactive]",
            Client,
            vec![
                spec("fichier", ArgKind::Word, false),
                spec(
                    "tick",
                    ArgKind::Int {
                        min: 0,
                        max: u32::MAX as i64,
                    },
                    false,
                ),
                spec("emplacement", ArgKind::Int { min: 0, max: 31 }, false),
                spec("adversaires", ArgKind::Word, true),
            ],
            |c, a| {
                let replay = practice_file(c, a[0].text(), "replays")?;
                let opponents = opponents_arg(a.get(3).map(|v| v.text()))?;
                let (tick, slot) = (a[1].int() as u32, a[2].int() as u8);
                c.actions
                    .push(Action::Practice(ps_server::SessionLaunch::Retry {
                        replay,
                        tick,
                        slot,
                        opponents: opponents.clone(),
                    }));
                Ok(format!(
                    "reprise : tick {tick}, emplacement {slot}, adversaires {opponents}"
                ))
            },
        ),
        action(
            "replay_takeover",
            &["takeover"],
            "pendant une relecture : prend la main sur un joueur au tick regardé",
            Client,
            vec![
                spec("emplacement", ArgKind::Int { min: 0, max: 31 }, false),
                spec("adversaires", ArgKind::Word, true),
            ],
            |c, a| {
                if !c.info.connected {
                    return Err("pas de relecture en cours".into());
                }
                let reactive = opponents_arg(a.get(1).map(|v| v.text()))? == "reactive";
                c.actions.push(Action::Takeover {
                    slot: a[0].int() as u8,
                    reactive,
                });
                Ok(String::new())
            },
        ),
        action(
            "scenario",
            &[],
            "joue un scénario d'entraînement (JSON du Scenario Generator)",
            Client,
            vec![spec("fichier", ArgKind::Word, false)],
            |c, a| {
                let file = practice_file(c, a[0].text(), "scenarios")?;
                c.actions
                    .push(Action::Practice(ps_server::SessionLaunch::Scenario {
                        file: file.clone(),
                    }));
                Ok(format!("scénario {}", file.display()))
            },
        ),
        // Training (lineups): checked here, applied by the server.
        training(
            "setpos",
            "place le joueur : setpos x y z (session d'entraînement)",
        ),
        training(
            "setang",
            "oriente la visée : setang pitch yaw [0] (session d'entraînement)",
        ),
        training(
            "setstance",
            "posture : setstance standing|crouched (session d'entraînement)",
        ),
        training(
            "getpos",
            "affiche les commandes qui reproduisent le placement actuel",
        ),
        training(
            "getpos_exact",
            "position exacte : pieds, collision, caméra, avec les bits des flottants",
        ),
        training("getang", "affiche la commande setang de la visée actuelle"),
        training(
            "lookat",
            "vise un point depuis l'œil : lookat x y z (session d'entraînement)",
        ),
        training(
            "getlookat",
            "affiche le point visé (premier impact du rayon)",
        ),
        training(
            "getstate",
            "santé, armure, arme, grenades, vitesse, posture, au sol",
        ),
        training(
            "setvelocity",
            "vitesse du joueur : setvelocity x y z (session d'entraînement)",
        ),
        training(
            "give",
            "donne une arme du catalogue : give smoke (session d'entraînement)",
        ),
        training(
            "reset_round",
            "retire grenades, fumées et feux ; soigne et recharge",
        ),
        training("reset_position", "revient au dernier placement demandé"),
        // Lineups: files from the website or `ps-lineup search --records`.
        action(
            "lineup_load",
            &[],
            "charge un lineup (identifiant ou fichier du dossier lineups) et place le joueur",
            Client,
            vec![spec("lineup", ArgKind::Word, false)],
            |c, a| {
                let dir = c
                    .cfg_dir
                    .parent()
                    .map(|p| p.join("lineups"))
                    .unwrap_or_default();
                let rec = crate::lineup::read_record(a[0].text(), &dir)?;
                let msg = format!(
                    "lineup {} ({}, {})",
                    rec.id,
                    rec.deps.map,
                    crate::lineup::grenade_name(rec.spec.kind)
                );
                c.actions
                    .push(Action::Lineup(LineupCmd::Load(Box::new(rec))));
                Ok(msg)
            },
        ),
        action(
            "lineup_preview",
            &[],
            "affiche la trajectoire du lineup chargé : lineup_preview [0|1]",
            Client,
            vec![spec("état", ArgKind::Word, true)],
            |c, a| {
                let on = match a.first().map(|v| v.text()) {
                    None => None,
                    Some("1" | "on") => Some(true),
                    Some("0" | "off") => Some(false),
                    Some(o) => return Err(format!("0 ou 1 attendu, pas « {o} »")),
                };
                c.actions.push(Action::Lineup(LineupCmd::Preview(on)));
                Ok(String::new())
            },
        ),
        action(
            "lineup_test",
            &[],
            "remet le round à zéro, place le joueur, donne la grenade et juge le prochain lancer",
            Permission::Training,
            vec![],
            |c, _| {
                c.actions.push(Action::Lineup(LineupCmd::Test));
                Ok(String::new())
            },
        ),
        action(
            "lineup_reset",
            &[],
            "revient au placement du lineup, round remis à zéro",
            Permission::Training,
            vec![],
            |c, _| {
                c.actions.push(Action::Lineup(LineupCmd::Reset));
                Ok(String::new())
            },
        ),
        action(
            "lineup_capture",
            &[],
            "capture d'écran du lineup dans le dossier captures : lineup_capture [nom]",
            Client,
            vec![spec("nom", ArgKind::Word, true)],
            |c, a| {
                let name = a.first().map(|v| v.text().to_string());
                if let Some(n) = &name
                    && !n
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                {
                    return Err("nom : lettres, chiffres, - et _ seulement".into());
                }
                c.actions.push(Action::Lineup(LineupCmd::Capture(name)));
                Ok(String::new())
            },
        ),
        // Files.
        action(
            "exec",
            &[],
            "exécute <nom>.cfg du dossier cfg de la configuration",
            Config,
            vec![spec("fichier", ArgKind::Word, false)],
            |c, a| {
                let registry = c.registry;
                let r = registry.exec_file(c, a[0].text());
                c.dirty = true;
                r
            },
        ),
        action(
            "writeconfig",
            &[],
            "écrit les réglages dans <nom>.cfg (config par défaut)",
            Config,
            vec![spec("fichier", ArgKind::Word, true)],
            |c, a| {
                let name = a.first().map_or("config", |v| v.text()).to_string();
                let registry = c.registry;
                registry.write_config(c, &name)
            },
        ),
        // Mouse.
        float_var(
            "sensitivity",
            &["sensibility"],
            "sensibilité de la souris",
            (0.05, 10.0),
            |s| s.sensitivity,
            |s, v| s.sensitivity = v,
        ),
        float_var(
            "m_yaw",
            &[],
            "degrés par unité de souris, horizontal",
            (0.001, 0.1),
            |s| s.m_yaw,
            |s, v| s.m_yaw = v,
        ),
        float_var(
            "m_pitch",
            &[],
            "degrés par unité de souris, vertical",
            (0.001, 0.1),
            |s| s.m_pitch,
            |s, v| s.m_pitch = v,
        ),
        float_var(
            "zoom_sensitivity_ratio",
            &[],
            "multiplicateur de sensibilité en zoom",
            (0.2, 2.0),
            |s| s.zoom_sensitivity,
            |s, v| s.zoom_sensitivity = v,
        ),
        // Audio.
        float_var(
            "volume",
            &["snd_master_volume"],
            "volume général (0 à 1)",
            (0.0, 1.0),
            |s| s.master_volume,
            |s, v| s.master_volume = v,
        ),
        float_var(
            "snd_game_volume",
            &[],
            "volume du jeu : armes, pas, grenades, bombe (0 à 1)",
            (0.0, 1.0),
            |s| s.game_volume,
            |s, v| s.game_volume = v,
        ),
        float_var(
            "snd_ui_volume",
            &[],
            "volume de l'interface et des retours de touche (0 à 1)",
            (0.0, 1.0),
            |s| s.ui_volume,
            |s, v| s.ui_volume = v,
        ),
        bool_var(
            "snd_mute",
            &[],
            "coupe tout le son",
            Config,
            |s| s.muted,
            |s, v| s.muted = v,
        ),
        unsupported(
            "snd_music_volume",
            "volume de la musique",
            "le jeu n'a pas de musique",
        ),
        unsupported(
            "snd_voice_volume",
            "volume des voix",
            "le jeu n'a pas de chat vocal",
        ),
        // Display and diagnostics.
        base(
            "fps_max",
            &[],
            "limite d'images par seconde (0 = aucune, sinon 30 à 1000)",
            Config,
            vec![spec("valeur", ArgKind::Int { min: 0, max: 1000 }, false)],
            Body::Var {
                get: Box::new(|s| s.fps_limit.to_string()),
                set: Box::new(|s, v| {
                    let n = v[0].int();
                    if n != 0 && n < 30 {
                        return Err("0 (aucune limite) ou 30 à 1000".into());
                    }
                    s.fps_limit = n as u32;
                    Ok(())
                }),
            },
        ),
        bool_var(
            "cl_showfps",
            &[],
            "affiche le compteur d'images par seconde",
            Dev,
            |s| s.show_fps,
            |s, v| s.show_fps = v,
        ),
        bool_var(
            "net_graph",
            &[],
            "affiche le graphe réseau",
            Dev,
            |s| s.net_graph,
            |s, v| s.net_graph = v,
        ),
        action(
            "ping",
            &[],
            "latence vers le serveur",
            Dev,
            vec![],
            |c, _| {
                c.info
                    .ping_ms
                    .map(|p| format!("ping {p:.0} ms"))
                    .ok_or_else(|| "non connecté".into())
            },
        ),
        // Viewmodel.
        float_var(
            "viewmodel_fov",
            &[],
            "champ de vision de l'arme",
            (54.0, 90.0),
            |s| s.viewmodel_fov,
            |s, v| s.viewmodel_fov = v,
        ),
        float_var(
            "viewmodel_offset_x",
            &[],
            "décalage de l'arme en x",
            (-10.0, 10.0),
            |s| s.viewmodel_offset[0],
            |s, v| s.viewmodel_offset[0] = v,
        ),
        float_var(
            "viewmodel_offset_y",
            &[],
            "décalage de l'arme en y",
            (-10.0, 10.0),
            |s| s.viewmodel_offset[1],
            |s, v| s.viewmodel_offset[1] = v,
        ),
        float_var(
            "viewmodel_offset_z",
            &[],
            "décalage de l'arme en z",
            (-10.0, 10.0),
            |s| s.viewmodel_offset[2],
            |s, v| s.viewmodel_offset[2] = v,
        ),
        unsupported(
            "viewmodel_opacity",
            "opacité de l'arme",
            "le rendu de l'arme n'a pas d'opacité réglable",
        ),
        // Crosshair: one command per field of `Crosshair`.
        crosshair_float(
            "cl_crosshairsize",
            "taille du réticule",
            (0.0, 30.0),
            |s| s.crosshair.size,
            |s, v| s.crosshair.size = v,
        ),
        crosshair_float(
            "cl_crosshairgap",
            "écart du réticule",
            (-5.0, 30.0),
            |s| s.crosshair.gap,
            |s, v| s.crosshair.gap = v,
        ),
        crosshair_float(
            "cl_crosshairthickness",
            "épaisseur du réticule",
            (0.0, 10.0),
            |s| s.crosshair.thickness,
            |s, v| s.crosshair.thickness = v,
        ),
        bool_var(
            "cl_crosshairdot",
            &[],
            "point central du réticule",
            Config,
            |s| s.crosshair.dot,
            |s, v| s.crosshair.dot = v,
        ),
        bool_var(
            "cl_crosshairoutline",
            &[],
            "contour du réticule",
            Config,
            |s| s.crosshair.outline,
            |s, v| s.crosshair.outline = v,
        ),
        base(
            "cl_crosshaircolor",
            &[],
            "couleur du réticule (rouge vert bleu, 0 à 255)",
            Config,
            ["rouge", "vert", "bleu"]
                .map(|n| spec(n, ArgKind::Int { min: 0, max: 255 }, false))
                .to_vec(),
            Body::Var {
                get: Box::new(|s| {
                    let c = s.crosshair.color;
                    format!("{} {} {}", c[0], c[1], c[2])
                }),
                set: Box::new(|s, v| {
                    s.crosshair.color = [v[0].int() as u8, v[1].int() as u8, v[2].int() as u8];
                    Ok(())
                }),
            },
        ),
    ]
}
