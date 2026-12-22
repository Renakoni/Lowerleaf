<div align="center">

# Lowerleaf

**在本地写 LaTeX 和 Typst，边写边看排版。**

[Windows x64 版](https://github.com/Renakoni/Lowerleaf/releases/latest) · [macOS 预览版](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.9.7-macos.1) · [English](README.md) · [反馈问题](https://github.com/Renakoni/Lowerleaf/issues)

</div>

![在排版页补上“会逐渐加快。”，左侧的 LaTeX 源码同步更新](assets/demo/latex-zh.gif)

## 在读到的地方改稿

读到一句不顺的话，直接点进 LaTeX 排版页的正文就能改。在分栏视图里，左边的 `.tex` 文件会跟着更新。遇到跨命令、跨公式的选区，可以回到源码精确修改。

写作时，Lowerleaf 优先更新你正在改的地方，后台继续排完整篇文稿。分页和引用可能还会变化。**等当前稿件完整排版成功后，才能导出 PDF。**

## 改一个数，看看整页怎么变

这篇 Typst 笔记用一个变量控制弹簧每秒振动的次数。改动 `cycles`，曲线、正文和公式就会一起更新。点一下预览，还能跳回对应的源码。

![修改 Typst 变量 cycles，阻尼振动的曲线、次数和公式随之变化](assets/demo/typst-zh.gif)

## 沿用手头的工程

- **打开文稿。** 可以直接打开本地文件、工程文件夹，或导入 ZIP。章节、插图和参考文献仍按原来的目录组织。
- **一起审稿。** 在 LaTeX 文稿上加批注、提段落修改建议。用工程 ZIP 交换意见，收到后逐条接受或拒绝。
- **配合其他工具。** 文稿保存在本地普通文件里。可以用其他编辑器修改，也可以在 Lowerleaf 里查看 Git 历史和差异。

### 我的 Overleaf 项目（Windows 源码版）

点「文件」左侧的叶子图标，Lowerleaf 会新开一个窗口，联网加载项目。可以直接搜索标题、刷新列表或点一篇论文开始编辑。原窗口里的草稿会留在原处。

- **登录。** 从项目窗口或「偏好设置 → Overleaf」登录，完成后关闭 Microsoft Edge 登录窗口。两处共用一个账号，都可以管理账号或退出登录。退出后，Lowerleaf 会记住上次使用的名字。免费账号可用，无需配置 Git 或令牌。
- **保留本地副本。** 每次打开都会重新下载源码。第一次按 <kbd>Ctrl</kbd> + <kbd>S</kbd> 选择存放位置。同名文件夹会自动加上 ` (1)`、` (2)`，已有文件不会被改写。
- **保存到 Overleaf。** 在「文件」菜单中选择「保存到 Overleaf…」。确认前可以查看原项目最近的修改人、修改时间和待上传的文件。确认后替换同一路径下的同名文件，保留仅在网上的文件。直接导入的 ZIP 和其他未关联的 LaTeX 工程会创建新项目。

普通保存只写入本地。在线操作依赖 Overleaf 网页，网页改版可能影响使用。源码副本不包含在线协作历史。

### 模板库（Windows 源码版）

点击“信息与日志”上方的四格图标，或按 <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>N</kbd>。在同一个窗口搜索、筛选和放大预览。点击“用此模板新建”后，Lowerleaf 会先把模板保存到本地，再在新窗口打开一份独立文稿。

- **本地模板** 初始为空，可以按 LaTeX 和 Typst 筛选。选择“文件 → 保存为模板…”保留当前工程的主稿、章节和资源，也可以在模板库导入工程 ZIP。以后从这里新建无需联网。
- **Overleaf** 公开模板可直接预览。首次使用某个模板时，Lowerleaf 会在已登录的账号下创建一个项目，免费账号即可。模板库与项目列表、偏好设置共用登录状态。只有首次创建的文稿关联该项目，之后使用本地模板生成的副本互相独立。
- **Typst Universe** 无需登录或安装 Typst 命令行。首次使用时由自带引擎下载所选版本和排版需要的依赖包。请保留本机的包缓存，以便离线排版。

### 信息与日志（源码版）

“文字”统计最近一次成功排版的可见内容。中文按字，英文按词，连续数字算一项。例如 `中文 LaTeX 2026` 的统计结果为 4。

## 运行环境

当前发布 **Windows x64** 版。LaTeX 使用本机的 TeX Live，已在 TeX Live 2026 上验证 pdfLaTeX、XeLaTeX 和 LuaLaTeX。Typst 编译器随包提供。遇到本地缺少的 Typst 包，可以为本次会话授权下载。

**Linux x86_64** 目前从源码运行，见 [Ubuntu 构建和启动步骤](LINUX.md)。

**macOS（Apple 芯片）** 可下载 [DMG 或 ZIP 预览版](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.9.7-macos.1)。应用使用临时签名，未经 Apple 公证，首次启动可能被系统拦截。已内置 Typst，使用 LaTeX 需另装 TeX Live 和 Poppler。详见 [安装、字体和打包步骤](MACOS.md)。

界面默认使用简体中文。按 <kbd>Ctrl</kbd> + <kbd>,</kbd> 打开偏好设置，切换中英文。Mac 上使用 <kbd>⌘</kbd> + <kbd>,</kbd>。

在当前 Windows 源码版中，可以连续滚动浏览设置，或点击左侧分类跳转。按 <kbd>F1</kbd> 查看和添加快捷键，默认按键仍然可用。在「关于 Lowerleaf」中可手动检查更新。

[许可证](LICENSE) · [致谢与源码](THIRD_PARTY.md) · [代码架构](ARCHITECTURE.md) · [历次发布](https://github.com/Renakoni/Lowerleaf/releases)
