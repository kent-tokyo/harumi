#!/usr/bin/env python3
"""Helpers shared by the real-PDF evaluation scripts.

    real-pdf-report.py provenance REPORT PROFILE
        Stamp REPORT with where and how it was produced: the harumi version and
        git commit it measured, the build profile, the host and the toolchain.

    real-pdf-report.py check-roundtrip REPORT BASELINE
        Fail (exit 1) when REPORT regresses against BASELINE: fewer matched or
        re-extracted targets, any moved/lost untouched text, object loss,
        replacement errors, render failures, or more render warnings. Every
        failing target is listed so the diff is readable in CI logs.

    real-pdf-report.py check-structure-edit REPORT
        Fail (exit 1) when harumi fails any structure edit it supports in
        REPORT, or passes fewer of an operation than lopdf or pdf_oxide, or
        when form fields could not be checked (pypdf missing).
"""
import json
import os
import pathlib
import platform
import re
import subprocess
import sys

REPO = pathlib.Path(__file__).resolve().parent.parent


def run(*cmd):
    try:
        return subprocess.run(cmd, cwd=REPO, capture_output=True, text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return None


def harumi_version():
    text = (REPO / "Cargo.toml").read_text()
    m = re.search(r'^\[package\][^\[]*?^version\s*=\s*"([^"]+)"', text, re.M | re.S)
    return m.group(1) if m else None


def provenance(path, profile):
    path = pathlib.Path(path)
    report = json.loads(path.read_text())
    dirty = run("git", "status", "--porcelain", "--untracked-files=no")
    if "backends" in report:
        report["backends"]["harumi"]["version"] = harumi_version()
    else:
        report["harumi_version"] = harumi_version()
    report["provenance"] = {
        "harumi_version": harumi_version(),
        "git_commit": run("git", "rev-parse", "HEAD"),
        "git_describe": run("git", "describe", "--tags", "--always", "--dirty"),
        "git_dirty": bool(dirty) if dirty is not None else None,
        "build_profile": profile,
        "rustc": run("rustc", "-V"),
        "host": f"{platform.system()} {platform.machine()}",
        "ci": bool(os.environ.get("CI")),
    }
    path.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")


def failing_targets(report):
    for doc in report["documents"]:
        for page in doc["pages"]:
            for strat in page["strategies"]:
                for t in strat["targets"]:
                    if t["matched"] == 0 or not t["new_text_extracted"] or t["error"] or t["missing_chars"]:
                        yield doc["file"], page["page"], strat["strategy"], t


def check_roundtrip(path, baseline_path):
    report = json.loads(pathlib.Path(path).read_text())
    base = json.loads(pathlib.Path(baseline_path).read_text())
    problems = []
    for name, s in report["summary"].items():
        b = base["summary"].get(name, {})
        for key in ("matched", "new_text_extracted", "targets"):
            if s[key] < b.get(key, 0):
                problems.append(f"{name}: {key} {s[key]} < baseline {b[key]}")
        if s["matched"] < s["targets"]:
            problems.append(f"{name}: matched {s['matched']}/{s['targets']}")
        if s["new_text_extracted"] < s["matched"]:
            problems.append(f"{name}: new text extracted {s['new_text_extracted']}/{s['matched']}")
        for key in ("untouched_moved", "untouched_lost", "pages_with_object_loss", "errors", "missing_chars"):
            if s[key] > 0:
                problems.append(f"{name}: {key} = {s[key]}")
    r, rb = report["render_summary"], base["render_summary"]
    if r["failed"] > 0:
        problems.append(f"render: {r['failed']} pages failed")
    if r["pages_with_warnings"] > rb["pages_with_warnings"]:
        problems.append(f"render: pages with warnings {r['pages_with_warnings']} > baseline {rb['pages_with_warnings']}")
    for kind, n in r["warnings_by_kind"].items():
        if n > rb["warnings_by_kind"].get(kind, 0):
            problems.append(f"render: '{kind}' on {n} pages > baseline {rb['warnings_by_kind'].get(kind, 0)}")
    for file, page, strat, t in failing_targets(report):
        problems.append(f"  {file} p{page} {strat}: {t['old']!r} -> {t['new']!r} matched={t['matched']} "
                        f"extracted={t['new_text_extracted']} missing={t['missing_chars']} error={t['error']}")
    if problems:
        print("real-PDF round-trip regressed against", baseline_path)
        print("\n".join(problems))
        sys.exit(1)
    print("real-PDF round-trip: no regression against", baseline_path)


def check_structure_edit(path):
    report = json.loads(pathlib.Path(path).read_text())
    problems = []
    if not report.get("form_check_available"):
        problems.append("pypdf is not installed: form fields were not checked")
    for op, engines in report["summary"].items():
        h = engines["harumi"]
        if h["passed"] < h["attempted"]:
            problems.append(f"{op}: harumi passed {h['passed']}/{h['attempted']}")
        for other in ("lopdf", "pdf_oxide"):
            o = engines.get(other, {})
            if o.get("passed", 0) > h["passed"]:
                problems.append(f"{op}: {other} passed {o['passed']} > harumi {h['passed']}")
    for o in report["harumi_failures"]:
        problems.append(f"  {o['file']} {o['op']}: error={o['error']} valid={o['valid']} pages={o['pages_ok']} "
                        f"rotation={o['rotation_ok']} text={o['text_pages_matched']}/{o['text_pages']} "
                        f"prefix={o['prefix_kept']} form={o['form_fields_kept']} signatures={o['signatures_kept']}")
    if problems:
        print("structure-edit comparison failed")
        print("\n".join(problems))
        sys.exit(1)
    print(f"structure-edit comparison: harumi passed every operation on {report['files']} files "
          f"({len(report['form_files'])} with forms, {len(report['signed_files'])} signed)")


if __name__ == "__main__":
    cmd, *args = sys.argv[1:]
    {"provenance": provenance, "check-roundtrip": check_roundtrip,
     "check-structure-edit": check_structure_edit}[cmd](*args)
