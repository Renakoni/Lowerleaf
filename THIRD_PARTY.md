# Credits and source code

Lowerleaf is built on the work of the TeX, Typst and Rust communities. Thank you to the people who maintain the engines, packages, fonts and libraries that make desktop typesetting possible.

The [Overleaf mark](assets/overleaf.svg) is from [Simple Icons](https://github.com/simple-icons/simple-icons/blob/develop/icons/overleaf.svg) under [CC0 1.0](https://github.com/simple-icons/simple-icons/blob/develop/LICENSE.md). It identifies the external service. Lowerleaf is an independent project.

## Where to find the source

Choose the [release](https://github.com/Renakoni/Lowerleaf/releases) that matches your copy of Lowerleaf.

- **Editor and Typst worker.** The Git tag contains the editor, the worker in `typst-engine`, and one `Cargo.lock` for both. The archives include `THIRD-PARTY.txt` with the Rust package versions, source links and notices. It also lists build dependencies.
- **Linux preview.** The editor uses system TeX Live, Poppler, Fontconfig and OpenGL. The bundled Typst worker links to the system OpenSSL libraries. The Windows tools described below are distributed separately.
- **macOS preview.** The application uses AppKit, Core Text and system TeX Live and Poppler installations. The editor and Typst worker are in `Lowerleaf.app/Contents/MacOS`. Licenses, font credits, Typst notices and the Rust library copyright file are in `Contents/Resources`.
- **Optional Windows tools.** The separate `Lowerleaf-<version>-native-source.zip` attachment for that version contains the source, patches, build scripts, notices and a `BUILD.md` for the programs in `engine/pdf`. GitHub’s automatic source archives contain the Git repository alone.
- **Your environment.** TeX Live supplies formats, packages, fonts and command-line tools. Git integration uses your local Git. A project can also use system fonts and Typst packages. These installations and your projects remain separate from Lowerleaf.

## Editor and typography

[egui](https://github.com/emilk/egui) powers the interface with OpenGL or, on Windows, [wgpu](https://github.com/gfx-rs/wgpu). The editor uses HarfRust, fontdone, stet-fonts, ttf-parser, ab_glyph, resvg, image and lopdf for text, figures and page previews. See `Attribution.txt` and `THIRD-PARTY.txt` for the font credits and terms.

The interface uses [Lucide](https://lucide.dev) through the [lucide-icons](https://crates.io/crates/lucide-icons) Rust crate. The ISC and MIT notices for the icons are included below.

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

## Lucide icons

ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

---

The following Lucide icons are derived from the Feather project:

airplay, alert-circle, alert-octagon, alert-triangle, aperture, arrow-down-circle, arrow-down-left, arrow-down-right, arrow-down, arrow-left-circle, arrow-left, arrow-right-circle, arrow-right, arrow-up-circle, arrow-up-left, arrow-up-right, arrow-up, at-sign, calendar, cast, check, chevron-down, chevron-left, chevron-right, chevron-up, chevrons-down, chevrons-left, chevrons-right, chevrons-up, circle, clipboard, clock, code, columns, command, compass, corner-down-left, corner-down-right, corner-left-down, corner-left-up, corner-right-down, corner-right-up, corner-up-left, corner-up-right, crosshair, database, divide-circle, divide-square, dollar-sign, download, external-link, feather, frown, hash, headphones, help-circle, info, italic, key, layout, life-buoy, link-2, link, loader, lock, log-in, log-out, maximize, meh, minimize, minimize-2, minus-circle, minus-square, minus, monitor, moon, more-horizontal, more-vertical, move, music, navigation-2, navigation, octagon, pause-circle, percent, plus-circle, plus-square, plus, power, radio, rss, search, server, share, shopping-bag, sidebar, smartphone, smile, square, table-2, tablet, target, terminal, trash-2, trash, triangle, tv, type, upload, x-circle, x-octagon, x-square, x, zoom-in, zoom-out

The MIT License (MIT) (for the icons listed above)

Copyright (c) 2013-present Cole Bemis

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
