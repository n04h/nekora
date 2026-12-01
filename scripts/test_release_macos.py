"""Release guards and failure handling; no Apple credentials/network are used."""
import base64
from contextlib import contextmanager
import io
import json
from pathlib import Path
import plistlib
import subprocess
import shutil
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import release_macos as release


class ReleaseTests(unittest.TestCase):
    def test_versions_match_source_and_prerelease_has_numeric_bundle_version(self):
        self.assertEqual(release.release_version("v0.1.0", "0.1.0"), "0.1.0")
        self.assertEqual(release.release_version("v1.2.3-beta.2", "1.2.3-beta.2"), "1.2.3")
        for tag, version in [("v01.2.3", "01.2.3"), ("v1.2.3-01", "1.2.3-01"), ("v1.2.3/path", "1.2.3/path"), ("v1.2.3\n", "1.2.3\n"), ("v1.2.3", "1.2.4")]:
            with self.subTest(tag=tag), self.assertRaises(release.ReleaseError):
                release.release_version(tag, version)

    def test_metadata_keeps_bundle_identity_icon_and_os_requirement(self):
        with tempfile.TemporaryDirectory() as temporary:
            app = Path(temporary) / "Nekora.app"
            info = app / "Contents/Info.plist"
            info.parent.mkdir(parents=True)
            original = {"CFBundleIdentifier": "jp.n04h.nekora", "CFBundleIconFile": "Nekora.icns", "LSMinimumSystemVersion": "13.0", "CFBundleVersion": "1"}
            info.write_bytes(plistlib.dumps(original))
            release.write_metadata(app, "0.2.0-beta.1", "12.2")
            updated = plistlib.loads(info.read_bytes())
            self.assertEqual(updated, {**original, "CFBundleShortVersionString": "0.2.0", "CFBundleVersion": "12.2"})
            for number in ["", "0", "1.2.3.4", "1\n", "../2"]:
                with self.subTest(number=number), self.assertRaises(release.ReleaseError):
                    release.write_metadata(app, "0.2.0", number)
            self.assertEqual(plistlib.loads(info.read_bytes()), updated)

    def git_fixture(self, root):
        def git(*args):
            return subprocess.run(["git", "-C", str(root), *args], check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True).stdout.strip()
        git("init", "-b", "main")
        for key, value in [("user.name", "Release Test"), ("user.email", "test@example.invalid"), ("commit.gpgsign", "false"), ("tag.gpgsign", "false"), ("core.hooksPath", "/dev/null")]:
            git("config", key, value)
        (root / "Cargo.toml").write_text('[package]\nname = "nekora"\nversion = "0.1.0"\n')
        git("add", "Cargo.toml")
        git("commit", "-m", "release source")
        git("tag", "v0.1.0")
        git("update-ref", "refs/remotes/origin/main", "HEAD")
        return git

    def test_tag_must_be_checked_out_clean_and_on_main(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            git = self.git_fixture(root)
            self.assertEqual(release.validate_source(root, "v0.1.0"), git("rev-parse", "HEAD"))
            (root / "untracked").write_text("unreviewed")
            with self.assertRaises(release.ReleaseError):
                release.validate_source(root, "v0.1.0")
            (root / "untracked").unlink()
            git("switch", "-c", "side")
            git("commit", "--allow-empty", "-m", "outside main")
            with self.assertRaises(release.ReleaseError):
                release.validate_source(root, "v0.1.0")
            git("tag", "-f", "v0.1.0")
            with self.assertRaises(subprocess.CalledProcessError):
                release.validate_source(root, "v0.1.0")

    def test_resolve_reads_the_tag_manifest_without_checking_out_or_running_tag_code(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            git = self.git_fixture(root)
            tag_commit = git("rev-parse", "HEAD")
            git("tag", "-f", "-a", "v0.1.0", "-m", "annotated release")
            (root / "Cargo.toml").write_text('[package]\nversion = "0.2.0"\n')
            git("commit", "-am", "next version")
            workflow_commit = git("rev-parse", "HEAD")
            self.assertEqual(release.resolve_release_commit(root, "v0.1.0", workflow_commit), tag_commit)
            self.assertEqual(git("rev-parse", "HEAD"), workflow_commit)
            git("tag", "v0.3.0")
            with self.assertRaises(release.ReleaseError):
                release.resolve_release_commit(root, "v0.3.0", workflow_commit)
            git("switch", "-c", "next")
            git("commit", "--allow-empty", "-m", "after workflow dispatch")
            git("tag", "-f", "v0.2.0")
            with self.assertRaises(subprocess.CalledProcessError):
                release.resolve_release_commit(root, "v0.2.0", workflow_commit)

    def test_assemble_copies_the_binary_and_tagged_resources(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            binary = directory / "Nekora"
            binary.write_bytes(b"test executable bytes")
            app = directory / "Nekora.app"
            link = directory / "link"
            link.symlink_to(binary)
            with self.assertRaises(release.ReleaseError):
                release.assemble_bundle(release.ROOT, app, link, None, "4.2", None)
            self.assertFalse(app.exists())
            release.assemble_bundle(release.ROOT, app, binary, None, "4.2", None)
            contents = app / "Contents"
            self.assertEqual((contents / "MacOS/Nekora").read_bytes(), binary.read_bytes())
            self.assertEqual((contents / "MacOS/Nekora").stat().st_mode & 0o777, 0o755)
            self.assertEqual(plistlib.loads((contents / "Info.plist").read_bytes())["CFBundleVersion"], "4.2")
            for resource in ["Nekora.icns", "LICENSE", "THIRD_PARTY_NOTICES.md", "licenses/Rust-dependencies.html"]:
                self.assertTrue((contents / "Resources" / resource).is_file())

    def test_assemble_rejects_links_at_every_tagged_source_boundary(self):
        for relative in [".", "Cargo.toml", "packaging", "packaging/Info.plist", "packaging/Nekora.icns",
                         "LICENSE", "THIRD_PARTY_NOTICES.md", "licenses", "licenses/nested", "licenses/nested/notice"]:
            with self.subTest(relative=relative), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                root = directory / "source"
                (root / "packaging").mkdir(parents=True)
                (root / "licenses/nested").mkdir(parents=True)
                (root / "Cargo.toml").write_text('[package]\nversion = "0.1.0"\n')
                (root / "packaging/Info.plist").write_bytes(plistlib.dumps({}))
                for name in ("packaging/Nekora.icns", "LICENSE", "THIRD_PARTY_NOTICES.md", "licenses/nested/notice"):
                    (root / name).write_text("fixture resource")
                binary = directory / "Nekora"
                binary.write_bytes(b"fixture executable")
                source = root / relative
                outside = directory / "outside"
                source.rename(outside)
                source.symlink_to(outside, target_is_directory=outside.is_dir())
                with self.assertRaises(release.ReleaseError):
                    release.assemble_bundle(root, directory / "Nekora.app", binary, None, None, None)

    def test_only_one_matching_developer_id_application_identity_is_accepted(self):
        sha = "A" * 40
        valid = f'  1) {sha} "Developer ID Application: Test (ABCDEFGHIJ)"\n  1 valid identities found\n'
        self.assertEqual(release.select_identity(valid, "ABCDEFGHIJ"), sha)
        for identities in [valid.replace("Application", "Installer"), valid.replace("ABCDEFGHIJ", "OTHERTEAM1"), valid + valid, "0 valid identities found"]:
            with self.assertRaises(release.ReleaseError):
                release.select_identity(identities, "ABCDEFGHIJ")

    def test_missing_secrets_do_not_create_a_keychain(self):
        with tempfile.TemporaryDirectory() as temporary, patch.object(release, "run") as command:
            directory = Path(temporary) / "credentials"
            with self.assertRaises(release.ReleaseError), release.signing_credentials(directory, {}):
                self.fail("Missing secrets must not yield credentials")
            self.assertFalse(directory.exists())
            command.assert_not_called()

    def test_failed_certificate_import_cleans_up_private_files_and_keychain(self):
        env = {key: "test-value" for key in release.REQUIRED_SECRETS}
        env.update(APPLE_TEAM_ID="ABCDEFGHIJ", MACOS_CERTIFICATE_BASE64=base64.b64encode(b"private certificate canary").decode())
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary) / "credentials"
            calls = []
            def command(args, **kwargs):
                calls.append(args)
                if args[:4] == ["security", "list-keychains", "-d", "user"]:
                    return SimpleNamespace(returncode=0, stdout='"login.keychain-db"\n')
                if args[:2] == ["security", "create-keychain"]:
                    Path(args[-1]).touch()
                if args[:2] == ["security", "import"]:
                    raise subprocess.CalledProcessError(1, args)
                return SimpleNamespace(returncode=0)
            with patch.object(release, "run", side_effect=command), self.assertRaises(subprocess.CalledProcessError):
                with release.signing_credentials(directory, env):
                    self.fail("Failed import must not yield credentials")
            self.assertFalse(directory.exists())
            self.assertTrue(any(call[:2] == ["security", "delete-keychain"] for call in calls))
            self.assertIn(["security", "list-keychains", "-d", "user", "-s", "login.keychain-db"], calls)

    def test_notary_rejection_and_timeout_are_not_success(self):
        identifier = "12345678-1234-1234-1234-123456789abc"
        for status, code in [("Invalid", 0), ("In Progress", 1), ("Accepted", 1)]:
            with self.subTest(status=status, code=code), tempfile.TemporaryDirectory() as temporary:
                response = SimpleNamespace(returncode=code, stdout=json.dumps({"id": identifier, "status": status}))
                with patch.object(release, "run", return_value=response), self.assertRaises(release.ReleaseError):
                    release.notarize(Path("app.zip"), Path("keychain"), Path(temporary), "app")
                self.assertTrue((Path(temporary) / "app-submission.json").exists())

    def test_accepted_notarization_records_submission_and_log_request(self):
        identifier = "12345678-1234-1234-1234-123456789abc"
        with tempfile.TemporaryDirectory() as temporary:
            response = SimpleNamespace(returncode=0, stdout=json.dumps({"id": identifier, "status": "Accepted"}))
            with patch.object(release, "run", return_value=response) as command:
                self.assertEqual(release.notarize(Path("app.zip"), Path("keychain"), Path(temporary), "app"), identifier)
                self.assertTrue(any(call.args[0][:3] == ["xcrun", "notarytool", "log"] for call in command.call_args_list))

    def test_malformed_notarization_response_is_rejected(self):
        for response in ["not json", '[]', '{"status":"Accepted"}', '{"id":"not-a-uuid","status":"Accepted"}']:
            with self.subTest(response=response), tempfile.TemporaryDirectory() as temporary:
                result = SimpleNamespace(returncode=0, stdout=response)
                with patch.object(release, "run", return_value=result), self.assertRaises(release.ReleaseError):
                    release.notarize(Path("app.zip"), Path("keychain"), Path(temporary), "app")

    def test_diagnostics_redact_credentials_even_when_json_escapes_them(self):
        secret = 'password-"canary'
        with patch.dict(release.os.environ, {"MACOS_CERTIFICATE_PASSWORD": secret}):
            diagnostic = release.safe_diagnostic(json.dumps({"message": secret, "nested": ["failed: " + secret]}))
            self.assertEqual(json.loads(diagnostic), {"message": "[REDACTED]", "nested": ["failed: [REDACTED]"]})

    def test_failed_app_or_dmg_notarization_never_exports_distribution(self):
        @contextmanager
        def credentials(*args):
            yield Path("temporary.keychain"), "A" * 40
        for failure in ["app", "dmg"]:
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                info = root / "dist/sparkle/Nekora.app/Contents/Info.plist"
                info.parent.mkdir(parents=True)
                info.write_bytes(plistlib.dumps({"CFBundleShortVersionString": "0.1.0", "CFBundleVersion": "1.1"}))
                release.configure_updater(info.parent.parent, base64.b64encode(bytes(32)).decode())
                def notarize(path, keychain, reports, label):
                    if label == failure:
                        raise release.ReleaseError("Rejected")
                    return "accepted-id"
                with patch.object(release, "validate_source", return_value="source-sha"), patch.object(release, "package_version", return_value="0.1.0"), patch.object(release, "signing_credentials", credentials), patch.object(release, "run", return_value=SimpleNamespace(stdout="arm64", returncode=0)), patch.object(release, "signing_details"), patch.object(release, "archive_app", side_effect=lambda app, path: path.touch()), patch.object(release, "create_dmg", side_effect=lambda app, path, stage: path.touch()), patch.object(release, "notarize", side_effect=notarize), self.assertRaises(release.ReleaseError):
                    release.release(root, "v0.1.0", "1.1", {"RUNNER_TEMP": temporary, "APPLE_TEAM_ID": "ABCDEFGHIJ"})
                self.assertFalse((root / "dist/release").exists())

    def test_command_failure_does_not_print_secret_arguments(self):
        error = subprocess.CalledProcessError(1, ["security", "import", "-P", "secret-password-canary"])
        with patch.object(release, "release", side_effect=error), patch("sys.stderr", new_callable=io.StringIO) as output:
            self.assertEqual(release.main(["notarize", "--tag", "v0.1.0", "--build-number", "1"]), 1)
            self.assertNotIn("secret-password-canary", output.getvalue())
            self.assertIn("security failed", output.getvalue())

    def test_updater_requires_a_public_key_and_stable_https_feed(self):
        with tempfile.TemporaryDirectory() as temporary:
            app = Path(temporary)
            info = app / "Contents/Info.plist"
            info.parent.mkdir()
            info.write_bytes(plistlib.dumps({"CFBundleVersion": "34.1"}))
            for key in (None, "", "#", base64.b64encode(bytes(31)).decode()):
                with self.assertRaises((ValueError, release.ReleaseError)):
                    release.configure_updater(app, key)
            public_key = base64.b64encode(bytes(range(32))).decode()
            release.configure_updater(app, public_key)
            metadata = plistlib.loads(info.read_bytes())
            self.assertEqual(metadata["CFBundleVersion"], "34.1")
            self.assertEqual(metadata["SUPublicEDKey"], public_key)
            self.assertEqual(metadata["SUFeedURL"], "https://github.com/n04h/nekora/releases/latest/download/appcast.xml")
            self.assertTrue(metadata["SURequireSignedFeed"])

    @unittest.skipUnless((release.ROOT / "dist/sparkle-sdk/bin/generate_appcast").is_file(), "requires pinned Sparkle SDK")
    def test_real_sparkle_feed_signatures_and_wrong_key(self):
        # Public RFC 8032 test vector, used only for this disposable macOS bundle.
        seed = bytes.fromhex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
        public = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
        key = base64.b64encode(seed).decode()
        sdk = release.ROOT / "dist/sparkle-sdk"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            app = root / "Nekora.app"
            macos = app / "Contents/MacOS"
            macos.mkdir(parents=True)
            shutil.copyfile(release.ROOT / "packaging/Info.plist", app / "Contents/Info.plist")
            shutil.copy("/usr/bin/true", macos / "Nekora")
            release.write_metadata(app, "0.2.0", "22.1")
            release.configure_updater(app, base64.b64encode(public).decode())
            subprocess.run(["codesign", "--force", "--sign", "-", app], check=True)
            archive = root / "Nekora-0.2.0-macos-arm64.zip"
            release.archive_app(app, archive)
            def verify(path, *args):
                return subprocess.run([sdk / "bin/sign_update", "--verify", "--ed-key-file", "-", path, *args],
                                      input=key, text=True, capture_output=True).returncode
            feed = release.create_appcast(sdk, archive, "v0.2.0", "22.1", key)
            item = release.ET.parse(feed).find("./channel/item/enclosure")
            signature = item.attrib[release.SPARKLE_NS + "edSignature"]
            self.assertEqual(verify(archive, signature), 0)
            self.assertEqual(verify(feed), 0)
            with self.assertRaises((release.ReleaseError, subprocess.CalledProcessError)):
                release.create_appcast(sdk, archive, "v0.2.0", "22.1", base64.b64encode(bytes(32)).decode())
            feed.write_bytes(feed.read_bytes().replace(b"v0.2.0/", b"v1.2.0/"))
            self.assertNotEqual(verify(feed), 0)
            with archive.open("ab") as output:
                output.write(b"modified")
            self.assertNotEqual(verify(archive, signature), 0)

    def test_checksums_match_exact_distributed_bytes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            app_zip = root / "Nekora-0.1.0-macos-arm64.zip"
            app_zip.write_bytes(b"abc")
            manifest = root / "SHA256SUMS"
            release.write_checksums([app_zip], manifest)
            self.assertEqual(manifest.read_text(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  Nekora-0.1.0-macos-arm64.zip\n")


if __name__ == "__main__":
    unittest.main()
