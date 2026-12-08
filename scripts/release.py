#!/usr/bin/env python3
"""Cut and check a model-router release.

  release.py prepare 0.5.0-rc.1     # prerelease: bump versions, commit, tag, push, add notes
  release.py prepare 0.5.0          # stable: also CHANGELOG and site/index.html
  release.py notes 0.5.0 [--print]  # (re)write the release's "What's Changed" section
  release.py verify 0.5.0           # check the published CLI and desktop assets

`prepare` runs on an up-to-date, clean `main`. It collects what changed since
the previous tag: pull requests merged in that range (GitHub's release notes
API, as `gh release create --generate-notes` uses) and commits pushed straight
to main. It bumps Cargo.toml and the model-router entry in Cargo.lock and
desktop/Cargo.lock, and sets the desktop app's versions (tauri.conf.json,
package.json, its crates and their desktop/Cargo.lock entries). A stable version also moves CHANGELOG's [Unreleased]
section under a dated heading, updates its compare links, and adds the release
to site/index.html, with a headline and paragraph made from those changes
(--headline/--notes override them). It commits "Prepare vX.Y.Z release", makes
an annotated tag, and asks before pushing both, which starts release.yml (CLI)
and then desktop-release.yml (macOS app). It then waits for dist to publish the
release and adds the "What's Changed" section to its notes.

The previous tag is the latest stable tag for a stable release, and the latest
tag of any kind for a prerelease, so 0.5.0 lists everything since 0.4.0 and
0.5.0-rc.2 lists what changed since 0.5.0-rc.1.

`verify` checks the release has the CLI archives and the desktop DMG, that the
DMG matches its .sha256, that a stable release has the updater feed
(latest.json pointing at its signed .app.tar.gz), and on macOS that Gatekeeper accepts the DMG and the
app inside it.

Standard library only. Commands run as argument lists, never through a shell.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import platform
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPO = "Tyru5/model-router"
SEMVER = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$")
LOCKFILES = [ROOT / "Cargo.lock", ROOT / "desktop" / "Cargo.lock"]
NOTES_START = "<!-- model-router-notes -->"
NOTES_END = "<!-- /model-router-notes -->"
DESKTOP_MARKER = "<!-- model-router-desktop -->"
PR_LINE = re.compile(r"^\* (?P<title>.+) by @\S+ in (?P<url>https://\S+/pull/\d+)$")


def fail(message: str) -> None:
    sys.exit(f"error: {message}")


def run(*argv: str, capture: bool = True, check: bool = True) -> str:
    result = subprocess.run(
        argv, check=False, cwd=ROOT, text=True, capture_output=capture
    )
    if check and result.returncode != 0:
        detail = (result.stderr or result.stdout or "").strip() if capture else ""
        fail(f"`{' '.join(argv)}` failed{': ' + detail if detail else ''}")
    return (result.stdout or "").strip() if capture else ""


def version_arg(raw: str) -> str:
    version = raw.removeprefix("v")
    if not SEMVER.match(version):
        raise argparse.ArgumentTypeError(
            f"'{raw}' is not a version like 1.2.3 or 1.2.3-rc.1"
        )
    return version


def version_key(version: str) -> tuple:
    major, minor, patch, pre = SEMVER.match(version).groups()
    # A prerelease sorts before its release; numeric identifiers compare as numbers.
    pre_key = (
        tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in pre.split("."))
        if pre
        else ()
    )
    return (int(major), int(minor), int(patch), 0 if pre else 1, pre_key)


def previous_tag(version: str) -> str | None:
    """Latest tag below `version`: stable only for a stable release, any for a prerelease."""
    stable = "-" not in version
    candidates = []
    for tag in run("git", "tag", "--list", "v*").split():
        other = tag.removeprefix("v")
        if (
            SEMVER.match(other)
            and version_key(other) < version_key(version)
            and (not stable or "-" not in other)
        ):
            candidates.append(other)
    return f"v{max(candidates, key=version_key)}" if candidates else None


@dataclass
class Changes:
    previous: str
    pulls: list[tuple[str, str]]  # (title, url), from GitHub's release notes API
    commits: list[tuple[str, str]]  # (sha, subject) pushed straight to main
    contributors: str  # GitHub's "New Contributors" section, if any
    full_changelog: str

    def items(self) -> list[str]:
        return [title for title, _ in self.pulls] + [
            subject for _, subject in self.commits
        ]


def collect_changes(tag: str, previous: str, target: str) -> Changes:
    generated = json.loads(
        run(
            "gh", "api", "-X", "POST", f"repos/{REPO}/releases/generate-notes",
            "-f", f"tag_name={tag}", "-f", f"target_commitish={target}", "-f", f"previous_tag_name={previous}",
        )
    )["body"]  # fmt: skip
    pulls = [
        (m["title"], m["url"])
        for line in generated.splitlines()
        if (m := PR_LINE.match(line.strip()))
    ]
    contributors = ""
    if (start := generated.find("## New Contributors")) != -1:
        contributors = generated[start:].split("**Full Changelog**")[0].strip()
    full = re.search(r"^\*\*Full Changelog\*\*: \S+$", generated, re.MULTILINE)

    # Commits on main's first-parent line that no merged pull request brought in.
    # Merge commits are the PRs above; a squash merge ends in "(#N)".
    log = run(
        "git",
        "log",
        "--reverse",
        "--first-parent",
        "--no-merges",
        "--format=%H%x09%s",
        f"{previous}..{target}",
    )
    commits = []
    for line in log.splitlines():
        sha, subject = line.split("\t", 1)
        if not re.fullmatch(r"Prepare v\S+ release", subject) and not re.search(
            r"\(#\d+\)$", subject
        ):
            commits.append((sha, subject))
    return Changes(
        previous, pulls, commits, contributors, full.group(0) if full else ""
    )


def notes_section(changes: Changes) -> str:
    lines = [NOTES_START, "## What's Changed", ""]
    if changes.pulls:
        lines += (
            ["### Pull requests", ""]
            + [f"* {title} in {url}" for title, url in changes.pulls]
            + [""]
        )
    if changes.commits:
        lines += ["### Commits", ""]
        lines += [
            f"* {subject} ([`{sha[:7]}`](https://github.com/{REPO}/commit/{sha}))"
            for sha, subject in changes.commits
        ]
        lines.append("")
    if changes.contributors:
        lines += [
            changes.contributors.replace("## New Contributors", "### New contributors"),
            "",
        ]
    if changes.full_changelog:
        lines += [changes.full_changelog, ""]
    lines.append(NOTES_END)
    return "\n".join(lines)


def with_notes(body: str, section: str) -> str:
    """Put the section above dist's install instructions and the desktop section, replacing an old one."""
    body = re.sub(
        rf"\n*{re.escape(NOTES_START)}.*?{re.escape(NOTES_END)}\n*",
        "\n\n",
        body,
        flags=re.DOTALL,
    ).strip("\n")
    anchors = [
        i for i in (body.find("\n## Install "), body.find(DESKTOP_MARKER)) if i != -1
    ]
    at = min(anchors) if anchors else len(body)
    return f"{body[:at].rstrip()}\n\n{section}\n\n{body[at:].lstrip()}".rstrip() + "\n"


