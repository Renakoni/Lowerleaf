<div align="center">

# Lowerleaf

**在本地写 LaTeX 和 Typst，边写边看排版。**

[下载 Windows x64 版](https://github.com/Renakoni/Lowerleaf/releases/latest) · [English](README.md) · [反馈问题](https://github.com/Renakoni/Lowerleaf/issues)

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

## 运行环境

当前发布 **Windows x64** 版。LaTeX 使用本机的 TeX Live，已在 TeX Live 2026 上验证 pdfLaTeX、XeLaTeX 和 LuaLaTeX。Typst 编译器随包提供。遇到本地缺少的 Typst 包，可以为本次会话授权下载。

**Linux x86_64** 目前从源码运行，见 [Ubuntu 构建和启动步骤](LINUX.md)。

界面默认使用简体中文。按 <kbd>Ctrl</kbd> + <kbd>,</kbd> 打开偏好设置，随时切换中英文。

[许可证](LICENSE) · [致谢与源码](THIRD_PARTY.md) · [代码架构](ARCHITECTURE.md) · [历次发布](https://github.com/Renakoni/Lowerleaf/releases)
