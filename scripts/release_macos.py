#!/usr/bin/env python3
"""Build metadata and Developer ID/notarization packaging for Nekora (stdlib only)."""
import argparse
import base64
import binascii
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import secrets
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib
import urllib.request
import uuid
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
REQUIRED_SECRETS = (
    "MACOS_CERTIFICATE_BASE64", "MACOS_CERTIFICATE_PASSWORD",
    "APPLE_ID", "APPLE_TEAM_ID", "APPLE_APP_SPECIFIC_PASSWORD", "SPARKLE_PRIVATE_ED_KEY",
)
GITHUB_RELEASES = "https://github.com/n04h/nekora/releases"
FEED_URL = GITHUB_RELEASES + "/latest/download/appcast.xml"
SPARKLE_NS = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"
TAG_PATTERN = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?")


class ReleaseError(Exception):
    pass


def run(args, *, capture=False, quiet=False, check=True, cwd=None):
    # Never print command arguments: security/notarytool arguments contain credentials.
    return subprocess.run(
        [str(a) for a in args], cwd=cwd, check=check, text=True,
        stdout=subprocess.PIPE if capture else (subprocess.DEVNULL if quiet else None),
    )


def source_directory(path):
    if not stat.S_ISDIR(path.lstat().st_mode):
        raise ReleaseError(f"Expected a regular source directory: {path}")
    return path


