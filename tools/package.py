#!/usr/bin/env python3
"""Builds the Project S client release archives from the compiled binary.

    python tools/package.py windows-client --content ../Project-s-content [--bin-dir target/release]
    python tools/package.py linux-client   --content ../Project-s-content [--bin-dir target/release]
    python tools/package.py third-party    # writes THIRD_PARTY_LICENSES.md only

Archives go to dist/ with a .sha256 file each. The content (configs/, maps/,
manifests/, assets/, catalog/, licenses/, from Project-s-content at the version of .content-version) sits next
to the executable, where the client looks for it first. The dedicated server is
released by Project-s-server.
"""
import argparse
import hashlib
import json
import shutil
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DIST = ROOT / "dist"
VERSION = (ROOT / "version.txt").read_text(encoding="utf-8").strip()

KINDS = {
    "windows-client": {
        "archive": "Project-S-Windows-x64.zip",
        "dir": "Project-S",
        "bins": ["Project-S.exe"],
        "packages": ["ps-client"],
    },
    "linux-client": {
        "archive": "Project-S-Linux-x64.tar.gz",
        "dir": "Project-S",
        "bins": ["Project-S"],
        "packages": ["ps-client"],
    },
}


def third_party_source(source):
    """Registry or git crates, except Project S's own repositories."""
    return source is not None and "github.com/SforSkill/" not in source


def third_party(packages, out: Path):
    """Lists every crate linked into the given packages (normal dependencies)."""
    meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=ROOT))
    by_id = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    roots = [p["id"] for p in meta["packages"] if p["name"] in packages and p["source"] is None]
    seen, stack = set(), list(roots)
    while stack:
        i = stack.pop()
        if i in seen:
            continue
        seen.add(i)
        for d in nodes[i]["deps"]:
            if any(k["kind"] in (None, "build") for k in d["dep_kinds"]):
                stack.append(d["pkg"])
    rows = sorted((by_id[i]["name"], by_id[i]["version"], by_id[i].get("license") or "voir le dépôt", by_id[i].get("repository") or "") for i in seen if third_party_source(by_id[i]["source"]))
    lines = [
        "# Licences tierces — Project S client " + VERSION,
        "",
        "Généré par `python tools/package.py third-party` depuis `cargo metadata` "
        f"pour : {', '.join(packages)}. {len(rows)} crates.",
        "",
        "Le texte complet de chaque licence est dans le dépôt de la crate (colonne Source)",
        "et dans `~/.cargo/registry/src/*/<crate>-<version>/`. Les licences MIT et Apache-2.0",
        "demandent de conserver la notice de copyright : ce fichier en tient lieu avec ces liens.",
        "",
        "Polices intégrées par egui (`default_fonts`) : Ubuntu-Light (Ubuntu Font Licence 1.0),",
        "Hack (MIT), Noto Emoji (SIL OFL 1.1), emoji-icon-font (SIL OFL 1.1).",
        "Polices de l'interface : Archivo et JetBrains Mono (SIL OFL 1.1, `assets/fonts/OFL-*.txt`).",
        "Textures de surface (couleur et relief) : ambientCG, CC0 1.0 (`assets/textures/SOURCES.md`).",
        "Modèles d'armes : Quaternius, CC0 1.0 (`assets/weapons/SOURCES.md`).",
        "Ciel : Poly Haven, CC0 1.0 (`assets/sky/SOURCES.md`).",
        "Sons enregistrés (armes réelles, pas, explosion) : OpenGameArt, CC0 1.0 (`assets/sounds/SOURCES.md`).",
        "",
        "Aucun asset (modèle, texture, son, carte) ne provient d'un jeu existant : la géométrie des cartes",
        "est générée par `tools/ps-mapgen` (Project-s-content), les sons sont enregistrés (CC0) ou synthétisés au démarrage.",
        "",
        "| Crate | Version | Licence | Source |",
        "|---|---|---|---|",
    ]
    lines += [f"| {n} | {v} | {lic} | {repo} |" for n, v, lic, repo in rows]
    out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return out


def sha256(path: Path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    digest = h.hexdigest()
    Path(str(path) + ".sha256").write_text(f"{digest}  {path.name}\n", encoding="utf-8")
    return digest


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("kind", choices=[*KINDS, "third-party"])
    ap.add_argument("--bin-dir", default="target/release")
    ap.add_argument("--content", default="Project-s-content", help="Project-s-content checkout at the pinned version")
    a = ap.parse_args()
    if a.kind == "third-party":
        print(third_party(["ps-client"], ROOT / "THIRD_PARTY_LICENSES.md"))
        return
    k = KINDS[a.kind]
    bin_dir = (ROOT / a.bin_dir).resolve()
    stage = DIST / "stage" / a.kind / k["dir"]
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    for b in k["bins"]:
        src = bin_dir / b
        if not src.is_file():
            sys.exit(f"binaire manquant : {src} (compiler d'abord en release)")
        shutil.copy2(src, stage / b)
    content = (ROOT / a.content).resolve()
    if not (content / "manifests" / "content.toml").is_file():
        sys.exit(f"contenu introuvable : {content} (cloner Project-s-content à la version de .content-version)")
    shutil.copytree(content / "configs", stage / "configs", ignore=shutil.ignore_patterns("local*"))
    shutil.copytree(content / "maps", stage / "maps")
    shutil.copytree(content / "manifests", stage / "manifests")
    # Client-only content (GLB props/characters, catalogue, asset licences).
    for d in ["assets", "catalog", "licenses"]:
        if (content / d).is_dir():
            shutil.copytree(content / d, stage / d)
    for f in ["README.md", "QUICKSTART.md", "LICENSE"]:
        shutil.copy2(ROOT / f, stage / f)
    third_party(k["packages"], stage / "THIRD_PARTY_LICENSES.md")
    (stage / "VERSION").write_text(VERSION + "\n", encoding="utf-8")
    DIST.mkdir(exist_ok=True)
    out = DIST / k["archive"]
    if out.suffix == ".zip":
        with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
            for p in sorted(stage.rglob("*")):
                z.write(p, p.relative_to(stage.parent))
    else:
        def norm(ti):
            ti.uid = ti.gid = 0
            ti.uname = ti.gname = "root"
            if ti.isfile() and Path(ti.name).name in k["bins"]:
                ti.mode = 0o755
            return ti
        # Same gzip format and level (9) as tarfile's "w:gz"; pigz compresses on
        # every core when it is installed (CI release), tarfile otherwise.
        pigz = shutil.which("pigz")
        if pigz:
            with open(out, "wb") as f:
                p = subprocess.Popen([pigz, "-9", "-c"], stdin=subprocess.PIPE, stdout=f)
                with tarfile.open(fileobj=p.stdin, mode="w|") as t:
                    t.add(stage, arcname=k["dir"], filter=norm)
                p.stdin.close()
                if p.wait() != 0:
                    sys.exit("pigz a échoué")
        else:
            with tarfile.open(out, "w:gz") as t:
                t.add(stage, arcname=k["dir"], filter=norm)
    digest = sha256(out)
    print(f"{out} ({out.stat().st_size / 1e6:.1f} Mo) sha256 {digest}")


if __name__ == "__main__":
    main()
