"""Assemble native release artifacts from existing Cargo and Tauri Release builds."""

import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tomllib
from urllib.parse import quote
import zipfile
import argparse


ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {
    "x86_64-pc-windows-msvc": ("windows-x64", {"nsis": ("*.exe", "-setup.exe")}),
    "aarch64-apple-darwin": ("macos-arm64", {"dmg": ("*.dmg", ".dmg")}),
    "x86_64-apple-darwin": ("macos-x64", {"dmg": ("*.dmg", ".dmg")}),
    "x86_64-unknown-linux-gnu": ("linux-x64", {
        "deb": ("*.deb", ".deb"), "appimage": ("*.AppImage", ".AppImage"),
    }),
}
NOTICE_NAME = re.compile(r"^(license|licence|copying|copyright|notice|third.party)", re.I)


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf8")


def sha256(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def rust_inventory(manifest, target):
    data = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1",
        "--manifest-path", str(manifest), "--filter-platform", target,
    ], cwd=ROOT, encoding="utf8"))
    locked = tomllib.loads(manifest.with_name("Cargo.lock").read_text(encoding="utf8"))
    checksums = {(pkg["name"], pkg["version"], pkg.get("source")): pkg.get("checksum")
                 for pkg in locked["package"]}
    references = {p["id"]: f"pkg:cargo/{p['name']}@{p['version']}" for p in data["packages"]}
    packages = {}
    for package in data["packages"]:
        key = package["id"]
        ref = references[key]
        packages[key] = {
            "ref": ref, "name": package["name"], "version": package["version"],
            "license": package["license"], "directory": Path(package["manifest_path"]).parent,
            "license_file": package["license_file"], "external": package["source"] is not None,
            "proc_macro": any("proc-macro" in target["kind"] for target in package["targets"]),
            "repository": package["repository"],
            "checksum": checksums.get((package["name"], package["version"], package["source"])),
        }
    graph = {node["id"]: {dep["pkg"]: dep["dep_kinds"] for dep in node["deps"]}
             for node in data["resolve"]["nodes"]}
    return packages, graph, data["target_directory"]


def components_for(manifest, binaries, target):
    packages, graph, target_dir = rust_inventory(manifest, target)
    roots = [key for key, pkg in packages.items() if not pkg["external"] and pkg["name"] in binaries]
    if len(roots) != len(binaries):
        raise ValueError(f"Missing component roots: {binaries}")
    inventory = {}
    edges = {}
    pending = [(root, "runtime graph") for root in roots]
    while pending:
        key, scope = pending.pop()
        pkg = packages[key]
        ref = pkg["ref"]
        if ref in inventory and (inventory[ref]["scope"] == "runtime graph" or scope == "build"):
            continue
        inventory[ref] = dict(pkg, scope=scope)
        edges[ref] = set()
        for dependent, kinds in graph[key].items():
            if any(kind["kind"] is None for kind in kinds):
                next_scope = "build" if packages[dependent]["proc_macro"] else scope
            elif any(kind["kind"] == "build" for kind in kinds):
                next_scope = "build"
            else:
                continue
            edges[ref].add(packages[dependent]["ref"])
            pending.append((dependent, next_scope))
    return inventory, edges, [packages[key]["ref"] for key in roots], Path(target_dir) / "release"


def npm_inventory():
    lock = json.loads((ROOT / "package-lock.json").read_text(encoding="utf8"))
    inventory, edges = {}, {}
    refs_by_path = {}
    for path, item in lock["packages"].items():
        if not path:
            continue
        name = item.get("name", path.rsplit("node_modules/", 1)[-1])
        if not item.get("version"):
            continue
        purl = f"pkg:npm/{quote(name, safe='/')}@{item['version']}"
        ref = purl + "#" + path
        refs_by_path[path] = ref
        directory = ROOT / path
        manifest = directory / "package.json"
        metadata = json.loads(manifest.read_text(encoding="utf8")) if manifest.exists() else {}
        license_name = item.get("license", metadata.get("license"))
        repository = metadata.get("repository")
        if isinstance(repository, dict):
            repository = repository.get("url")
        inventory[ref] = {
            "ref": ref, "purl": purl, "name": name, "version": item["version"],
            "license": license_name, "directory": directory, "license_file": None,
            "external": True, "checksum": None, "integrity": item.get("integrity"),
            "repository": repository,
            "scope": "build" if item.get("dev") else "frontend runtime graph",
        }
    for path, ref in refs_by_path.items():
        item = lock["packages"][path]
        edges[ref] = set()
        for name in (item.get("dependencies", {}) | item.get("optionalDependencies", {}) |
                     item.get("peerDependencies", {})):
            folder = path
            while True:
                resolved = (folder + "/" if folder else "") + "node_modules/" + name
                if resolved in refs_by_path:
                    edges[ref].add(refs_by_path[resolved])
                    break
                if not folder:
                    break
                folder = folder.rpartition("/node_modules/")[0]
    declared = lock["packages"][""].get("dependencies", {}) | lock["packages"][""].get("devDependencies", {})
    return inventory, edges, [refs_by_path[f"node_modules/{name}"] for name in declared]


