# Credits and source code

Lowerleaf is built on the work of the TeX, Typst and Rust communities. Thank you to the people who maintain the engines, packages, fonts and libraries that make desktop typesetting possible.

## Where to find the source

Choose the [release](https://github.com/Renakoni/Lowerleaf/releases) that matches your copy of Lowerleaf.

- **Editor and Typst worker.** The Git tag contains the editor, the worker in `typst-engine`, and one `Cargo.lock` for both. The archives include `THIRD-PARTY.txt` with the Rust package versions, source links and notices. It also lists build dependencies.
- **Linux preview.** The editor uses system TeX Live, Poppler, Fontconfig and OpenGL. The bundled Typst worker links to the system OpenSSL libraries. The Windows tools described below are distributed separately.
- **Optional Windows tools.** The separate `Lowerleaf-<version>-native-source.zip` attachment for that version contains the source, patches, build scripts, notices and a `BUILD.md` for the programs in `engine/pdf`. GitHub’s automatic source archives contain the Git repository alone.
- **Your environment.** TeX Live supplies formats, packages, fonts and command-line tools. Git integration uses your local Git. A project can also use system fonts and Typst packages. These installations and your projects remain separate from Lowerleaf.

## Editor and typography

[egui](https://github.com/emilk/egui) powers the interface with OpenGL or, on Windows, [wgpu](https://github.com/gfx-rs/wgpu). The editor uses HarfRust, fontdone, stet-fonts, ttf-parser, ab_glyph, resvg, image and lopdf for text, figures and page previews. See `Attribution.txt` and `THIRD-PARTY.txt` for the font credits and terms.

[Typst](https://github.com/typst/typst) provides compilation, navigation and PDF output. The worker uses Typst's bundled font assets. See `engine/LICENSE-typst.txt`, `engine/NOTICE-typst.txt` and the typst-assets entry in `THIRD-PARTY.txt`. The workspace pins an [upstream Citationberg revision](https://github.com/typst/citationberg/commit/06a591e2f237d25e1dfdedac3f3d1494c496c52d). Source for the unmodified MPL-licensed option-ext crate is available [on crates.io](https://crates.io/crates/option-ext/0.2.0).

## Native tools

The Windows distribution includes Lowerleaf builds derived from [TeX Live](https://tug.org/texlive/), its Windows port and [Poppler](https://poppler.freedesktop.org/). Lowerleaf's changes include incremental preview, file lookup, image processing and page rendering. The original projects do not maintain these modifications.

- **Typesetting and navigation** use pdfTeX, XeTeX, LuaHBTeX, Web2C, xdvipdfmx, BibTeX, SyncTeX and Kpathsea.
- **Text and fonts** use FreeType, Fontconfig, HarfBuzz, Graphite, ICU, TECkit and FontForge code.
- **Documents and images** use Xpdf, pplib, Poppler, Little CMS, libpng, libjpeg-turbo and Expat. The renderer includes selected [Debian Poppler maintenance patches](https://tracker.debian.org/pkg/poppler).
- **Runtime and compression** include Lua and its extensions, mimalloc, LZ4, zlib, zlib-ng and zziplib.

The component licenses and copyright notices travel with the tools under `engine/pdf` and in the source attachment. Each component retains its own license.

Portions of this software are copyright © 1996-2026 The FreeType Project (https://freetype.org). All rights reserved.

This software is based in part on the work of the Independent JPEG Group.
