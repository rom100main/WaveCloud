#!/usr/bin/env python3
"""Prepare and sign the updater bundle produced on this release runner."""

import argparse
import os
from pathlib import Path
import subprocess
import tarfile

from generate_manifest import bundles


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True)
    parser.add_argument("--platform", required=True)
    parser.add_argument("--tag", default=os.environ.get("WAVECLOUD_RELEASE_TAG"))
    args = parser.parse_args()
    if not args.tag:
        parser.error("Provide --tag or set WAVECLOUD_RELEASE_TAG")

    version = args.tag.removeprefix("v")
    name, _ = bundles(version)[args.platform]
    directory = Path("target") / args.target / "release"
    bundle = directory / name

    if args.platform.startswith("macos-"):
        app_bundle = directory / "WaveCloud.app"
        if not app_bundle.is_dir():
            raise FileNotFoundError(app_bundle)
        with tarfile.open(bundle, "w:gz") as archive:
            archive.add(app_bundle, arcname="WaveCloud.app")

    if not bundle.is_file():
        raise FileNotFoundError(bundle)
    subprocess.run(["cargo", "packager", "signer", "sign", str(bundle)], check=True)


if __name__ == "__main__":
    main()
