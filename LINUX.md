# Lowerleaf · Linux x86_64

Linux 目前从源码运行。以下步骤适用于 Ubuntu 24.04 x86_64 的 Wayland 或 X11 桌面。

## 构建工具

安装 Git、C 编译工具和 OpenSSL 开发文件。使用当前稳定版 Rust 和 Cargo。锁定的 Typst 依赖要求 Rust 1.92 或更高版本。

```sh
sudo apt update
sudo apt install git build-essential pkg-config libssl-dev
```

尚未安装 Rust 时，可运行以下命令。已有可用工具链可跳过此步。

```sh
sudo apt install rustup
rustup default stable
```

## Ubuntu 24.04 运行依赖

程序需要可用的 OpenGL 驱动和桌面文件选择器。精简桌面上可以安装以下运行库、字体和对话框工具。

```sh
sudo apt install libgl1 libegl1 libxkbcommon-x11-0 libwayland-client0 libwayland-cursor0 \
    libx11-6 libxcursor1 libxi6 libxrandr2 libssl3t64 fontconfig fonts-noto-cjk xdg-utils zenity
```

只编辑 Typst 时可以跳过 TeX Live 和 Poppler。请安装项目指定的字体。新建的中文 Typst 文稿使用 Fontconfig 选出的简体中文字体，新建 LaTeX 文稿遵循本机 ctex 的字体设置。

编辑 LaTeX 还需要 Poppler 和 TeX Live。以下示例覆盖常用的 pdfLaTeX、XeLaTeX、LuaLaTeX 和中文模板。内置的中文 LuaLaTeX 模板需要 `texlive-lang-japanese` 中的 `luatexja`。

```sh
sudo apt install --no-install-recommends poppler-utils poppler-data texlive-xetex texlive-luatex \
    texlive-lang-chinese texlive-lang-japanese texlive-fonts-recommended texlive-plain-generic
```

已有独立安装的 TeX Live 时，只需补装 `poppler-utils` 和 `poppler-data`。请确保从启动程序的环境中能找到所选引擎、`kpsewhich` 和 `synctex`。论文模板可能需要更新的 TeX Live、额外宏包和 Biber。转换 EPS 需要 `epstopdf` 和 Ghostscript。使用 Ubuntu 自带的 TeX Live 时，可用 `sudo apt install texlive-font-utils ghostscript` 补齐。

偏好设置和缓存默认位于 `~/.config/Lowerleaf` 和 `~/.cache/Lowerleaf`，可使用绝对路径的 `XDG_CONFIG_HOME` 和 `XDG_CACHE_HOME` 更改。使用 WSLg 时，如果 Wayland 输入法无法显示候选词，可在配好 XIM 的 X11 环境中尝试 `env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET ./target/release/lowerleaf`。

## 从 Git 构建 · Build from Git

首次构建需要联网获取 Rust 依赖。保留 `--workspace`，让 Cargo 一次构建编辑器和 Typst 引擎。

```sh
git clone --branch linux-x86_64 https://github.com/Renakoni/Lowerleaf.git
cd Lowerleaf
cargo build --workspace --release --locked
./target/release/lowerleaf
```

也可以运行 `./target/release/lowerleaf "论文/main.tex"` 或打开 `.typ` 文稿。编辑器会在同目录中找到 `lowerleaf-typst`。以后在该分支运行 `git pull --ff-only`，再执行上面的构建和启动命令即可。

## Running from source

On Ubuntu 24.04 x86_64, install the build tools above and use current stable Rust. If Rust is already installed, you can skip the rustup commands. Follow the Git commands above to check out `linux-x86_64` and build both executables with `--workspace`. Run `./target/release/lowerleaf` on a Wayland or X11 desktop with a working OpenGL driver. You can pass a document path as the first argument. Press **Ctrl+,** and choose **Language → English**.

The runtime lists cover desktop libraries, Chinese fonts and a file dialog fallback, followed by optional LaTeX dependencies. Typst works without TeX Live or Poppler. Install the fonts required by your project. The Chinese LuaLaTeX templates use `luatexja` from `texlive-lang-japanese`. If you already use upstream TeX Live, add `poppler-utils` and `poppler-data` and check that the engine, `kpsewhich` and `synctex` are on your launcher's `PATH`. Some templates need newer packages or Biber. EPS conversion uses `epstopdf` and Ghostscript, available in Ubuntu's `texlive-font-utils` and `ghostscript` packages.

## 可选打包 · Optional packaging

需要可移动目录时，在源码根目录用 Python 3.11 或更高版本运行 `python3 scripts/package-linux.py`。压缩包与校验文件生成在 `dist/`。解压后保留整个目录，运行 `./lowerleaf`，引擎位于 `engine/bin/lowerleaf-typst`。

To create a portable directory, run `python3 scripts/package-linux.py` from the source root with Python 3.11 or later. Extract the archive from `dist/`, keep the directory together and run `./lowerleaf`.
