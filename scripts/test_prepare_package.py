"""Checks the release metadata and binary copied for each packaging target."""

import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("prepare_package", Path(__file__).with_name("prepare-package.py"))
prepare_package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare_package)


class PreparePackageTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.original_root = prepare_package.ROOT
        prepare_package.ROOT = self.root
        self.addCleanup(setattr, prepare_package, "ROOT", self.original_root)
        (self.root / "Cargo.toml").write_text('[package]\nname = "SoundCumulus"\nversion = "1.2.3"\n')
        (self.root / "packager.toml").write_text('''
identifier = "local.soundcumulus.preview"
binaries = [{ path = "soundcumulus", main = true }]
icons = ["icon.png"]
resources = [{ src = "NOTICE", target = "NOTICE" }]
[nsis]
installer-icon = "icon.ico"
[deb]
desktop-template = "app.desktop"
''')

    def test_windows_binary_and_metadata(self):
        directory = self.root / "target" / "x86_64-pc-windows-msvc" / "release"
        directory.mkdir(parents=True)
        (directory / "SoundCumulus.exe").write_bytes(b"executable")
        prepare_package.prepare("x86_64-pc-windows-msvc")
        self.assertEqual((directory / "soundcumulus.exe").read_bytes(), b"executable")
        config = json.loads((directory / "packager.json").read_text())
        self.assertEqual(config["version"], "1.2.3")
        self.assertEqual(config["identifier"], "local.soundcumulus.preview")
        self.assertEqual(config["out-dir"], str(directory))
        self.assertEqual(config["resources"][0]["src"], str(self.root / "NOTICE"))
        self.assertEqual(config["deb"]["desktop-template"], str(self.root / "app.desktop"))

    def test_missing_binary_does_not_create_config(self):
        with self.assertRaises(FileNotFoundError):
            prepare_package.prepare("aarch64-apple-darwin")
        self.assertFalse((self.root / "target" / "aarch64-apple-darwin" / "release" / "packager.json").exists())

    def test_case_insensitive_alias_is_not_copied_onto_itself(self):
        directory = self.root / "target" / "aarch64-apple-darwin" / "release"
        directory.mkdir(parents=True)
        binary = directory / "SoundCumulus"
        binary.write_bytes(b"executable")
        alias = directory / "soundcumulus"
        if not alias.exists():
            alias.hardlink_to(binary)
        prepare_package.prepare("aarch64-apple-darwin")
        self.assertEqual(binary.read_bytes(), b"executable")
        self.assertTrue((directory / "packager.json").exists())


if __name__ == "__main__":
    unittest.main()
