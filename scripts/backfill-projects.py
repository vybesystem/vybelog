#!/usr/bin/env python3
"""List, per project, the graph nodes its Claude Code sessions wrote.

For a graph that predates projects. Nodes written then were produced by runs
with no project, so a scoped read cannot see them. Claude Code keeps every
session's transcript, and a transcript records both where the session ran and
the id each `remember` call returned, which is enough to say which project
wrote which node.

This only reads transcripts and writes id lists. Nothing here touches the
graph; applying a list is a separate, deliberate step:

    vybelog tag-project --project <name> --ids-file <out>/<name>.ids --dry-run
    vybelog tag-project --project <name> --ids-file <out>/<name>.ids

Usage: backfill-projects.py OUT_DIR [TRANSCRIPTS_DIR]
"""

import collections
import json
import os
import pathlib
import re
import subprocess
import sys

VYBELOG = os.environ.get("VYBELOG_BIN", os.path.expanduser("~/.local/bin/vybelog"))
NODE_ID = re.compile(r"^((?:clm|dec|qst|art)-[0-9a-f]{12})\b")


def project_name(directory):
    """The project a directory maps to, by the one rule `vybelog` also uses."""
    try:
        out = subprocess.run(
            [VYBELOG, "project-name", directory], capture_output=True, text=True, check=True
        )
        return out.stdout.strip() or None
    except (OSError, subprocess.CalledProcessError):
        return None


def text_of(content):
    if isinstance(content, str):
        return content
    return " ".join(b.get("text", "") for b in content or [] if isinstance(b, dict))


def scan(folder):
    """The directories a project folder's sessions ran in, and the ids they wrote."""
    cwds, ids, pending = collections.Counter(), set(), set()
    for path in folder.rglob("*.jsonl"):
        with open(path, errors="replace") as lines:
            for line in lines:
                if '"cwd"' not in line and "vybelog" not in line and "tool_result" not in line:
                    continue
                try:
                    entry = json.loads(line)
                except ValueError:
                    continue
                if entry.get("cwd"):
                    cwds[entry["cwd"]] += 1
                content = (entry.get("message") or {}).get("content")
                if not isinstance(content, list):
                    continue
                for block in content:
                    if not isinstance(block, dict):
                        continue
                    if block.get("type") == "tool_use" and str(block.get("name", "")).endswith(
                        "vybelog__remember"
                    ):
                        pending.add(block.get("id"))
                    elif block.get("type") == "tool_result" and block.get("tool_use_id") in pending:
                        pending.discard(block["tool_use_id"])
                        match = NODE_ID.match(text_of(block.get("content")).strip())
                        if match and not block.get("is_error"):
                            ids.add(match.group(1))
    return cwds, ids


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    out = pathlib.Path(sys.argv[1])
    transcripts = pathlib.Path(
        sys.argv[2] if len(sys.argv) > 2 else os.path.expanduser("~/.claude/projects")
    )
    out.mkdir(parents=True, exist_ok=True)

    by_project = collections.defaultdict(set)
    for folder in sorted(p for p in transcripts.iterdir() if p.is_dir()):
        cwds, ids = scan(folder)
        if not ids:
            continue
        # A session may wander into subdirectories; the project is the
        # shortest directory any of its sessions ran in.
        root = min(cwds, key=len) if cwds else None
        name = project_name(root) if root else None
        if not name:
            print(f"skipped {folder.name}: {len(ids)} ids, but no usable directory", file=sys.stderr)
            continue
        by_project[name] |= ids
        print(f"{folder.name}: {len(ids)} nodes written from {root} -> project {name}")

    seen = collections.Counter(i for ids in by_project.values() for i in ids)
    shared = sum(1 for n in seen.values() if n > 1)
    for name, ids in sorted(by_project.items()):
        path = out / f"{name}.ids"
        path.write_text("".join(f"{i}\n" for i in sorted(ids)))
        print(f"wrote {path} ({len(ids)} ids)")
    print(f"{len(seen)} distinct nodes; {shared} written by more than one project (they join each)")


if __name__ == "__main__":
    main()
