# Prism 的文稿导航、编译与 PDF 阅读

2026-12-11，在已登录的 Prism 编辑器中观察，和 Lowerleaf 0.6.10（`ce86b64`）对照。建议优先讨论两项阅读体验：在当前视图中按章节跳转，以及在鼠标所指位置缩放 PDF。编译方面，最值得借鉴的是让读者知道眼前的页面对应哪一版稿件。以下为设计讨论稿。[Prism](https://prism.openai.com/)

## 文件、大纲和 Tools 各占哪块空间

| 在 Prism 中操作 | 实际表现 | Lowerleaf 的取舍 |
|---|---|---|
| 打开 Files | 文件树在左栏上半部，大纲在下半部。文件较多时，两个区域可以分别滚动。 | 保留同栏上下排列。读长文时可以缩小文件树，把高度给大纲。 |
| 收起 Outline | 在本次窗口里，大纲从 248 缩到 48 CSS 像素，文件区从 399 增到 599。展开后恢复。分界处可拖动。 | 增加可拖动分界并记住用户选定的高度。现有文件区有 55% 的高度上限，大纲只有标题缩进和整区折叠。 |
| 选择章节 | 每行高 24 CSS 像素，每层缩进 16 像素；选中行有底色。有子项的行带箭头，首次单击定位，再点已选行可折叠其子项。 | 建议把两个动作分清：点标题跳转，点箭头折叠。读 PDF 时，当前章节也应可见。后者是 Lowerleaf 的设计建议。 |
| 打开 Tools | 右侧预览区切换为工具面板，顶端依次是 Project Info、Versions、Comments、Logs。切换标签复用同一块空间，关闭后回到 PDF。 | 优先沿用左侧活动栏的版本历史和批注。审阅时能同时看到批注与原页；再加右侧 Tools 会占用正在阅读的位置。 |

Prism 的大纲针对**当前打开的文件**。客户端观察其文本，约 200 ms 归并一次更新，通过 Worker 的 `PARSE_OUTLINE` / `OUTLINE_RESULT` 交换结果，按请求编号处理迟到结果。节点带源码行列，选择后交给编辑器定位。这条链路独立于 TeX 编译，所以章节导航可以先于新版 PDF 更新。[Prism 前端资源](https://prism.openai.com/_next/static/chunks/0ge0f1ts04qun.js)

Lowerleaf 已经能从主稿沿 `\input`、`\include` 收集七级标题，并记录文件与字节位置。当前点击章节会定位源码，在纯排版模式下还会切成分栏。建议保留跨文件索引：源码模式定位源码，纯排版模式滚到章节对应的 PDF 段落，分栏模式同步两边。PDF 与稿本一致时可复用 SyncTeX 和现有画布定位；新版尚在排版时，可先选中标题，等对应版本完成再定位，避免拿新行号查询旧 PDF。[索引](../src/app/navigator/index.rs) · [导航面板](../src/app/navigator/mod.rs) · [源码定位的版本检查](../src/app/commands.rs) · [PDF 定位](../src/typeset/edition/synctex.rs)

Tools 的四项也各有不同的使用频率。Prism 的 Project Info 会请求主文档的字数统计；Versions 展示版本，Comments 针对当前文件，Logs 可在结构化错误、警告和原始日志间切换。Lowerleaf 已有按需打开的文件属性和字数统计，后者按最终 PDF 的可见文字计数，含页码与参考文献。两个产品的“字数”口径不同。布局上可以维持现有菜单；日志入口按既定安排留在原处，版本与编译也应作为两个独立概念呈现。[文件属性与字数口径](../src/app/dialogs.rs) · [现有日志入口](../src/app/frame.rs)

## 一次编译从点击到可读经历了什么

使用 Playwright 点击一次已处于 **Compiled** 的按钮，沿用项目中的现有稿本。下表是同一次操作，以开始观察为零点；状态文字由约 110 ms 间隔的采样取得。HTTP 响应头到达、完整 PDF 下载及界面状态切换是三个不同的时间点。

| 相对时间 | 浏览器观察 |
|---|---|
| 约 0.13 s | 按钮变为 Compiling。 |
| 约 0.26–1.15 s | 浏览器提交异步 render 请求，收到 HTTP 202，响应声明正在处理，并提供状态查询和取消信息。请求包含主文档名、客户端状态向量和删除集更新。 |
| 约 1.22–6.30 s | 浏览器查询 render-status，本次响应直接给出 HTTP 200 和 `application/pdf`。 |
| 约 6.37 s | 界面显示 Downloading PDF。 |
| 约 16.38 s | 界面恢复 Compiled。另有成功返回的 SyncTeX 和日志请求。本次后端日志标明 pdfTeX 1.40.28、TeX Live 2025，预加载格式为 pdflatex。 |

这次观察确认了**沙箱执行排版，浏览器负责调度和显示**。这是已有工程的一次手动重编，16.38 秒包含调度、传输与前端处理，无法从中分离 TeX 运行时间，也不能当作自动编译的典型耗时。

### 连续输入时的调度

公开客户端的代码把前端划分为协作文档、编译调度、沙箱客户端和 PDF 显示几层。界面可见 Monaco 编辑器和独立的 PDF 画布。以下是已下发代码中的执行分支，未在用户稿件上输入文字做计时。[编译调度](https://prism.openai.com/_next/static/chunks/0ge0f1ts04qun.js) · [预览与编译控件](https://prism.openai.com/_next/static/chunks/0x4-kad_eypgy.js)

```mermaid
flowchart LR
    doc["浏览器中的协作文档"] --> outline["当前文件的大纲 Worker"]
    doc --> schedule["编译调度与稿本校验"]
    schedule --> sandbox["远端 TeX 沙箱"]
    sandbox --> pdf["PDF 字节"]
    pdf --> viewer["浏览器中的 PDF.js 阅读区"]
    sandbox --> sync["SyncTeX 定位数据"]
    sandbox --> logs["编译日志与诊断"]
```

1. **输入与触发。** 打开实时模式后，调度器订阅 Yjs 文档更新，记录本地修订与协作状态。连续输入静默约 1 秒后尝试提交。提交还要求工程已同步、主文档可用、后端就绪。打开工程、手动编译和启用保存时编译也有各自的触发路径。
2. **输入追上在途任务。** 实时模式遇到新编辑会中止旧的客户端请求；已取得任务信息时，前端也会尽力通知服务端取消。普通模式可让在途任务完成，再处理待编译的新版本。客户端另做代次检查，防止迟到结果覆盖新稿。服务端何时停止 TeX 进程，仅凭前端无法确认。
3. **取得结果。** 状态接口可以直接返回 PDF，也可以先返回任务状态，再提供结果地址。客户端按服务端建议间隔查询，缺省约 1 秒。结果校验并读成 PDF 字节后交给预览层。接口中的 `stream-v1` 描述结果传输；这次观察没有证据表明沙箱只编译可见页、只重排当前段落，或在 TeX 仍运行时逐页交付。
4. **显示与定位。** PDF.js 使用 Worker 解析 PDF，并按可见页及邻页渲染。已有成功预览可从缓存或最近结果恢复；“当前有可读 PDF”与“这份 PDF 对应最新稿本”分别记录。SyncTeX 和日志另行取得。未生成 PDF 时，前端有自动展示 Logs 中警告与错误的分支。

### 对 Lowerleaf 编译架构的含义

| 问题 | Lowerleaf 当前行为 | 建议 |
|---|---|---|
| 谁触发正式编译？ | 输入静默约 320 ms 后自动保存，worker 依据最近输入约 360 ms 的安静窗口处理工程，两者不是顺次相加。手动刷新也可触发。 | 保留本地节奏，用真实打字序列测响应；Prism 的 1 秒还服务于网络及协作同步。 |
| 输入比编译更快怎么办？ | 本地 worker 通常让在途的 latexmk 完成以复用辅助文件；发布前同时核对修订号和工程输入。失败时仍可读上次成功稿。 | 沿用版本检查。可在已有编译按钮的说明中区分“正在排新版、当前显示上次成功稿”和“当前稿已排版”。 |
| 什么最先能看到？ | 单词回显、受限的本地常驻 rtex 段落预览、首次构建时可能提早取得的首页，以及最终整篇 PDF，是不同阶段。含 ctex、luatexja 或相应中日韩字符的输入会回到正式排版路径。 | 评估中文写作体验时单列中文、多文件引用和跨页改动。英文热段落的延迟不能代表这些情形。 |
| 哪份可以导出？ | 普通导出会检查稿件、工程输入与最终 PDF 的一致性。审阅的已接受稿有独立导出路径。 | 阅读允许暂看旧稿，导出继续要求目标版本一致。 |

本地适合分别记录**最后一次输入到首个正确可见变化、整篇新版可读、最终可导出**三个时间，区分冷启动和热编辑。仓库历史实验中，英文热段落的 4.53–4.64 ms 是纹理就绪的中位数；500 页样稿连续输入后等待整篇新版的 8.87 s 是另一项单轮测量。它们都不是本次 Prism 手动重编的同条件对照。[保存与输入](../src/editor/mod.rs) · [本地编译调度](../src/typeset/worker.rs) · [首次预览与全篇编译](../src/typeset/compiler.rs) · [实时预览](../src/editor/preview.rs) · [导出校验](../src/editor/export.rs) · [历史实验](realtime-compile.zh-CN.md)

## 编译编排的公开资料与本地对照

对 Lowerleaf 最有价值的两个问题是：连续输入时，后台应该为哪一版稿件工作？一版 PDF 生成之后，读者还得等哪些工作才能看到当前页？

### Prism 如何安排一次编辑

| 时刻 | 公开客户端可核对的行为 | 对原生阅读器的意义 |
|---|---|---|
| 用户连续键入 | 实时模式在每次文档更新后重置约一秒的定时器；已有请求会收到取消信号。按钮与保存有独立的触发入口。 | 区分自动触发与用户主动刷新。停顿窗口可以用本地写作节奏确定。 |
| 用户输入快于编译 | 实时模式使旧请求失效。关闭实时模式时，在途请求可以完成，后续手动或保存请求只保留最近一次；稿件修订发生变化时再补编。 | Lowerleaf 可以让在途 TeX 写完可复用的辅助文件，同时跳过已过时稿件的后处理。 |
| 编译结果到达 | 只有当前请求的结果能成为新稿。客户端分别记录已有成功 PDF，以及这份 PDF 是否对应当前修订。随后按需取得 SyncTeX 和日志，并在写回前核对它们仍属于同一个 PDF 结果。 | 只读显示、源码定位和页上编辑可以有不同的就绪时间。旧页仍可读；定位和编辑需要与所示 PDF 同版的数据。 |
| 分析一次慢更新 | 客户端分别记录触发来源、等待就绪、请求开始、完成或取消，以及 PDF 下载耗时和字节数。页面纹理出现仍是另一个事件。 | 本地值得单独记录末次输入、TeX 启动、PDF 生成、当前页纹理就绪，以及源码定位可用。这样能看到时间花在哪一步。 |

这四行来自已发布的客户端代码。可从 `realtimeCompilation`、`new_edit`、`lastSuccessfulRenderMatchesCurrentDocument`、`blocked_duration_ms` 和 `pdf_body_download_ms` 复核。上文的手动重编观测只验证了提交、接收 PDF 和后续取日志的路径。[Prism 编译调度](https://prism.openai.com/_next/static/chunks/0ge0f1ts04qun.js)

**官方资料。** OpenAI 的排障文档明确写到刷新页面会强制干净重编，问题中列出了 Aux、toc 和 bbl。这给普通重编提供了一个实验对照。文中的 “Edit incrementally” 指建议作者小步修改并经常编译。发布公告介绍了 Crixet 的产品沿革；本次查到的官方材料没有进一步规定输入防抖、请求合并或页面发布顺序。官方迁移指南列出的关闭日期是 2027-01-01。[Prism 排障文档](https://help.openai.com/en/articles/20001050-troubleshooting-prism) · [发布公告](https://openai.com/index/introducing-prism/) · [迁移指南](https://help.openai.com/en/articles/20001615-prism-to-codex-migration-guide)

**可独立复核的参考。**

- LaTeX Workshop 将触发构建与执行队列分开。执行器串行运行构建计划，等待中的较新有效计划可以替换旧计划。这份源码最贴近 Lowerleaf 的连续输入场景。[执行器](https://github.com/James-Yu/LaTeX-Workshop/blob/4e04796420262dde43f4b62757d52d2f89693454/src/compile/executor.ts) · [构建流程说明](https://github.com/James-Yu/LaTeX-Workshop/blob/4e04796420262dde43f4b62757d52d2f89693454/src/compile/README.md)
- Crixet 的发布者在 2024 年 10 月介绍过用 Emscripten 在浏览器运行 pdfLaTeX；同一账号在 2025 年 12 月说明后来转向了服务端。第三方项目 OpenPrism 自称逆向 Prism，其编译模块默认调用本地 `latexmk`。前者解释了不同时期的架构描述，后者可供阅读本地实现。[早期发布帖](https://news.ycombinator.com/item?id=42009254) · [作者说明的公开存档](https://arctic-shift.photon-reddit.com/api/comments/ids?ids=nvhl1gz) · [第三方复刻的编译代码](https://github.com/nvmaditya/OpenPrism/blob/fb7b40971b1c9dc2940fd75f368b294e3400e701/backend/app/compile/engine.py)
- 如要研究编辑后哪些区域可先重排，Chen、Harrison、Minakata 的 *Incremental Document Formatting*（1988）直接讨论 VORTEX 如何针对受影响的文档区域重新排版和显示。另有题名直接对比 Prism 的 Bibby AI 预印本，其实验测量编译错误诊断与修复。两份材料回答的问题不同。[VORTEX 论文](https://doi.org/10.1145/62506.62523) · [Bibby AI 预印本](https://arxiv.org/abs/2602.16432)

### 当前页在等什么

Lowerleaf 的正式排版路径在 TeX 结束后先复制 PDF，建立 SyncTeX 索引，对整篇运行 `pdftotext -bbox-layout`，然后解析全部页面词框。工作线程拿到完整的 `Edition` 才做最终修订与输入校验，编辑器随后请求页面纹理。首次构建可能提早显示封面，已有稿件中间页的正式更新仍经过上述路径。这也意味着一份在 TeX 运行期间已过时的稿件，仍可能花时间生成一整份不会发布的索引。[编译](../src/typeset/compiler.rs) · [索引与栅格化](../src/typeset/edition/mod.rs) · [修订校验](../src/typeset/worker.rs) · [页面发布](../src/editor/preview.rs)

2026-12-11，在后台生成一份固定的 300 页英文单栏稿，每页六个正文段落、显式换页。用 pdfTeX（TeX Live 2026）编成一份 PDF，随后用 Poppler 25.02.0 处理同一文件。每种顺序先预热一次，再各跑六轮，每对交换先后次序。两个命令串行执行，均含进程启动和输出写盘；绘图参数与 Lowerleaf 一致，指定第 151 页、长边 1700 像素。

| 同一 PDF 的处理顺序 | 第 151 页 PNG 就绪，中位数 | 两项工作均完成，中位数 |
|---|---:|---:|
| 提取全篇词框，再画第 151 页 | 4.19 s | 4.19 s |
| 先画第 151 页，再提取全篇词框 | 0.89 s | 4.12 s |

每一对中，当前页就绪时间差的中位数是 **3.30 s**。十二次的 PNG 字节完全一致，SHA-256 为 `c6540a66826c9b1c10ce3a32ad2ddaba3bb9dc01b588fc1dd6afa7f40f8e0ca0`。测量从已有 PDF 开始，到 Poppler 写出文件为止；应用内还要计入修订校验、索引解析、纹理上传和屏幕刷新。它给出这份长稿上可挪出阅读等待路径的时间，产品端到端收益仍需实测。

**建议的改动顺序。** 第一处放在 TeX 结束与建立索引之间：修订已经过时就跳过该稿的读取和索引，保留 TeX 产物供下一版复用，并保留发布前的最终校验。第二处针对当前修订：基于同一份稳定的 PDF 副本先画读者停留的页；页数或尺寸改变时按新稿重算连续画布的位置。等同版词框与 SyncTeX 齐备后再开放依赖它们的点选、源码跳转和页上编辑。最后验证“旧任务运行时又输入”“在中页编辑后翻页”“编译失败后修复”三条轨迹，分别记录正确新页可读、定位可用和最终可导出的时间。已有英文短段热预览和需走全篇排版的中文跨页修改应分别统计。

## Ctrl＋滚轮的实际作用域

在 Prism 的 PDF 区域发送一次 Ctrl＋滚轮。适合宽度时纸面宽 472 CSS 像素，手势后变为 704 像素，工具栏显示 118%；源码栏始终宽 810 像素，浏览器视口缩放系数始终为 1。预览容器的水平和垂直滚动位置同时调整，观察期间没有 render 提交。操作后已恢复原倍率和阅读位置。客户端监听预览容器的 wheel，以鼠标所在的页内位置为锚点，并按动画帧合并更新。[Prism 缩放实现](https://prism.openai.com/_next/static/chunks/0x4-kad_eypgy.js)

**Lowerleaf 0.6.10 尚无 PDF 专用 Ctrl＋滚轮。** 菜单已有 55%–250% 缩放，画布在改宽时照顾阅读中心的纵向位置。egui 0.31.1 会把修饰键滚轮转换成缩放增量，当前 PDF 画布没有消费它。建议让手势只在指针位于 PDF 时更新现有倍率，把指针所指的页内坐标固定在屏幕同一位置。这样看公式或图注时，放大后无需再找一遍；普通滚轮仍连续翻阅。这个改动可以与编译系统独立讨论和实现。[缩放控件](../src/app/paper/toolbar.rs) · [连续画布](../src/app/paper/canvas.rs) · [egui 输入处理](https://docs.rs/egui/0.31.1/src/egui/input_state/mod.rs.html)

## 证据范围

浏览器页面标记的 Prism 发布版本为 `b58051f6369a3670862acb36917a5fce06096f53`。关键代码可用下列语义锚点重查。

| 公开资源 | SHA-256 | 锚点 |
|---|---|---|
| `0ge0f1ts04qun.js` | `f2f43e6e3aea9bc94b30b0562b76a6a271ac356237e25bcdb896458efee4d371` | `PARSE_OUTLINE`、`openFileByLineAndColumn`、`lastSuccessfulRenderMatchesCurrentDocument`、`renderMode=async` |
| `0x4-kad_eypgy.js` | `32ca0defcd7b0d45fcbf949ef3d1cf5a6f6909d2c99d8f810ce786826d0c6a29` | `compileButtonLabel`、`getPdfjs`、`anchorViewport`、`pendingZoom` |

REA 对预览等选定资源的静态分析记录为 `ev_90aa435aeaeb75a285b74a580603d342bb3a5889df668e4778b4f25529b62eea`。主包整体 AST 分析超时，因此对主包的判断使用对应哈希下的定点源码阅读，并与运行时观察互证。当前证据能确认本次项目使用的引擎、客户端如何提交和消费结果；沙箱内部的缓存命中、重跑范围、并发策略和其他项目的引擎配置仍未知。