def sentence(text: str) -> str:
    text = text.strip()
    return text if text.endswith((".", "!", "?")) else f"{text}."


def site_text(changes: Changes) -> tuple[str, str]:
    items = changes.items()
    shown = [sentence(item) for item in items[:5]]
    if len(items) > 5:
        shown.append(f"And {len(items) - 5} more changes.")
    return sentence(items[0]), " ".join(shown)


def html_escape(text: str) -> str:
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def current_version() -> str:
    match = re.search(r'(?m)^version = "([^"]+)"', (ROOT / "Cargo.toml").read_text())
    if not match:
        fail("no version in Cargo.toml")
    return match.group(1)


def replace_once(text: str, pattern: str, repl, what: str, flags: int = 0) -> str:
    new, count = re.subn(pattern, repl, text, count=1, flags=flags)
    if count != 1:
        fail(f"could not find {what}")
    return new


def bump_cargo(old: str, new: str) -> None:
    path = ROOT / "Cargo.toml"
    path.write_text(
        replace_once(
            path.read_text(),
            rf'(?m)^version = "{re.escape(old)}"$',
            f'version = "{new}"',
            "the Cargo.toml version",
        )
    )
    for lock in LOCKFILES:
        lock.write_text(
            replace_once(
                lock.read_text(),
                rf'(name = "model-router"\nversion = )"{re.escape(old)}"',
                rf'\g<1>"{new}"',
                f"model-router {old} in {lock.relative_to(ROOT)}",
            )
        )


