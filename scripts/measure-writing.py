#!/usr/bin/env python3
"""Measure how agents write the text a person reads in vybelog's interfaces.

Four kinds of text are read by a person in a line or two:
  - a question's text (the Inbox, the band, a toast: someone must answer it);
  - an owed item's text (the Owed view, often weeks later);
  - a handoff's next step (the line the interfaces show, picked as the shared
    nextStep() picks it: the first line of a `## next` section, else a labelled
    line, "Next:", "very next action:" and the like);
  - the first line of any claim, decision or question (list rows, cards and
    toasts cut a node to one line).

Nodes brought in by `vybelog owed import` are counted: agents wrote that
register's rows, into a Markdown file. Their written time is the import's, so a
window of days takes all of them in. --without-imports leaves them out.

The limits are ASD-STE100's: a descriptive sentence at most 25 words (a
question's ask, a node's first sentence), a procedural one at most 20 (a
handoff's next step, an owed item: each says what to do).

This reads the graph and changes nothing: SELECTs through the `dolt` client.
Run it before and after a change to how agents are asked to write, and compare.

  scripts/measure-writing.py                  # the last 30 days, every project
  scripts/measure-writing.py --since 0        # everything
  scripts/measure-writing.py --project p --examples 5
  scripts/measure-writing.py --json > baseline.json
"""

import argparse
import json
import os
import re
import statistics
import subprocess
import sys
from datetime import datetime, timedelta, timezone
from urllib.parse import urlparse

DESCRIPTIVE = 25  # words: ASD-STE100's most for a descriptive sentence
PROCEDURAL = 20  # words: and for a procedural one, which says what to do
ROW = 100  # characters: about what a one-line row shows before it is cut

WORD = re.compile(r"\S+")
# The shared nextStep() of harnesses/shared/src/model/text.ts, which the interfaces use:
# a `## next` section's first line (docs/06 §2.4), else a labelled line.
NEXT = re.compile(r"(?:very\s+)?next(?:\s+(?:action|step))?\s*(?:is|:|—|-)\s*(.+)", re.I)
HEADING = re.compile(r"^##[ \t]+next[ \t]*$", re.I)
BULLET = re.compile(r"^(?:[-*+]|\d+[.)])\s+")
# A question that says what its asker will do without an answer, or which option it favours.
DEFAULT = re.compile(
    r"\b(default|recommend\w*|I'll|I will|I'd|unless|otherwise|propos\w+|prefer\w*|lean(?:ing)?|"
    r"go(?:ing)? with|carry(?:ing)? on with|my (?:pick|choice|plan))\b",
    re.I,
)
SENTENCE_END = re.compile(r"(?<=[.!?])\s+(?=\S)")


def words(text):
    return len(WORD.findall(text))


def first_line(text):
    return next((line.strip() for line in text.splitlines() if line.strip()), "")


def sentences(text):
    return len([s for s in SENTENCE_END.split(text.strip()) if s])


def next_step(text):
    """The handoff's next step and where it was found: ("section" | "label", line), or (None, None)."""
    lines = [line.rstrip("\r") for line in text.split("\n")]
    at = next((i for i, line in enumerate(lines) if HEADING.match(line)), None)
    if at is not None:
        for line in lines[at + 1 :]:
            if line.startswith("##") and line[2:3] in (" ", "\t"):
                break
            found = BULLET.sub("", line.strip())
            if found:
                return "section", found
    m = NEXT.search(text)
    return ("label", m.group(1).strip()) if m else (None, None)


def first_sentence(text):
    """The first sentence of the first line: what a reader meets before anything else."""
    return SENTENCE_END.split(first_line(text))[0]


def query(args, sql):
    url = urlparse(args.dolt_url)
    cmd = [
        "dolt", "--host", url.hostname or "127.0.0.1", "--port", str(url.port or 3399),
        "--user", url.username or "root", "--password", url.password or "", "--no-tls",
        "--use-db", (url.path or "/vybelog").lstrip("/"), "sql", "-r", "json", "-q", sql,
    ]
    out = subprocess.run(cmd, capture_output=True, text=True)
    if out.returncode != 0:
        sys.exit(f"measure-writing: the graph did not answer: {out.stderr.strip()}")
    return json.loads(out.stdout or '{"rows": []}').get("rows", [])


