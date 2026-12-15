# Lowerleaf

[![Release](https://img.shields.io/badge/release-v0.6.33_Demo-blue)](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.6.33)
[![Platform](https://img.shields.io/badge/platform-Windows_x64-0078D6)](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.6.33)
[![License](https://img.shields.io/badge/license-AGPL--3.0-orange)](LICENSE)
[![Benchmark](https://img.shields.io/badge/166_篇真实期刊-0_提前错图-brightgreen)](#真实期刊稿件实测成绩200-篇基准)

**告别云端编译卡顿与超时，也不再需要在 Overleaf 和本地 AI 编程助手之间来回复制粘贴。**

Lowerleaf 是一款仅 **8.4 MB 的纯 Rust 本地 LaTeX 桌面编辑器**，专为真实投稿工程打造：提供三大原生引擎（`pdfLaTeX` / `XeLaTeX` / `LuaLaTeX`）的**零误差提前预览**、**排版页原位编辑**、**自然段级 Word 式审阅修订**，以及与 **Codex / Claude Code / Git** 无缝共享本地磁盘源码的工作流。

[English](README.md) | [简体中文](README.zh-CN.md) | [下载 Windows 便携体验版 (`v0.6.33`)](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.6.33)

> **当前状态（`v0.6.33`，Windows x64 便携版）：** 已完成第一阶段核心技术验证，具备对外展示 Demo 和真实用户早期试用条件。运行需本机已安装 TeX Live（已在 Windows 11 x64 + TeX Live 2026 上完成验收）。

---

## 为什么做 Lowerleaf？

当前的学术 LaTeX 写作普遍卡在两种不完美的选择之间：
- **云端编辑器（如 Overleaf）**：上手方便，但在重型期刊稿上编译慢、受超时与配额限制，且天然割裂本地文件系统，难以让本地 AI 编程助手（Codex、Claude Code）、Python 绘图脚本和 Git 直接协同改稿。
- **传统本地 IDE**：文件在本地，但仍停留在“改源码 → 等全篇重编 → 看只读 PDF”的割裂循环，缺少在排版页上直接微调文字以及类似 Word 的导师审阅体验。

**Lowerleaf** 的设计原则非常克制：
1. **本地磁盘唯一真源**：左侧源码、右侧排版页与外部 AI Agent / Git 共享同一份本地 `.tex` 文件，支持外部变更感知与冲突保护。
2. **尊重原工程引擎，零误差提前预览**：不要求放弃现有期刊模板，也不强行把所有稿件切到 LuaLaTeX。最终导出严格由原工程指定的 `pdfLaTeX` / `XeLaTeX` / `LuaLaTeX` 生成；在此之前，通过多层带严格核验的快速路径提前交付与终稿逐像素一致的当前页画面。
3. **源码 / 排版 / 分栏三视图与原位编辑**：支持在排版页上直接点击改字、插入元素并精确写回 `.tex` 源码，支持跨 `\input`/`\include` 的多文件大纲跳转与鼠标锚点缩放。
4. **自然段级审阅模式（`Ctrl+Shift+E`）**：在源码或排版页上均可提出修订建议，按自然段展示词句级差异，支持精确挂词批注（`Ctrl+Alt+M`）、逐段接受/拒绝，以及通过工程 ZIP 与导师离线往返交接，接受前不污染正式 `.tex`。

---

## 真实期刊稿件实测成绩（200 篇基准）

为了避免“只在单页玩具样本上跑分”，我们选取了来自 **200 家不同期刊的 200 篇真实 arXiv 作者稿**（涵盖 32 个文档类；按 2024 SJR 最佳学科分区含 Q1 165 篇、Q2 30 篇、Q3 5 篇）。

- **166 篇**在指定原生引擎下取得了可独立复核的初稿与可见变化终稿（`163 篇 pdfLaTeX`、`3 篇 XeLaTeX`）。其余 34 篇原生初稿失败或无可见变化页（其中 19 篇在附加条件下可恢复核验，按纪律单独统计，不混入主表）。
- 同一固定版本 **`0.6.32`**（Windows 11 x64、TeX Live 2026、系统默认调度）逐篇串行重测全部 **166 篇**（核对 4,673 页初稿 + 4,675 页终稿）：

| 指标（166 篇真实期刊稿，`0.6.32`） | 最终成绩 |
|---|---:|
| 提前显示且与原生终稿画面逐像素一致 | **129 篇（77.7%）** |
| 静默退回等待整篇完成 | **37 篇（22.3%）** |
| 提前画面错误 | **0 篇** |
| 编辑器核对失败 | **0 篇** |
| 修改 → 首次吻合（中位数 / P95） | **3.64 秒 / 16.77 秒** |
| 修改 → 整篇完成（中位数 / P95） | **6.83 秒 / 19.60 秒** |
| 首次打开 → 就绪（中位数） | **13.52 秒** |
| 同时满足 ≤ 6 秒见正确画面且 ≤ 15 秒整篇完成 | **123 篇 / 166 篇** |

> **客观口径说明：** 对重型复杂期刊稿件，当前体验应准确描述为**按秒计的提前预览**（提前中位数比整篇完成早 3.21 秒），距离复杂稿件上的 Typora 式连续跟手仍有距离。另需说明：166 处编辑点中有 162 处为数学、插图、表格、多文件、版面与前置内容等硬场景，仅 4 处为普通正文（首次吻合 1.35–3.16 秒）。

### `0.6.33` 定向优化进展

`0.6.33` 在隔离预览副本中引入了受限范围的标题 `.aux` 预测，并在正式编译满足大图与恢复副本条件时暂缓首遍 PDF 写出（取消时可完整回滚）：

| 真实期刊定向案例 | `0.6.32` 首次吻合 | `0.6.33` 首次吻合 | `0.6.32` → `0.6.33` 整篇完成 |
|---|---:|---:|---:|
| **ESWA**（横向表格长标题） | 9.52 秒 | **5.10 秒** | 19.60 秒 → **12.25 秒** |
| **JOCS**（同名子图标题） | 4.34 秒 | **1.76 秒** | 8.25 秒 → **6.35 秒** |
| **EJOR**（牵涉目录与书签的章节标题，对照） | 5.04 秒 | 5.19 秒 | 7.74 秒 → 8.04 秒 |

*（`0.6.33` 尚未重跑全部 166 篇，因此上方整组成绩仍严格归属于 `0.6.32`。）*

### 核心性能瓶颈定位：`pdfLaTeX` 大型 RGBA 插图

200 篇稿件中，93 篇带有作者明确的投稿引擎配置，其中 **90 篇指定 `pdfLaTeX`**、3 篇指定 `XeLaTeX`。在全部 163 篇 `pdfLaTeX` 稿件中，整篇编译超过 15 秒的累计超时为 **88.5 秒**，其中 **80.4 秒（90.8%）** 集中在仅 **17 篇**登记了 ≥ 2,500 万像素 8 位 RGBA PNG 的大图稿件中（整篇中位数 **17.92 秒** vs. 其余 146 篇的 **6.40 秒**）。

---

## 核心架构原理

Lowerleaf 不修改用户本机的 TeX 引擎二进制文件，也绝不把投机预览产物拿去导出。每一条加速路径都有独立的不变式检查，无法证明等价时静默等待原生整篇完成。

```mermaid
flowchart LR
    Edit["编辑事件（源码 / 排版页 / 外部 AI Agent）"] --> Fast{"带核验的多层快速路径"}
    Edit --> Full["权威原生编译\n（latexmk + pdf/Xe/LuaLaTeX）"]

    Fast -->|"普通段落 / 公式 / 图注\n（原生段落试排 / rtex）"| Local["亚秒级局部纹理更新\n（与 Poppler 同像素网格对齐）"]
    Fast -->|"换图 / 等宽汉字替换"| Patch["PDF 增量对象热替换"]
    Fast -->|"通用正文修改\n（预热待命引擎 Standby）"| Standby["导言区挂起原生引擎\n+ 非当前页 1-bit PNG 几何替身\n+ .fls / .aux / lopdf 可达性审计"]

    Local --> Canvas["原生 egui 排版画布\n（0 误差提前画面）"]
    Patch --> Canvas
    Standby --> Canvas
    Full -->|"非压缩 SyncTeX +\nPDF 对象复用按页坐标回读"| Canvas
    Full --> Export["权威投稿级 PDF 导出"]
```

---

## 快速开始（Windows x64）

### 运行前提
- **Windows 10 / 11 (x64)**
- 本机已安装 **TeX Live** 并已加入系统 `PATH`（需要 `pdflatex`、`xelatex`、`lualatex`、`latexmk`、`pdftoppm`、`pdftotext`、`synctex`）。本轮在 **TeX Live 2026** 上验证通过。

### 方式一：直接下载便携包（推荐）
1. 前往 [GitHub Releases](https://github.com/Renakoni/Lowerleaf/releases) 下载 `Lowerleaf-0.6.33-windows-x64.zip`。
2. 解压后直接运行 `Lowerleaf.exe`。
3. 打开 `.tex` 文件、论文工程目录或工程 `.zip`（支持直接拖入窗口）。

### 方式二：从源码构建
需要 Rust（2024 edition 工具链）：

```powershell
# 直接编译运行
cargo run --release

# 打包 Windows x64 便携版 ZIP（会自动下载并校验伴随引擎 rtex v0.0.11）
powershell -ExecutionPolicy Bypass -File scripts/package.ps1
```

---

## 当前限制与下一阶段优先级

- **需本地 TeX Live**：便携包约 8.4 MB，暂不内置 TeX 发行版。
- **目前仅验收 Windows x64**：macOS / Linux 适配尚未完成全套验证。
- **下一轮研发重点**：
  1. 攻坚 `pdfLaTeX` 大型插图（含带 EXIF 的 PNG 与多小图稿件）及整篇编译加速。
  2. 验证渐进式首屏，缩短打开大稿时的空白等待。
  3. 在重型期刊稿件中专项验证普通正文的连续输入延迟。
  4. 扩充国内期刊、硕博学位论文（如 `ctex` / SJTUTeX）与中文字体基准。

---

## 开源许可

本项目采用 **[GNU Affero General Public License v3.0 (AGPL-3.0)](LICENSE)** 协议开源。

- 你可以按照 AGPL-3.0 条款自由使用、研究、修改与分发 Lowerleaf。
- 如需商业闭源授权或合作，请提交 Issue 或联系仓库作者。

## 致谢与第三方声明

- 伴随 LuaTeX 实时引擎：[`realtime-tex`](https://github.com/HenryXiaoYang/realtime-tex)（MIT）
- 界面与底层库：[`eframe` / `egui`](https://github.com/emilk/egui)、[`lopdf`](https://github.com/J-F-Liu/lopdf)、`stet-fonts`、`fontdone`（完整许可声明见 [`assets/`](assets/)）
