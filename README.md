<div align="center">

# Lowerleaf

**Write LaTeX and Typst on your desktop. See the page change as you type.**

[Download for Windows x64](https://github.com/Renakoni/Lowerleaf/releases/latest) · [简体中文](README.zh-CN.md) · [Report an issue](https://github.com/Renakoni/Lowerleaf/issues)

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

## What you need

The current release is for **Windows x64**. LaTeX uses your local TeX Live installation, tested with TeX Live 2026 and pdfLaTeX, XeLaTeX and LuaLaTeX. The Typst compiler is included. If a Typst package is missing, you can allow a download for that session.

**Linux x86_64** is available from source. See [building and running on Ubuntu](LINUX.md).

The interface starts in Simplified Chinese. Press <kbd>Ctrl</kbd> + <kbd>,</kbd> and choose **Language → English**.

[License](LICENSE) · [Credits and source code](THIRD_PARTY.md) · [Architecture](ARCHITECTURE.md) · [Release history](https://github.com/Renakoni/Lowerleaf/releases)
