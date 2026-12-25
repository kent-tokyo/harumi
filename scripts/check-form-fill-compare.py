#!/usr/bin/env python3
"""Fills every form of the 705-PDF corpus with harumi and pdf_oxide.

Two independent readers judge each field of the saved files:
  stored  pypdf reads the new value (and, for buttons, the widget state)
  shown   Pdfium, which draws only saved appearance streams, flattens the page
          and the value is in the text inside the field's rectangle; for
          buttons, the widget's /AS names one of its own drawn states

usage: scripts/check-form-fill-compare.py [--update]
needs: pypdf, pypdfium2
env:   CORPUS_DIR (default: the render comparison's download cache)
"""

import json
import logging
import os
import pathlib
import subprocess
import sys
import tempfile

import pypdf
import pypdfium2 as pdfium
import pypdfium2.raw as raw

logging.disable(logging.CRITICAL)
ROOT = pathlib.Path(__file__).resolve().parent.parent
BASELINE = ROOT / "docs/fixtures/form-fill-compare.json"
TOOL = ROOT / "tools/form-fill-compare"
FONT = ROOT / "tests/fixtures/NotoSansJP-Regular.ttf"
ENGINES = ("harumi", "pdf_oxide")
READ_ONLY, PASSWORD, RADIO, PUSH = 1, 1 << 13, 1 << 15, 1 << 16
HIDDEN = 2 | 32  # Hidden, NoView


def open_pdf(path):
    reader = pypdf.PdfReader(path)
    if reader.is_encrypted:
        reader.decrypt("")
    return reader


def inherited(widget, key, default=None):
    for _ in range(32):
        if widget is None:
            break
        if key in widget:
            return widget[key]
        parent = widget.get("/Parent")
        widget = parent.get_object() if parent is not None else None
    return default


def full_name(widget):
    parts = []
    for _ in range(32):
        if widget is None:
            break
        if "/T" in widget:
            parts.append(str(widget["/T"]))
        parent = widget.get("/Parent")
        widget = parent.get_object() if parent is not None else None
    return ".".join(reversed(parts))


def states(widget):
    normal = widget.get("/AP", {}).get("/N") if widget.get("/AP") else None
    if normal is None or hasattr(normal.get_object(), "get_data"):
        return []
    return [k for k in normal.get_object() if k != "/Off"]


def widgets(reader):
    """name -> [(page index, widget)] for the fields of the document."""
    found = {}
    for index, page in enumerate(reader.pages):
        for annot in page.get("/Annots") or []:
            annot = annot.get_object()
            if annot and annot.get("/Subtype") == "/Widget" and inherited(annot, "/FT"):
                found.setdefault(full_name(annot), []).append((index, annot))
    return found


def option(item):
    item = item.get_object()
    pair = isinstance(item, list)
    return (str(item[0]), str(item[1])) if pair else (str(item), str(item))


def plan_for(path):
    entries = []
    for number, (name, found) in enumerate(widgets(open_pdf(path)).items()):
        page, widget = found[0]
        flags = int(inherited(widget, "/Ff", 0))
        kind = inherited(widget, "/FT")
        if not name or flags & READ_ONLY or int(widget.get("/F", 0)) & HIDDEN:
            continue
        if kind == "/Tx" and not flags & PASSWORD:
            text = f"Q{number}z"[: int(inherited(widget, "/MaxLen", 99)) or 99]
            entries.append({"name": name, "kind": "text", "value": text, "shown": text})
        elif kind == "/Btn" and not flags & PUSH:
            drawn = [s for _, w in found for s in states(w)]
            if drawn:
                entries.append({"name": name, "kind": "radio" if flags & RADIO else "checkbox",
                                "value": drawn[-1][1:], "shown": drawn[-1]})
        elif kind == "/Ch":
            options = [option(o) for o in inherited(widget, "/Opt", [])]
            if options:
                entries.append({"name": name, "kind": "choice",
                                "value": options[-1][0], "shown": options[-1][1]})
    return entries


def flattened_text(path, wanted):
    """Text inside each (page, rect) after Pdfium flattens the page."""
    document = pdfium.PdfDocument(path)
    out = []
    pages = {}
    for index, rect in wanted:
        if index not in pages:
            page = document[index]
            raw.FPDFPage_Flatten(page.raw, raw.FLAT_NORMALDISPLAY)
            pages[index] = document[index].get_textpage()
        left, bottom, right, top = rect
        out.append(pages[index].get_text_bounded(left - 1, bottom - 1, right + 1, top + 1))
    return out


