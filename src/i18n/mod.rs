//! User interface strings. Commands and persisted settings never depend on translated labels.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Language {
    #[serde(rename = "en")]
    English,
    #[default]
    #[serde(rename = "zh-CN", other)]
    Chinese,
}

// Each application window runs in its own process. Background jobs can also
// produce messages, so they read the same language as the UI thread.
static CURRENT: AtomicU8 = AtomicU8::new(Language::Chinese as u8);

impl Language {
    pub(crate) fn activate(self) {
        CURRENT.store(self as u8, Ordering::Relaxed);
    }
    fn current() -> Self {
        match CURRENT.load(Ordering::Relaxed) {
            n if n == Self::English as u8 => Self::English,
            _ => Self::Chinese,
        }
    }
}

// Pair translations at the definition so a missing language is a build error.
macro_rules! labels {
    ($($key:ident => $zh:expr, $en:expr;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub(crate) enum Text { Empty, $($key,)+ }

        impl Text {
            pub(crate) fn get(self) -> &'static str {
                self.in_language(Language::current())
            }

            pub(crate) fn in_language(self, language: Language) -> &'static str {
                match self {
                    Self::Empty => "",
                    $(Self::$key => match language {
                        Language::Chinese => $zh,
                        Language::English => $en,
                    },)+
                }
            }
        }

        #[test]
        fn every_label_has_both_translations() {
            for key in [$(Text::$key,)+] {
                for language in [Language::Chinese, Language::English] {
                    assert!(!key.in_language(language).trim().is_empty(), "{key:?}");
                }
            }
        }
    }
}

// Named arguments let each locale use its own word order. Rust checks both
// formats and the call sites without parsing templates on the editing path.
macro_rules! messages {
    ($($key:ident($($arg:ident),+) => $zh:literal, $en:literal;)+) => {
        $(pub(crate) fn $key($($arg: impl std::fmt::Display),+) -> String {
            match Language::current() {
                Language::Chinese => format!($zh, $($arg = $arg),+),
                Language::English => format!($en, $($arg = $arg),+),
            }
        })+
    }
}

