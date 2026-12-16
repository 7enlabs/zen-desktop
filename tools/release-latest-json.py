#!/usr/bin/env python3
"""Build the Tauri updater latest.json manifest from a release dist directory.

Usage: release-latest-json.py --dist DIR --tag vX.Y.Z --repo OWNER/REPO [--notes TEXT]

Each platform entry needs the Tauri updater artifact and its <artifact>.sig
file: linux-x86_64 <- *.AppImage, darwin-aarch64 <- *.app.tar.gz,
windows-x86_64 <- *-setup.exe (NSIS) or *.msi. The signature is the content of
the .sig file; the URL points at the GitHub release asset.
"""
import argparse
import fnmatch
import json
import os
import sys
import urllib.parse
from datetime import datetime, timezone

PLATFORMS = [
    ("linux-x86_64", ["*.AppImage"]),
    ("darwin-aarch64", ["*.app.tar.gz"]),
    ("windows-x86_64", ["*-setup.exe", "*.msi"]),
]


def pick(dist, patterns):
    files = sorted(os.listdir(dist))
    for pat in patterns:
        hits = [f for f in files if fnmatch.fnmatch(f, pat)]
        if len(hits) > 1:
            sys.exit(f"error: more than one {pat} in {dist}: {hits}")
        if hits:
            return hits[0]
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dist", required=True)
    ap.add_argument("--tag", required=True, help="release tag, e.g. v0.1.0")
    ap.add_argument("--repo", required=True, help="owner/name")
    ap.add_argument("--version", help="default: tag without a leading v")
    ap.add_argument("--notes", default="See CHANGELOG.md")
    ap.add_argument("--pub-date", help="RFC3339; default: now UTC")
    args = ap.parse_args()

    version = args.version or (args.tag[1:] if args.tag.startswith("v") else args.tag)
    pub_date = args.pub_date or datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    base = f"https://github.com/{args.repo}/releases/download/{urllib.parse.quote(args.tag)}"

    platforms = {}
    for target, patterns in PLATFORMS:
        name = pick(args.dist, patterns)
        if not name:
            print(f"skip {target}: no artifact matching {patterns}", file=sys.stderr)
            continue
        sig_path = os.path.join(args.dist, name + ".sig")
        if not os.path.isfile(sig_path):
            sys.exit(f"error: {name} has no signature file {name}.sig")
        with open(sig_path, encoding="utf-8") as f:
            signature = f.read().strip()
        if not signature:
            sys.exit(f"error: {sig_path} is empty")
        tokens = [t.lstrip("v") for t in name.split("_")]
        if version not in tokens:
            print(
                f"warning: {name} has no _{version}_ token; "
                "check_update_offer will reject it",
                file=sys.stderr,
            )
        platforms[target] = {
            "signature": signature,
            "url": f"{base}/{urllib.parse.quote(name)}",
        }

    if not platforms:
        sys.exit("error: no updater artifacts found in dist")

    manifest = {
        "version": version,
        "notes": args.notes,
        "pub_date": pub_date,
        "platforms": platforms,
    }
    out = os.path.join(args.dist, "latest.json")
    with open(out, "w", encoding="utf-8") as f:
        json.dump(manifest, f, indent=2)
        f.write("\n")
    print(f"wrote {out}: {', '.join(platforms)}")


if __name__ == "__main__":
    main()
