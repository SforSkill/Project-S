# Changelog

Tenu par release-please à partir des titres de PR (Conventional Commits) : ne pas éditer à la main.

## Non publié

Séparation en dépôts : ce dépôt ne garde que le client. Comportement de jeu, format réseau et réglages du joueur inchangés.

### Modifié
- `game-client` → `ps-client` (binaire `Project-S` inchangé), `game-netclient` → `ps-netclient`.
- Les crates partagées viennent des dépôts publiés, épinglés par tag : Project-s-protocol, Project-s-netcode, Project-s-simulation (`ps-sim`, `ps-sim-net`…), Project-s-server (`ps-server` sans la feature `admin`, serveur local embarqué) et Project-s-engine (`ps-engine-character` remplace le module `character/` du client, qui garde l'intégration au jeu et le test `hitbox_fit`).
- Le contenu vient de Project-s-content (`.content-version`) : `--data`, `PS_CONTENT_DIR`, dossier de l'exécutable ou dépôt voisin ; les archives du client l'embarquent.
- Les archives du client ne contiennent plus le serveur dédié, publié par Project-s-server.

### Retiré
- `engine-*`, `game-rules`, `game-sim`, `game-server`, `configs/`, `maps/`, `tools/mapgen`, `deploy/` (dans leurs dépôts respectifs) ; `tools/netlab` et ses résultats (Project-s-lab) ; documentation transversale (Project-s-docs).

## [0.1.0-alpha.11](https://github.com/SforSkill/Project-S/compare/v0.1.0-alpha.10...v0.1.0-alpha.11) (2026-12-09)


### Features

* **lineups:** console lineup commands, projet-s:// links and lineup videos ([#43](https://github.com/SforSkill/Project-S/issues/43)) ([8ad1268](https://github.com/SforSkill/Project-S/commit/8ad12682329bcf513c389fe0e6d2f8f99836dbf0))
* **net:** transmettre le ticket de connexion signé par le Core ([#40](https://github.com/SforSkill/Project-S/issues/40)) ([ddfadd2](https://github.com/SforSkill/Project-S/commit/ddfadd2ca5c417ea10d17fbc5204169ed9ce252f))
* **practice:** replay, Replay & Retry et scénarios depuis le jeu ([#41](https://github.com/SforSkill/Project-S/issues/41)) ([2037fc3](https://github.com/SforSkill/Project-S/commit/2037fc3f158fbfacf4fdd94a8c65a02fadaa2f74))


### Bug Fixes

* **autotest:** time screenshots from entering the game (X-P0-02) ([#44](https://github.com/SforSkill/Project-S/issues/44)) ([7a33882](https://github.com/SforSkill/Project-S/commit/7a338827f030eae9d4a68b9b2a244c8a5407c002))

## [0.1.0-alpha.10](https://github.com/SforSkill/Project-S/compare/v0.1.0-alpha.9...v0.1.0-alpha.10) (2026-12-05)


### Features

* **console:** commandes d'entraînement setpos, setang, setstance, getpos ([#38](https://github.com/SforSkill/Project-S/issues/38)) ([1c79473](https://github.com/SforSkill/Project-S/commit/1c79473622fbafe6a7e45a949b5fdbafd2560bb2))

## [0.1.0-alpha.9](https://github.com/SforSkill/Project-S/compare/v0.1.0-alpha.8...v0.1.0-alpha.9) (2026-12-04)


### Bug Fixes

* **content:** contenu v0.6.1, modèles d'armes et personnage liquide ([#37](https://github.com/SforSkill/Project-S/issues/37)) ([0452353](https://github.com/SforSkill/Project-S/commit/045235355f79157580a1dc426a4e2a3c7265788f))
* **deps:** simulation v0.3.1 et serveur v0.2.0 ([#35](https://github.com/SforSkill/Project-S/issues/35)) ([827cda5](https://github.com/SforSkill/Project-S/commit/827cda510c6303af15b6c7698e5c42c9bcca4f80))

## [0.1.0-alpha.8](https://github.com/SforSkill/Project-S/compare/v0.1.0-alpha.7...v0.1.0-alpha.8) (2026-12-03)


### Features

* armes texturées, sons enregistrés, ragdoll et personnage liquide ([#33](https://github.com/SforSkill/Project-S/issues/33)) ([65755fc](https://github.com/SforSkill/Project-S/commit/65755fcf6f99368394e1c29cdcdc7f0bee531c76))
* **autotest:** option --turn pour la rotation de la vue ([#30](https://github.com/SforSkill/Project-S/issues/30)) ([a1b1622](https://github.com/SforSkill/Project-S/commit/a1b1622fc7704ee8ad020e5f99befbafeb472802))

## [0.1.0-alpha.7](https://github.com/SforSkill/Project-s/compare/v0.1.0-alpha.6...v0.1.0-alpha.7) (2026-12-01)


### Features

* **character:** fusil épaulé et inspection d'arme visible des autres joueurs ([#25](https://github.com/SforSkill/Project-s/issues/25)) ([175699a](https://github.com/SforSkill/Project-s/commit/175699a6eeb886ed2a8a051c1c8523b7bfa6ccfb))

## [0.1.0-alpha.6](https://github.com/SforSkill/Project-s/compare/v0.1.0-alpha.5...v0.1.0-alpha.6) (2026-12-01)


### Features

* **character:** poses procédurales GLB, inspection, clips échantillonnés et captures ([#22](https://github.com/SforSkill/Project-s/issues/22)) ([c971523](https://github.com/SforSkill/Project-s/commit/c9715236bfffff27809206819ac7c4a96cba59be))

## [0.1.0-alpha.5](https://github.com/SforSkill/Project-s/compare/v0.1.0-alpha.4...v0.1.0-alpha.5) (2026-11-30)


### Bug Fixes

* **release:** embarquer les assets du contenu dans les archives client ([#20](https://github.com/SforSkill/Project-s/issues/20)) ([4d18296](https://github.com/SforSkill/Project-s/commit/4d18296bc5f541a14bc57b93f1f50a71b7e4899d))

## [0.1.0-alpha.4](https://github.com/SforSkill/Project-s/compare/v0.1.0-alpha.3...v0.1.0-alpha.4) (2026-11-30)


### Features

* **client:** habillage GLB des cartes, personnages animés, sélection des cartes ([#18](https://github.com/SforSkill/Project-s/issues/18)) ([879d85e](https://github.com/SforSkill/Project-s/commit/879d85effa565ff03186467bff8b66f28f9ab8e3))

## [0.1.0-alpha.3](https://github.com/SforSkill/Project-s/compare/v0.1.0-alpha.2...v0.1.0-alpha.3) (2026-11-29)


### Features

* **client:** console développeur, réglages audio et copier-coller de l'adresse ([#15](https://github.com/SforSkill/Project-s/issues/15)) ([80c2a70](https://github.com/SforSkill/Project-s/commit/80c2a705734f9403483efa396fc56fd631e7d3c1))


### Bug Fixes

* **deps:** simulation v0.2.0, serveur v0.2.0-alpha.2 et contenu v0.3.0 ([#17](https://github.com/SforSkill/Project-s/issues/17)) ([cf9f2f6](https://github.com/SforSkill/Project-s/commit/cf9f2f6e314bfa3dfb1b00a76b097b692f44c68f))

## [0.1.0-alpha.2](https://github.com/SforSkill/Project-s/compare/v0.1.0-alpha.1...v0.1.0-alpha.2) (2026-11-28)


### Features

* **client:** textures, ciel, modèles d'armes, sons et charte UI ([#10](https://github.com/SforSkill/Project-s/issues/10)) ([76d58fc](https://github.com/SforSkill/Project-s/commit/76d58fc89920197a8933ff8ab7da147c85d19ad5))
* **content:** embarque le contenu v0.2.0 ([#14](https://github.com/SforSkill/Project-s/issues/14)) ([35d2bcb](https://github.com/SforSkill/Project-s/commit/35d2bcb7a91d46967dc4f1f53d48f58672903598))

## [0.1.0-alpha.1](https://github.com/SforSkill/Project-s/compare/v0.1.0-alpha...v0.1.0-alpha.1) (2026-11-27)


### Features

* **client:** personnages « peinture liquide » à la place des cubes ([48f7ee3](https://github.com/SforSkill/Project-s/commit/48f7ee3c2732421018f768f5b04aee71b0b558e4))
* Projet S v0.1.0-alpha ([bc97fe0](https://github.com/SforSkill/Project-s/commit/bc97fe027085047dee12aa68f284bb53d87f02cd))


### Bug Fixes

* **client:** plein écran F11/Alt+Entrée et capture du curseur fiable ([25aa37c](https://github.com/SforSkill/Project-s/commit/25aa37c71a0f189185ad0f364771f3e9d28b53e0))

## 0.1.0-alpha (2026-11-26)

Première alpha jouable : déplacement de type Source, tir déterministe, serveur autoritaire 128 Hz, fumigènes hybrides, compétitif 5v5 avec bombe et économie, bots, replays, serveur dédié Linux. Détail : [`docs/release-notes.md`](docs/release-notes.md) et [`docs/status.md`](docs/status.md).