labels! {

    // Menus and editing
    NewLaTeX => "新建 LaTeX 文稿", "New LaTeX document";
    NewTypst => "新建 Typst 文稿", "New Typst document";
    FromTemplate => "从模板新建…", "New from template…";
    NewWindow => "新建窗口", "New window";
    OpenFile => "打开文件…", "Open file…";
    OpenFolder => "打开工程文件夹…", "Open project folder…";
    Recent => "最近打开", "Open recent";
    QuickOpen => "快速打开工程文件…", "Quick open…";
    Save => "保存", "Save";
    SaveAs => "另存为…", "Save as…";
    FilePropertiesMenu => "文件属性…", "File properties…";
    Reveal => "打开文件位置", "Show in folder";
    Project => "工程", "Project";
    NewFile => "新建工程文件…", "New project file…";
    NewFolder => "新建文件夹…", "New folder…";
    CloneProject => "创建工程副本…", "Make a copy…";
    History => "版本历史", "Version history";
    CountMenu => "字数统计…", "Word count…";
    Import => "导入", "Import";
    OpenZip => "打开工程 ZIP…", "Open project ZIP…";
    CloneGit => "从 Git 克隆工程…", "Clone from Git…";
    AddFile => "添加文件到当前工程…", "Add file to project…";
    MergeReviews => "合并审阅意见 ZIP…", "Merge reviews from ZIP…";
    Export => "导出", "Export";
    ExportPdf => "排版稿 PDF…", "PDF…";
    ExportPage => "当前页 PNG…", "Current page as PNG…";
    Word => "Word（.docx）…", "Word (.docx)…";
    OpenDocument => "OpenDocument（.odt）…", "OpenDocument (.odt)…";
    Markdown => "Markdown…", "Markdown…";
    Html => "HTML…", "HTML…";
    Epub => "EPUB 电子书…", "EPUB…";
    ExportZip => "工程 ZIP（含审阅记录）…", "Project ZIP with reviews…";
    Print => "打印…", "Print…";
    Preferences => "偏好设置…", "Preferences…";
    CloseWindow => "关闭窗口", "Close window";
    HeadingLevel => "标题层级", "Heading level";
    Body => "正文", "Body text";
    HeadingOne => "一级标题", "Heading 1";
    HeadingTwo => "二级标题", "Heading 2";
    HeadingThree => "三级标题", "Heading 3";
    Paragraph => "段标题", "Paragraph";
    Subparagraph => "子段标题", "Subparagraph";
    Bold => "粗体", "Bold";
    Italic => "斜体", "Italic";
    Underline => "下划线", "Underline";
    Monospace => "等宽文字", "Monospace";
    NewParagraph => "另起一段", "New paragraph";
    LineBreak => "换行", "Line break";
    BlankLine => "插入一行留白", "Insert blank line";
    Centered => "居中段落", "Center paragraph";
    Quote => "引用段落", "Block quote";
    Bullets => "项目列表", "Bulleted list";
    Numbered => "编号列表", "Numbered list";
    Nest => "增加列表层级", "Increase list level";
    Unnest => "减少列表层级", "Decrease list level";
    Indent => "增加源码缩进", "Indent source";
    Outdent => "减少源码缩进", "Outdent source";
    Undo => "撤销", "Undo";
    Redo => "重做", "Redo";
    Cut => "剪切", "Cut";
    Copy => "复制", "Copy";
    Paste => "粘贴", "Paste";
    SelectAll => "全选", "Select all";
    FinishEditing => "完成排版页编辑", "Finish editing the page";
    FindInFile => "在当前文件中查找", "Find in file";
    FindReplace => "查找与替换", "Find and replace";
    FindInProject => "在工程中查找", "Find in project";
    InlineMathMenu => "行内公式…", "Inline equation…";
    DisplayMathMenu => "独立公式…", "Display equation…";
    MathSymbols => "数学符号", "Math symbols";
    LinkMenu => "超链接…", "Link…";
    LabelMenu => "标签…", "Label…";
    CrossReferenceMenu => "交叉引用…", "Cross-reference…";
    CitationMenu => "文献引用…", "Citation…";
    Image => "图片", "Image";
    Table => "表格", "Table";
    Comment => "批注", "Comment";
    Shortcuts => "键盘快捷键", "Keyboard shortcuts";
    Guide => "使用指南 ↗", "User guide ↗";
    GoToSource => "从排版页定位源码", "Go to source";
    Back => "返回上个阅读位置", "Back to reading position";
    Recompile => "重新排版", "Recompile";
    SourceOnly => "仅源码", "Source only";
    SplitView => "源码与排版", "Source and preview";
    PreviewOnly => "仅排版", "Preview only";
    ReviewMode => "审阅视图", "Review mode";
    ShowSidebar => "显示侧栏", "Show sidebar";
    GoToPreview => "从源码定位排版页", "Go to preview";
    Presentation => "演示模式", "Present";
    AutoCompile => "自动编译", "Auto compile";
    CleanCompile => "完整重编", "Clean build";
    File => "文件", "File";
    Edit => "编辑", "Edit";
    Format => "格式", "Format";
    Insert => "插入", "Insert";
    View => "视图", "View";
    Help => "帮助", "Help";
    SelectTableSize => "选择行列数", "Choose table size";
    InsertAtCursor => "插入到源码光标处", "Insert at source cursor";
    InsertOnPage => "插入到排版正文", "Insert on page";
    PickBody => "请点选可编辑的排版正文", "Click editable text on the page";
    ImagePath => "填写图片路径", "Enter image path";
    ChooseImage => "选择图片文件…", "Choose image…";
    NoRecent => "暂无最近打开记录", "No recent files";
    ClearRecent => "清空最近打开记录", "Clear recent files";
    ImageMenu => "图片…", "Image…";
    SaveAcceptedAs => "已接受的源文件另存为…", "Save accepted source as…";
    SaveSourceAs => "当前源文件另存为…", "Save current source as…";
    AcceptedPdf => "已接受稿 PDF…", "Accepted PDF…";
    SuggestedPage => "当前建议稿页面 PNG…", "Page with suggestions as PNG…";
    PrintAccepted => "打印已接受稿…", "Print accepted document…";
    PageImageHint => "导出当前页的排版图像，保留公式和插图。审阅标记属于屏幕视图。", "Save this page with equations and figures. Review markers stay on screen.";
    ConvertAccepted => "使用本机 Pandoc 转换已接受的源码", "Convert accepted text with local Pandoc";
    ConvertMarkdown => "使用本机 Pandoc 转换，图片沿用工程内的相对路径", "Convert with local Pandoc and keep relative image paths";
    ConvertPandoc => "使用本机 Pandoc 转换文稿", "Convert with local Pandoc";
    BodyHint => "将标题还原为正文", "Turn a heading into body text";
    SectionHint => "节 · \\section", "Section · \\section";
    SubsectionHint => "小节 · \\subsection", "Subsection · \\subsection";
    SubsubsectionHint => "子小节 · \\subsubsection", "Subsubsection · \\subsubsection";
    ParagraphHint => "\\paragraph · 标准 article 中与后文接排", "\\paragraph · Runs into the following text in the article class";
    SubparagraphHint => "\\subparagraph · 标准 article 中缩进并与后文接排", "\\subparagraph · Indented run-in heading in the article class";
    LineBreakHint => "Shift+Enter 在正文中换行，在标题中进入正文", "Shift+Enter breaks a line or starts body text after a heading";
    BlankLineHint => "在最终排版中留出一行高度", "Leave one line of space in the output";
    ToggleSidebar => "显示或收起侧栏 · F9", "Toggle sidebar · F9";
    Preview => "排版", "Preview";
    Split => "分栏", "Split";
    Source => "源码", "Source";

    // Files, templates and export
    LoadExternalFirst => "请先载入外部更改", "Load external changes first";
    FinishEdit => "请先完成当前编辑", "Finish editing first";
    ChooseDocument => "请先选择一份文稿", "Select a document first";
    NewWindowFailed => "无法打开新窗口", "Could not open a new window";
    RecentChanged => "最近打开记录已更新", "Recent files have changed";
    OpenProjectZip => "打开工程或模板 ZIP", "Open a project or template ZIP";
    ProjectZip => "工程 ZIP", "Project ZIP";
    OpenProject => "打开 LaTeX 或 Typst 工程", "Open a LaTeX or Typst project";
    FinishInput => "请先完成输入", "Finish typing first";
    ReviewZip => "选择导师返回的 Lowerleaf 工程 ZIP", "Choose a reviewed Lowerleaf project ZIP";
    LabelsInSource => "请在源码中插入标签或交叉引用", "Insert labels and cross-references in the source";
    NoUndo => "没有可撤销的编辑", "Nothing to undo";
    FileChanged => "文件已在外部更新", "This file changed on disk";
    Waiting => "正在等待排版", "Waiting for compilation";
    ProjectChanged => "工程已更新，请等待当前排版", "The project changed. Wait for compilation to finish.";
    DocumentFilter => "LaTeX / Typst 稿件或模板", "LaTeX or Typst document or template";
    Properties => "文件属性", "File properties";
    ProjectLocation => "工程位置", "Project folder";
    Unsaved => "尚未保存", "Not saved yet";
    MainFile => "编译主文件", "Main file";
    Typesetter => "排版引擎", "Typesetter";
    DraftSize => "当前文本", "Current text";
    Count => "字数统计", "Word count";
    CountHint => "按最新排版 PDF 的可见文字统计，含标题、页码和参考文献。", "Counts visible text in the latest PDF, including headings, page numbers and references.";
    Close => "关闭", "Close";
    ArticleSource => include_str!("../../templates/article.tex"), include_str!("../../templates/en/article.tex");
    NotesSource => include_str!("../../templates/notes.tex"), include_str!("../../templates/en/notes.tex");
    TypstSource => include_str!("../../templates/article.typ"), include_str!("../../templates/en/article.typ");
    Gallery => "从模板新建", "New from template";
    BlankDocument => "空白文稿", "Blank document";
    BlankHint => "直接开始写正文", "Start writing on the page";
    TypstArticle => "Typst 学术文章", "Typst article";
    TypstHint => "中文示例、公式与表格", "An equation, a table and a cross-reference";
    Article => "学术文章", "LaTeX article";
    ArticleHint => "标题、摘要与章节", "Title, abstract and sections";
    Notes => "研究笔记", "Research notes";
    NotesHint => "研究问题与观察记录", "Questions and observations";
    ZipHint => "支持导入 LaTeX 或 Typst 工程 ZIP。", "Import a LaTeX or Typst project as a ZIP file.";
    ImportTemplate => "导入模板 ZIP…", "Import template ZIP…";
    TemplateGallery => "模板库 ↗", "Template gallery ↗";
    SignInOverleaf => "登录 Overleaf ↗", "Sign in to Overleaf ↗";
    TemplateZip => "模板 ZIP", "Template ZIP";
    SaveQuestion => "保存这份未命名稿件？", "Save this untitled document?";
    SaveHint => "保存后可以从磁盘继续编辑。", "Save a copy on disk to keep editing later.";
    SaveDialog => "保存…", "Save…";
    Discard => "放弃草稿", "Discard draft";
    Cancel => "取消", "Cancel";
    Untitled => "未命名", "Untitled";
    WaitForCompilation => "等待排版完成", "Wait for compilation to finish";
    NoPrintTool => "无法启动 PDF 打印工具 pdftocairo", "Could not start pdftocairo for printing";
    PrintClosed => "打印对话框已关闭", "Print dialog closed";
    SaveProjectFiles => "保存文件树中的源码、资源与工程批注", "Save project sources, assets and comments";
    ExportingAccepted => "正在导出已接受稿 PDF", "Exporting accepted PDF";
    FinishCurrentInput => "请先完成当前输入", "Finish the current input first";
    PdfInterrupted => "PDF 任务已中断", "PDF task interrupted";
    ShowLog => "查看日志", "View log";
    SwitchHint => "打开设置，应用后切换排版引擎", "Open settings to switch typesetters";
    ConvertEps => "转换 EPS 插图", "Convert EPS images";
    BatchSelect => "批量选择…", "Select multiple…";
    TrustFiles => "仅转换可信文件", "Convert only files you trust";
    Conflict => "文件冲突，草稿已保留", "File conflict. Your draft is intact.";
    SaveDraftAs => "草稿另存为…", "Save draft as…";
    ReadOnlySource => "源文件只读，请将草稿另存为新文件。", "This file is read-only. Save the draft under a new name.";
    RenameDraft => "请选择不同的文件名，保留外部修改。", "Choose a different name to keep the changes on disk.";
    UseDisk => "采用磁盘版本", "Use disk version";
    ExternalChanges => "检测到外部更改", "External changes detected";
    LoadChanges => "载入更改", "Load changes";
    RecompileToJump => "工程已更新，请重新排版后定位", "The project changed. Recompile to jump to the matching line.";
    LineMissing => "未找到对应源码行", "No matching source line found";
    OpenOrNew => "从工程文件中打开或新建文稿", "Open or create a document in the project sidebar";
    Proof => "排版稿", "Preview";
    CloseTab => "关闭标签", "Close tab";
    NoDocument => "没有可保存的稿件", "No document to save";
    SaveProjectAs => "保存完整工程 · 输入新的文件夹名称", "Save the whole project to a new folder";
    UntitledTypst => "未命名.typ", "Untitled.typ";
    UntitledTex => "未命名.tex", "Untitled.tex";
    SaveSource => "保存源文件", "Save source file";
    SourceFile => "源文件", "Source file";
    OutsideWorkspace => "请选择工作区以外的保存位置", "Choose a location outside the workspace";
    Saved => "已保存", "Saved";
    OpenReviewProject => "请先打开接收意见的工程", "Open the project you want to merge reviews into";
    WrongProject => "工程标识不同。请选择从当前工程导出的审阅 ZIP", "Choose a review ZIP exported from this project.";

    // Preferences
    Settings => "设置", "Settings";
    Editor => "编辑器", "Editor";
    SourceFontSize => "源码字号", "Source font size";
    DefaultZoom => "默认页面缩放", "Default zoom";
    FitWidth => "适合宽度", "Fit width";
    FitPage => "整页", "Fit page";
    Fixed => "固定", "Fixed";
    Workspace => "工作区", "Workspace";
    PairDelimiters => "源码括号和公式定界符自动配对", "Pair brackets and math delimiters";
    LineNumbers => "显示源码行号", "Show line numbers";
    OpenSidebar => "展开侧栏", "Open sidebar";
    Graphics => "图形", "Graphics";
    Acceleration => "使用硬件加速（重启后生效）", "Hardware acceleration (restart required)";
    AccelerationHint => "使用显卡绘制窗口和预览。关闭后由 CPU 绘制，滚动和缩放可能变慢。", "Draw the window and preview with the GPU. CPU rendering may slow down scrolling and zooming.";
    CurrentProject => "当前工程", "Current project";
    PreviewTarget => "预览文稿", "Preview target";
    SelectTarget => "请选择可排版的文稿", "Select a document to preview";
    TypstCompiler => "编译引擎    Typst 0.15.1", "Compiler    Typst 0.15.1";
    Compiler => "编译引擎", "Compiler";
    EngineHint => "应用后会将引擎选择写入所选文稿开头。", "Applying adds the compiler choice at the top of the selected document.";
    Apply => "应用设置", "Apply";
    LocalTypst => "本地 Typst 编译器 · 首次使用外部包时可按需下载。", "Local Typst compiler. You can download packages on first use.";

    // Conversion and insertion
    ConvertAcceptedTitle => "导出已接受稿", "Export accepted document";
    ConvertTitle => "导出文稿", "Export document";
    ConversionStopped => "转换进程已停止", "Conversion stopped";
    Exporting => "正在导出文稿…", "Exporting document…";
    RetryExport => "导出时工程已更新，请重试", "The project changed during export. Try again.";
    OutputMissing => "缺少输出目录", "Missing output folder";
    PandocMissing => "无法启动 Pandoc，请安装后重试", "Could not start Pandoc. Check that it is installed.";
    BatchEps => "批量转换 EPS 插图", "Convert EPS images";
    EpsSelection => "已按源码中的文件名预选。请只勾选可信的插图。", "Images referenced in the source are selected. Only convert files you trust.";
    EpsOutput => "使用本机 epstopdf，转换结果仅保存在排版副本中。", "Local epstopdf saves converted images in the build folder.";
    Clear => "清空", "Clear";
    SelectMath => "请选择完整的公式内容，选区不能截断 LaTeX 命令", "Select the entire equation, including complete LaTeX commands";
    EnterMath => "请输入公式", "Enter an equation";
    EnterKeys => "请输入引用键，多条文献用英文逗号分隔", "Enter citation keys separated by commas";
    ValidLink => "请输入有效的 HTTP、HTTPS 或 mailto 链接", "Enter a valid HTTP, HTTPS or mailto link";
    AfterParagraph => "排版正文 · 段落之后", "On page · After paragraph";
    OnPage => "排版正文", "On page";
    LaTeXMath => "LaTeX 公式", "LaTeX equation";
    SearchCitations => "搜索或输入引用键", "Search or enter a citation key";
    LinkUrl => "链接地址", "Link address";
    LinkCaption => "显示文字", "Display text";
    SelectHeading => "请选择正文中的标题", "Select a heading in the document body";
    SingleParagraph => "请选择单个正文段落或已有标题；复杂结构可在源码中直接编辑", "Select one paragraph or heading. Edit complex structures in the source.";
    CommentHeading => "注释不能转换为标题", "Comments cannot become headings";
    SelectToFormat => "请先选中需要设置格式的文字", "Select text to format first";
    FormatParagraph => "请在普通正文段落中设置此格式", "Use this format in a plain paragraph";
    InlineMath => "行内公式", "Inline equation";
    DisplayMath => "独立公式", "Display equation";
    Citation => "文献引用", "Citation";
    Link => "超链接", "Link";
    PlaceCaret => "请在可编辑的正文或源码中定位光标", "Place the cursor in editable text or source";
    ClickInsert => "请先点击要插入的位置", "Click where you want to insert first";
    ClickBody => "请先在排版页点选可编辑的正文", "Click editable text in the preview";
    InvalidSelection => "生成的编号或跨结构选区不能作为插入位置", "Choose text within one block and avoid generated numbering";
    PlaceBodyCaret => "请在文档正文中定位光标", "Place the cursor in the document body";
    PickParagraph => "请点选单个普通正文段落；标题、表格或复杂环境内的插入点可在源码视图指定", "Select one plain paragraph. For headings, tables or complex environments, use the source.";
    InsertImage => "插入图片", "Insert image";
    MissingImage => "找不到所选图片", "Could not find the selected image";
    SupportedImage => "请选择当前排版引擎支持的图片", "Choose an image supported by the current compiler";
    MissingImageName => "缺少图片文件名", "Missing image file name";
    ImagePathEncoding => "图片路径不是有效的 UTF-8", "The image path must be valid UTF-8";
    RenameImage => "图片路径含有特殊字符，请先重命名", "Rename the image to remove special characters from its path";
    ImageFolderMissing => "缺少图片目录", "Missing image folder";
    ImageFolderOutside => "图片目录位于工程外", "The image folder is outside this project";
    ImageExists => "工程中已有同名图片，请先重命名", "An image with this name exists. Rename the new image first.";
    CrossesPreamble => "选区跨越了导言区和正文", "The selection spans the preamble and body";
    Reselect => "原文已更新，请重新选择插入位置", "The source changed. Choose the insertion point again.";
    Done => "完成", "Done";
    SelectLine => "请先选择一行正文", "Select a line of body text";
    NotForTypst => "当前格式不适用于 Typst", "This format is unavailable for Typst";
    StartWriting => "开始写作…", "Start writing…";

    // Sidebar and project navigation
    ProjectRelative => "请输入工程内的相对文件名", "Enter a path relative to the project";
    FolderMissing => "缺少文件夹", "Missing folder";
    ProjectMissing => "找不到工程目录", "Could not find the project folder";
    OutsideProject => "目标文件夹位于工程外", "The destination is outside this project";
    QuickOpenTitle => "快速打开工程文件", "Quick open";
    PathHint => "输入文件名或相对路径", "File name or relative path";
    NoMatches => "没有匹配的工程文件", "No matching project files";
    AddProjectFile => "添加工程文件", "Add project file";
    RelativePath => "相对路径", "Relative path";
    Add => "添加", "Add";
    NewProjectFolder => "新建工程文件夹", "New project folder";
    Create => "创建", "Create";
    FileType => "请选择支持的工程源文件或资源类型", "Choose a supported source file or asset";
    AlreadyExists => "同名文件已存在", "A file with this name already exists";
    ProjectFiles => "工程文件", "Project files";
    ProjectSearchHint => "工程搜索 · Ctrl+Shift+F", "Search project · Ctrl+Shift+F";
    InfoLogs => "信息与日志", "Info and logs";
    NewFileMenu => "新建文件…", "New file…";
    ImportFileMenu => "导入文件…", "Import file…";
    PreviewCurrent => "预览当前文稿", "Preview current document";
    ReselectSection => "章节已更新，请重新选择", "The section changed. Select it again.";
    NoSectionPreview => "当前稿件尚未成功排版，无法定位章节", "Compile the document to jump to a section";
    WaitForSection => "工程已更新，请在排版完成后重新选择章节", "The project changed. Wait for compilation and select the section again.";
    Outline => "文档大纲", "Outline";

    // Find and replace
    ExpandReplace => "展开替换  Ctrl+H", "Show replace  Ctrl+H";
    ExpandProjectReplace => "展开工程替换", "Show project replace";
    CollapseReplace => "收起替换", "Hide replace";
    PreviousMatch => "上一个匹配项  Shift+Enter", "Previous match  Shift+Enter";
    NextMatch => "下一个匹配项  Enter", "Next match  Enter";
    CloseEsc => "关闭  Esc", "Close  Esc";
    FindInSelection => "在选定内容中查找", "Find in selection";
    ReplaceOne => "替换当前  Enter", "Replace  Enter";
    ReplaceAllHint => "全部替换  Ctrl+Alt+Enter", "Replace all  Ctrl+Alt+Enter";
    MatchCase => "区分大小写", "Match case";
    WholeWords => "全字匹配", "Whole words";
    UseRegex => "使用正则表达式", "Use regular expression";
    PreserveCase => "保留大小写", "Preserve case";
    SelectScope => "请先在源码中选中查找范围", "Select a range in the source first";
    InvalidRegex => "正则有误", "Invalid regex";
    NoResults => "无结果", "No results";
    Replace => "替换", "Replace";
    ReloadFile => "文件已在外部更新，请先重新载入", "The file changed on disk. Reload it first.";
    Unchanged => "替换前后内容相同", "No change after replacement";
    Find => "查找", "Find";
    ProjectReplace => "工程替换", "Replace in project";
    Deletion => "（删除）", "(delete)";
    ConfirmReplace => "确认后将保存修改。可在各文件中分别按 Ctrl+Z 撤销。", "Confirm to save the changes. Use Ctrl+Z in each file to undo.";
    ReplaceAll => "全部替换", "Replace all";
    FinishEditingFirst => "请先完成编辑", "Finish editing first";
    ReloadFailed => "工程替换完成，重新载入失败", "Replacement finished, but the project could not reload";
    ProjectSearch => "工程搜索", "Search project";
    PickResult => "文件内容已更新，请重新选择搜索结果", "The file changed. Select a search result again.";

    // Paper, navigation and compilation
    WaitToJump => "请等当前修改排版完成后再定位", "Wait for compilation before jumping";
    Unmapped => "当前阅读位置没有可靠的源码映射", "No reliable source location for this part of the page";
    PageFailed => "无法绘制此页，请重新编译", "Could not render this page. Recompile to try again.";
    Drawing => "正在绘制页面…", "Rendering page…";
    ReplacePaste => "粘贴替换", "Paste over selection";
    DeleteSelection => "删除选区", "Delete selection";
    AutoCompileHint => "关闭后继续自动保存，用 Ctrl+Enter 更新预览", "When off, autosave stays on. Press Ctrl+Enter to update the preview.";
    CompilerSettings => "编译器设置…", "Compiler settings…";
    WaitingExternal => "等待载入外部更改", "Waiting for external changes";
    ResolveConflict => "请先处理磁盘冲突", "Resolve the file conflict first";
    Compiling => "正在排版", "Compiling";
    LastFailed => "上次排版失败", "Last compilation failed";
    Queued => "等待编译", "Waiting to compile";
    UpToDate => "预览已更新", "Preview up to date";
    CompilePreview => "编译并预览  Ctrl+Enter", "Compile and preview  Ctrl+Enter";
    CompileOptions => "编译选项", "Compile options";
    SelectPreview => "请从源码标签栏选择预览文稿", "Choose a document to preview in the source tab bar";
    PackagesMissing => "文稿依赖尚未缓存的 Typst 包。", "This document needs Typst packages that are not cached locally.";
    DownloadPackages => "从 Typst Universe 下载", "Download from Typst Universe";
    DownloadHint => "允许本工程在本次会话中下载所需的包及其依赖", "Allow this project to download packages and dependencies for this session";
    LastGood => "当前稿件排版失败 · 显示上次成功的页面", "Compilation failed · Showing the last successful preview";
    PreviewFailed => "无法完成排版预览", "Could not build the preview";
    SeeLog => "详细信息见下方日志", "See the log below for details";
    PageContent => "页面文字", "Page text";
    Added => "+ 新增", "+ Added";
    Deleted => "− 删除", "− Deleted";
    Original => "− 原段", "− Original";
    Continued => "修订续页", "Continued changes";
    DrawingOriginal => "正在绘制原段…", "Rendering original paragraph…";
    ViewSource => "在源码中查看", "View in source";
    NoSelection => "没有选中文字", "No text selected";
    SelectionBoundary => "选区端点没有可编辑的源码位置", "The selection has no editable source at its endpoints";
    UnknownHyphen => "无法确认断词位置", "Cannot locate the hyphenated word";
    SelectContinuous => "请选择同一个源文件内连续的正文", "Select continuous text from one source file";
    ComplexSelection => "选区包含公式、命令或不连续的文字，请缩小选区或到源码中修改", "This selection crosses equations, commands or gaps. Select less text or edit the source.";
    PickLocation => "请先定位插入位置", "Choose an insertion point";
    PdfOutdated => "当前 PDF 与源码尚未同步，请排版后重新选择", "The PDF is out of date. Compile and select again.";
    SelectAgain => "源文件已更新，请重新选择", "The source changed. Select again.";
    FirstPreview => "首轮预览", "First pass";
    UpdatingPreview => "正在更新预览", "Updating preview";
    FirstHint => "正在完成全文排版，页码和引用可能变化", "Still compiling. Page numbers and references may change.";
    NextPage => "下一页", "Next page";
    PageNumber => "拖动或点击输入页码", "Drag or click to enter a page number";
    PreviousPage => "上一页", "Previous page";
    ExportAccepted => "导出已接受稿 PDF", "Export accepted PDF";
    ExportPdfButton => "导出 PDF", "Export PDF";
    ZoomInHint => "放大  Ctrl++", "Zoom in  Ctrl++";
    ZoomOutHint => "缩小  Ctrl+-", "Zoom out  Ctrl+-";
    ApplyZoom => "应用", "Apply";
    FitWholePage => "适合整页", "Fit page";
    WaitToPresent => "请先完成编辑并等待排版完成", "Finish editing and wait for compilation";

    // Assets
    ResourcePage => "拖动或输入页码", "Drag or enter a page number";
    SvgSource => "查看 SVG 源码（只读）", "View SVG source (read-only)";
    ZoomOut => "缩小", "Zoom out";
    ActualSize => "实际大小", "Actual size";
    ZoomIn => "放大", "Zoom in";
    FitWindow => "适合窗口", "Fit window";
    WhiteBackground => "白底", "White";
    Transparency => "切换透明棋盘格与白色背景", "Switch between a checkerboard and a white background";
    Unsupported => "此文件不受支持，无法在应用内打开。", "This file type cannot be previewed.";
    SvgCanvas => "无法分配 SVG 画布", "Could not allocate an SVG canvas";
    Unreadable => "文件已移走或无法读取。", "The file moved or cannot be read.";
    NotInProject => "文件不在当前工程中。", "The file is outside the current project.";
    ProtectedPdf => "此 PDF 受密码保护，无法预览。", "Cannot preview a password-protected PDF.";
    BadPdf => "无法读取 PDF，请检查文件是否完整。", "Could not read the PDF. Check that the file is complete.";
    ConvertedEps => "EPS · 转换预览", "EPS · Converted preview";
    SvgReadError => "无法读取 SVG 源码。", "Could not read the SVG source.";
    ReadError => "无法按 UTF-8 读取此文件。", "Could not read the file as UTF-8.";
    BadSvg => "无法解析 SVG，请检查文件是否完整。", "Could not parse the SVG. Check that the file is complete.";
    MissingImages => "部分引用图片未加载", "Some linked images could not be loaded";
    FirstTiffPage => "TIFF · 第 1 页", "TIFF · First page";
    FirstFrame => "静态预览 · 第 1 帧", "Still preview · First frame";
    UnsupportedImage => "图片格式、尺寸或编码不受支持。", "Unsupported image format, size or encoding.";
    ImageMemory => "可用内存不足，无法解码图片。", "Insufficient memory to decode the image.";
    BadImage => "无法解码图片，请检查文件是否完整。", "Could not decode the image. Check that the file is complete.";
    EpsTrust => "EPS 需要调用本机 epstopdf 转换。仅转换可信文件。", "EPS previews require local epstopdf. Convert only files you trust.";
    ConvertPreview => "转换并预览", "Convert and preview";
    PreviewInterrupted => "预览任务已中断。", "Preview interrupted.";

    // Review and source editing
    Accept => "接受", "Accept";
    Reject => "拒绝", "Reject";
    SelectionChanged => "选区已更新", "The selection changed";
    SelectComment => "请选中要批注的文字", "Select text to comment on";
    NotesOutside => "批注位于工程外", "Comments are outside the project";
    NotesReadError => "无法读取工程批注", "Could not read project comments";
    NotesFolderOutside => "批注目录位于工程外", "The comments folder is outside the project";
    NotesChanged => "批注文件已更新，请重试", "The comments file changed. Try again.";
    NotesFileOutside => "批注文件位于工程外", "The comments file is outside the project";
    AddComment => "添加批注", "Add comment";
    CommentHint => "写下批注…", "Write a comment…";
    SaveComment => "保存批注", "Save comment";
    Reopen => "重新打开", "Reopen";
    Resolve => "标为已解决", "Resolve";
    CommentChanged => "这条批注已更新，请重新打开", "This comment changed. Open it again.";
    ReselectOriginal => "重新选取原文", "Reselect text";
    LeaveComment => "为选区留言…", "Comment on selection…";
    ShowResolved => "显示已解决", "Show resolved";
    CommentMoved => "批注对应的文件已移走", "The file with this comment moved";
    AmbiguousComment => "已打开文件。批注原文已改变或出现多次，无法唯一定位", "The file is open. The quoted text changed or appears more than once.";
    ToggleFold => "折叠 / 展开  F2", "Fold or unfold  F2";
    PendingSuggestions => "待核对的段落建议", "Suggestions to check";
    Reading => "正在读取文件…", "Reading file…";
    AddedParagraph => "新增段落", "Paragraph added";
    DeletedParagraph => "删除段落", "Paragraph deleted";
    ChangedParagraph => "段落修订", "Paragraph edited";
    Greek => "希腊", "Greek";
    Arrows => "箭头", "Arrows";
    Operators => "运算", "Operators";
    Relations => "关系", "Relations";
    Other => "其他", "Other";
    SymbolHint => "搜索符号、名称或 LaTeX 命令", "Search by symbol, name or LaTeX command";
    Handwriting => "手写", "Draw";
    NoSymbols => "没有匹配的符号", "No matching symbols";
    DrawHere => "在这里画符号", "Draw a symbol here";
    ClearDrawing => "清除笔迹", "Clear drawing";

    // Project info and logs
    CompilingEllipsis => "正在排版…", "Compiling…";
    PreviousLog => "正在排版，下方为上次排版日志。", "Compiling. The log below is from the previous build.";
    NoLogs => "没有匹配的日志", "No matching log entries";
    CopyRaw => "复制原始日志", "Copy raw logs";
    ProjectInfo => "工程信息", "Project info";
    Logs => "日志", "Logs";
    CloseTools => "关闭工具", "Close tools";
    HanCount => "汉字", "Han characters";
    OtherWords => "其他词项", "Other words";
    Pages => "页数", "Pages";
    Headings => "章节标题", "Headings";
    Figures => "插图", "Figures";
    Equations => "行间公式", "Display equations";
    SourceFiles => "源码文件", "Source files";
    Statistics => "文稿统计", "Document statistics";
    LastPageCount => "页数以最近一次成功排版为准。", "Page count from the last successful build.";
    LastCounts => "字数与页数来自上次成功排版。", "Word and page counts from the last successful build.";
    WaitingCounts => "字数与页数待排版完成后更新。", "Word and page counts will update after compilation.";

    // Git
    GitStopped => "Git 任务已停止", "Git task stopped";
    Completed => "操作已完成", "Done";
    ConnectGit => "连接 Git 远端", "Connect a Git remote";
    CloneTitle => "从 Git 克隆工程", "Clone a Git project";
    RepoUrl => "HTTPS 仓库地址", "HTTPS repository URL";
    OverleafGit => "Overleaf 工程可使用其 Git 地址和系统 Git 已保存的凭据。", "For Overleaf projects, use the Git URL and credentials saved by your system Git client.";
    ConnectOrigin => "连接为 origin", "Connect as origin";
    ChooseLocation => "选择保存位置…", "Choose location…";
    CloneToFolder => "将工程克隆到新文件夹", "Clone to a new folder";
    ChooseNewFolder => "请选择尚不存在的文件夹", "Choose a new folder name";
    DiffTitle => "所选版本与当前文件的差异", "Selected revision compared with the current file";
    SameFile => "文件内容相同", "No differences";
    RestoreRevision => "用此版本替换当前文件", "Replace current file with this revision";
    RecheckDiff => "文件已更新，请重新查看差异", "The file changed. Review the diff again.";
    RestoredRevision => "已恢复到所选版本", "Restored the selected revision";
    GitRunning => "正在执行 Git 操作…", "Running Git…";
    SaveForHistory => "保存工程后即可建立版本历史。", "Save the project to start tracking its history.";
    NoRepository => "此工程目录还没有 Git 仓库。", "This project has no Git repository.";
    InitGit => "在此目录初始化 Git", "Initialize Git in this folder";
    CloneMenu => "从 Git 克隆…", "Clone from Git…";
    ConnectRemote => "连接远端…", "Connect remote…";
    CommitMessage => "版本说明", "Commit message";
    CommitReview => "提交当前文件和审阅意见", "Commit current file and reviews";
    CommitFile => "提交当前文件", "Commit current file";
    Pull => "拉取", "Pull";
    Push => "推送", "Push";
    Upstream => "使用当前分支跟踪的 Git 远端", "Use the upstream remote of the current branch";
    Refresh => "刷新", "Refresh";
    NoCommits => "当前文件还没有提交记录。", "No commits for this file yet.";

    // Editor status
    ChooseChapterOwner => "请选择此章节所属的 LaTeX 文稿", "Choose the LaTeX document that contains this chapter";
    TargetMissing => "所选文稿已移走或不可用", "The selected document moved or is unavailable";
    SavedManual => "修改已保存，按 Ctrl+Enter 排版", "Saved. Press Ctrl+Enter to compile.";
    Updated => "已更新", "Updated";
    ChoosePdf => "请选择 .pdf 文件", "Choose a .pdf file";
    ExportAfterBuild => "等待当前稿件完成排版后再导出", "Wait for compilation to finish before exporting";
    ExportChanged => "工程已改变，等待最新排版后再导出", "The project changed. Wait for the latest build before exporting.";
    InitialBuild => "等待首次排版完成", "Waiting for the first build";
    ChoosePng => "请选择 .png 文件", "Choose a .png file";
    ExportAfterPage => "等待当前页面完成排版后再导出", "Wait for this page to finish rendering before exporting";
    WaitForPage => "等待页面绘制完成", "Waiting for the page to render";
    NoOutputFolder => "无输出目录", "No output folder";
    AcceptedChanged => "正式稿在导出期间已更新，请重试", "The accepted manuscript changed during export. Try again.";
    ReadSourceFailed => "无法读取 UTF-8 源稿", "Could not read the source as UTF-8";
    NoProjectFolder => "无工程目录", "No project folder";
    NoRoot => "找不到 % !TeX root 指定的主文件", "Could not find the main file specified by % !TeX root";
    ChapterOutside => "章节位于工程目录以外", "This chapter is outside the project folder";
    ResolveDisk => "请先处理磁盘上的修改", "Resolve the changes on disk first";
    Typeset => "排版已更新", "Typesetting complete";
    TypstNoReview => "Typst 文稿暂不支持审阅修订", "Tracked changes are unavailable for Typst";
    ChangeAccepted => "已接受段落修改", "Paragraph change accepted";
    ChangeRejected => "已拒绝段落修改", "Paragraph change rejected";
    SavedCompiling => "已保存，正在排版", "Saved. Compiling…";
    SavedWaiting => "已保存，按 Ctrl+Enter 排版", "Saved. Press Ctrl+Enter to compile.";
    FinishPage => "请先提交或取消页面文字", "Finish or cancel the page edit first";
    LoadedDisk => "已载入磁盘版本", "Loaded from disk";
    ConvertingEps => "正在转换 EPS 插图", "Converting EPS images";
    FinishIme => "请先完成输入法选字", "Finish composing text first";
    SelectionUpdating => "排版选区正在更新", "Updating the page selection";
    AmbiguousSource => "当前位置没有唯一的源码映射", "This position has no unique source location";
    NoProof => "尚无排版结果", "No preview yet";
    WaitForDisk => "正在等待与磁盘一致的排版", "Waiting for a preview of the saved document";
    ChangedOutside => "工程已在外部更新，请等待新版排版", "The project changed on disk. Wait for an updated preview.";
    SourceChanged => "源文件已变更，待页面更新后重新选择", "The source changed. Select again when the page updates.";
    LocatedLine => " · 已定位源码行，请点击源码选择具体插入位置", " · Source line found. Click in the source to position the cursor.";
    WaitForUpdate => "等待页面更新", "Waiting for the page to update";
    LocatingCaret => "正在定位下一处光标", "Positioning the cursor";
    EditingPage => "正在编辑页面正文", "Editing on the page";
    PageConflict => "源码已改变。页面输入已保留，可复制后载入磁盘版本。", "The source changed. Copy your page edits before loading the disk version.";
    SavedSuggestion => "页面修改已保存为建议", "Page edit saved as a suggestion";
    SavedToSource => "页面修改已写回源文件", "Page edit saved to the source";
    FirstPass => "首遍预览，正在更新全篇", "First pass. Updating the full document…";
    KeepingPage => "保留上次成功的页面", "Showing the last successful preview";
    FinishLine => "结束本行编辑后更新排版", "Finish editing this line to update the preview";
    UpdatingMarks => "建议稿已预览，正在更新修订标记", "Suggestions previewed. Updating change markers…";
    PreviewingEdits => "已预览改字，正在更新全篇", "Edits previewed. Updating the full document…";
    RestoredPreview => "已恢复上次预览，正在更新全篇", "Preview restored. Updating the full document…";
    ParagraphReady => "段落已排版，正在更新全篇", "Paragraph updated. Updating the full document…";
    PageReady => "当前页已排版，正在更新全篇", "Page updated. Updating the full document…";
    Downloading => "正在从 Typst Universe 下载所需依赖…", "Downloading packages from Typst Universe…";
    TypstReady => "Typst · 排版已更新", "Typst · Preview up to date";
    TypstFailed => "Typst 排版失败", "Typst compilation failed";
    PreviousPages => "当前稿件有误，保留上次成功的页面", "Document errors. Showing the last successful preview.";
    WaitCurrent => "请等待当前稿件排版完成", "Wait for this document to finish compiling";
    WaitDrawing => "请等待页面绘制完成", "Wait for the page to finish rendering";
    NoSoftwareDevice => "未找到可用的 Windows 软件绘制设备", "No Windows software renderer found";
    HardwarePrompt => "无法启动 Windows 软件绘制。本次要使用硬件加速打开吗？", "Software rendering failed. Use hardware acceleration this time?";

    // Compiler selection
    EngineFromSource => "由主文件开头的引擎指令指定。", "Set by a directive at the top of the main file.";
    EngineFromManifest => "由 arXiv 工程的 00README.json 指定。", "Set by the arXiv project’s 00README.json.";
    EngineConflict => "导言区的宏包或驱动要求不同的引擎，请检查后再排版。", "Packages or drivers in the preamble require different compilers.";
    XeOnly => "导言区使用了 XeTeX 专用功能。", "The preamble uses XeTeX features.";
    LuaOnly => "导言区使用了 LuaTeX 专用功能。", "The preamble uses LuaTeX features.";
    PdfOnly => "导言区使用了 pdfTeX 专用命令或驱动。", "The preamble uses pdfTeX commands or drivers.";
    FontEngines => "字体设置支持 LuaLaTeX 和 XeLaTeX。", "These font settings support LuaLaTeX and XeLaTeX.";
    ClassEngine => "按文档类的引擎选项自动选择。", "Selected from the document class options.";
    AcmEngine => "acmart 的 Unicode 数学字体与 bm 宏包可能冲突，优先选择 pdfLaTeX。", "pdfLaTeX avoids a possible conflict between acmart’s Unicode math fonts and bm.";
    DecimalEngine => "文档类按小数字号生成传统数学字体名，优先选择 pdfLaTeX。", "pdfLaTeX works best with this class’s legacy math font naming.";
    TraditionalEngine => "按传统 T1 字体编码优先选择 pdfLaTeX。", "pdfLaTeX is preferred for T1 encoding.";
    DefaultEngine => "主文件未指定引擎，默认使用 LuaLaTeX。", "No compiler specified. Using LuaLaTeX.";
    TypstEngineMissing => "找不到 Typst 引擎，请检查 engine/bin 目录或运行 cargo build --locked --workspace --release。", "Typst worker missing. Check engine/bin or run cargo build --locked --workspace --release.";

    // Dialog details
    SettingsFolderMissing => "找不到用户设置目录", "Could not find the settings folder";
    Language => "语言 / Language", "Language / 语言";
    Chinese => "简体中文", "简体中文";
    English => "English", "English";
}