def bump_desktop(new: str) -> None:
    """Set the desktop app's own versions, so local builds report the release."""
    desktop = ROOT / "desktop"
    targets = [
        (desktop / "src-tauri" / "tauri.conf.json", r'(?m)^(  "version": )"[^"]+"'),
        (desktop / "package.json", r'(?m)^(  "version": )"[^"]+"'),
        (desktop / "src-tauri" / "Cargo.toml", r'(?m)^(version = )"[^"]+"'),
        (desktop / "crates" / "desktop-core" / "Cargo.toml", r'(?m)^(version = )"[^"]+"'),
        (desktop / "Cargo.lock", r'(name = "model-router-desktop"\nversion = )"[^"]+"'),
        (desktop / "Cargo.lock", r'(name = "desktop-core"\nversion = )"[^"]+"'),
    ]  # fmt: skip
    for path, pattern in targets:
        path.write_text(
            replace_once(
                path.read_text(),
                pattern,
                rf'\g<1>"{new}"',
                f"the version in {path.relative_to(ROOT)}",
            )
        )


def move_changelog(version: str, date: dt.date) -> None:
    path = ROOT / "CHANGELOG.md"
    text = path.read_text()
    unreleased = re.search(r"(?ms)^## \[Unreleased\]\n(.*?)(?=^## \[)", text)
    if not unreleased or not unreleased.group(1).strip():
        fail("CHANGELOG.md has nothing under ## [Unreleased]")
    text = text.replace(
        "## [Unreleased]\n",
        f"## [Unreleased]\n\n## [{version}] - {date.isoformat()}\n",
        1,
    )
    link = re.search(
        rf"(?m)^\[Unreleased\]: https://github\.com/{REPO}/compare/(v\S+?)\.\.\.HEAD$",
        text,
    )
    if not link:
        fail("CHANGELOG.md has no [Unreleased] compare link")
    text = text.replace(
        link.group(0),
        f"[Unreleased]: https://github.com/{REPO}/compare/v{version}...HEAD\n"
        f"[{version}]: https://github.com/{REPO}/compare/{link.group(1)}...v{version}",
        1,
    )
    path.write_text(text)


def update_site(version: str, date: dt.date, headline: str, notes: str) -> None:
    path = ROOT / "site" / "index.html"
    text = path.read_text()
    text = replace_once(
        text,
        r'(<a class="rel" href="[^"]*"><b>)[^<]*(</b><span>)[^<]*(</span><em>Release notes</em></a>)',
        lambda m: f"{m.group(1)}{version}{m.group(2)}{headline}{m.group(3)}",
        "the release lede in site/index.html",
    )
    day = f"{date.day} {date.strftime('%B %Y')}"
    entry = f'<li><div class="v">{version}<span>{day}</span></div><p>{notes}</p></li>'
    text = replace_once(
        text,
        r'(<ol class="releases">\n)(\s*)',
        lambda m: f"{m.group(1)}{m.group(2)}{entry}\n{m.group(2)}",
        "the release list in site/index.html",
    )
    text = replace_once(
        text,
        r"Model Router \S+\. MIT",
        f"Model Router {version}. MIT",
        "the footer version in site/index.html",
    )
    # The desktop DMG's name carries the version, so its links can't use
    # releases/latest. desktop-release.yml attaches it after the tag publishes.
    text, links = re.subn(
        r"releases/download/v[^/\"]+/model-router-desktop-[^\"/]+?-macos-universal\.dmg",
        f"releases/download/v{version}/model-router-desktop-{version}-macos-universal.dmg",
        text,
    )
    text, labels = re.subn(
        r'(<span class="dmg-v">)[^<]*(</span>)', rf"\g<1>{version}\g<2>", text
    )
    if not links or not labels:
        fail("could not find the desktop download in site/index.html")
    path.write_text(text)


