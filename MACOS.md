# Lowerleaf · macOS（Apple 芯片）

预览版沿用桌面编辑器和排版引擎，使用 AppKit 的菜单、窗口、文件选择器和输入法。可直接打开本地 LaTeX、Typst 工程。Overleaf 连接、云模板和专用 XeTeX 暂停功能仍限于 Windows。

## 安装预览版

在 [0.9.7 macOS Preview 1](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.9.7-macos.1) 中选择一个安装包。仅提供 Apple 芯片的 arm64 构建，在 M4、macOS 27.0 上验证。较早系统和 Intel Mac 未实测。

- **DMG** 适合常规安装。打开磁盘映像，将 Lowerleaf 拖到「应用程序」，推出映像后启动。
- **ZIP** 可解压到自己的应用目录。保留完整的 `Lowerleaf.app`，内含同一版本的 Typst 工作进程。
- **SHA256SUMS.txt** 列出两个下载文件的校验值。在下载目录中用 `shasum -a 256 文件名` 计算所选文件的校验值并核对。若两个包均已下载，可运行 `shasum -a 256 -c SHA256SUMS.txt`。

应用使用本机临时签名，未使用 Developer ID 签名，也未经 Apple 公证。系统可能拦截从网络下载的应用。请核对下载来源和校验值，参阅 [Apple 的应用安全说明](https://support.apple.com/zh-cn/102445)。也可按下文从源码构建。

新建 Typst 稿可以直接排版。LaTeX 需要单独安装 TeX Live 和 Poppler。可以在「偏好设置 → 关于 Lowerleaf」手动查询适合本机的版本，包含预发布版。

## 从源码启动

准备 Xcode 或 Command Line Tools、Git 和稳定版 Rust。使用 arm64 终端。在仓库根目录执行以下命令。首次构建需要下载锁文件中的依赖。

```sh
uname -m
xcrun --show-sdk-path
rustc -vV
export CARGO_BUILD_JOBS=4
cargo build --workspace --locked
file target/debug/lowerleaf target/debug/lowerleaf-typst
./target/debug/lowerleaf
```

两份程序应显示 `arm64`。建新 Typst 稿可以直接写作。打开已有工程时，可将主文件路径作为第一个参数传入。两份可执行文件要放在一起，单独编译编辑器可能找不到配套的 Typst 工作进程。

## 排版环境和中文字体

LaTeX 需要 TeX Live 和 Poppler。已有环境时先检查命令。缺少 TeX 时可安装 MacTeX 或使用个人目录里的 TeX Live。用 Homebrew 安装 Poppler 可执行 `brew install poppler`。新建中文稿使用 LuaLaTeX，需要 ctex、luatexja 和本机中文字体。文稿转换使用 Pandoc，处理 EPS 时还需 Ghostscript。

```sh
export PATH="/Library/TeX/texbin:/opt/homebrew/bin:$HOME/texlive/bin/universal-darwin:$PATH"
for tool in kpsewhich lualatex xelatex pdflatex synctex bibtex biber pdftoppm pdftocairo pdftotext pdfinfo pdffonts
do
  command -v "$tool" || echo "缺少 $tool"
done
kpsewhich ctex.sty luatexja.sty
```

从访达启动时，应用会在已有 PATH 后补上存在的 `/Library/TeX/texbin`、`/opt/homebrew/bin`、`/usr/local/bin` 和 `~/texlive/bin/universal-darwin`。安装后重新启动，在「偏好设置 → LaTeX 与 Typst」中重新检查并实际排版一份文稿。

- **新建 LaTeX** 由 ctex 选择系统字体。旧稿若明确写有 `fontset=fandol`，先用 `kpsewhich FandolSong-Regular.otf` 检查。若 TeX Live 的仓库缺少该包，可以从 [TeX Live 2025 字体包](https://ftp.math.utah.edu/pub/tex/historic/systems/texlive/2025/tlnet-final/archive/fandol.tar.xz) 取出 `fonts/opentype/public/fandol` 文件夹，按原层级放在 `kpsewhich -var-value=TEXMFHOME` 显示的个人目录内。再次运行检查，并用 LuaLaTeX 编译该稿。
- **新建 Typst** 优先用带可读轮廓的 PingFang SC。若系统仅提供当前排版库无法绘制的苹方，模板会选用 Heiti SC。现有稿件保留原字体声明。若出现未知字体警告，请检查实际字族和导出 PDF 中的嵌入字体。需要固定版式时，使用工程指定且排版库可读的字体。

## 本机应用包

在仓库根目录执行打包脚本。需要 Python 3 和 Rust 的标准库版权文件。若使用精简版 rustup，可用 `rustup component add rust-docs` 补齐。输出目录可含空格。若已有同名应用，另选一个输出目录。

```sh
output="$PWD/dist/macos"
bash scripts/package-macos.sh "$output"
codesign --verify --deep --strict --verbose=2 "$output/Lowerleaf.app"
open -R "$output/Lowerleaf.app"
```

脚本同批构建编辑器和 Typst 工作进程，生成图标与文件类型声明，复制许可证，再做本机临时签名。双击访达中的 `Lowerleaf.app`，可从「文件 → 打开」选择稿件。打开桌面、文稿或下载目录中的多文件工程时，macOS 可能询问文件夹访问权限。临时签名随构建改变，重新打包后可能再次询问。

### 制作预发布附件

使用 Python 3.11 或更高版本，在支持 `diskutil image` 的 Mac 上执行。预览序号为 1 到 255 的整数。下例在空目录生成 `Lowerleaf.app`、DMG、ZIP 和校验文件。脚本会挂载映像并解压 ZIP，分别检查应用签名。它不会上传文件或修改 Git 引用。

```sh
python3 -m venv dist/pack-tools
dist/pack-tools/bin/python -m pip install dmgbuild==2.0.0
PATH="$PWD/dist/pack-tools/bin:$PATH" bash scripts/package-macos.sh --preview 1 dist/preview-1
(cd dist/preview-1 && shasum -a 256 -c SHA256SUMS.txt)
```

发布时仅选择 DMG、ZIP 和 `SHA256SUMS.txt`。预发布标签采用 `v0.9.7-macos.1` 的形式，末尾数字与预览序号一致。

## 写作与验证

| 操作 | Mac 默认键 |
|---|---|
| 打开、保存、另存为 | ⌘O、⌘S、⇧⌘S |
| 撤销、重做 | ⌘Z、⇧⌘Z |
| 查找、替换、工程搜索 | ⌘F、⌥⌘F、⇧⌘F |
| 手动排版、返回上次定位 | ⌘↩、⌘[ |
| 按词移动、移到行首或行尾 | ⌥← / →、⌘← / →，加 ⇧ 扩选 |
| 偏好设置、隐藏、关闭、退出 | ⌘,、⌘H、⌘W、⌘Q |

使用输入法组字时，先选词或按 Esc 取消，再按保存、查找等编辑快捷键。若组字时尝试这些操作，底栏会提示完成选字。选字后提示自动消失，先前按下的快捷键不会重新执行。

默认配置和缓存分别写入 `~/Library/Application Support/Lowerleaf` 和 `~/Library/Caches/Lowerleaf`。需要隔离数据时，可从终端启动前指定绝对路径的 `XDG_CONFIG_HOME` 和 `XDG_CACHE_HOME`。这些变量仅作用于继承该环境的进程。

常规检查用 `cargo fmt --all -- --check` 和 `cargo test --workspace --locked -- --test-threads=2`。要运行排版扩展检查，请先构建 release 工作区、装好 TeX 和 Poppler，再执行以下命令。跳过的一项依赖 Windows 专用 XeTeX。

```sh
cargo build --workspace --release --locked
cargo test -p lowerleaf --release --locked -- --ignored --test-threads=1 \
  --skip a_chapter_pause_only_follows_compatible_editions
```