def sbom(output, kind, version, target, inventory, edges, roots, files):
    refs = []
    components = []
    for ref, package in sorted(inventory.items()):
        component = {"type": "library", "bom-ref": ref, "name": package["name"],
                     "version": package["version"], "purl": package.get("purl", ref),
                     "properties": [{"name": "ai-cli-notify:dependency-graph", "value": package["scope"]}]}
        if package["license"]:
            license_name = package["license"]
            if not isinstance(license_name, str) or license_name.startswith("SEE LICENSE"):
                component["licenses"] = [{"license": {"name": str(license_name)}}]
            else:
                component["licenses"] = [{"expression": license_name.replace("/", " OR ")}]
            if "MPL-" in str(license_name) or "GPL-" in str(license_name):
                refs.append((package["name"], package["version"], license_name, package["scope"]))
        if package["checksum"]:
            component["hashes"] = [{"alg": "SHA-256", "content": package["checksum"]}]
        if package.get("integrity"):
            component["properties"].append({"name": "ai-cli-notify:npm-integrity", "value": package["integrity"]})
        if isinstance(package.get("repository"), str):
            repository = package["repository"].removeprefix("git+")
            if repository.startswith(("https://", "http://")):
                component["externalReferences"] = [{"type": "vcs", "url": repository}]
        components.append(component)

    ref = f"urn:ai-cli-notify:{kind}:{version}:{target}"
    for path in files:
        components.append({"type": "file", "bom-ref": path.name, "name": path.name,
                           "hashes": [{"alg": "SHA-256", "content": sha256(path)}]})
    write_json(output, {
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {"component": {"type": "application", "bom-ref": ref,
                                   "name": f"AI CLI Notify {kind}", "version": version,
                                   "licenses": [{"expression": "ISC"}]}},
        "components": components,
        "dependencies": [{"ref": ref, "dependsOn": sorted(set(roots) | {p.name for p in files})}]
        + [{"ref": node, "dependsOn": sorted(children)} for node, children in sorted(edges.items())],
    })
    return refs


