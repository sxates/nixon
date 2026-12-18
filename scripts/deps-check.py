#!/usr/bin/env python3
"""Monthly dependency report for Nixon: what's outdated and what has a known advisory.

Covers what Dependabot can't see: the native engines bundled through -sys crates and
build scripts (sherpa-onnx + ONNX Runtime, whisper.cpp, llama.cpp, FFmpeg), alongside the
Rust and npm dependencies and security advisories (OSV for every locked crate, `pnpm audit`
for shipped npm packages).

Usage (repo root):  python3 scripts/deps-check.py [--out report.md]
Read-only: queries crates.io, GitHub releases and api.osv.dev; changes nothing.
Needs: cargo (for `cargo metadata`), pnpm with frontend/node_modules installed, curl.
Run monthly by .github/workflows/deps-report.yml, which files the report as an issue.
"""
import argparse
import json
import re
import subprocess
import sys
import tomllib
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FRONTEND = ROOT / "frontend"
UA = "nixon-deps-check (automated)"
MANIFESTS = [ROOT / "frontend/src-tauri/Cargo.toml", ROOT / "llama-helper/Cargo.toml"]
SEVERITY_ORDER = {"critical": 0, "high": 1, "moderate": 2, "low": 3, "info": 4}


def run(cmd, cwd=ROOT, data=None):
    r = subprocess.run(cmd, cwd=cwd, input=data, capture_output=True, text=True)
    return r.stdout


def curl_json(url, body=None):
    cmd = ["curl", "-sfL", "-A", UA, url]
    if body is not None:
        cmd += ["-H", "Content-Type: application/json", "--data-binary", "@-"]
    out = run(cmd, data=json.dumps(body) if body is not None else None)
    try:
        return json.loads(out)
    except json.JSONDecodeError:
        return None


def gh_latest(repo):
    d = curl_json(f"https://api.github.com/repos/{repo}/releases/latest")
    return (d or {}).get("tag_name", "?")


def crates_latest(name):
    d = curl_json(f"https://crates.io/api/v1/crates/{name}")
    return ((d or {}).get("crate") or {}).get("max_stable_version") or "?"


def breaking(cur, new):
    """True when moving cur -> new crosses a semver-incompatible boundary."""
    def key(v):
        p = re.split(r"[.+-]", v)
        return tuple(p[:2]) if p[0] == "0" else (p[0],)
    try:
        return key(cur) != key(new)
    except IndexError:
        return False


def locked_packages():
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
    return [p for p in lock if p.get("source", "").startswith("registry")]


def direct_rust_deps():
    names = set()
    for m in MANIFESTS:
        def walk(d):
            for k, v in d.items():
                if k in ("dependencies", "dev-dependencies", "build-dependencies"):
                    names.update(v.keys())
                elif isinstance(v, dict):
                    walk(v)
        walk(tomllib.loads(m.read_text()))
    return sorted(names)


def manifest_dirs():
    """crate name -> (version, source dir) for every package cargo resolved."""
    meta = json.loads(run(["cargo", "metadata", "--format-version", "1", "--locked"]) or "{}")
    return {p["name"]: (p["version"], Path(p["manifest_path"]).parent)
            for p in meta.get("packages", [])}


def native_engines(pkgs):
    rows = []
    sherpa = pkgs.get("sherpa-onnx-sys")
    if sherpa:
        # The official crate's version is the sherpa-onnx release it downloads.
        rows.append(("sherpa-onnx (speaker labels)", f"v{sherpa[0]}", gh_latest("k2-fsa/sherpa-onnx"),
                     f"via sherpa-onnx-sys {sherpa[0]} (shared prebuilt)"))
    # sherpa-onnx 2.x ships an unversioned libonnxruntime.dylib; its version string
    # is embedded as a NUL-terminated literal.
    ort = sorted(ROOT.glob("target/*/libonnxruntime*.dylib"))
    found = sorted(set(re.findall(rb"\x00(1\.\d{2}\.\d+)\x00", ort[-1].read_bytes()))) if ort else []
    ort_v = found[-1].decode() if found else "? (build once to detect)"
    rows.append(("ONNX Runtime", ort_v, gh_latest("microsoft/onnxruntime"),
                 "ships inside the sherpa-onnx prebuilt"))
    w = pkgs.get("whisper-rs-sys")
    if w:
        rows.append(("whisper.cpp (transcription)", f"whisper-rs-sys {w[0]}",
                     gh_latest("ggml-org/whisper.cpp"), "vendored by whisper-rs-sys"))
    l = pkgs.get("llama-cpp-sys-2")
    if l:
        rows.append(("llama.cpp (built-in model)", f"llama-cpp-sys-2 {l[0]}",
                     f"llama-cpp-2 {crates_latest('llama-cpp-2')}", "pinned in llama-helper/Cargo.toml"))
    ff = re.search(r"ffmpeg-(\d+\.\d+(?:\.\d+)?)", (ROOT / "frontend/src-tauri/build/ffmpeg.rs").read_text())
    rows.append(("FFmpeg sidecar", ff.group(1) if ff else "?", "see ffmpeg.org/download",
                 "frontend/src-tauri/build/ffmpeg.rs"))
    return rows


