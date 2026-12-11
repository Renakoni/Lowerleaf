use super::blocks::Action;

#[derive(Clone, Copy)]
pub enum Format {
    Bold,
    Italic,
    Section,
    Subsection,
    Subsubsection,
    Body,
    Paragraph,
    LineBreak,
    Space,
    List,
    Numbered,
    Nest,
    Unnest,
    Underline,
    Monospace,
    Center,
    ParaTitle,
    SubparaTitle,
    Indent,
    Outdent,
    Quote,
}
impl Format {
    pub(crate) fn is_heading(self) -> bool {
        matches!(
            self,
            Self::Body
                | Self::Section
                | Self::Subsection
                | Self::Subsubsection
                | Self::ParaTitle
                | Self::SubparaTitle
        )
    }
    pub(crate) fn delimiters(self) -> (&'static str, &'static str) {
        match self {
            Self::Bold => ("\\textbf{", "}"),
            Self::Underline => (r"\underline{", "}"),
            Self::Monospace => (r"\texttt{", "}"),
            Self::Numbered => ("\\begin{enumerate}\n  \\item ", "\n\\end{enumerate}"),
            Self::ParaTitle => (r"\paragraph{", "}"),
            Self::SubparaTitle => (r"\subparagraph{", "}"),
            Self::Indent | Self::Outdent | Self::Nest | Self::Unnest => ("", ""),
            Self::Center => ("\\begin{center}\n", "\n\\end{center}"),
            Self::Quote => ("\\begin{quote}\n", "\n\\end{quote}"),
            Self::Italic => ("\\emph{", "}"),
            Self::Section => ("\\section{", "}"),
            Self::Subsection => ("\\subsection{", "}"),
            Self::Subsubsection => ("\\subsubsection{", "}"),
            Self::Body => ("", ""),
            Self::Paragraph => ("\n\n", ""),
            Self::LineBreak => ("\\\\\n", ""),
            Self::Space => ("\n\n\\vspace{\\baselineskip}\n\n", ""),
            Self::List => ("\\begin{itemize}\n  \\item ", "\n\\end{itemize}"),
        }
    }
    pub(crate) fn action(self) -> Option<Action> {
        Some(match self {
            Self::Paragraph => Action::Paragraph,
            Self::LineBreak => Action::LineBreak,
            Self::Space => Action::Space,
            _ => return None,
        })
    }
}
