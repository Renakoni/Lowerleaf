# Lowerleaf

[![Release](https://img.shields.io/badge/release-v0.6.33_Demo-blue)](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.6.33)
[![Platform](https://img.shields.io/badge/platform-Windows_x64-0078D6)](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.6.33)
[![License](https://img.shields.io/badge/license-AGPL--3.0-orange)](LICENSE)
[![Benchmark](https://img.shields.io/badge/166_real_journals-0_preview_errors-brightgreen)](#real-world-benchmark-200-journal-manuscripts)

**Stop waiting on slow cloud compiles — and stop choosing between Overleaf and your local AI coding agents.**

Lowerleaf is an **8.4 MB native Rust LaTeX desktop editor** built for real submission-ready manuscripts: **zero-divergence early previews on stock `pdfLaTeX` / `XeLaTeX` / `LuaLaTeX`**, direct **in-place proof editing**, **Word-style paragraph review**, and **effortless local disk co-editing** with Codex, Claude Code, and Git.

[English](README.md) | [简体中文](README.zh-CN.md) | [Download Windows Demo (`v0.6.33`)](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.6.33)

> **Current Demo Status (`v0.6.33`, Windows x64):** Ready for public demo and real-world early testing. Portable Windows builds require a local TeX Live installation (verified on Windows 11 x64 with TeX Live 2026).

---

## Why Lowerleaf?

Modern academic LaTeX workflows are caught between two worlds:
- **Cloud editors (e.g., Overleaf)** are convenient to start with, but slow on heavy manuscripts, limited by compile timeouts/quotas, and disconnected from local filesystems and local coding agents (Codex, Claude Code, Git scripts).
- **Traditional local IDEs** keep files on disk, but remain a rigid *edit source → wait for full recompile → inspect read-only PDF* loop without proof-side editing or Word-style review.

**Lowerleaf** is designed for real submission-ready LaTeX projects on your local machine:
1. **Local Disk as Single Source of Truth:** Edit `.tex` files in Lowerleaf while Codex, Claude Code, Python figure scripts, or Git modify the same project directory — Lowerleaf detects external changes safely and keeps drafts conflict-aware.
2. **Zero-Divergence Fast Previews on Stock TeX Engines:** Instead of replacing TeX or forcing every paper onto LuaLaTeX, Lowerleaf keeps your project's native `pdfLaTeX`, `XeLaTeX`, or `LuaLaTeX` compiler authoritative and uses verified multi-tier preview paths to deliver pixel-identical page updates earlier.
3. **Source, Typeset Proof, and Split Views:** Click directly on the typeset PDF page to edit text or insert elements back into the exact `.tex` source, navigate multi-file `\input`/`\include` outlines, and zoom continuously at the pointer.
4. **Paragraph-Level Review Mode (`Ctrl+Shift+E`):** Make suggested edits in either Source or Proof view, review word-level diffs per paragraph, leave anchored comments (`Ctrl+Alt+M`), accept/reject individually, and exchange review bundles offline via project ZIP without polluting the accepted `.tex` until accepted.

---

## Real-World Benchmark (200 Journal Manuscripts)

Rather than tuning only on synthetic single-page samples, we evaluated Lowerleaf against **200 real arXiv author manuscripts across 200 distinct journals** (32 document classes; 165 Q1, 30 Q2, 5 Q3 by 2024 SJR).

- **166 manuscripts** produced an independently verifiable baseline and visible edit diff under their designated stock engine (`163 pdfLaTeX`, `3 XeLaTeX`). The remaining 34 failed native baseline compilation or lacked a comparable change page (19 of those were separately recovered under documented conditions and excluded from the main 166).
- All **166 manuscripts** (4,673 draft pages + 4,675 revised pages) were re-tested serially on a single frozen build (**`0.6.32`**, Windows 11 x64, TeX Live 2026, default OS scheduling):

| Metric (166 Real Journal Manuscripts, `0.6.32`) | Result |
|---|---:|
| Early preview shown & pixel-identical to native output | **129 / 166 (77.7%)** |
| Fell back cleanly to waiting for full build | **37 / 166 (22.3%)** |
| Wrong early preview frames | **0** |
| Verification failures | **0** |
| Edit → First matching frame (Median / P95) | **3.64 s / 16.77 s** |
| Edit → Full document ready (Median / P95) | **6.83 s / 19.60 s** |
| Open project → Ready (Median) | **13.52 s** |
| Met both ≤ 6 s first-match & ≤ 15 s full build | **123 / 166** |

> **Honest framing:** On heavy, figure-rich real journal manuscripts, Lowerleaf currently delivers **seconds-scale early preview** (median 3.21 s ahead of full completion), not universal sub-second Typora-like typing. Notably, 162 of the 166 test edits targeted hard elements (math, figures, tables, multi-file, layout, frontmatter) and only 4 were plain prose edits (1.35–3.16 s).

### Targeted Improvements in `0.6.33`

`0.6.33` adds bounded `.aux` caption prediction for temporary previews and deferred intermediate PDF output for heavy-figure formal builds (preserving rollback on cancellation):

| Targeted Real-Manuscript Edit | `0.6.32` First Match | `0.6.33` First Match | `0.6.32` → `0.6.33` Full Build |
|---|---:|---:|---:|
| **ESWA** (long rotated table caption) | 9.52 s | **5.10 s** | 19.60 s → **12.25 s** |
| **JOCS** (duplicate-caption subfigure) | 4.34 s | **1.76 s** | 8.25 s → **6.35 s** |
| **EJOR** (section title affecting TOC/bookmarks, control) | 5.04 s | 5.19 s | 7.74 s → 8.04 s |

*(The full 166-paper suite has not yet been re-run on `0.6.33`, so aggregate benchmark numbers above are attributed to `0.6.32`.)*

### Key Bottleneck Identified: Heavy RGBA PNGs in `pdfLaTeX`

Of the 93 manuscripts with explicit author engine configuration, **90 specify `pdfLaTeX`** and 3 specify `XeLaTeX`. Across all 163 `pdfLaTeX` manuscripts in the benchmark, total full-build time exceeding 15 s summed to **88.5 s** — and **80.4 s (90.8%)** came from just **17 manuscripts** with ≥ 25M total pixels of 8-bit RGBA PNG figures (median full build **17.92 s** vs. **6.40 s** for the other 146).

---

## How It Works

Lowerleaf never modifies your TeX Live binaries and never promotes speculative artifacts to final export. Every fast path carries strict verification guards; if any invariant cannot be proven, it silently waits for the authoritative native build.

```mermaid
flowchart LR
    Edit["Edit (.tex / Proof / External Agent)"] --> Fast{"Verified Fast Paths"}
    Edit --> Full["Authoritative Stock TeX\n(latexmk + pdf/Xe/LuaLaTeX)"]

    Fast -->|"Plain paragraph / math / caption\n(stock worker / rtex)"| Local["Sub-second Partial Texture\n(same pixel grid as Poppler)"]
    Fast -->|"Replaced image / equal-width Han"| Patch["Incremental PDF Patch"]
    Fast -->|"General body edit\n(Standby Warm Engine)"| Standby["Preamble-Suspended Stock Engine\n+ Off-page 1-bit PNG Surrogates\n+ .fls / .aux / lopdf Verification"]

    Local --> Canvas["Native egui Proof Canvas\n(0-divergence early frame)"]
    Patch --> Canvas
    Standby --> Canvas
    Full -->|"Uncompressed SyncTeX +\nObject-Reuse Coordinate Indexing"| Canvas
    Full --> Export["Authoritative Submission PDF"]
```

---

## Quick Start (Windows x64)

### Prerequisites
- **Windows 10 / 11 (x64)**
- **Local TeX Live** installed and available on `PATH` (`pdflatex`, `xelatex`, `lualatex`, `latexmk`, `pdftoppm`, `pdftotext`, `synctex`). Tested with **TeX Live 2026**.

### Option 1: Portable Release (Recommended)
1. Download `Lowerleaf-0.6.33-windows-x64.zip` from [GitHub Releases](https://github.com/Renakoni/Lowerleaf/releases).
2. Extract anywhere and launch `Lowerleaf.exe`.
3. Open a `.tex` file, project folder, or project `.zip` (drag-and-drop supported).

### Option 2: Build from Source
Requires Rust (2024 edition toolchain):

```powershell
# Run in debug/release mode
cargo run --release

# Build the portable Windows x64 zip (fetches verified rtex v0.0.11 companion binary)
powershell -ExecutionPolicy Bypass -File scripts/package.ps1
```

---

## Known Limitations & Next Priorities

- **Local TeX Live required:** No bundled TeX distribution yet (~5 GB local TeX Live needed).
- **Windows-first:** Currently tested and packaged on Windows 11 x64; macOS/Linux parity is not yet verified.
- **Next R&D priorities:**
  1. Accelerate `pdfLaTeX` heavy-figure builds (including EXIF PNGs and multi-small-image manuscripts) to cut P95 latency.
  2. Progressive first-page rendering to reduce initial cold-open wait on large papers.
  3. Continuous plain-prose typing benchmarks on heavy journal templates (including consecutive edits after consuming a warm standby process).
  4. Expand Chinese journal, thesis (`ctex`/SJTUTeX), and CJK font benchmark coverage.

---

## License

Lowerleaf is licensed under the **[GNU Affero General Public License v3.0 (AGPL-3.0)](LICENSE)**.

- You are free to use, study, modify, and redistribute Lowerleaf under the terms of AGPL-3.0.
- For commercial or proprietary licensing inquiries, please open an issue or contact the repository owner.

## Acknowledgments & Third-Party Components

- Companion LuaTeX live engine: [`realtime-tex`](https://github.com/HenryXiaoYang/realtime-tex) (MIT)
- GUI & rendering: [`eframe` / `egui`](https://github.com/emilk/egui), [`lopdf`](https://github.com/J-F-Liu/lopdf), `stet-fonts`, `fontdone` (see license notices in [`assets/`](assets/))