def source_file(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ReleaseError(f"Expected a regular source file: {path}")
    return path


def package_version(root=ROOT):
    manifest = source_file(source_directory(root) / "Cargo.toml")
    return tomllib.loads(manifest.read_text())["package"]["version"]


def release_version(tag, expected_version=None):
    match = TAG_PATTERN.fullmatch(tag)
    if not match or (match[4] and any(part.isdigit() and len(part) > 1 and part[0] == "0" for part in match[4].split("."))):
        raise ReleaseError("Tag must be vX.Y.Z or vX.Y.Z-prerelease (no leading zeroes).")
    if expected_version is not None and tag[1:] != expected_version:
        raise ReleaseError("Release tag must match Cargo.toml package.version.")
    return ".".join(match.group(i) for i in (1, 2, 3))


def build_number(value):
    if not re.fullmatch(r"[1-9][0-9]*(?:\.[0-9]+){0,2}", value):
        raise ReleaseError("Build number must contain one to three numeric components.")
    return value


def write_metadata(app, version, number=None):
    core = release_version("v" + version, version)
    path = app / "Contents/Info.plist"
    info = plistlib.loads(path.read_bytes())
    info["CFBundleShortVersionString"] = core
    if number is not None:
        info["CFBundleVersion"] = build_number(number)
    path.write_bytes(plistlib.dumps(info, sort_keys=False))


def configure_updater(app, public_key):
    if not public_key or len(base64.b64decode(public_key, validate=True)) != 32:
        raise ReleaseError("SPARKLE_PUBLIC_ED_KEY must be a Base64-encoded Ed25519 public key.")
    path = app / "Contents/Info.plist"
    info = plistlib.loads(path.read_bytes())
    info.update(SUPublicEDKey=public_key, SUFeedURL=FEED_URL, SURequireSignedFeed=True,
                SUVerifyUpdateBeforeExtraction=True, SUAllowsAutomaticUpdates=False)
    path.write_bytes(plistlib.dumps(info, sort_keys=False))


def copy_license_directory(source, destination):
    source_directory(source)
    destination.mkdir(exist_ok=True)
    for entry in source.iterdir():
        target = destination / entry.name
        if stat.S_ISDIR(entry.lstat().st_mode):
            copy_license_directory(entry, target)
        else:
            shutil.copyfile(source_file(entry), target)


def assemble_bundle(root, app, binary, sdk, number, public_key):
    if binary.is_symlink() or not binary.is_file():
        raise ReleaseError("The app executable must be a regular file.")
    version = package_version(root)
    packaging = source_directory(root / "packaging")
    contents = app / "Contents"
    resources = contents / "Resources"
    resources.mkdir(parents=True, exist_ok=True)
    (contents / "MacOS").mkdir(exist_ok=True)
    executable = contents / "MacOS/Nekora"
    shutil.copyfile(binary, executable)
    executable.chmod(0o755)
    shutil.copyfile(source_file(packaging / "Info.plist"), contents / "Info.plist")
    write_metadata(app, version, number)
    shutil.copyfile(source_file(packaging / "Nekora.icns"), resources / "Nekora.icns")
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        shutil.copyfile(source_file(root / name), resources / name)
    copy_license_directory(root / "licenses", resources / "licenses")
    if sdk:
        (contents / "Frameworks").mkdir(exist_ok=True)
        run(["ditto", sdk / "Sparkle.framework", contents / "Frameworks/Sparkle.framework"])
        shutil.copyfile(sdk / "LICENSE", resources / "licenses/Sparkle.txt")
        configure_updater(app, public_key)


def sign_app(app, identity, keychain):
    framework = app / "Contents/Frameworks/Sparkle.framework"
    version = framework / "Versions/B"
    command = ["codesign", "--force", "--sign", identity, "--keychain", keychain, "--options", "runtime", "--timestamp"]
    run(command + ["--preserve-metadata=entitlements", version / "XPCServices/Downloader.xpc"])
    for component in [version / "XPCServices/Installer.xpc", version / "Autoupdate",
                      version / "Updater.app", framework, app]:
        run(command + [component])


def create_appcast(sdk, archive, tag, number, private_key):
    if not private_key:
        raise ReleaseError("Missing GitHub Secret: SPARKLE_PRIVATE_ED_KEY")
    prefix = f"{GITHUB_RELEASES}/download/{tag}/"
    # Isolate the final, stapled ZIP from the DMG so there is exactly one update per build.
    with tempfile.TemporaryDirectory(dir=archive.parent) as temporary:
        directory = Path(temporary)
        (directory / archive.name).hardlink_to(archive)
        subprocess.run([sdk / "bin/generate_appcast", "--ed-key-file", "-", "--maximum-deltas", "0",
                        "--download-url-prefix", prefix, "--full-release-notes-url",
                        f"{GITHUB_RELEASES}/tag/{tag}", directory],
                       input=private_key.strip() + "\n", text=True, check=True)
        feed = directory / "appcast.xml"
        items = ET.parse(feed).findall("./channel/item")
        if len(items) != 1:
            raise ReleaseError("Expected one Sparkle update for the release.")
        item = items[0]
        enclosure = item.find("enclosure")
        if (item.findtext(SPARKLE_NS + "version") != number or enclosure is None
                or enclosure.get("url") != prefix + archive.name
                or enclosure.get("length") != str(archive.stat().st_size)
                or len(base64.b64decode(enclosure.get(SPARKLE_NS + "edSignature", ""), validate=True)) != 64):
            raise ReleaseError("Sparkle update signature, URL, size or build number is invalid. Check the signing key pair.")
        # Signed feeds include a trailing XML comment. Verify the exact file before copying it.
        subprocess.run([sdk / "bin/sign_update", "--verify", "--ed-key-file", "-", feed],
                       input=private_key.strip() + "\n", text=True, check=True)
        return Path(shutil.copyfile(feed, archive.parent / "appcast.xml"))


def resolve_release_commit(root, tag, main):
    # Resolve only objects until ancestry has been established in the trusted checkout.
    release_version(tag)
    target = run(["git", "rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}"], capture=True, cwd=root).stdout.strip()
    run(["git", "merge-base", "--is-ancestor", target, main], cwd=root)
    manifest = run(["git", "show", f"{target}:Cargo.toml"], capture=True, cwd=root).stdout
    release_version(tag, tomllib.loads(manifest)["package"]["version"])
    return target


def validate_source(root, tag):
    source_directory(root)
    target = resolve_release_commit(root, tag, "refs/remotes/origin/main")
    head = run(["git", "rev-parse", "HEAD"], capture=True, cwd=root).stdout.strip()
    if head != target:
        raise ReleaseError("Checkout must match the requested release tag.")
    if run(["git", "status", "--porcelain"], capture=True, cwd=root).stdout:
        raise ReleaseError("Release source must have a clean working tree.")
    return head


def select_identity(output, team):
    if not re.fullmatch(r"[A-Z0-9]{10}", team):
        raise ReleaseError("APPLE_TEAM_ID must be a 10-character Team ID.")
    matches = re.findall(r'^\s*\d+\) ([A-Fa-f0-9]{40}) "Developer ID Application: [^"\n]+ \(' + re.escape(team) + r'\)"\s*$', output, re.M)
    if not matches:
        if "Developer ID Application:" in output:
            raise ReleaseError("A valid Developer ID Application identity exists, but its name does not match APPLE_TEAM_ID.")
        if re.search(r'^\s*\d+\) [A-Fa-f0-9]{40} "', output, re.M):
            raise ReleaseError("Valid signing identities were imported, but none is a Developer ID Application identity.")
        raise ReleaseError("The temporary keychain contains no valid code signing identity. Check the private key, certificate validity and chain.")
    if len(matches) > 1:
        raise ReleaseError("Multiple valid Developer ID Application identities match APPLE_TEAM_ID.")
    return matches[0]


def signing_details(app, team):
    result = subprocess.run(["codesign", "--display", "--verbose=4", str(app)], capture_output=True, text=True, check=True)
    details = result.stderr
    if f"TeamIdentifier={team}" not in details.splitlines() or "Authority=Developer ID Application:" not in details:
        raise ReleaseError("App signature does not match the expected Developer ID team.")
    if not re.search(r"flags=0x[0-9a-f]+\([^\n]*runtime", details):
        raise ReleaseError("Hardened Runtime is missing from the app signature.")
    if "Timestamp=" not in details:
        raise ReleaseError("The app signature has no secure timestamp.")
    run(["codesign", "--verify", "--deep", "--strict", app])


@contextmanager
def signing_credentials(directory, env):
    for key in REQUIRED_SECRETS:
        if not env.get(key):
            raise ReleaseError(f"Missing GitHub Secret: {key}")
    if not re.fullmatch(r"[A-Z0-9]{10}", env["APPLE_TEAM_ID"]):
        raise ReleaseError("APPLE_TEAM_ID must be a 10-character Team ID.")
    if directory.exists():
        raise ReleaseError("Signing directory already exists; clean up the previous signing attempt first.")
    directory.mkdir(mode=0o700, parents=True)
    keychain = directory / "release.keychain-db"
    password = secrets.token_urlsafe(32)
    original_search_list = None
    try:
        try:
            certificate = base64.b64decode("".join(env["MACOS_CERTIFICATE_BASE64"].split()), validate=True)
        except (binascii.Error, ValueError):
            raise ReleaseError("MACOS_CERTIFICATE_BASE64 is not valid Base64.") from None
        if not certificate:
            raise ReleaseError("MACOS_CERTIFICATE_BASE64 decoded to an empty file.")
        certificate_path = directory / "DeveloperID.p12"
        certificate_path.write_bytes(certificate)
        certificate_path.chmod(0o600)
        original_search_list = shlex.split(run(["security", "list-keychains", "-d", "user"], capture=True).stdout)
        run(["security", "create-keychain", "-p", password, keychain], quiet=True)
        run(["security", "list-keychains", "-d", "user", "-s", keychain, *original_search_list], quiet=True)
        run(["security", "set-keychain-settings", "-lut", "21600", keychain], quiet=True)
        run(["security", "unlock-keychain", "-p", password, keychain], quiet=True)
        print("Importing the Developer ID signing identity.", flush=True)
        run(["security", "import", certificate_path, "-k", keychain, "-P", env["MACOS_CERTIFICATE_PASSWORD"], "-t", "cert", "-f", "pkcs12", "-T", "/usr/bin/codesign"], quiet=True)
        # Apple's current Developer ID intermediate, imported only into this keychain.
        intermediate = directory / "DeveloperIDG2CA.cer"
        with urllib.request.urlopen("https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer", timeout=30) as response:
            intermediate.write_bytes(response.read())
        fingerprint = hashlib.sha256(intermediate.read_bytes()).hexdigest().upper()
        installed = run(["security", "find-certificate", "-a", "-Z", keychain], capture=True).stdout
        if f"SHA-256 hash: {fingerprint}" not in installed.splitlines():
            print("Importing the Developer ID G2 intermediate certificate.", flush=True)
            run(["security", "import", intermediate, "-k", keychain], quiet=True)
        run(["security", "set-key-partition-list", "-S", "apple-tool:,apple:,codesign:", "-s", "-k", password, keychain], quiet=True)
        valid = run(["security", "find-identity", "-v", "-p", "codesigning", keychain], capture=True).stdout
        try:
            identity = select_identity(valid, env["APPLE_TEAM_ID"])
        except ReleaseError:
            identities = run(["security", "find-identity", "-p", "codesigning", keychain], capture=True).stdout
            print(f"Developer ID Application identity present: {'Developer ID Application:' in identities}. "
                  f"Certificate for configured team present: {('(' + env['APPLE_TEAM_ID'] + ')') in installed}. "
                  f"Trust errors: {sorted(set(re.findall(r'CSSMERR_[A-Z_]+', identities)))}.", flush=True)
            raise
        run(["xcrun", "notarytool", "store-credentials", "NekoraRelease", "--apple-id", env["APPLE_ID"], "--team-id", env["APPLE_TEAM_ID"], "--password", env["APPLE_APP_SPECIFIC_PASSWORD"], "--keychain", keychain, "--validate"], quiet=True)
        yield keychain, identity
    finally:
        try:
            if original_search_list is not None:
                run(["security", "list-keychains", "-d", "user", "-s", *original_search_list], quiet=True)
        finally:
            cleanup_credentials(directory)


def cleanup_credentials(directory):
    keychain = directory / "release.keychain-db"
    if keychain.exists():
        run(["security", "delete-keychain", keychain], quiet=True, check=False)
    if directory.exists():
        shutil.rmtree(directory)


def safe_diagnostic(text):
    values = [os.environ.get(key, "") for key in REQUIRED_SECRETS]
    def redact(value):
        if isinstance(value, str):
            for secret in values:
                if secret:
                    value = value.replace(secret, "[REDACTED]")
        elif isinstance(value, dict):
            value = {key: redact(item) for key, item in value.items()}
        elif isinstance(value, list):
            value = [redact(item) for item in value]
        return value
    try:
        return json.dumps(redact(json.loads(text)), indent=2) + "\n"
    except json.JSONDecodeError:
        return redact(text)


def notarize(path, keychain, reports, label):
    result = run(["xcrun", "notarytool", "submit", path, "--keychain-profile", "NekoraRelease", "--keychain", keychain, "--wait", "--timeout", "30m", "--output-format", "json"], capture=True, check=False)
    reports.mkdir(parents=True, exist_ok=True)
    (reports / f"{label}-submission.json").write_text(safe_diagnostic(result.stdout))
    try:
        response = json.loads(result.stdout)
    except json.JSONDecodeError:
        raise ReleaseError("Notarization returned no JSON result; see the Actions log.") from None
    try:
        submission_id = str(uuid.UUID(response["id"]))
    except (KeyError, TypeError, ValueError, AttributeError):
        raise ReleaseError("Notarization returned no valid submission ID; see the Actions log.") from None
    print(f"{label} notarization: {response.get('status', 'unknown')} ({submission_id})", flush=True)
    log = reports / f"{label}-log.json"
    run(["xcrun", "notarytool", "log", submission_id, "--keychain-profile", "NekoraRelease", "--keychain", keychain, log], check=False, quiet=True)
    if log.exists():
        log.write_text(safe_diagnostic(log.read_text()))
    if result.returncode != 0 or response.get("status") != "Accepted":
        raise ReleaseError(f"{label} notarization was not Accepted. Distribution files were not published.")
    return submission_id


def archive_app(app, destination):
    run(["ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app, destination])


def create_dmg(app, destination, stage):
    stage.mkdir()
    run(["ditto", app, stage / "Nekora.app"])
    (stage / "Applications").symlink_to("/Applications")
    run(["hdiutil", "create", "-volname", "Nekora", "-srcfolder", stage, "-format", "UDZO", destination])
    run(["hdiutil", "verify", destination])


def write_checksums(paths, destination):
    destination.write_text("".join(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}\n" for path in paths))


def release(root, tag, number, env, *, dist=None):
    commit = validate_source(root, tag)
    build_number(number)
    dist = dist if dist is not None else root / "dist"
    app = dist / "sparkle/Nekora.app"
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    version = package_version(root)
    if info["CFBundleShortVersionString"] != release_version(tag, version) or info["CFBundleVersion"] != number:
        raise ReleaseError("Bundle metadata does not match the release. Build with NEKORA_BUILD_NUMBER first.")
    if run(["lipo", "-archs", app / "Contents/MacOS/Nekora"], capture=True).stdout.strip() != "arm64":
        raise ReleaseError("This release workflow requires an Apple Silicon (arm64) binary.")
    output = dist / "release"
    if output.exists():
        raise ReleaseError("dist/release already exists; release files are never overwritten.")
    runner_temp = Path(env.get("RUNNER_TEMP", tempfile.gettempdir()))
    reports = dist / "notarization"
    if info.get("SUFeedURL") != FEED_URL or not info.get("SURequireSignedFeed") or not info.get("SUPublicEDKey"):
        raise ReleaseError("Build the distribution bundle with --sparkle and configure its update key.")
    with signing_credentials(runner_temp / "nekora-signing", env) as (keychain, identity):
        sign_app(app, identity, keychain)
        signing_details(app, env["APPLE_TEAM_ID"])
        with tempfile.TemporaryDirectory(prefix="nekora-distribution-", dir=runner_temp) as temporary:
            work = Path(temporary)
            submission = work / "submission.zip"
            archive_app(app, submission)
            app_id = notarize(submission, keychain, reports, "app")
            run(["xcrun", "stapler", "staple", app])
            run(["xcrun", "stapler", "validate", app])
            run(["spctl", "--assess", "--type", "execute", "--verbose=4", app])
            prefix = f"Nekora-{version}-macos-arm64"
            ready = work / "ready"
            ready.mkdir()
            zip_path = ready / f"{prefix}.zip"
            archive_app(app, zip_path)  # Recreate only after stapling the .app.
            dmg = ready / f"{prefix}.dmg"
            create_dmg(app, dmg, work / "dmg-stage")
            run(["codesign", "--force", "--sign", identity, "--keychain", keychain, "--timestamp", dmg])
            dmg_id = notarize(dmg, keychain, reports, "dmg")
            run(["xcrun", "stapler", "staple", dmg])
            run(["xcrun", "stapler", "validate", dmg])
            run(["codesign", "--verify", "--strict", dmg])
            run(["spctl", "--assess", "--type", "open", "--context", "context:primary-signature", "--verbose=4", dmg])
            # Check the exact ZIP being shipped, including its stapled ticket.
            unpacked = work / "zip-check"
            run(["ditto", "-x", "-k", zip_path, unpacked])
            signing_details(unpacked / "Nekora.app", env["APPLE_TEAM_ID"])
            run(["xcrun", "stapler", "validate", unpacked / "Nekora.app"])
            feed = create_appcast(dist / "sparkle-sdk", zip_path, tag, number, env.get("SPARKLE_PRIVATE_ED_KEY"))
            write_checksums([zip_path, dmg, feed], ready / "SHA256SUMS")
            (ready / "release-metadata.json").write_text(json.dumps({"tag": tag, "commit": commit, "version": version, "build": number, "architecture": "arm64", "minimum_macos": "13.0", "app_notarization_id": app_id, "dmg_notarization_id": dmg_id}, indent=2) + "\n")
            shutil.copytree(ready, output)
    print(f"Verified release files: {output}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    metadata = sub.add_parser("metadata")
    metadata.add_argument("--app", type=Path, required=True)
    metadata.add_argument("--build-number", default=os.environ.get("NEKORA_BUILD_NUMBER"))
    configure = sub.add_parser("configure-updater")
    configure.add_argument("--app", type=Path, required=True)
    assemble = sub.add_parser("assemble")
    assemble.add_argument("--source-root", type=Path, default=ROOT)
    assemble.add_argument("--app", type=Path, required=True)
    assemble.add_argument("--binary", type=Path, required=True)
    assemble.add_argument("--sparkle-sdk", type=Path)
    resolve = sub.add_parser("resolve")
    resolve.add_argument("--tag", required=True)
    resolve.add_argument("--main", required=True)
    validate = sub.add_parser("validate")
    validate.add_argument("--tag", required=True)
    notarize_parser = sub.add_parser("notarize")
    notarize_parser.add_argument("--source-root", type=Path, default=ROOT)
    notarize_parser.add_argument("--dist", type=Path)
    notarize_parser.add_argument("--tag", required=True)
    notarize_parser.add_argument("--build-number", required=True)
    sub.add_parser("cleanup")
    args = parser.parse_args(argv)
    try:
        if args.command == "metadata":
            write_metadata(args.app, package_version(), args.build_number)
        elif args.command == "configure-updater":
            configure_updater(args.app, os.environ.get("SPARKLE_PUBLIC_ED_KEY"))
        elif args.command == "assemble":
            assemble_bundle(args.source_root, args.app, args.binary, args.sparkle_sdk,
                            os.environ.get("NEKORA_BUILD_NUMBER"), os.environ.get("SPARKLE_PUBLIC_ED_KEY"))
        elif args.command == "resolve":
            print(resolve_release_commit(ROOT, args.tag, args.main))
        elif args.command == "validate":
            print(validate_source(ROOT, args.tag))
        elif args.command == "cleanup":
            if not os.environ.get("RUNNER_TEMP"):
                raise ReleaseError("Cleanup requires RUNNER_TEMP.")
            cleanup_credentials(Path(os.environ["RUNNER_TEMP"]) / "nekora-signing")
        else:
            release(args.source_root.absolute(), args.tag, args.build_number, os.environ, dist=args.dist)
    except subprocess.CalledProcessError as error:
        # CalledProcessError.__str__ includes the full command, which may contain secrets.
        print(f"{Path(str(error.cmd[0])).name} failed (exit {error.returncode}); see the preceding tool output.", file=sys.stderr)
        return 1
    except (ReleaseError, OSError, ValueError, ET.ParseError) as error:
        print(str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