messages! {
    moved(path) => "文件或工程已移动：{path}", "File or project moved to {path}";
    bytes(size) => "UTF-8 · {size} 字节", "UTF-8 · {size} bytes";
    word_count(p, h, w) => "{p} 页    {h} 个汉字    {w} 个其他词项", "Pages {p}    Han characters {h}    Other words {w}";
    page_exported(page, path) => "已导出第 {page} 页 · {path}", "Exported page {page} · {path}";
    print_failed(reason) => "打印未完成 · {reason}", "Printing failed · {reason}";
    saved_to(path) => "已保存到 {path}", "Saved to {path}";
    accepted_exported(path) => "已导出已接受稿 PDF · {path}", "Exported accepted PDF · {path}";
    exported(path) => "已导出 {path}", "Exported {path}";
    eps_progress(i, n) => "已转换 EPS 插图  {i} / {n}", "EPS images converted  {i} / {n}";
    try_engine(engine) => "尝试 {engine}…", "Try {engine}…";
    eps_hint(file) => "使用本机 epstopdf 转换 {file}。仅在当前排版目录中生成 PDF。", "Convert {file} with local epstopdf. The PDF stays in the build folder.";
    preview_tab(path) => "排版稿 · {path}", "Preview · {path}";
    recent_error(e) => "无法更新最近打开记录 · {e}", "Could not update recent files · {e}";
    saved_as(path) => "已另存为 {path}", "Saved as {path}";
    reviews_imported(changes, notes) => "已导入 {changes} 条段落建议、{notes} 条批注", "Imported suggestions {changes} · Comments {notes}";
    engine_hint(name, reason, other) => "当前指定了 {name}。{reason}可尝试 {other}。", "Selected {name}. {reason} Try {other}.";
    choose_extension(ext) => "请选择 .{ext} 文件", "Choose a .{ext} file";
    export_done(path, detail) => "已导出 {path}{detail}", "Exported {path}{detail}";
    convert_selected(count) => "转换选中的 {count} 张", "Convert selected ({count})";
    insert_title(kind) => "插入{kind}", "Insert {kind}";
    insert_at(location, file, line) => "{location}  ·  {file}  ·  第 {line} 行", "{location}  ·  {file}  ·  Line {line}";
    load_package(name) => "未能定位主文件导言区，请在源码中加载 {name} 宏包", "Could not find the preamble. Load {name} in the source.";
    replaced(n) => "已替换 {n} 处 · Ctrl+Z 撤销", "Replacements {n} · Ctrl+Z to undo";
    matches(files, count) => "{files} 个文件 · {count} 个匹配项", "Files {files} · Matches {count}";
    file_matches(file, count) => "{file}   ·   {count} 处", "{file}   ·   Matches {count}";
    file_updated(file) => "{file} 已更新，请重新搜索", "{file} changed. Search again.";
    replace_failed(file, err) => "无法替换 {file}：{err}", "Could not replace text in {file}. {err}";
    rollback_failed(file, rollback) => "。未能恢复 {file}：{rollback}", ". Could not restore {file}. {rollback}";
    files_replaced(count) => "已替换 {count} 个文件，正在排版", "Files updated {count} · Compiling";
    results(files, count) => "{files} 个文件 · {count} 个结果", "Files {files} · Results {count}";
    jump_to_page(page) => "跳转到第 {page} 页", "Go to page {page}";
    compile_hint(file, status) => "{file} · {status} · 重新编译", "{file} · {status} · Recompile";
    slide(page, total) => "{page} / {total}     Esc 退出演示", "{page} / {total}     Esc to exit";
    original_source(file) => "原稿源码  {file}", "Original source  {file}";
    revision(file) => "源码修订 · {file}", "Source changes · {file}";
    zoom_hint(percent) => "页面缩放  {percent}% · Ctrl + 滚轮", "Zoom  {percent}% · Ctrl + wheel";
    suggestion(detail) => "段落建议 · {detail}", "Suggestion · {detail}";
    duplicate_links(count) => "PDF 中有 {count} 个重复的链接目标，详见 Raw logs。", "Duplicate link destinations in the PDF ({count}). See Raw logs.";
    branch(name) => "分支  {name}", "Branch  {name}";
    not_found(path) => "找不到 {path}", "Could not find {path}";
    line_number(path, line) => "{path} · 第 {line} 行", "{path} · Line {line}";
    page_failed(page, e) => "PDF 已生成，无法绘制第 {page} 页：{e:#}", "PDF generated. Could not render page {page}. {e:#}";
    typst_warnings(count) => "Typst · 排版已更新，{count} 条警告", "Typst · Preview up to date · Warnings {count}";
    table_size(row, col) => "{row} 行 × {col} 列", "Rows {row} × Columns {col}";
}
