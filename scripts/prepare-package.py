#!/usr/bin/env python3
"""Prepare a cargo-packager configuration for an already-built release binary."""

import argparse
import json
import os
from pathlib import Path
import shutil
import tomllib

ROOT = Path(__file__).resolve().parent.parent


def prepare(target):
    package = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]
    config = tomllib.loads((ROOT / "packager.toml").read_text())
    directory = ROOT / "target" / target / "release"
    suffix = ".exe" if "windows" in target else ""
    built = directory / (package["name"] + suffix)
    if not built.is_file():
        raise FileNotFoundError(f"Build the release binary first: {built}")
    packaged = directory / (config["binaries"][0]["path"] + suffix)
    # macOS and Windows filesystems commonly treat these names as identical.
    if built != packaged and not (packaged.exists() and built.samefile(packaged)):
        shutil.copy2(built, packaged)
    config["version"] = package["version"]
    config["out-dir"] = str(directory)
    config["icons"] = [str(ROOT / icon) for icon in config["icons"]]
    config["nsis"]["installer-icon"] = str(ROOT / config["nsis"]["installer-icon"])
    config["deb"]["desktop-template"] = str(ROOT / config["deb"]["desktop-template"])
    if target.endswith("-apple-darwin") and os.environ.get("APPLE_SIGNING_IDENTITY"):
        config.setdefault("macos", {})["signing-identity"] = os.environ["APPLE_SIGNING_IDENTITY"]
    for resource in config["resources"]:
        resource["src"] = str(ROOT / resource["src"])
    output = directory / "packager.json"
    output.write_text(json.dumps(config, indent=2) + "\n")
    print(f"Prepared {package['name']} {package['version']} for {target}: {output}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, help="Rust target triple used for the release build")
    prepare(parser.parse_args().target)