def squash(text):
    return "".join(text.split())


def judge(path, entries):
    result = {e["name"]: [False, False] for e in entries}
    try:
        found = widgets(open_pdf(path))
        texts = []
        for e in entries:
            here = found.get(e["name"], [])
            if not here:
                continue
            value = inherited(here[0][1], "/V")
            if e["kind"] in ("text", "choice"):
                if isinstance(value, list):
                    value = value[0] if value else None
                result[e["name"]][0] = str(value) == e["value"]
                rect = [float(v) for v in here[0][1]["/Rect"]]
                rect = [min(rect[0], rect[2]), min(rect[1], rect[3]),
                        max(rect[0], rect[2]), max(rect[1], rect[3])]
                texts.append((e, (here[0][0], rect)))
            else:
                result[e["name"]][0] = str(value) == e["shown"]
                on = [w for _, w in here if w.get("/AS", "/Off") != "/Off"]
                right = [w for w in on if w["/AS"] == e["shown"] and e["shown"] in states(w)]
                result[e["name"]][1] = bool(right) and on == right
        for (e, _), text in zip(texts, flattened_text(path, [w for _, w in texts])):
            result[e["name"]][1] = squash(e["shown"]) in squash(text)
    except Exception as error:  # an unreadable output fails all its fields
        print(f"{path}: {error}", file=sys.stderr)
    return result


def run(target, corpus, out, plan, font=None):
    """Fills `plan` with each engine and scores the output files."""
    (out / "plan.json").write_text(json.dumps(plan))
    command = [str(target / "release/harumi-form-fill-compare"), str(out / "plan.json"),
               str(corpus), str(out)]
    subprocess.run(command + ([font] if font else []), check=True, stderr=subprocess.DEVNULL)
    engines = {}
    for engine in ENGINES:
        score, failed = {}, {}
        for name, entries in plan.items():
            result = judge(out / engine / name, entries)
            for e in entries:
                kind = score.setdefault(e["kind"], {"fields": 0, "stored": 0, "shown": 0})
                stored, shown = result[e["name"]]
                kind["fields"] += 1
                kind["stored"] += stored
                kind["shown"] += shown
                if not (stored and shown):
                    failed.setdefault(name, []).append(
                        f"{e['name']} ({e['kind']}): stored={stored} shown={shown}")
        total = {k: sum(s[k] for s in score.values()) for k in ("fields", "stored", "shown")}
        engines[engine] = {"total": total, **dict(sorted(score.items())), "failed": failed}
        print("japanese" if font else "latin", engine, total, dict(sorted(score.items())))
    return engines


def main():
    cache = pathlib.Path(os.environ.get("XDG_CACHE_HOME", pathlib.Path.home() / ".cache"))
    corpus = pathlib.Path(os.environ.get("CORPUS_DIR") or cache / "harumi/real-pdf-render-corpus")
    plan = {}
    for path in sorted(corpus.glob("*.pdf")):
        try:
            entries = plan_for(path)
        except Exception:
            continue
        if entries:
            plan[path.name] = entries
    subprocess.run(["cargo", "build", "--release", "--quiet", "--manifest-path",
                    str(TOOL / "Cargo.toml")], check=True)
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", TOOL / "target"))
    report = {"files": len(plan)}
    with tempfile.TemporaryDirectory() as out:
        out = pathlib.Path(os.environ.get("KEEP_DIR") or out)
        out.mkdir(exist_ok=True)
        report["engines"] = run(target, corpus, out, plan)
        # The same text fields with Japanese values; harumi gets a font.
        japanese = {}
        for name, entries in plan.items():
            texts = [{**e, "value": f"\u6c0f{i}", "shown": f"\u6c0f{i}"}
                     for i, e in enumerate(entries) if e["kind"] == "text"]
            if texts:
                japanese[name] = texts
        (out / "ja").mkdir(exist_ok=True)
        report["japanese"] = run(target, corpus, out / "ja", japanese, str(FONT))
    if "--update" in sys.argv:
        BASELINE.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
        return
    if BASELINE.exists():
        baseline = json.loads(BASELINE.read_text())
        for group in ("engines", "japanese"):
            before = baseline[group]["harumi"]["total"]
            now = report[group]["harumi"]["total"]
            if now["stored"] < before["stored"] or now["shown"] < before["shown"]:
                sys.exit(f"harumi regressed ({group})")
        print("no regression")


if __name__ == "__main__":
    main()
