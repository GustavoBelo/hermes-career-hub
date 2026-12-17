#!/usr/bin/env python3
"""Fail CI if personal paths, tailnet domains, emails, secrets, or forbidden names
appear in tracked files of the public repository."""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

FORBIDDEN = [
    (r"/home/belo\b", "personal Linux home path"),
    (r"/Users/belo\b", "personal macOS home path"),
    (r"\.tail[a-z0-9]+\.ts\.net", "private tailnet hostname"),
    (r"100\.(?:6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.\d+\.\d+", "tailnet IP (use 192.0.2.x or example.ts.net in docs)"),
    (r"gen-lang-client-\d+", "personal GCP project ID"),
    (r"gustavobelo28@", "personal email"),
    (r"hefesto\.belo@", "personal mailbox"),
    (r"AIza[0-9A-Za-z_-]{30,}", "Google API key"),
    (r"sk-[A-Za-z0-9]{20,}", "API secret key"),
    (r"BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY", "private key material"),
    (r"\b(?:hefesto|emily|baruque|popcom|portobank)\b", "private household agent/company name"),
]

SKIP_PATHS = {"scripts/check_public_hygiene.py", "LICENSE", "NOTICE"}


def main() -> int:
    files = subprocess.check_output(["git", "ls-files"], text=True).splitlines()
    hits = []
    for rel in files:
        if rel in SKIP_PATHS or rel.endswith((".png", ".jpg", ".ico", ".woff2", ".lock")):
            continue
        p = Path(rel)
        if not p.is_file():
            continue
        txt = p.read_text(encoding="utf-8", errors="ignore")
        for lineno, line in enumerate(txt.splitlines(), 1):
            for pat, reason in FORBIDDEN:
                if re.search(pat, line, re.I):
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
