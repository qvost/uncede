#!/usr/bin/env python3
"""Build exitcheck from fresh copies of only artifact and check, with locked crates.

This establishes source/workspace separation and a recorded build. It does not
establish a hermetic toolchain, native product behavior, or bit reproducibility.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time
import tomllib


ROOT = Path(__file__).resolve().parents[1]
CRATES = ("artifact", "check")
LOCAL_PACKAGES = {"uncede-artifact", "uncede-check"}
MAX_FILES = 200
MAX_SOURCE_BYTES = 16 * 1024 * 1024


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def msrv_verified(rustc_output, declared):
    match = re.match(r"^rustc (\d+)\.(\d+)\.(\d+)(?:\s|$)", rustc_output)
    declared_match = re.fullmatch(r"(\d+)\.(\d+)", declared)
    if not match or not declared_match:
        return False
    return tuple(map(int, match.groups()[:2])) == tuple(map(int, declared_match.groups()))


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def toml_value(value):
    if isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return str(value)
    if isinstance(value, list):
        return "[" + ", ".join(map(toml_value, value)) + "]"
    if isinstance(value, dict):
        return "{ " + ", ".join(f"{json.dumps(key)} = {toml_value(item)}" for key, item in value.items()) + " }"
    raise TypeError("unsupported Cargo metadata value")


def inherited_dependencies(manifest):
    dependencies = set()
    for section in ("dependencies", "build-dependencies", "dev-dependencies"):
        for name, value in manifest.get(section, {}).items():
            if isinstance(value, dict) and value.get("workspace"):
                dependencies.add(name)
            elif isinstance(value, dict):
                require(not value.get("git") and not value.get("path"), "unadmitted direct source dependency")
    for target in manifest.get("target", {}).values():
        dependencies.update(inherited_dependencies(target))
    return dependencies


def minimal_workspace(root, manifests):
    source = root["workspace"]
    needed = set().union(*(inherited_dependencies(manifest) for manifest in manifests))
    lines = ['[workspace]', 'resolver = "2"', 'members = ["crates/artifact", "crates/check"]', '', '[workspace.package]']
    require(source["package"]["rust-version"] == "1.89", "review the standalone build when the declared MSRV changes")
    for key, value in source["package"].items():
        lines.append(f"{key} = {toml_value(value)}")
    lines += ['', '[workspace.dependencies]']
    for name in sorted(needed):
        value = source["dependencies"][name]
        if isinstance(value, dict):
            require(not value.get("git") and not value.get("registry"), "only normal Cargo registry dependencies are admitted")
            if "path" in value:
                require(name == "uncede-artifact" and value["path"] == "crates/artifact", "dependency escaped the two copied crates")
        lines.append(f"{json.dumps(name)} = {toml_value(value)}")
    for profile in ("release", "dev"):
        if profile in root.get("profile", {}):
            lines += ['', f'[profile.{profile}]']
            lines.extend(f'{key} = {toml_value(value)}' for key, value in root["profile"][profile].items())
    return "\n".join(lines) + "\n"


def locked_subset(raw):
    parts = raw.split("[[package]]")
    packages = []
    for block in parts[1:]:
        parsed = tomllib.loads("[[package]]" + block)["package"][0]
        require("source" not in parsed or parsed["source"] == "registry+https://github.com/rust-lang/crates.io-index",
                "nonstandard source found in the root dependency lock")
        packages.append((parsed, block))
    by_name = {}
    for package, _ in packages:
        by_name.setdefault(package["name"], []).append(package)
    pending = [(name, None) for name in sorted(LOCAL_PACKAGES)]
    selected = set()
    while pending:
        name, version = pending.pop()
        matches = [item for item in by_name.get(name, []) if version is None or item["version"] == version]
        require(len(matches) == 1, f"ambiguous or missing locked dependency {name}")
        package = matches[0]
        key = (name, package["version"])
        if key in selected:
            continue
        require(package.get("source") is not None or name in LOCAL_PACKAGES,
                "another local product package entered the standalone dependency graph")
        selected.add(key)
        for dependency in package.get("dependencies", []):
            terms = dependency.split()
            require(len(terms) <= 2, "review a newly qualified Cargo dependency identity")
            pending.append((terms[0], terms[1] if len(terms) == 2 else None))
    result = parts[0] + "".join("[[package]]" + block for package, block in packages
                                if (package["name"], package["version"]) in selected)
    return result


def source_files(source):
    files = []
    size = 0
    for crate in CRATES:
        directory = source / "crates" / crate
        require(directory.is_dir() and not directory.is_symlink(), "source crate missing or symlinked")
        for path in sorted(directory.rglob("*")):
            require(not path.is_symlink(), "source symlinks are not admitted")
            require(not any(part in ("target", ".git", ".cargo") for part in path.relative_to(directory).parts),
                    "build output or local Cargo configuration was found inside a source crate")
            if path.is_file():
                size += path.stat().st_size
                files.append(path)
    require(len(files) <= MAX_FILES and size <= MAX_SOURCE_BYTES, "source snapshot exceeds the reviewed copy bounds")
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--source", type=Path, default=ROOT, help="Uncede source root, defaults to this checkout")
    parser.add_argument("--out", type=Path, required=True, help="fresh private build/evidence directory; never overwritten")
    args = parser.parse_args()
    source, output = args.source.resolve(), args.out.resolve()
    require(not output.exists(), "--out already exists; use a fresh directory")
    require(not source.is_relative_to(output), "output cannot contain the source checkout")
    require(not any((Path("/.cargo") / name).exists() for name in ("config", "config.toml")),
            "root-level Cargo configuration would affect this recorded build")
    cargo, rustc = shutil.which("cargo"), shutil.which("rustc")
    require(cargo and rustc, "Cargo and rustc must already be installed")
    os.umask(0o077)
    output.mkdir(parents=True, mode=0o700)
    workspace = output / "workspace"
    workspace.mkdir(mode=0o700)
    commands = []
    result = {"status": "failed", "evidence": str(output)}
    try:
        inventory = {}
        paths = [source / "Cargo.toml", source / "Cargo.lock", *source_files(source)]
        for path in paths:
            inventory[str(path.relative_to(source))] = sha(path.read_bytes())
        for path in paths[2:]:
            target = workspace / path.relative_to(source)
            target.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
            shutil.copyfile(path, target)
            require(sha(target.read_bytes()) == inventory[str(path.relative_to(source))], "source changed during copying")
        root = tomllib.loads((source / "Cargo.toml").read_text())
        manifests = [tomllib.loads((workspace / "crates" / crate / "Cargo.toml").read_text()) for crate in CRATES]
        (workspace / "Cargo.toml").write_text(minimal_workspace(root, manifests))
        (workspace / "Cargo.lock").write_text(locked_subset((source / "Cargo.lock").read_text()))
        lock_hash = sha((workspace / "Cargo.lock").read_bytes())
        write_json(output / "input-files.json", {"source": str(source), "sha256": inventory,
            "copied_crates": list(CRATES), "root_manifest": "derived minimal workspace, recorded separately",
            "lock_policy": "exact transitive package entries selected from the current root lock; no version resolution",
            "standalone_lock_sha256": lock_hash, "harness_sha256": sha(Path(__file__).read_bytes())})
        cargo_home = output / "cargo-home"
        cargo_home.mkdir(mode=0o700)
        original_cargo_home = Path(os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")))
        registry = original_cargo_home / "registry"
        if registry.is_dir():
            (cargo_home / "registry").symlink_to(registry.resolve(), target_is_directory=True)
        environment = {"PATH": os.environ.get("PATH", os.defpath), "LANG": "C.UTF-8", "HOME": str(Path.home()),
            "CARGO_HOME": str(cargo_home), "CARGO_TARGET_DIR": str(workspace / "target"),
            "CARGO_BUILD_JOBS": "4", "CARGO_INCREMENTAL": "0"}
        manifest_path = str(workspace / "Cargo.toml")

        def command(name, argv, timeout=900, separate_stderr=False):
            log = output / f"{name}.log"
            started = time.monotonic()
            stderr_log = output / f"{name}.stderr.log"
            with log.open("wb") as stream, stderr_log.open("wb") as errors:
                completed = subprocess.run(argv, cwd="/", env=environment, stdout=stream,
                                           stderr=errors if separate_stderr else subprocess.STDOUT,
                                           timeout=timeout, check=False)
            commands.append({"name": name, "argv": argv, "cwd": "/", "exit_code": completed.returncode,
                             "duration_ms": round((time.monotonic()-started)*1000, 3), "log": log.name,
                             "stderr_log": stderr_log.name if separate_stderr else None})
            write_json(output / "commands.json", commands)
            require(completed.returncode == 0, f"{name} failed; see {log}")
            return log

        command("cargo-version", [cargo, "--version", "--verbose"])
        rustc_log = command("rustc-version", [rustc, "--version", "--verbose"])
        rustc_output = rustc_log.read_text().splitlines()[0]
        command("build", [cargo, "build", "--manifest-path", manifest_path, "--locked", "--release",
                          "--package", "uncede-check", "--bin", "exitcheck"])
        command("cargo-tree", [cargo, "tree", "--manifest-path", manifest_path, "--locked",
                               "--package", "uncede-check", "--edges", "normal,build,dev"])
        metadata_log = command("cargo-metadata", [cargo, "metadata", "--manifest-path", manifest_path,
                                                   "--locked", "--format-version", "1"], separate_stderr=True)
        metadata = json.loads(metadata_log.read_bytes())
        local = {package["name"] for package in metadata["packages"] if package["source"] is None}
        require(local == LOCAL_PACKAGES, "metadata includes an unexpected local package")
        names = {package["name"] for package in metadata["packages"]}
        require(not names.intersection({"uncede-capture", "uncede-migrate", "uncede-cli"}), "product compiler modules entered the dependency graph")
        require(all(Path(package["manifest_path"]).is_relative_to(workspace) for package in metadata["packages"]
                    if package["source"] is None), "a local package resolves outside the copied workspace")
        require(sha((workspace / "Cargo.lock").read_bytes()) == lock_hash, "the locked build modified its dependency lock")
        require(all(sha((source / name).read_bytes()) == digest for name, digest in inventory.items()),
                "production source changed during the recorded build; run again against a stable snapshot")
        require(all(sha((workspace / name).read_bytes()) == digest for name, digest in inventory.items() if name.startswith("crates/")),
                "a copied source file changed during the recorded build")
        executable = workspace / "target/release/exitcheck"
        require(executable.is_file(), "release exitcheck was not produced")
        command("exitcheck-help", [str(executable), "--help"], timeout=30)
        declared_msrv = root["workspace"]["package"]["rust-version"]
        result = {"status": "passed", "evidence": str(output), "executable": str(executable),
            "executable_sha256": sha(executable.read_bytes()), "executable_bytes": executable.stat().st_size,
            "standalone_lock_sha256": lock_hash, "local_packages": sorted(local), "dependency_packages": len(names),
            "source_files": len(inventory)-2, "cargo_build_jobs": 4,
            "declared_msrv": declared_msrv, "rustc": rustc_output,
            "msrv_verified": msrv_verified(rustc_output, declared_msrv),
            "boundary": "Fresh copies of exact artifact/check sources; minimal workspace; root-locked registry versions; separate compiled target; normal host Cargo/rustc and registry cache.",
            "limitations": (["The build did not use a compiler from the declared MSRV series."]
                            if not msrv_verified(rustc_output, declared_msrv) else [])
                           + ["Physical source and dependency-graph independence is established; hostile filesystem/toolchain isolation is not.",
                            "Normal Cargo registry downloads may occur. No application service or native product API is contacted by this harness.",
                            "This build does not establish native source/destination behavior or byte-for-byte reproducibility across machines."]}
        write_json(output / "result.json", result)
        print(json.dumps(result))
        return 0
    except Exception as error:
        result.update({"type": type(error).__name__, "message": str(error)})
        write_json(output / "result.json", result)
        print(json.dumps(result), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
