<div align="center">

# Lowerleaf

**Write LaTeX and Typst on your desktop. See the page change as you type.**

[Windows x64](https://github.com/Renakoni/Lowerleaf/releases/latest) · [macOS preview](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.9.7-macos.1) · [简体中文](README.zh-CN.md) · [Report an issue](https://github.com/Renakoni/Lowerleaf/issues)

</div>

![Editing the word “faster” on the typeset page updates the corresponding line in Motion.tex](assets/demo/latex.gif)

## Edit a sentence on the page

Click a word in a LaTeX paragraph and start typing. In split view, you can watch the same edit land in your `.tex` file. When a selection crosses a command or an equation, switch to source to make the change precisely.

Lowerleaf updates the part you're writing while the engine finishes the document in the background. Page breaks and references can still move. **PDF export waits for a successful build of the current text.**

## Change a value and see what follows

In this Typst document, one variable sets the number of oscillations. Change it and the plot, sentence and equation update together. Click the preview to jump back to the source.

![Editing cycles in a Typst file changes a damped oscillation, the text and its equation](assets/demo/typst.gif)

## Work with your own files

- **Open a project.** Start with a local file, a project folder or a ZIP. Keep your figures, bibliography and chapter files together.
- **Review a LaTeX draft.** Leave comments and suggest changes to a paragraph. Exchange a project ZIP and accept or reject the edits when it comes back.
- **Keep your workflow.** Edit in another tool, compare changes or use an existing Git repository. Lowerleaf works with ordinary files on disk.

### My Overleaf projects in the Windows source build

Click the leaf to the left of **File**. Lowerleaf opens a new window and loads your online projects. Search by title, refresh the list or click a project to start editing. Your draft stays in the original window.

- **Sign in.** Start from the projects window or **Preferences → Overleaf**. Sign in through Microsoft Edge and close the sign-in window. Both places share the same account and let you manage it or sign out. Lowerleaf remembers your last display name after sign-out. A free account works without Git or an access token.
- **Keep a local copy.** Every open downloads a fresh copy of the sources. Press <kbd>Ctrl</kbd> + <kbd>S</kbd> to choose where to keep it. If the folder already exists, Lowerleaf adds ` (1)`, ` (2)` and so on.
- **Save to Overleaf.** Choose **File → Save to Overleaf…** to review the original project's last edit and the files to upload. Confirming replaces files with matching paths and keeps files that exist only online. Imported ZIPs and other unlinked LaTeX projects create new projects.

Ordinary saves stay local. Online actions depend on Overleaf’s web interface and may be affected by changes to the site. Source copies omit online collaboration history.

### Template library in the Windows source build

Click the grid above **Info and logs** or press <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>N</kbd>. Search, filter and enlarge previews in the library. Choose **Use template** to save the template locally and open an independent draft in a new window.

- The **Local templates** tab starts empty. Filter by LaTeX or Typst. Use **File → Save as template…** to keep the current project's main file, chapters and assets, or import a project ZIP in the library. Saved templates work offline.
- **Overleaf** lets you preview public templates without signing in. First use creates a project in your account. A free account works. The library shares your sign-in with the projects window and preferences. Only the first draft links to that project. Later drafts from the local template start independently.
- **Typst Universe** requires no account or separate Typst CLI. On first use, the bundled engine downloads the selected version and the dependencies it needs to typeset the document. Keep the package cache for offline typesetting.

### Info and logs in the current source build

The word count covers the visible text in the last successful layout. Each Chinese character, English word or run of digits counts as one. For example, `中文 LaTeX 2026` counts as four.

## What you need

The current release is for **Windows x64**. LaTeX uses your local TeX Live installation, tested with TeX Live 2026 and pdfLaTeX, XeLaTeX and LuaLaTeX. The Typst compiler is included. If a Typst package is missing, you can allow a download for that session.

**Linux x86_64** is available from source. See [building and running on Ubuntu](LINUX.md).

**macOS on Apple silicon** is available as a [DMG or ZIP preview](https://github.com/Renakoni/Lowerleaf/releases/tag/v0.9.7-macos.1). The app is ad-hoc signed and has no Apple notarization. macOS may block the first launch. Typst is included. For LaTeX, install TeX Live and Poppler. See [installation, fonts and building from source](MACOS.md).

The interface starts in Simplified Chinese. Press <kbd>Ctrl</kbd> + <kbd>,</kbd> (<kbd>⌘</kbd> + <kbd>,</kbd> on Mac) and choose **Language → English**.

In the current Windows source build, scroll through Preferences or select a section on the left. Press <kbd>F1</kbd> to look up shortcuts or add a second key combination. Check for updates in **About Lowerleaf**.

[License](LICENSE) · [Credits and source code](THIRD_PARTY.md) · [Architecture](ARCHITECTURE.md) · [Release history](https://github.com/Renakoni/Lowerleaf/releases)
