# Sons enregistrés

Extraits générés par `python tools/sounds.py` (un tir par fichier, mono 16 bits 44,1 kHz,
normalisés et adoucis par un limiteur) à partir de packs d'[OpenGameArt](https://opengameart.org)
sous licence **CC0 1.0** (domaine public : ni attribution ni restriction ; liste tenue pour la
traçabilité). Ce sont des enregistrements d'armes et de bruits réels ; rien ne vient d'un autre jeu.
Le client les embarque dans le binaire (`RECORDED` dans `crates/ps-client/src/audio.rs`) ;
les autres sons (retours de touche, bombe, flash, fumigène, interface) restent synthétisés.

| Fichiers | Son du jeu | Source (CC0) |
|---|---|---|
| `shot_pistol_*.wav` | tir de pistolet | [The Free Firearm Sound Library](https://opengameart.org/content/the-free-firearm-sound-library) (Ben Jaszczak et al.), Walther PPQ 9 mm, `X_39P.wav` |
| `shot_rifle_*.wav` | tir de fusil | même bibliothèque, AK-47 7.62x39, `C_28P.wav` |
| `shot_sniper_*.wav` | tir de fusil de précision | même bibliothèque, Tikka T3 .30-06, `W_29P.wav` |
| `footstep_*.wav`, `land_*.wav` | pas, réception de saut | [Fantozzi's Footsteps (Grass/Sand & Stone)](https://opengameart.org/content/fantozzis-footsteps-grasssand-stone) |
| `explosion_0.wav` | grenade explosive | [Muffled Distant Explosion](https://opengameart.org/content/muffled-distant-explosion) (Nenad Simic) |
| `reload_0.wav` | rechargement | [Gun reload sounds](https://opengameart.org/content/gun-reload-sounds), `assaultriflereload1.wav` |
| `knife_0.wav` | couteau | [3 melee sounds](https://opengameart.org/content/3-melee-sounds) (qubodup), `melee sound.wav` |

Changer une source : modifier `main()` dans `tools/sounds.py`, relancer le script ; un nouveau
son s'ajoute aussi à `RECORDED` dans `audio.rs`.
