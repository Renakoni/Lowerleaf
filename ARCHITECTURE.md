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

LaTeX 行内编辑保留未改动的 PDF 字形，新增文字复用[局部预览的字形绘制](src/typeset/live/ink.rs)。输入时的临时图层只用于显示。两种引擎共用[文字统计规则](src/count.rs)，LaTeX 读取完整 PDF 的文字坐标记录，Typst 在工作进程内遍历最终页面的文本。界面读取已有结果，不为统计触发排版。

## 偏好设置

[设置窗口](src/app/settings/view.rs)共用一个滚动区域，侧栏按各节实际位置跳转和高亮。[设置草稿](src/app/settings.rs)在应用时分别写入用户偏好、当前文稿的编译指令和工程的自动编译选项。快捷键来自[菜单命令](src/app/menus.rs)，启动和应用设置时解析按键。检查更新、检测 Git 和管理账号由[后台任务](src/app/settings/services.rs)执行。

## Overleaf 项目

- [窗口与任务](src/app/overleaf.rs)和[项目列表](src/app/overleaf/view.rs)负责搜索、打开和保存确认。Windows 入口启动 `Lowerleaf.exe --overleaf`，在独立进程里加载列表。下载成功后同一窗口接入已有的草稿和编辑器。原窗口的文稿、选区与侧栏保持不变。
- [工程处理](src/project/overleaf.rs)复用普通工程的解压、主稿选择和输入扫描。每份副本只在 `.lowerleaf/overleaf-id` 记录上游项目 ID。导入外部 ZIP 会丢弃这一关联。首次本地保存遇到同名目录时递增编号。上传前暂存待确认的文件，已有项目按目录更新，未关联的工程用源码 ZIP 新建。
- [Windows 连接](src/platform/windows/overleaf.rs)由 Edge 在独立配置中保存免费账号的登录状态。只有用户选择登录或管理账号时才显示浏览器。项目窗口通过[进程管道](src/platform/windows/overleaf/pipe.rs)复用后台连接，闲置或切换窗口时释放。只读请求断连后可重连一次，上传开始后不自动重发。[网页适配](src/platform/windows/overleaf/project.js)集中处理项目列表、编辑器文件树及上传表单。普通编辑、排版和本地保存无需联网。
- [账号信息](src/platform/windows/overleaf/account.rs)由设置和项目窗口共用。项目页返回的姓名、邮箱和登录状态只用于本机显示。窗口之间通过本地缓存同步这些信息，实际访问权限由网站确认。退出后只保留上次使用的名字。

## 模板库

- [窗口](src/app/dialogs/templates.rs)保留各来源的搜索条件和选择。切换条目会取消旧预览，只有“用此模板新建”启动独立编辑器。保存当前工程时，[本地库](src/project/templates.rs)复用工程输入扫描，将编辑缓冲区的文字叠加到快照，保留主文件路径和资源，排除审阅记录、版本历史和上游关联。
- [Overleaf 模板](src/platform/windows/overleaf/templates.rs)复用项目窗口的登录和下载。网页提供公开目录、搜索配置及创建入口。创建成功后先记下项目，再下载 ZIP，重试沿用该项目。只有首次新建的草稿写入上游关联。
- [Typst 目录](src/app/dialogs/templates/catalog.rs)按当前编译器选择兼容版本。[引擎](typst-engine/src/world.rs)下载模板和编译正文共用包缓存，按 `typst.toml` 的模板目录及入口初始化。首次在线创建时，实际排版可以补齐依赖。之后从本地模板打开无需重新访问目录或下载源码。

## 平台边界

| 修改目标 | 入口和约束 |
|---|---|
| 窗口、输入法、缩放 | [main](src/main.rs)、[frame](src/app/frame.rs) 和 [theme](src/app/theme.rs) 处理窗口及字体接入。预编辑、提交、撤销的语义保持一致。 |
| 配置、缓存、磁盘和字体发现 | 由 [platform](src/platform/mod.rs) 提供系统能力。特有实现放在 [windows](src/platform/windows.rs) 或 [linux](src/platform/linux.rs)。模板应用发现的字体，不改写用户已有工程。 |
| 进程和排版工具 | [process](src/typeset/process.rs) 负责工具生命周期，系统决定如何等待、取消和回收进程。[texlive](src/typeset/texlive.rs) 管理 Windows 特有的 TeX 工具启动。编译策略由排版模块决定。 |
| macOS | [AppKit](src/platform/macos.m) 接受访达事件、管理原生菜单与输入上下文，窗口和事件循环由 winit 持有。[平台入口](src/platform/macos.rs) 把文稿和命令交给[现有工作区](src/app/mac_menu.rs)。[Core Text 字体选择](src/platform/mac_font.rs) 由编辑器与 Typst 工作进程共用。 |
| 依赖和构建 | [Cargo.toml](Cargo.toml) 声明目标平台依赖，工作区共用锁文件。用 `cargo build --workspace --release --locked` 同时构建两个程序。[Windows](scripts/package.ps1)、[Linux](scripts/package-linux.py) 和 [macOS](scripts/package-macos.sh) 分开处理打包。 |

新增平台时，先复用已有入口，再为实际有差异的系统能力增加实现。以 macOS 为例，先核对字体、配置目录、菜单快捷键、输入法、子进程和应用内资源路径。保持一套编辑器、两条排版路径，避免把操作系统条件扩散到草稿、修订和导出规则中。

按改动范围选择验证方式。输入法候选窗适合在真实桌面检查，排版和导出可以用相同引擎、字体与宏包的独立编译结果核对。一次性的操作回放和测速脚本用完即清。