def kept(rows, args, cutoff):
    seen, out = set(), []
    for r in rows:
        if r["id"] in seen or not r.get("text"):
            continue
        if args.project and r.get("project") != args.project:
            continue
        if cutoff and (r.get("written") or "") < cutoff:
            continue
        if args.without_imports and " import " in f" {r.get('image') or ''} ":
            continue
        seen.add(r["id"])
        out.append(r)
    return out


def share(n, of):
    return {"n": n, "of": of, "pct": round(100 * n / of) if of else None}


def measure(args):
    cutoff = None
    if args.since > 0:
        cutoff = (datetime.now(timezone.utc) - timedelta(days=args.since)).strftime("%Y-%m-%dT%H:%M:%S")
    # Each node with when it was written, its project, and the image of the run that wrote it.
    run = "LEFT JOIN edge e ON e.src_id = x.id AND e.etype = 'produced-by' LEFT JOIN run u ON u.id = e.dst_id"
    where = f"LEFT JOIN node_written w ON w.id = x.id LEFT JOIN node_project p ON p.id = x.id {run}"
    questions = kept(query(args, f"SELECT x.id, x.text, w.written, p.project, u.image FROM question x {where}"), args, cutoff)
    owed = kept(
        query(
            args,
            "SELECT x.id, x.text, w.written, r.project, r.n, u.image FROM register_id r JOIN claim x ON x.id = r.node_id "
            f"LEFT JOIN node_written w ON w.id = x.id {run} WHERE r.prefix = 'OW'",
        ),
        args,
        cutoff,
    )
    handoffs = kept(
        query(
            args,
            f"SELECT x.id, x.text, t.written, t.project, u.image FROM node_track t JOIN claim x ON x.id = t.id {run} WHERE t.mark = 'handoff'",
        ),
        args,
        cutoff,
    )
    nodes = kept(
        query(
            args,
            f"SELECT x.id, x.text, w.written, p.project, u.image FROM claim x {where} UNION ALL "
            f"SELECT x.id, x.text, w.written, p.project, u.image FROM decision x {where} UNION ALL "
            f"SELECT x.id, x.text, w.written, p.project, u.image FROM question x {where}",
        ),
        args,
        cutoff,
    )

    q_words = [words(r["text"]) for r in questions]
    o_words = [words(r["text"]) for r in owed]
    nexts = [(r, *next_step(r["text"])) for r in handoffs]
    labelled = [(r, line) for r, how, line in nexts if how]
    firsts = [(r, len(first_line(r["text"]))) for r in nodes]
    med = lambda xs: statistics.median(xs) if xs else None  # noqa: E731

    report = {
        "window": {"since_days": args.since, "from": cutoff, "project": args.project, "without_imports": args.without_imports},
        "questions": {
            "count": len(questions),
            "median_words": med(q_words),
            "over_25_words": share(sum(w > DESCRIPTIVE for w in q_words), len(questions)),
            "first_sentence_over_25_words": share(sum(words(first_sentence(r["text"])) > DESCRIPTIVE for r in questions), len(questions)),
            "more_than_one_question": share(sum(r["text"].count("?") > 1 for r in questions), len(questions)),
            "names_a_default": share(sum(bool(DEFAULT.search(r["text"])) for r in questions), len(questions)),
        },
        "owed": {
            "count": len(owed),
            "median_words": med(o_words),
            "over_20_words": share(sum(w > PROCEDURAL for w in o_words), len(owed)),
            "first_sentence_over_20_words": share(sum(words(first_sentence(r["text"])) > PROCEDURAL for r in owed), len(owed)),
            "first_sentence_median_words": med([words(first_sentence(r["text"])) for r in owed]),
            "more_than_one_sentence": share(sum(sentences(r["text"]) > 1 for r in owed), len(owed)),
        },
        "handoffs": {
            "count": len(handoffs),
            "next_step_found": share(len(labelled), len(handoffs)),
            "under_a_next_line": share(sum(how == "section" for _, how, _ in nexts), len(handoffs)),
            "next_step_over_20_words": share(sum(words(line) > PROCEDURAL for _, line in labelled), len(labelled)),
            "next_step_median_words": med([words(line) for _, line in labelled]),
        },
        "first_lines": {
            "count": len(nodes),
            "median_chars": med([n for _, n in firsts]),
            "over_100_chars": share(sum(n > ROW for _, n in firsts), len(nodes)),
            "over_200_chars": share(sum(n > 2 * ROW for _, n in firsts), len(nodes)),
            "first_sentence_over_25_words": share(sum(words(first_sentence(r["text"])) > DESCRIPTIVE for r in nodes), len(nodes)),
            "first_sentence_median_words": med([words(first_sentence(r["text"])) for r in nodes]),
        },
    }
    if args.examples:
        longest = lambda rows, key: [r["id"] for r in sorted(rows, key=key, reverse=True)[: args.examples]]  # noqa: E731
        report["examples"] = {
            "longest_questions": longest(questions, lambda r: words(r["text"])),
            "questions_without_a_default": [r["id"] for r in questions if not DEFAULT.search(r["text"])][: args.examples],
            "longest_owed": longest(owed, lambda r: words(r["text"])),
            "handoffs_without_a_next_step": [r["id"] for r, how, _ in nexts if not how][: args.examples],
            "longest_first_lines": longest(nodes, lambda r: len(first_line(r["text"]))),
        }
    return report