def confirm(question: str) -> bool:
    return input(f"{question} [y/N] ").strip().lower().startswith("y")


def print_changes(changes: Changes) -> None:
    print(
        f"Changes since {changes.previous}: {len(changes.pulls)} pull request(s), {len(changes.commits)} commit(s)"
    )
    for title, url in changes.pulls:
        print(f"  PR  {title} ({url.rsplit('/', 1)[-1]})")
    for sha, subject in changes.commits:
        print(f"  {sha[:7]} {subject}")


def write_notes(tag: str, changes: Changes) -> None:
    body = run(
        "gh", "release", "view", tag, "--repo", REPO, "--json", "body", "--jq", ".body"
    )
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as handle:
        handle.write(with_notes(body, notes_section(changes)))
    run("gh", "release", "edit", tag, "--repo", REPO, "--notes-file", handle.name)
    Path(handle.name).unlink()
    print(f"Added What's Changed to https://github.com/{REPO}/releases/tag/{tag}")


def wait_for_release(tag: str, minutes: int) -> bool:
    print(
        f"Waiting up to {minutes} min for dist to publish {tag} (Ctrl-C to stop; `notes` adds them later)",
        end="",
        flush=True,
    )
    deadline = time.monotonic() + minutes * 60
    while time.monotonic() < deadline:
        if (
            subprocess.run(
                ["gh", "release", "view", tag, "--repo", REPO],
                check=False,
                capture_output=True,
            ).returncode
            == 0
        ):
            print(" published.")
            return True
        print(".", end="", flush=True)
        time.sleep(30)
    print(" timed out.")
    return False


def prepare(args: argparse.Namespace) -> None:
    version: str = args.version
    tag = f"v{version}"
    stable = "-" not in version
    kind = "release" if stable else "prerelease"
    old = current_version()
    if old == version:
        fail(f"Cargo.toml is already at {version}")

    if run("git", "branch", "--show-current") != "main":
        fail("check out main first")
    if run("git", "status", "--porcelain"):
        fail("the worktree has uncommitted changes")
    run("git", "fetch", "--quiet", "--tags", "origin", "main")
    head = run("git", "rev-parse", "HEAD")
    if head != run("git", "rev-parse", "origin/main"):
        fail("main differs from origin/main; pull or push first")
    if run("git", "tag", "--list", tag) or run(
        "git", "ls-remote", "--tags", "origin", f"refs/tags/{tag}"
    ):
        fail(f"{tag} already exists")
    previous = previous_tag(version)
    if not previous:
        fail(f"no earlier tag to list changes from for {tag}")

    changes = collect_changes(tag, previous, head)
    if not changes.items():
        fail(f"nothing changed since {previous}")
    print_changes(changes)

    date = args.date or dt.date.today()
    try:
        bump_cargo(old, version)
        bump_desktop(version)
        if stable:
            headline, notes = site_text(changes)
            headline = args.headline or html_escape(headline)
            notes = args.notes or html_escape(notes)
            print(f"Site headline: {headline}\nSite notes:    {notes}")
            move_changelog(version, date)
            update_site(version, date, headline, notes)
        # Both lockfiles must still satisfy --locked, as CI and the release builds run.
        run("cargo", "metadata", "--locked", "--format-version", "1")
        run(
            "cargo",
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--manifest-path",
            "desktop/Cargo.toml",
        )
        print(run("git", "diff", "--stat"))
        if not args.yes and not confirm(f"Commit and tag {tag} ({kind})?"):
            fail("stopped")
    except (SystemExit, KeyboardInterrupt):
        run("git", "checkout", "--", ".")  # the worktree was clean before
        print("Changes reverted.")
        raise

    run("git", "commit", "--quiet", "--all", "--message", f"Prepare {tag} release")
    run("git", "tag", "--annotate", tag, "--message", tag)
    print(
        f"Committed and tagged {tag}: {run('git', 'log', '-1', '--format=%h %an <%ae>')}"
    )

    later = (
        f"When ready: git push origin main {tag} && scripts/release.py notes {version}"
    )
    if args.no_push or (
        not args.yes and not confirm(f"Push main and {tag}? This publishes the {kind}.")
    ):
        print(f"Not pushed. {later}")
        return
    run("git", "push", "--quiet", "origin", "main", capture=False)
    run("git", "push", "--quiet", "origin", tag, capture=False)
    print(f"Pushed. CLI: https://github.com/{REPO}/actions/workflows/release.yml")
    print(
        f"Desktop (after the CLI release): https://github.com/{REPO}/actions/workflows/desktop-release.yml"
    )
    if args.no_wait or not wait_for_release(tag, args.wait_minutes):
        print(
            f"Add the notes once the release is published: scripts/release.py notes {version}"
        )
    else:
        write_notes(tag, changes)
    print(f"When the desktop workflow finishes: scripts/release.py verify {version}")


