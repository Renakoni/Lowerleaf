#set page(paper: "a4", margin: 25mm)
#set text(lang: "en", font: ("Libertinus Serif", "Microsoft YaHei"), size: 11pt)
#set heading(numbering: "1.1")

#align(center)[
  #text(18pt, weight: "bold")[Article title]

  Author name
]

= Introduction

Write your first paragraph here. Use *bold* for emphasis and $a^2 + b^2 = c^2$ for an equation.

= Methods

== Study design

#figure(
  table(columns: 2, [Method], [Score], [Baseline], [0.82], [Proposed], [0.91]),
  caption: [Results],
) <results>

Compare the scores in @results.
