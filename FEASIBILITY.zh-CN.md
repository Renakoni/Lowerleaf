# 本地所见即所得 LaTeX 编辑器可行性调研

2026-12-09 · Windows 实测 · 面向已有 LaTeX 工程和本地 Codex 工作流

**值得做。** 打开一个论文目录，在排版后的页面上把“方法”改成“算法”，磁盘上的章节文件随之改变。Codex 再改同一份文件，打开的页面跟着更新。这个工作流已有可复用的排版引擎和页面编辑器。本项目最值得投入的是让两条编辑路径在真实论文中都可靠，尤其是中文、多文件和人机同时修改的情况。

本报告按“手里有原始工程、作者在应用内编辑页面、交付时导出标准 PDF”评估。只有一份外部 PDF 时，源文件名、注释、宏调用和作者的组织方式可能已经丢失。同一页上的 “Echo” 既可能来自四个源码字符，也可能来自一个宏。这样的页面可以编辑，恢复原稿则需要额外的来源信息。

## 三个指定项目，各自解决了哪一步

| 项目与调研版本 | 已有实现 | 对本项目的取舍 |
|---|---|---|
| **realtime-tex** `b354552`，v0.0.11，MIT | Rust 宿主调度常驻 LuaLaTeX。前台交回段落的字形、位置和跨页片段，后台重新计算分页、浮动体和引用。`rtex serve` 用标准输入输出收发 JSON 行，支持把编辑后的整个文件交给 `set_document`。 | 直接作为首选排版引擎。读取事件中的版本和精确度标志，整页绘制有降级时显示对应 PDF。`spans` 给出源码块的字节范围，逐字符光标仍要由宿主建立。[嵌入接口](https://github.com/HenryXiaoYang/realtime-tex/blob/b3545523fa5628ed8dcf9eba715dea171e33515f/docs/embedding.md) |
| **Papilot** `fa1c210e`，MIT | 能点选 PDF 上的一段话，在源码面板直接修改并保存，整个过程可以不用 AI。也能圈出公式或图，让代理在独立 Git worktree 改稿，再在页面上接受或拒绝。源码锚点带文件、版本、行范围和引文。 | 借鉴从页面提出修改、查看排版差异、接受改动的交互，以及文件已改变时保留草稿的处理。直接打字的光标需要更细的映射。Papilot 自己的差异定位也会放弃有歧义的字形匹配。[页面编辑入口](https://github.com/PapilotAI/papilot/blob/fa1c210edc3a46d1a8a3495a6a84a3fe6731e399/src/web/pdf-tool-rail.tsx) · [保存与版本检查](https://github.com/PapilotAI/papilot/blob/fa1c210edc3a46d1a8a3495a6a84a3fe6731e399/src/server/manuscript-source.ts) · [字形匹配](https://github.com/PapilotAI/papilot/blob/fa1c210edc3a46d1a8a3495a6a84a3fe6731e399/engine/src/render/source-spans.ts) |
| **Ayakaleaf Pro** `ab562773d4`，AGPL-3.0 | 编译服务调用 `latexmk -synctex=1`，前端把反向搜索结果交给“打开文件并跳到该行”。MCP 将编译、日志、产物和批注等操作提供给代理。另有项目历史、变更跟踪和文献管理集成，部署使用 MongoDB、Redis 等服务。 | 借鉴编译诊断和后续的代理接口。首版里，Codex 直接编辑本地文件已经足以进入预览流程。独立实现本地服务可以控制部署体积。若直接移植其代码，需按 AGPL 的条件处理。[编译调用](https://github.com/ayaka-notes/ayakaleaf-pro/blob/ab562773d4e024db37487a83d4e7dc0b6c14ccfe/services/clsi/app/js/LatexRunner.js) · [反向定位](https://github.com/ayaka-notes/ayakaleaf-pro/blob/ab562773d4e024db37487a83d4e7dc0b6c14ccfe/services/web/frontend/js/features/pdf-preview/hooks/use-synctex.ts) · [MCP](https://github.com/ayaka-notes/ayakaleaf-pro/tree/ab562773d4e024db37487a83d4e7dc0b6c14ccfe/services/web/modules/mcp-server/app/src) |

### 已经能在排版页面上打字的参考实现

**与设想最接近的是同一作者的 realtime-tex-desktop。** 它用 Rust 和 GPUI 绘制页面，支持正文光标、选区、输入法、撤销、原位打开源码和公式编辑面板。`glyphmap.rs` 将页面字形与源码中可见的字符对齐，处理部分连字和引号。`caret.rs` 再将可编辑字符关联到 UTF-8 字节范围。数学和宏生成的内容可以作为整体处理。这比从空白画布实现光标更接近可用起点。[桌面项目](https://github.com/HenryXiaoYang/realtime-tex-desktop/tree/03320c72ab3349352c4b178ff8109401a2f3967b) · [字形映射](https://github.com/HenryXiaoYang/realtime-tex-desktop/blob/03320c72ab3349352c4b178ff8109401a2f3967b/src/document/glyphmap.rs) · [光标](https://github.com/HenryXiaoYang/realtime-tex-desktop/blob/03320c72ab3349352c4b178ff8109401a2f3967b/src/document/caret.rs)

这个项目也考虑了 Codex。它每 250 ms 检查打开文件的状态，等变化稳定后读取。有未保存的人工修改时保留双方内容，保存前再检查磁盘。可从这里借用冲突交互。浏览器本地服务还需要覆盖未打开的章节、`.bib`、样式和图片变更。该检出版本默认下载 rtex v0.0.8，接入 v0.0.11 要核对协议和渲染结果。桌面项目为 Apache-2.0，复用代码时应保留相应 NOTICE。[磁盘同步](https://github.com/HenryXiaoYang/realtime-tex-desktop/blob/03320c72ab3349352c4b178ff8109401a2f3967b/src/ui/editor/disk.rs) · [版本固定](https://github.com/HenryXiaoYang/realtime-tex-desktop/blob/03320c72ab3349352c4b178ff8109401a2f3967b/src/engine/download.rs) · [NOTICE](https://github.com/HenryXiaoYang/realtime-tex-desktop/blob/03320c72ab3349352c4b178ff8109401a2f3967b/NOTICE)

## 论文里的 1 ms，到底测了什么

Clemens Lode 的预印本《Real-Time LuaTeX: Recompiling Large Documents in 1 ms》把输入过程拆成两个时间尺度。给定相同的字体、行宽、段落参数和必要上下文，常驻 LuaTeX 可以只为正在写的段落断行，直接从节点中提取字形位置。整段增高之后，下一页的图移到哪里、页码怎样变化，由后台完整编译确定。表 1 的段落断行中位数为短段 **0.17 ms**、四到五行 **0.70 ms**、十行以上 **1.99 ms**。表 3 加入节点遍历和进程通信后的短段、中段往返为 **0.79 ms、6.11 ms**。浏览器绘制、启动、输入法和全篇收敛需要另外测。论文的 Typst 对照还包含全局布局，两列完成的工作量不同。[本地论文，第 2–3 页，表 1、3、4](../lode-realtime.pdf) · [作者公开稿](https://www.tug.org/tug2026/preprints/lode-realtime.pdf)

rtex 上游另测了 10、100、300 页的生成书稿。在一台 Linux 虚机的热会话中各做 300 次单字符修改，四行段落从 `apply_edit` 到宿主拿到更新的中位数为 0.91、1.12、1.11 ms。当段落依赖页面状态、导言区改变、上下文过期或存在编译错误时，宿主可保留最后一次成功的页面，等相应版本的结果再替换。[上游基准及口径](https://github.com/HenryXiaoYang/realtime-tex/blob/b3545523fa5628ed8dcf9eba715dea171e33515f/docs/benchmarks.md) · [快速路径条件](https://github.com/HenryXiaoYang/realtime-tex/blob/b3545523fa5628ed8dcf9eba715dea171e33515f/docs/how-it-works.md)

## Windows 实验

环境为 Core i9-12900H、TeX Live 2026、LuaHBTeX 1.24.0、rtex 官方 Windows x64 v0.0.11。页面点击用 PDF 中实际单词的边框中心模拟，外部编辑用本地文件写入模拟。三个指定项目和桌面应用的产品能力按源码和文档核对。以下实测覆盖命令行编译和服务通信。

| 实验 | 观察结果 | 能据此决定什么 |
|---|---|---|
| 点击子文件中唯一的普通词 | `pdftotext -bbox` 取到 `amber` 的页面坐标。`synctex edit` 指向 `parts/intro.tex` 第 1 行，列 `-1`。确认该纯文本行只有一个匹配后写成 `cobalt`，重新编译能读出新词，主文件及子文件其余字节保持原样。 | 对唯一且结构明确的原文，可以形成“页面选择 → 局部改源 → 新 PDF”的闭环。 |
| 同行两个字面量和一个宏打印相同文本 | 源码为 `Echo and \labelword{} and Echo again.`，宏展开为 `Echo`。三个不同坐标均返回同一子文件第 3 行、列 `-1`。 | SyncTeX 很适合定位附近源码。自动写回还需要知道点击的是哪个字面量或哪个宏。仅凭这一行和选中的词会选错。 |
| 像 Codex 一样改磁盘上的英文章节 | 一页 `article`，先等版面收敛，再修改 `intro.tex`，宿主用 `set_document` 传入。首次请求 **77.18 ms**。再做 30 次等长交替替换、每次间隔约 20 ms，宿主发送到解析出同版本段落事件 **P50 0.80 ms，P95 1.01 ms**。最终 PDF 含最后一次修改，整页 150 dpi 灰度像素与独立 LuaLaTeX 编译一致。 | 子文件改动可以快速进入引擎，且样例可正确导出。计时从读完文件开始，未包含文件监听、浏览器传输、绘制与屏幕刷新。 |
| 中文及首次编辑 | 单文件 `ctexart`、Fandol 的一次 CLI 编辑收到了 `ok` 段落事件，引擎自报 **0.872 ms**，首次编辑宿主实际等待 **528.640 ms**。另测把中文正文放进 `\input` 子文件，热会话一次更新未在 90 秒内完成，尚未定位根因。相同结构走完整 LuaLaTeX 编译，两次修改均可从 PDF 读回。 | 单文件结果不能推广到中文学位论文。首版应给用户保留完整编译通路，把中文多文件和输入法列为发布条件。 |

复测脚本覆盖普通词回写、同词歧义、中文完整编译、英文热编辑及导出像素对照。它只操作临时样例。准备 `lualatex`、`synctex`、`pdftotext`、`pdftoppm` 和 Fandol 字体，将官方 rtex 压缩包解压后，从本报告所在目录运行以下命令。中文热会话超时单列为调查发现，脚本默认不重复该场景。[复测脚本](research/probe.py) · [rtex v0.0.11](https://github.com/HenryXiaoYang/realtime-tex/releases/tag/v0.0.11)

~~~powershell
python research/probe.py --rtex C:\tools\rtex\bin\rtex.exe
~~~

## “可编辑 PDF”该从哪些项目借东西

| 参考路线 | 它能改什么 | 在这里的位置 |
|---|---|---|
| Mozilla PDF.js | 渲染真实 PDF，提供可选择文本层、自由文本批注等。文本选择和批注编辑各有对应组件。 | 适合显示完整编译页、选字和批注。若用户批注“删掉这句”，应用还要决定对应的 `.tex` 范围。[文本层](https://github.com/mozilla/pdf.js/blob/master/src/display/text_layer.js) · [自由文本批注](https://github.com/mozilla/pdf.js/blob/master/src/display/editor/freetext.js) |
| PDF4QT / PDFium | PDF4QT 有“编辑页面内容”的交互。PDFium 可修改已有文本对象并重新生成页面内容流。 | 可借鉴命中测试、缩放和对象操作。直接保存这些改动后，下一次从 `.tex` 编译仍会恢复原文。PDF 对象没有所需的 LaTeX 参数身份。[PDF4QT 编辑插件](https://github.com/JakubMelka/PDF4QT/blob/ad154731d1a92c4c0c626ec813b7fa8d69d09e7c/Pdf4QtEditorPlugins/EditorPlugin/editorplugin.cpp) · [PDFium 页面编辑 API](https://github.com/chromium/pdfium/blob/main/public/fpdf_edit.h) |
| i-LaTeX，CHI 2022 研究原型 | 在 PDF 上点公式、表格或图片，操作专用控件，再修改源代码。其 `.sty` 给 PDF 批注加入唯一 ID，并把同一 ID、文件和位置写入旁路映射文件。 | 这是结构化回写的先例。原型要求 `imaths`、`itabular` 等专用标记。兼容旧稿时可在临时编译副本上尝试标记，逐例检查标记前后的排版一致性。项目注明仅支持 macOS/Linux。[实现说明](https://github.com/exsitu-projects/ilatex/blob/5e888e422561d97849e44cafb82b9a83fc41959b/TECHNICAL-GUIDE.md) · [论文](https://doi.org/10.1145/3491102.3517494) |

## 本地服务的最小设计

1. **同一份磁盘源码。** 一个只监听回环地址的进程打开工程根目录和主文件。浏览器通过本机 HTTP 打开项目，经 WebSocket 接收排版事件。左侧源码、右侧排版页、Codex 三者共享现有 `.tex` 文件。服务跟踪工程输入依赖，合并编辑器原子替换文件产生的事件。`.tex` 正文变化传入 rtex，文献、样式、图片或导言区变化使对应布局失效。宿主负责落盘和更新 rtex 的内存会话。普通文字保存为最小字节补丁，保留注释、宏定义、换行和编码约定。
2. **页面的三层信息。** 同版本的整页为底，快速返回的段落按字形位置局部重绘，第三层保存字符选择、光标与输入法组合态。将浏览器坐标换算为页内坐标，再找段落、字形簇和合法插入点。中文 IME 组合期间先显示草稿，提交时写回一次。JS 的 UTF-16 索引、用户可见的字素簇与 Rust 的 UTF-8 字节偏移需要显式转换。翻页、缩放或两栏排版后继续用源位置维持选区。
3. **每个可写区域都有来历。** 绑定“工程内文件、源码版本、UTF-8 范围、节点类型、页面几何”。已知字面段落和 `\emph{...}` 的文本参数可做字符级修改。引号、自动断词、连字、重复文本须结合源片段验证。对未知宏展开或多个候选，一次点击打开相应源码片段。引用编号给出引用键，公式先编辑同一公式的 TeX，图宽可映射到 `\includegraphics` 的已知参数。rtex 可选的 `math_owner_attribute` 还能传回数学原子 ID 和部分空槽位置。源范围、ID 分配、宏归属和版本仍由宿主维护。[数学来源元数据](https://github.com/HenryXiaoYang/realtime-tex/blob/b3545523fa5628ed8dcf9eba715dea171e33515f/docs/embedding.md#math-source-ownership)
4. **让 Codex 和人都能持续写作。** 每个页面补丁携带基准版本和被替换的原文。先核对最新磁盘内容，遇到已改变的目标就保留草稿并显示局部差异。旧预览事件不能覆盖新输入。原子替换可避免写出半个文件，独立进程的并发覆盖还需验证，特别是外部工具恰在检查与写入之间保存的情形。重命名、删除、自己的写回触发监听和多文件批量修改都进入验收。
5. **最终导出服从项目的编译配置。** LuaLaTeX 工程优先走 rtex。已有 XeLaTeX、pdfLaTeX 模板保留原引擎的完整编译和 SyncTeX 跳转。对页面过期、编译失败、引用尚未收敛等状态给出可见反馈，导出取当前版本的完整编译产物。这样用户拿走 `.tex` 和 `.pdf` 后仍可按原有流程投稿。

**Rust 的价值在本地服务。** 文件监听、版本校验、进程管理、字节补丁和 rtex 都适合 Rust，页面先用系统已有的浏览器。此次下载的 rtex Windows 包约 **4.85 MB**，其中 `rtex.exe` 解压后约 **7.60 MB**，按十进制计。这个包依赖本机 LuaLaTeX。桌面参考项目给出的完整 TeX Live 安装方案即使省略文档仍约 **5 GB**。优先发现已有发行版，分别衡量服务下载量、TeX 和字体的磁盘用量、运行内存及首次打开时间。若以现成桌面编辑器为产品，直接扩展其 GPUI 界面是更短路径。本地服务加浏览器需要自己接入页面渲染与输入。[运行依赖与安装说明](https://github.com/HenryXiaoYang/realtime-tex-desktop/blob/03320c72ab3349352c4b178ff8109401a2f3967b/README.md#requirements)

## 第一版怎样验收

| 顺序 | 作者能做的事 | 建议通过条件 |
|---|---|---|
| 1. 先验回写 | 在双栏稿件的第二栏选一句正文，将其中一个词改成另一个，撤销，再看源码。 | 在含 `\input`、重复段落、连字、注释、`\emph` 和宏展开的固定样本中，逐例比对预期文件与字节差异，歧义样本零误写。另记可直接编辑的正文比例，避免靠全部退回源码来通过。 |
| 2. 再接实时页面 | 同一窗口既看见自己的输入，也看见 Codex 改另一个章节。 | 在 10 页和 100 页稿上分别记录首次打开、首次编辑、热输入到屏幕绘制 P50/P95、外部保存到显示、全篇收敛。建议热正文输入到绘制先以 **P95 ≤ 50 ms** 为目标。本次实验只测到了宿主收到事件。 |
| 3. 最后验真实投稿 | 用一份真实中文学位论文和一份期刊模板编辑、保存、关闭重开、导出。 | 中文组合输入、重排跨页、文件外部改写、编译错误后恢复均保留稿件。在相同字体和引擎下，对最终页数、交叉引用、文献及逐页渲染做基线比对。中文多文件快速更新通过前，产品应明确显示正在使用完整编译。 |

建议从 `rtex serve` 和桌面项目的 `glyphmap`、`caret` 开始，先交付“点击并改对一个词，Codex 同时能看见和修改同一稿件”。这个闭环成立之后，再接 Papilot 的页面批注与逐项审稿。此次额外保留了两个源码检出，位于工作区的 `ref/realtime-tex-desktop` 和 `ref/ilatex`。