def notices(path, inventory):
    missing = []
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, strict_timestamps=False) as archive:
        written = set()
        for ref, package in sorted(inventory.items()):
            if not package["external"]:
                continue
            folder = package["directory"]
            texts = set()
            if folder.is_dir():
                texts.update(entry for entry in folder.iterdir()
                             if entry.is_file() and NOTICE_NAME.match(entry.name))
                for subfolder in folder.iterdir():
                    if subfolder.is_dir() and subfolder.name.lower() in {"licenses", "license"}:
                        texts.update(entry for entry in subfolder.rglob("*") if entry.is_file())
            if package["license_file"]:
                license_file = (folder / package["license_file"]).resolve()
                if license_file.is_relative_to(folder.resolve()) and license_file.is_file():
                    texts.add(folder / license_file.relative_to(folder.resolve()))
            if not texts:
                missing.append({"component": ref, "license": package["license"],
                                "scope": package["scope"], "source_on_host": folder.is_dir()})
            library = f"{package['name'].replace('/', '_')}-{package['version']}"
            if package["checksum"] and "MPL-" in str(package["license"]):
                source = folder.parents[2] / "cache" / folder.parent.name / f"{library}.crate"
                if not source.is_file() or sha256(source) != package["checksum"]:
                    raise ValueError(f"Missing or altered source archive for {ref}")
                archive.write(source, f"source/{library}.crate")
            for entry in sorted(texts):
                target = f"dependencies/{library}/{entry.relative_to(folder).as_posix()}"
                if target not in written:
                    archive.write(entry, target)
                    written.add(target)
        for name in ["LICENSE", "deepseek-LICENSE", "README.md"]:
            archive.write(ROOT / "src-ui/assets/sources" / name, f"assets/sources/{name}")
        archive.writestr("missing-license-texts.json", json.dumps(missing, indent=2))
    return missing


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--target", choices=PLATFORMS, help="Expected native Rust target")
    args = parser.parse_args()
    compiler = subprocess.check_output(["rustc", "-vV"], cwd=ROOT, encoding="utf8")
    target = next(line.split()[1] for line in compiler.splitlines() if line.startswith("host: "))
    if target not in PLATFORMS or args.target and args.target != target:
        parser.error(f"Unexpected Rust host {target} (expected {args.target or 'a supported target'})")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    version = json.loads((ROOT / "package.json").read_text(encoding="utf8"))["version"]
    desktop_version = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf8"))["version"]
    desktop_manifest = ROOT / "src-tauri/Cargo.toml"
    desktop_package = tomllib.loads(desktop_manifest.read_text(encoding="utf8"))["package"]
    desktop_name = desktop_package["name"]
    if version != desktop_version or version != desktop_package["version"]:
        raise ValueError("Package, Tauri, and desktop Cargo versions must match")
    cli, cli_edges, cli_roots, cli_path = components_for(
        ROOT / "Cargo.toml", {"notify-cli", "notify-sources"}, target)
    gui, gui_edges, gui_roots, gui_path = components_for(
        desktop_manifest, {desktop_name}, target)
    npm, npm_edges, npm_roots = npm_inventory()
    platform, bundle_formats = PLATFORMS[target]
    windows = "-windows-" in target
    extension = ".exe" if windows else ""
    start = f"{desktop_name}-{version}-{platform}"
    cli_files = [cli_path / f"{name}{extension}" for name in ("ai-reminder", "notify-hook")]
    desktop_binary = gui_path / f"{desktop_name}{extension}"
    gui_sidecar = ROOT / "src-tauri/binaries" / f"ai-reminder-{target}{extension}"
    desktop_files = [desktop_binary, gui_sidecar]
    installers = []
    for kind, (pattern, suffix) in bundle_formats.items():
        bundle_pattern = f"{desktop_name}_{version}_{pattern}"
        candidates = sorted((gui_path / "bundle" / kind).glob(bundle_pattern))
        if len(candidates) != 1:
            raise ValueError(f"Expected one {kind} bundle, found: {candidates}")
        installer = output / f"{start}{suffix}"
        shutil.copy2(candidates[0], installer)
        installers.append(installer)
    notice_path = output / "third-party-notices.zip"
    all_packages = cli | gui | npm
    missing = notices(notice_path, all_packages)
    documents = [ROOT / "LICENSE", ROOT / "README.md", ROOT / "README_zh.md", notice_path]
    archive_paths = []
    if windows:
        for label, binaries in [("cli-daemon", cli_files), ("portable", desktop_files)]:
            archive_path = output / f"{start}-{label}.zip"
            with zipfile.ZipFile(archive_path, "w", zipfile.ZIP_DEFLATED,
                                 strict_timestamps=False) as archive:
                for path in [*binaries, *documents]:
                    archive.write(path, "ai-reminder.exe" if path == gui_sidecar else path.name)
            archive_paths.append(archive_path)
    else:
        archive_path = output / f"{start}-cli-daemon.tar.gz"
        with tarfile.open(archive_path, "w:gz") as archive:
            for path in [*cli_files, *documents]:
                archive.add(path, arcname=path.name)
        archive_paths.append(archive_path)
    restricted = sbom(output / "cli.cdx.json", "cli-daemon", version, target, cli, cli_edges,
                      cli_roots, cli_files)
    restricted.extend(sbom(output / "desktop.cdx.json", "desktop", version, target, all_packages,
                           cli_edges | gui_edges | npm_edges, cli_roots + gui_roots + npm_roots,
                           [*desktop_files, *installers]))
    write_json(output / "license-inventory.json", {
        "conditional_license_components": sorted({tuple(item) for item in restricted}),
        "missing_notice_texts": missing,
        "scope": f"{target} Cargo build and runtime graph plus npm lock build/frontend graph",
    })
    names = [p.name for p in [*archive_paths, *installers, notice_path]]
    names.extend(["cli.cdx.json", "desktop.cdx.json", "license-inventory.json"])
    names.sort()
    sums = "".join(f"{sha256(output / name)}  {name}\n" for name in names)
    (output / "SHA256SUMS").write_text(sums, encoding="ascii", newline="\n")
    print(output)


if __name__ == "__main__":
    main()
