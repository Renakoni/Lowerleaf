#set page(paper: "a4", margin: 25mm)
#set text(lang: "zh", font: ("Libertinus Serif", "Microsoft YaHei"), size: 11pt)
#set heading(numbering: "1.1")

#align(center)[
  #text(18pt, weight: "bold")[论文标题]

  作者姓名
]

= 引言

在此输入正文。用 *粗体* 强调重点，用 $a^2 + b^2 = c^2$ 输入公式。

= 研究方法

== 实验设计

#figure(
  table(columns: 2, [方法], [结果], [基线], [0.82], [改进], [0.91]),
  caption: [实验结果],
) <results>

实验结果见 @results。
