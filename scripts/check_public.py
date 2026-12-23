"""Check outgoing history, release notes and packaged Windows files without logging matches."""
import argparse
import re
import subprocess
from pathlib import Path

BASE = "9bb0478814a0a2dae2dd2558a6ae56683abc7cdd"
OWNER = "asuno <112067832+asunoaim@users.noreply.github.com>"
BOT = "GitHub <noreply@github.com>"
HOME = re.compile(
    rb"(?:[a-z]:[/\\]+users[/\\]+|/(?:home|users)/)(?!runneradmin[/\\])"
    rb"|file:/{3}[a-z]:/|onedrive\s+-\s+|(?:desktop|laptop)-[a-z0-9]{7}\b", re.I
)
EMAIL = re.compile(rb"[\w.+-]+@(?![0-9]+x\.png\b)(?!(?:users\.noreply\.github\.com|github\.com|anthropic\.com)\b)"
                   rb"[\w.-]+\.[a-z]{2,}\b", re.I)
SECRET = re.compile(rb"-----BEGIN (?:[A-Z]+ )?PRIVATE KEY-----|gh[pousr]_[\w]{30,}|github_pat_\w{40,}")


def git(*args):
    return subprocess.check_output(["git", *args])


def check(data, label, binary=False, private=None):
    if binary:
        data = data.replace(b"\0", b"")
    if (HOME.search(data) or SECRET.search(data) or (not binary and EMAIL.search(data))
            or (private and private.search(data))):
        raise SystemExit(f"Review private information in {label}. Match hidden.")


def notes(version, text):
    blocks = text.strip().split("\n\n")
    bullets = blocks[-2].splitlines() if len(blocks) > 1 else []
    if not (4 <= len(blocks) <= 5 and blocks[0].startswith(f"## shrink {version}: ")
            and 2 <= sum(len(b.splitlines()) for b in blocks[1:-2]) <= 3
            and 5 <= len(bullets) <= 8 and all(b.startswith("- ") for b in bullets)
            and len(blocks[-1].splitlines()) == 1 and not blocks[-1].startswith("- ")
            and not re.search(r"\b(?:discord|ffmpeg|tauri|github|steam|obs|nvidia)\b",
                              re.sub(r"\]\(https://[^)]+\)", "]", text), re.I)):
        raise SystemExit(f"Review {version} against docs/releases/STYLE.md.")


def repository(ref):
    tip = git("rev-parse", "--verify", ref + "^{commit}").decode().strip()
    if subprocess.call(["git", "merge-base", "--is-ancestor", BASE, tip]):
        raise SystemExit("Use the current main history and a full checkout.")
    private_file = Path(git("rev-parse", "--git-common-dir").decode().strip()) / "private-pattern"
    private = re.compile(private_file.read_bytes().strip(), re.I) if private_file.exists() else None
    span = f"{BASE}..{tip}"
    for line in git("log", "--format=%an <%ae>%x09%cn <%ce>", span).decode().splitlines():
        if line not in {f"{OWNER}\t{OWNER}", f"{OWNER}\t{BOT}", f"{BOT}\t{BOT}"}:
            raise SystemExit("Unexpected author or committer. Check the public Git identity.")
    check(git("log", "--format=%B", span), "commit messages", private=private)
    reviewed = set(Path("scripts/reviewed-images.txt").read_text().splitlines())
    # Include files that were added and deleted within a single push.
    objects = git("rev-list", "--objects", span).splitlines()
    for entry in objects:
        oid, _, path = entry.partition(b" ")
        if not path or git("cat-file", "-t", oid.decode()).strip() != b"blob":
            continue
        check(path, "a filename", private=private)
        data = git("cat-file", "blob", oid.decode())
        if b"\0" in data or path.lower().endswith((b".svg", b".png", b".jpg", b".webp")):
            if entry.decode() not in reviewed:
                raise SystemExit("Inspect new media and record its Git blob ID and path in scripts/reviewed-images.txt.")
        else:
            check(data, "a tracked file (" + oid[:8].decode() + ")", private=private)
    for path in Path("docs/releases").glob("[0-9]*.md"):
        notes(path.stem, path.read_text(encoding="utf-8"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", nargs="+", type=Path)
    parser.add_argument("--ref", default="HEAD")
    args = parser.parse_args()
    if args.binary:
        for path in args.binary:
            if path.stat().st_size == 0:
                raise SystemExit("Empty installer or payload.")
            check(path.read_bytes(), "release package", binary=True)
    else:
        repository(args.ref)
