# Client (`ps-client`)

Binaire `Project-S` (Bevy 0.20 + egui). Il ne contient aucune règle de jeu : il échantillonne les entrées, les envoie par `ps-netclient` et affiche l'état reçu. Jouer seul lance un serveur embarqué (`ps_server::spawn_local`, Project-s-server compilé sans la feature `admin`) sur 127.0.0.1, avec la même boucle 128 Hz que le serveur dédié. Commandes et réglages côté joueur : [`QUICKSTART.md`](../QUICKSTART.md).

## Options de lancement

| Option | Effet |
|---|---|
| `--version` | affiche la version et quitte |
| `--data <dossier>` | dossier Project-s-content (`configs/`, `maps/`) ; sinon `PS_CONTENT_DIR`, le dossier de l'exécutable ou un dépôt `Project-s-content` voisin |
| `--check` | valide les données (nombre de cartes, empreinte) et quitte |
| `--connect <adresse>` | ouvre le menu « Rejoindre » sur cette adresse |
| `--character-demo` | scène de test des personnages « peinture liquide » ([personnages](#personnages)) |
| `--capture-map <carte> …` | charge une carte sans serveur, photographie des points de vue, quitte ([capture de carte](#capture-de-carte)) |
| `--autotest …` | partie locale scriptée avec captures et rapport JSON ([autotest](#autotest)) |
| `--play-replay <fichier> [--tick N]` | regarde un replay dans le jeu ([console](console.md#replays-et-entraînement)) |
| `--retry-replay <fichier> --tick N --slot S [--opponents recorded\|reactive]` | reprend un joueur d'un replay au tick N |
| `--play-scenario <fichier>` | joue un scénario d'entraînement (lancé par l'Académie du site) |

## Ordre d'une image (`main.rs`)

| Étape Bevy | Systèmes | Fichier |
|---|---|---|
| `Startup` | caméras, sons (enregistrés et synthétisés) | `game.rs`, `audio.rs` |
| `PreUpdate` | réception réseau | `net.rs` |
| `Update` / `Input` | entrées, puis autotest | `game.rs`, `autotest.rs` |
| `Update` / `Send` | envoi des `UserCmd` | `net.rs` |
| `Update` / `Present` | carte, scène (joueurs, grenades, fumées, feux, bombe, traceurs), personnages et effets liquides, événements, caméra, volume, fenêtre (F11 / Alt+Entrée) | `game.rs`, `world.rs`, `character/` |
| `EguiPrimaryContextPass` | thème (deux premières images), HUD puis menus | `theme.rs`, `ui.rs` |
| `Last` | limite d'images, arrêt propre | `main.rs` |

Écrans : `Screen::Menu` et `Screen::Game`. Ressources principales : `Net` (session et `NetClient`), `Hud`, `Scene`, `Settings`, `MenuState`.

## Modules

| Fichier | Rôle |
|---|---|
| `net.rs` | connexion à un serveur distant ou embarqué, horloge, envoi/réception |
| `game.rs` | présentation en jeu : entrées, caméra, joueurs distants, effets, viewmodel. Recul de l'arme en main : ressort amorti (`ViewKick`, impulsion par tir, pas fixe 1/240 s), donc une rafale fait monter et osciller l'arme sans à-coup ; l'animation de tir du moteur n'est jouée qu'en vue tierce. Headshot : son métallique distinct (`HitHead`), kill en tête avec son (`KillHead`) et marqueur rouge cerclé, giclée triple sur la tête |
| `world.rs` | maillage de la carte (un par matériau, UV à l'échelle de la texture), lumières (`SUN_OFFSET`) |
| `sky.rs` | ciel : cubemap embarquée (`assets/sky/`, CC0 Poly Haven), skybox de la caméra principale |
| `textures.rs` | textures de surface embarquées (`assets/textures/`, CC0) : couleur photo et carte de normales (tangentes posées par `world.rs`), répétition et mipmaps ; régénérées par `python tools/textures.py` |
| `theme.rs` | identité visuelle de l'interface ([`brand.md`](brand.md)) : couleurs, polices, logo, boutons facettés, règle de ticks |
| `ui.rs` | menu principal, HUD, tableau des scores, achat, discussion, réglages, graphe réseau, inspecteur de tirs (F3) |
| `bindings.rs` | liaisons de touches : noms stockés dans `[keys]` (touches physiques, `Mouse1`–`Mouse5`), libellés affichés, capture dans Paramètres → Touches, détection des doublons |
| `keyboard_layout.rs` | ce qu'imprime chaque touche sur la disposition du joueur (« Z » pour `W` en AZERTY) : Windows interrogé par `MapVirtualKeyExW` (seul code `unsafe` du client, exception locale à `unsafe_code = "deny"`), ailleurs appris à la première frappe |
| `settings.rs` | réglages du joueur (`settings.toml`) : sensibilité, viewmodel (FOV du monde fixe : `FOV` = 84°), réticule, touches `[keys]`, son, images, réseau, échelle de l'interface |
| `audio.rs` | sons du monde enregistrés (tirs d'armes réelles, pas, réceptions, explosion, rechargement, couteau : extraits CC0 de `assets/sounds/`, régénérés par `python tools/sounds.py`), autres sons procéduraux « liquides » (bulles, gouttes, éclaboussures), spatialisés, variantes jouées en alternance ; écoute : `cargo test -p ps-client --release audio::tests::export_wavs -- --ignored` → `target/sfx-preview/` |
| `autotest.rs` | test de bout en bout d'un build sur une vraie machine |
| `character/` | intégration des personnages `ps-engine-character` : branchement ECS (`runtime.rs`, alimenté par `game.rs` via `CharacterFeed`), couleurs d'équipe (`settings.rs`), arme tenue (`hold_for`) et ses modèles CC0 (`weapon_models.rs`, `assets/weapons/`), test `hitbox_fit.rs` ; voir [personnages](#personnages) |
| `demo.rs` | `--character-demo` : scène de test des personnages |

Les touches se changent dans **Paramètres → Touches** (`bindings.rs` : clic sur l'action puis appui sur une touche ou un bouton de souris, Échap annule, les doublons s'affichent en orange) ou dans la section `[keys]` de `settings.toml`. Le fichier garde le nom physique (`KeyCode`, indépendant de la disposition) ; l'écran affiche la touche de la disposition active (`keyboard_layout.rs`). Échap n'est pas réassignable.

## Personnages

Le squelette, le maillage, l'animation, le matériau liquide, les palettes et les effets viennent de `ps-engine-character` ([Project-s-engine `docs/characters.md`](https://github.com/SforSkill/Project-s-engine/blob/main/docs/characters.md) : garanties compétitives, performance, démo, limites). Le client y ajoute :

- `character/runtime.rs` : un personnage par joueur visible, nourri par l'état réseau (`CharacterFeed`) ; bras et arme en première personne sur le viewmodel ;
- `character/settings.rs` : réglages **Paramètres → Personnages** (qualité, mode de couleur « Par camp » ou « Alliés / ennemis », deux palettes), deux équipes n'ont jamais la même palette ;
- `character/hitbox_fit.rs` : test qui vérifie que plus de 90 % de la peau reste à moins de 3 unités des hitboxes `ps-hitreg` (debout, accroupi, course, pistolet).

```
Project-S.exe --character-demo
Project-S.exe --character-demo --shots <dossier>   # captures + report.json, puis quitte
```

## Capture de carte

Habillage (`maps/dressing/<carte>.ron`) : le client place les GLB du catalogue et ne dessine pas la brique de collision d'un prop dont le modèle est chargé (boîte identique, recalculée depuis `catalog/assets.toml`), sinon elle recouvrirait le modèle. Le champ optionnel `ambience: (sound, volume)` lance une boucle WAV sous le dossier de contenu (chemin relatif, sans `..`), à `volume` × volume « jeu » du joueur (coupure comprise).

`Project-S --capture-map <carte> [--cam x,y,z,yaw,pitch]… [--size 640x360] [--out dossier]` charge la carte (brushes, habillage GLB de `maps/dressing/`, éclairage), place la caméra à chaque `--cam` (unités du jeu, degrés ; vue d'ensemble si aucun) et écrit `<carte>-<n>.png` puis quitte ; sous Xvfb (rendu logiciel) : `xvfb-run -a target/release/Project-S --capture-map aim_redline_ps --size 640x360 --out maps/thumbs`.

## Lineups (phase 4)

Un lineup est un `LineupRecord` (JSON) de `ps-lineup` : le site le télécharge dans `<configuration>/lineups/<id>.json` ; `ps-lineup search --records` en produit aussi. Toute la physique vient de la simulation (`ps-lineup`, même révision que le serveur) : le client ne recalcule rien.

| Commande | Effet |
|---|---|
| `lineup_load <id\|fichier>` | En session d'entraînement : envoie `setpos`, `setang`, `setstance` et `give <grenade>` au serveur. Hors session : démarre une session d'entraînement locale sur la carte du lineup (scénario sans adversaire, placement et grenade du lineup). |
| `lineup_preview [0\|1]` | Trace la trajectoire native, les rebonds, le point d'arrivée et le repère de visée. |
| `lineup_test` | `reset_round`, placement, grenade ; le prochain impact du même type est comparé au point prévu (« lineup réussi / manqué », tolérance = rayon de la cible). |
| `lineup_reset` | Round remis à zéro et retour au placement du lineup. |
| `lineup_capture [nom]` | Capture d'écran dans `<configuration>/captures/`. |

Commandes d'entraînement transmises au serveur (vérifiées par l'analyseur de la simulation avant envoi) : `setpos`, `setang`, `setstance`, `getpos`, `getpos_exact`, `getang`, `lookat`, `getlookat`, `getstate`, `setvelocity`, `give`, `reset_round`, `reset_position`. Le serveur les refuse hors session d'entraînement.

### Liens `projet-s://`

`Project-S projet-s://lineup/<id>[?mode=train|preview]` (ou `--lineup-link <url>`) ouvre une session d'entraînement au placement du lineup, aperçu affiché si `mode=preview`. Le format est fermé : identifiant de 16 chiffres hexadécimaux, un seul paramètre connu, rien d'autre (pas de commande, pas de chemin, pas d'adresse de serveur). Le fichier doit déjà être dans le dossier `lineups` ; son identifiant doit être celui du lien. Le retour au site se fait par le navigateur : le client ne lance aucune URL.

### Vidéos de lineup

`Project-S --capture-lineup <record.json> [--cut short|full] [--fps 24] [--size 960x540] [--frames a..b] [--out dossier]` rend la vidéo image par image avec la vraie carte (brushes texturés, habillage GLB, éclairage, ciel), le personnage GLB (pose de lancer) et la grenade à sa position **simulée** à chaque image (`ps_lineup::video::plan`). Segments : itinéraire depuis le spawn, placement, repère, visée, lancer (vue subjective, réticule), trajectoire (vue extérieure, trace et rebonds), résultat (fumée à son rayon réel). Surimpressions : `setpos`, `setang`, posture, type de lancer, mouvement, coordonnées du repère, robustesse simulée, difficulté estimée, durée de vol, titre du chapitre, instruction du segment. Écrit `frame-NNNNN.png`, `plan.json`, `manifest.json`. `--clean` rend la scène seule (sans surimpression, trace ni surbrillance) : ce sont ces images que `ps-lineup vision` analyse, jamais une image où le réticule dessiné recouvre le repère.

`tools/lineup_render.py` fait le reste du pipeline : file d'attente (`enqueue`, `work`), workers en priorité minimale qui attendent si la machine est chargée, cache par clé (record, binaire, empreinte des données, coupe, taille, cadence), vérification physique (`ps-lineup video-check` : la trajectoire contre un `Sim` complet aux vrais boutons, au bit près), validation des images (nombre, taille, pas d'image uniforme), encodage MP4 (H.264) et WebM (VP9), miniature, carte de partage 1200 × 630, captures, manifeste, trois essais avec délai croissant. La publication reste une décision du site. Il ne tourne jamais sur un serveur de match.

Sans GPU (Xvfb, rendu logiciel lavapipe), le rendu prend environ 1,8 s par image en 960 × 540 avec un build de développement : quelques minutes pour une vidéo courte. Pas de bras en vue subjective dans les vidéos (le modèle de vue suit l'état réseau d'un joueur, absent en capture).

## Autotest

Partie locale (ou distante avec `--connect`) jouée avec des entrées scriptées sur une vraie fenêtre et un vrai GPU : déplacement, rotation, tir, inspecteur de tirs ; captures d'écran puis `autotest-report.json` (images : nombre, FPS moyen, p50, p99, max ; réseau : snapshots, pertes, RTT, gigue, interpolation, tampon de commandes, corrections, événements urgents, erreurs de décodage ; joueurs distants affichés).

```sh
target/release/Project-S --autotest --map ps_citadel --mode deathmatch --bots 5 --seconds 25 --out autotest-dm
target/release/Project-S --autotest --map ps_citadel --mode competitive --bots 9 --seconds 25 --out autotest-comp
target/release/Project-S --autotest --connect 127.0.0.1:27015 --seconds 25 --out autotest-net
target/release/Project-S --autotest --scenario ragdoll --map ps_aim_duel --bots 1 --seconds 60 --out autotest-ragdoll
```

`--turn <degrés/s>` règle la rotation de la vue (25 par défaut, 0 : vue du point d'apparition) ; le site s'en sert pour ses captures.

La première exécution après un build compile les shaders : ses temps maximaux sont plus élevés. `--scenario ragdoll` vise le bot le plus proche, capture `ragdoll-0-vivant.png` (et mesure dans `facing_dot` que le corps regarde où le bot vise, 1 = aligné), tire jusqu'à la mort puis capture la chute (+0,1, +0,5, +1,5, +4 s) et enregistre la trajectoire du cadavre (`ragdoll.samples` : bassin, tête, point le plus bas, repos) ; code de sortie non nul si le bot n'a pas été tué. Résultats de référence : [`results/autotest/`](results/autotest/) ; méthode complète de validation : [Project-s-docs `docs/validation.md`](https://github.com/SforSkill/Project-s-docs/blob/main/docs/validation.md).

## Personnages GLB (Quaternius UBC + UAL)

`character/glb.rs` remplace le corps procédural par `assets/characters/liquid_male.glb` (humanoïde liquide dérivé du mannequin masculin, même squelette) et `ubc_superhero_female.glb` du contenu (source d'assets `content://`, dossier de `ps_server::find_data_dir`), animé par un `AnimationGraph` partagé (`ual_locomotion.glb`, `ual_combat.glb`). Matière `MI_Liquid_*` : textures cuites gardées (couleur quasi blanche, rugosité, normales), couleur de base remplacée par la teinte d'équipe, vernis brillant ; autres corps : teinte d'équipe opaque brillante (palette du personnage procédural), yeux sombres, cheveux masqués. Le contenu doit contenir `liquid_male.glb` (sinon repli procédural pour tous). Le personnage procédural reste le repli : il n'est caché que pour un joueur dont le corps GLB est chargé ; `--procedural-characters` force le repli. Bras en vue subjective, effets liquides, hitboxes et réseau : inchangés.

- Haut/bas du corps : groupes de masque (`spine_01` et descendants / reste) ; bas = locomotion (idle, marche, accroupi, saut, chute, réception), haut = pose pistolet (visée haut/neutre/bas selon le tangage), couteau, tir, rechargement (durée du jeu), impact tête/torse. Mort : ragdoll (voir ci-dessous), plus aucun clip.
- Cadence = vitesse réelle : vitesse de lecture = vitesse / référence, avec référence 71 u/s (marche) et 42 u/s (accroupi), mesurées par cinématique directe du pied d'appui sur `walk_fwd` / `crouch_walk_fwd` ; plafond 3,6 (250 u/s / 71 = 3,5 : pas de glissement à la vitesse maximale). Recul = lecture inversée ; déplacement latéral = jambes tournées vers la direction de déplacement et buste recontre-tourné.
- Une animation n'écrit rien dans la simulation : elle ne peut pas ralentir un joueur.
- Clips absents de la bibliothèque (rien de fabriqué) : 8 directions = marche avant tournée vers le déplacement, torse contre-tourné ; marche silencieuse = même marche à sa cadence réelle ; rotation sur place = petits pas (cadence d'une marche à 30 u/s dès 60°/s).
- Couche procédurale `character/ik.rs` (IK deux os sur les bras, après les clips) : fusil et sniper épaulés (main droite ramenée vers l'épaule, orientation de l'arme imposée sur l'axe de visée du clip, main gauche sur le garde-main), grenade (armé puis lancer), pose/désamorçage de bombe (accroupi, mains basses devant), changement d'arme (arme baissée puis relevée), réapparition (le corps remonte d'une flaque, échelle de la racine). Inspection d'arme : touche « Inspecter l'arme » (F par défaut), animation 1re personne (`Action::Inspect` du moteur, annulée par tir, rechargement ou changement d'arme) ; le serveur la suit (2,2 s, mêmes annulations) et la diffuse par `eflags::INSPECTING`, les autres joueurs la voient (GLB : arme amenée devant la poitrine et tournée, main libre baissée ; personnage procédural : `Action::Inspect`). Cosmétique, sans effet sur les hitboxes. Bras 1re personne et personnages procéduraux : clips échantillonnés `assets/animations/clips/*.ron` du contenu (atterrissage, impact, mort ; `ClipBank`), sans eux le mouvement reste procédural.
- Capture : `--char …,grenade|bomb,…,w|t|s` (pose de bombe, lancer figé, changement figé). Captures réelles : [`docs/captures/`](captures/README.md).
- Ragdoll de mort (`character/ragdoll.rs`, cosmétique, client seul) : 15 points (bassin, buste, tête, bras, jambes) en Verlet, os rigides, buste indéformable ; amplitudes humaines : genoux pliés vers l'arrière seulement (charnière avec un peu de jeu), hanches (peu d'extension, écart limité) et épaules en cônes, pli maximal des coudes et genoux, pas de membre dans le corps (collisions entre parties), friction articulaire (les membres suivent le corps au lieu de fouetter) ; gravité du jeu, collisions par `trace_box` sur la carte, frottement au sol. Départ = pose et vitesse du joueur à la mort, moitié de la vitesse du joueur, plus l'impulsion du dernier tir reçu (< 0,5 s avant la mort, ou jusqu'à 0,25 s après si le tir arrive en retard) : direction tireur → victime, force 150 + 6 × dégâts (200 à 1000 u/s), pleine sur la partie touchée (tête si headshot), 75 % sur ses voisines, 50 % ailleurs : le corps tombe à l'opposé du tireur même en pleine course. Le corps reste au sol 10 s, même après la réapparition du joueur (cadavre séparé, retiré au changement de carte). Hitboxes et réseau inchangés.
- Orientation : les GLB regardent +Z, le jeu −Z à lacet nul ; `glb_rotation` ajoute π (test `glb_body_faces_the_view_and_the_hitboxes`).
- Arme tenue : maillages solides existants attachés à `hand_r` (`WEAPON_GRIP`, réglé sur captures).
- Capture : `--char x,y,z,yaw,vavant,vdroite,main,equipe[,drapeaux[,arme]]` (main : empty|pistol|rifle|sniper|knife, équipe : red|blue, drapeaux : c accroupi, a en l'air, d mort, f tir, w pose de bombe, t lancer figé, s changement figé, i inspection figée, arme : identifiant de `configs/weapons.toml` pour afficher son modèle GLB, par exemple `rifle` ou `flash`) place des personnages dans `--capture-map`.
- Armes texturées : une arme dont le contenu fournit `assets/weapons/<id>.glb` (identifiant de `configs/weapons.toml`) est dessinée avec ce modèle, en première et en troisième personne (`character/weapon_glb.rs`) ; les autres gardent les modèles intégrés. Le GLB suit les conventions de `weapon_mesh` (unités du jeu, canon vers −z, origine à la prise) ; une grenade, modélisée autour du centre de son corps, est placée sur la prise de la grenade procédurale.