def pct(s):
    return f"{s['pct']}% ({s['n']} of {s['of']})" if s["of"] else "none to measure"


def text_report(r):
    w = r["window"]
    span = f"since {w['from'][:10]} ({w['since_days']} days)" if w["from"] else "all time"
    scope = f"project {w['project']}" if w["project"] else "every project"
    imports = "imports left out" if w["without_imports"] else "imports counted"
    out = [f"vybelog writing, nodes written {span}, {scope}, {imports}", ""]
    q, o, h, f = r["questions"], r["owed"], r["handoffs"], r["first_lines"]
    out += [
        f"questions: {q['count']}, median {q['median_words']} words",
        f"  over 25 words           {pct(q['over_25_words'])}",
        f"  first sentence over 25  {pct(q['first_sentence_over_25_words'])}",
        f"  more than one question  {pct(q['more_than_one_question'])}",
        f"  names a default         {pct(q['names_a_default'])}",
        f"owed items: {o['count']}, median {o['median_words']} words",
        f"  over 20 words           {pct(o['over_20_words'])}",
        f"  first sentence over 20  {pct(o['first_sentence_over_20_words'])} (median {o['first_sentence_median_words']} words)",
        f"  more than one sentence  {pct(o['more_than_one_sentence'])}",
        f"handoffs: {h['count']}",
        f"  a next step found       {pct(h['next_step_found'])}",
        f"  under a ## next line    {pct(h['under_a_next_line'])}",
        f"  that line over 20 words {pct(h['next_step_over_20_words'])} (median {h['next_step_median_words']} words)",
        f"first lines of claims, decisions and questions: {f['count']}, median {f['median_chars']} characters",
        f"  over 100 characters     {pct(f['over_100_chars'])}",
        f"  over 200 characters     {pct(f['over_200_chars'])}",
        f"  first sentence over 25  {pct(f['first_sentence_over_25_words'])} (median {f['first_sentence_median_words']} words)",
    ]
    for name, ids in r.get("examples", {}).items():
        out.append(f"{name.replace('_', ' ')}: {' '.join(ids) or 'none'}")
    return "\n".join(out)


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--dolt-url", default=os.environ.get("VYBELOG_DOLT_URL", "mysql://root@127.0.0.1:3399/vybelog"))
    p.add_argument("--since", type=int, default=30, help="days back; 0 for all time (default 30)")
    p.add_argument("--project", help="one project only")
    p.add_argument("--examples", type=int, default=0, help="name this many node ids for each finding")
    p.add_argument("--without-imports", action="store_true", help="leave out the nodes `vybelog owed import` brought in")
    p.add_argument("--json", action="store_true", help="the numbers as JSON, to keep and compare")
    args = p.parse_args()
    r = measure(args)
    print(json.dumps(r, indent=1) if args.json else text_report(r))


if __name__ == "__main__":
    main()
