#!/usr/bin/env python3
"""Fail CI if personal paths, tailnet hosts, emails or secrets appear in tracked files.

Only generic checks live here so the public repository never has to name anything
private. Maintainers can add their own literals (household names, mailboxes, project
ids) without committing them: put one regex per line, optionally `regex | reason`, in
a gitignored `.hygiene-local-patterns.txt` or in the file named by the
HYGIENE_EXTRA_PATTERNS_FILE environment variable.
"""
from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

# Placeholder account names that are safe to show in docs and fixtures.
SAFE_HOME_USERS = r"(?:user|username|you|your[-_]?user|me|name|example|alice|bob|runner|ubuntu|<[^>]*>|\$\{?[A-Za-z_]+\}?)"

FORBIDDEN: list[tuple[str, str]] = [
    (rf"/home/(?!{SAFE_HOME_USERS}(?![A-Za-z0-9._-]))[A-Za-z0-9._-]+", "personal Linux home path"),
    (rf"/Users/(?!{SAFE_HOME_USERS}(?![A-Za-z0-9._-]))[A-Za-z0-9._-]+", "personal macOS home path"),
    (r"100\.(?:6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.\d+\.\d+", "tailnet IP (use 192.0.2.x or example.ts.net in docs)"),
    (r"gen-lang-client-\d+", "Google AI Studio project ID"),
    (r"[A-Za-z0-9._%+-]+@(?:gmail|googlemail|outlook|hotmail|live|yahoo|icloud|me|proton(?:mail)?|pm)\.[a-z]{2,}", "personal email address"),
    (r"AIza[0-9A-Za-z_-]{30,}", "Google API key"),
    (r"sk-[A-Za-z0-9]{20,}", "API secret key"),
    (r"gh[pousr]_[A-Za-z0-9]{30,}", "GitHub token"),
    (r"BEGIN (?:RSA |EC |OPENSSH |DSA |PGP )?PRIVATE KEY", "private key material"),
]

TS_NET = re.compile(r"[A-Za-z0-9][A-Za-z0-9.-]*\.ts\.net\b", re.I)

SKIP_PATHS = {"scripts/check_public_hygiene.py", "LICENSE", "NOTICE"}
SKIP_SUFFIXES = (".png", ".jpg", ".ico", ".woff2", ".lock")
LOCAL_PATTERNS_DEFAULT = ".hygiene-local-patterns.txt"


def load_extra_patterns() -> list[tuple[str, str]]:
    path = os.environ.get("HYGIENE_EXTRA_PATTERNS_FILE") or LOCAL_PATTERNS_DEFAULT
    p = Path(path)
    if not p.is_file():
        return []
    extra: list[tuple[str, str]] = []
    for raw in p.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        pattern, _, reason = line.partition(" | ")
        extra.append((pattern.strip(), reason.strip() or "local private pattern"))
    return extra


def scan_line(line: str, patterns: list[tuple[str, str]]) -> list[str]:
    reasons = [reason for pat, reason in patterns if re.search(pat, line, re.I)]
    for match in TS_NET.finditer(line):
        host = match.group(0).lower()
        if host != "example.ts.net" and not host.endswith(".example.ts.net"):
            reasons.append("private tailnet hostname (use example.ts.net in docs)")
    return reasons


def main() -> int:
    patterns = FORBIDDEN + load_extra_patterns()
    files = subprocess.check_output(["git", "ls-files"], text=True).splitlines()
    hits = []
    for rel in files:
        if rel in SKIP_PATHS or rel.endswith(SKIP_SUFFIXES):
            continue
        p = Path(rel)
        if not p.is_file():
            continue
        txt = p.read_text(encoding="utf-8", errors="ignore")
        for lineno, line in enumerate(txt.splitlines(), 1):
            for reason in scan_line(line, patterns):
                hits.append(f"{rel}:{lineno}: {reason}")
    if hits:
        print("Public hygiene check FAILED:", file=sys.stderr)
        for h in hits:
            print("  " + h, file=sys.stderr)
        return 1
    print(f"Public hygiene check OK ({len(files)} tracked files scanned).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
