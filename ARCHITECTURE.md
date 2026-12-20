# Lowerleaf · Architecture

One Rust workspace builds the editor and the Typst worker. All desktops share the editing model, project files and PDF export checks. LaTeX and Typst own their respective layout and navigation. Keep operating system details close to the window, filesystem, font and process APIs that need them.

```text
src/app                  source view, paper view, IME, commands
    │
    ▼
src/editor               Editor owns the draft, Session owns a preview
    ├── src/project      Inputs, files, revisions, external changes
    └── src/typeset      Worker, revision tracking, diagnostics
         ├── LaTeX       live preview / Compiler → Edition
         └── Typst       Scheduler → Pipe ↔ lowerleaf-typst → Proof

src/platform             OS services shared by the modules above
```

## 一次改稿经过哪些模块

1. [写作控件](src/app/writing.rs)暂存输入法候选及选区，提交后才修改正文。[排版页编辑](src/app/paper/inline.rs)与源码编辑共用输入处理。[src/tex](src/tex/mod.rs)负责 LaTeX 文本与源码位置之间的转换。
2. [Editor](src/editor/mod.rs)持有同一份可写草稿，处理自动保存、冲突与撤销后的状态。每个排版目标由独立的 [Session](src/editor/compilation.rs) 维护页面和任务。切换目标无需复制草稿。
3. [工程模块](src/project/mod.rs)读取输入快照并在写入前核对磁盘内容。[Worker](src/typeset/worker.rs)调度排版，界面处理结果时检查其对应的修订。局部预览可以先显示，过期结果不能覆盖新稿。
4. [导出入口](src/editor/export.rs)先检查编辑状态，再核对当前工程与完整排版所用的输入。局部纹理、未确认的输入、编译失败时保留的旧页都不能成为当前稿件的 PDF。

## 两种排版引擎

| 路径 | 负责的工作 |
|---|---|
| [LaTeX 局部预览](src/typeset/live.rs) 与 [页面更新](src/editor/preview.rs) | 处理可验证的段落和页内变化。遇到不支持的输入时回到可信页面。 |
| [LaTeX 完整编译](src/typeset/compiler.rs) 与 [Edition](src/typeset/edition/mod.rs) | 管理私有工作目录、原生编译轮次、PDF、SyncTeX 和文字坐标。缓存复用必须重新核对输入和输出。 |
| [Typst 调度](src/typeset/typst/mod.rs) 与 [工作进程](typst-engine/src/main.rs) | 常驻进程持有布局和导航信息。编辑器通过 [Pipe](src/typeset/typst/pipe.rs) 请求预览、定位和完整 PDF。两端共用一份[协议定义](typst-engine/src/protocol.rs)。 |

## 平台边界

| 修改目标 | 入口和约束 |
|---|---|
| 窗口、输入法、缩放 | [main](src/main.rs)、[frame](src/app/frame.rs) 和 [theme](src/app/theme.rs) 处理窗口及字体接入。预编辑、提交、撤销的语义保持一致。 |
| 配置、缓存、磁盘和字体发现 | 由 [platform](src/platform/mod.rs) 提供系统能力。特有实现放在 [windows](src/platform/windows.rs) 或 [linux](src/platform/linux.rs)。模板应用发现的字体，不改写用户已有工程。 |
| 进程和排版工具 | [process](src/typeset/process.rs) 负责工具生命周期，系统决定如何等待、取消和回收进程。[texlive](src/typeset/texlive.rs) 管理 Windows 特有的 TeX 工具启动。编译策略由排版模块决定。 |
| 依赖和构建 | [Cargo.toml](Cargo.toml) 声明目标平台依赖，工作区共用锁文件。用 `cargo build --workspace --release --locked` 同时构建两个程序。[Windows](scripts/package.ps1) 和 [Linux](scripts/package-linux.py) 分开处理分发格式。 |

新增平台时，先复用已有入口，再为实际有差异的系统能力增加实现。以 macOS 为例，先核对字体、配置目录、菜单快捷键、输入法、子进程和应用内资源路径。保持一套编辑器、两条排版路径，避免把操作系统条件扩散到草稿、修订和导出规则中。

跨平台改动的回归测试跟随所属模块。输入法还需用真实桌面检查候选窗，排版和导出还需用相同引擎、字体与宏包的独立编译结果核对。