def notes(args: argparse.Namespace) -> None:
    tag = f"v{args.version}"
    run("git", "fetch", "--quiet", "--tags", "origin")
    target = run("git", "rev-list", "-n", "1", tag, check=False)
    if not target:
        fail(f"no tag {tag}")
    previous = args.since or previous_tag(args.version)
    if not previous:
        fail(f"no earlier tag to list changes from for {tag}")
    changes = collect_changes(tag, previous, target)
    if args.print:
        print(notes_section(changes))
        return
    print_changes(changes)
    write_notes(tag, changes)


def verify(args: argparse.Namespace) -> None:
    tag = f"v{args.version}"
    release = json.loads(
        run("gh", "release", "view", tag, "--repo", REPO, "--json", "assets,body")
    )
    names = [asset["name"] for asset in release["assets"]]
    problems: list[str] = []

    cli = [
        name
        for name in names
        if name.startswith("model-router-") and name.endswith(".tar.xz")
    ]
    print(f"CLI archives: {len(cli)}")
    if not cli:
        problems.append("no CLI archives (release.yml)")
    if NOTES_START not in release["body"]:
        problems.append(
            f"no What's Changed section (scripts/release.py notes {args.version})"
        )

    dmg = f"model-router-desktop-{args.version}-macos-universal.dmg"
    if dmg not in names or f"{dmg}.sha256" not in names:
        problems.append(f"no {dmg} (+ .sha256) yet")
        runs = run(
            "gh", "run", "list", "--repo", REPO, "--workflow", "desktop-release.yml", "--limit", "3",
            "--json", "status,conclusion,url", "--jq", '.[] | "  \\(.status) \\(.conclusion) \\(.url)"',
            check=False,
        )  # fmt: skip
        print("Desktop release runs:\n" + (runs or "  none"))
    else:
        signed = "Signed with a Developer ID and notarized" in release["body"]
        print(
            f"Desktop DMG: {dmg} ({'notarized' if signed else 'ad-hoc signed, not notarized'})"
        )
        if not signed:
            problems.append(
                "the DMG is not notarized (signing secrets missing when it was built?)"
            )
        with tempfile.TemporaryDirectory() as tmp:
            run(
                "gh",
                "release",
                "download",
                tag,
                "--repo",
                REPO,
                "--dir",
                tmp,
                "--pattern",
                dmg,
                "--pattern",
                f"{dmg}.sha256",
            )
            path = Path(tmp) / dmg
            expected = (Path(tmp) / f"{dmg}.sha256").read_text().split()[0]
            actual = hashlib.sha256(path.read_bytes()).hexdigest()
            print(f"SHA-256: {'ok' if actual == expected else 'MISMATCH'}")
            if actual != expected:
                problems.append("the DMG does not match its .sha256")
            if platform.system() == "Darwin":
                problems += gatekeeper(path)
            else:
                print(
                    "Gatekeeper: skipped (run verify on a Mac to check the signature)"
                )

    # Installed apps poll releases/latest/download/latest.json, which skips
    # prereleases, so only a stable release needs the feed.
    if "-" not in args.version:
        archive = f"model-router-desktop-{args.version}-macos-universal.app.tar.gz"
        missing = [
            name
            for name in ("latest.json", archive, f"{archive}.sig")
            if name not in names
        ]
        if missing:
            problems.append(f"no updater feed: missing {', '.join(missing)}")
        else:
            with tempfile.TemporaryDirectory() as tmp:
                run(
                    "gh", "release", "download", tag, "--repo", REPO,
                    "--dir", tmp, "--pattern", "latest.json",
                )  # fmt: skip
                feed = json.loads((Path(tmp) / "latest.json").read_text())
            urls = {p.get("url") for p in feed.get("platforms", {}).values()}
            expected_url = (
                f"https://github.com/{REPO}/releases/download/{tag}/{archive}"
            )
            ok = feed.get("version") == args.version and urls == {expected_url}
            print(
                f"Updater feed: {'ok' if ok else 'WRONG'} ({feed.get('version')}, "
                f"{', '.join(sorted(feed.get('platforms', {})))})"
            )
            if not ok:
                problems.append(f"latest.json does not point at {archive}")

    if problems:
        sys.exit("\n".join(["FAILED:"] + [f"  - {p}" for p in problems]))
    print(f"{tag} looks good.")