def rust_outdated():
    lock = {}
    for p in locked_packages():
        lock.setdefault(p["name"], []).append(p["version"])
    rows = []
    for n in direct_rust_deps():
        cur = lock.get(n)
        if not cur:
            continue
        latest = crates_latest(n)
        newest_locked = sorted(cur, key=lambda v: [int(x) if x.isdigit() else 0 for x in re.split(r"[.+-]", v)])[-1]
        if latest not in ("?", newest_locked):
            rows.append((n, ", ".join(cur), latest, breaking(newest_locked, latest)))
    return rows


def rust_advisories():
    pk = locked_packages()
    q = {"queries": [{"package": {"name": p["name"], "ecosystem": "crates.io"}, "version": p["version"]} for p in pk]}
    res = (curl_json("https://api.osv.dev/v1/querybatch", q) or {}).get("results", [])
    hits = []
    for p, r in zip(pk, res):
        for v in r.get("vulns", []):
            hits.append((p["name"], p["version"], v["id"]))
    summaries = {}
    for _, _, vid in hits:
        if vid not in summaries:
            d = curl_json(f"https://api.osv.dev/v1/vulns/{vid}") or {}
            fixed = [e["fixed"] for a in d.get("affected", []) for r in a.get("ranges", [])
                     for e in r.get("events", []) if "fixed" in e]
            summaries[vid] = (d.get("summary", "")[:110], ", ".join(fixed[-2:]))
    return [(n, v, vid, *summaries[vid]) for n, v, vid in hits]


def npm_outdated():
    out = run(["pnpm", "outdated", "--format", "json"], cwd=FRONTEND)
    try:
        d = json.loads(out or "{}")
    except json.JSONDecodeError:
        return []
    return sorted(((k, v["current"], v["latest"], v.get("dependencyType", ""),
                    breaking(v["current"], v["latest"])) for k, v in d.items()),
                  key=lambda r: (not r[4], r[0]))


def npm_advisories():
    out = run(["pnpm", "audit", "--prod", "--json"], cwd=FRONTEND)
    try:
        adv = json.loads(out or "{}").get("advisories", {})
    except json.JSONDecodeError:
        return []
    rows = [(a["module_name"], a["severity"], a["title"][:110], a.get("patched_versions", ""))
            for a in adv.values()]
    return sorted(rows, key=lambda r: (SEVERITY_ORDER.get(r[1], 9), r[0]))


def table(headers, rows):
    if not rows:
        return "_None._\n"
    esc = lambda s: str(s).replace("|", "\\|")
    lines = ["| " + " | ".join(headers) + " |", "|" + "---|" * len(headers)]
    lines += ["| " + " | ".join(esc(c) for c in r) + " |" for r in rows]
    return "\n".join(lines) + "\n"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=Path)
    args = ap.parse_args()

    pkgs = manifest_dirs()
    engines = native_engines(pkgs)
    r_out = rust_outdated()
    r_adv = rust_advisories()
    n_out = npm_outdated()
    n_adv = npm_advisories()

    md = [f"# Nixon dependency report — {date.today():%Y-%m-%d}\n",
          f"Rust: {len(r_out)} direct deps behind ({sum(r[3] for r in r_out)} breaking), "
          f"{len({(a[0], a[1]) for a in r_adv})} locked crates with advisories. "
          f"npm: {len(n_out)} outdated ({sum(r[4] for r in n_out)} major), "
          f"{len(n_adv)} advisories in shipped packages.\n",
          "Triage: not every advisory reaches users (e.g. Next.js server advisories don't apply "
          "to the static export). Low-risk round: `cargo update` + `pnpm update` in `frontend/`, "
          "then keep the Tauri crates and `@tauri-apps/*` packages on the same minor.\n",
          "## Bundled native engines\n",
          table(["Engine", "We ship", "Latest", "Notes"], engines),
          "## Rust security advisories (OSV)\n",
          table(["Crate", "Locked", "Advisory", "Summary", "Fixed in"], r_adv),
          "## npm security advisories (shipped packages, `pnpm audit --prod`)\n",
          table(["Package", "Severity", "Title", "Patched"], n_adv),
          "## Rust direct dependencies behind latest\n",
          table(["Crate", "Locked", "Latest", "Breaking"],
                [(n, c, l, "yes" if b else "") for n, c, l, b in sorted(r_out, key=lambda r: (not r[3], r[0]))]),
          "## npm packages behind latest\n",
          table(["Package", "Current", "Latest", "Type", "Major"],
                [(k, c, l, t, "yes" if m else "") for k, c, l, t, m in n_out])]
    text = "\n".join(md)
    if args.out:
        args.out.write_text(text)
        print(f"wrote {args.out}", file=sys.stderr)
    else:
        print(text)


if __name__ == "__main__":
    main()