def gatekeeper(dmg: Path) -> list[str]:
    problems: list[str] = []
    checks = [
        ("DMG stapled", ["xcrun", "stapler", "validate", str(dmg)]),
        (
            "DMG accepted",
            [
                "spctl",
                "--assess",
                "--type",
                "open",
                "--context",
                "context:primary-signature",
                "-vv",
                str(dmg),
            ],
        ),
    ]
    with tempfile.TemporaryDirectory() as mount:
        run(
            "hdiutil",
            "attach",
            "-nobrowse",
            "-readonly",
            "-mountpoint",
            mount,
            str(dmg),
        )
        try:
            app = next(Path(mount).glob("*.app"), None)
            if app is None:
                return ["no .app inside the DMG"]
            checks += [
                (
                    "app signature",
                    ["codesign", "--verify", "--deep", "--strict", str(app)],
                ),
                (
                    "app accepted",
                    ["spctl", "--assess", "--type", "execute", "-vv", str(app)],
                ),
            ]
            for label, argv in checks:
                ok = (
                    subprocess.run(argv, check=False, capture_output=True).returncode
                    == 0
                )
                print(f"Gatekeeper {label}: {'ok' if ok else 'FAILED'}")
                if not ok:
                    problems.append(f"{label} failed: {' '.join(argv)}")
        finally:
            run("hdiutil", "detach", "-quiet", mount, check=False)
    return problems


def main() -> None:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("prepare", help="bump, commit, tag, push, and add release notes")
    p.add_argument("version", type=version_arg)
    p.add_argument(
        "--headline", help="site lede for a stable release (default: from the changes)"
    )
    p.add_argument(
        "--notes",
        help="site release-list paragraph, HTML allowed (default: from the changes)",
    )
    p.add_argument(
        "--date", type=dt.date.fromisoformat, help="release date (default: today)"
    )
    p.add_argument(
        "--no-push", action="store_true", help="commit and tag, but don't push"
    )
    p.add_argument(
        "--no-wait", action="store_true", help="don't wait to add the release notes"
    )
    p.add_argument(
        "--wait-minutes",
        type=int,
        default=45,
        help="how long to wait for dist (default: 45)",
    )
    p.add_argument(
        "--yes", action="store_true", help="don't ask before committing and pushing"
    )
    p.set_defaults(func=prepare)
    n = sub.add_parser(
        "notes", help="(re)write a published release's What's Changed section"
    )
    n.add_argument("version", type=version_arg)
    n.add_argument("--since", help="previous tag (default: as prepare picks it)")
    n.add_argument(
        "--print",
        action="store_true",
        help="print the section instead of editing the release",
    )
    n.set_defaults(func=notes)
    v = sub.add_parser("verify", help="check a published release's assets")
    v.add_argument("version", type=version_arg)
    v.set_defaults(func=verify)
    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
