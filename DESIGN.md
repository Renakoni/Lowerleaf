---
name: Lowerleaf
description: 给长时间写作、排版和校对使用的原生桌面界面
colors:
  primary: "#116B59"
  ink: "#1F2D2E"
  muted: "#5A6A6D"
  tint: "#D8EFE6"
  danger: "#AB3836"
  chrome: "#F4F7F6"
  tabs: "#E8EEEC"
  navigation: "#F1F5F4"
  rail: "#EDF2F1"
  panel: "#FDFEFE"
  source: "#FBFDFC"
  canvas: "#E5EBE9"
  paper: "#FFFFFF"
  rule: "#DAE2E0"
  border: "#C9D4D2"
  hover: "#E7EEEC"
  dark-primary: "#8BDBC4"
  dark-ink: "#E1E9EC"
  dark-muted: "#A3B1B6"
  dark-tint: "#284F4A"
  dark-danger: "#FF9590"
  dark-chrome: "#171A1C"
  dark-tabs: "#262A2D"
  dark-navigation: "#202326"
  dark-rail: "#1E2124"
  dark-panel: "#222629"
  dark-source: "#1B1E21"
  dark-canvas: "#16191C"
  dark-rule: "#343A3E"
  dark-border: "#465055"
  dark-hover: "#31383C"
typography:
  heading:
    fontFamily: "Segoe UI Semibold, Microsoft YaHei, sans-serif"
    fontSize: "20px"
    fontWeight: 600
  body:
    fontFamily: "Segoe UI, Microsoft YaHei, sans-serif"
    fontSize: "14px"
    fontWeight: 400
  source:
    fontFamily: "Cascadia Mono, Microsoft YaHei, monospace"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.48
  detail:
    fontFamily: "Segoe UI, Microsoft YaHei, sans-serif"
    fontSize: "13px"
    fontWeight: 400
rounded:
  control: "7px"
  workspace: "8px"
  menu: "10px"
  window: "14px"
spacing:
  gap: "10px"
  gutter: "5px"
  inset: "18px"
  dialog: "24px"
  content: "32px"
components:
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.panel}"
    rounded: "{rounded.control}"
    height: "34px"
  button-secondary:
    backgroundColor: "{colors.panel}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    height: "34px"
  button-discard:
    textColor: "{colors.danger}"
    rounded: "{rounded.control}"
    height: "34px"
  search:
    backgroundColor: "{colors.panel}"
    textColor: "{colors.ink}"
    rounded: "{rounded.control}"
    padding: "7px 25px 7px 30px"
  navigation-selected:
    backgroundColor: "{colors.tint}"
    textColor: "{colors.primary}"
    rounded: "{rounded.control}"
    height: "38px"
  switch:
    backgroundColor: "{colors.primary}"
    width: "38px"
    height: "22px"
  theme-switch:
    backgroundColor: "{colors.canvas}"
    textColor: "{colors.primary}"
    height: "34px"
    width: "168px"
  draft-dialog:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.window}"
    padding: "{spacing.dialog}"
    width: "442px"
---

# Lowerleaf

## Overview

**让作者的视线留在文稿上。**

长时间写作需要反复对照代码、公式和排版。左侧导航按需展开，右侧工作区最多分为左右两栏。新建文稿遵循默认视图，打开后就能输入。

**使用场景**

- 写作时让排版页保持原位。
- 校对时能区分当前输入栏、选中的文稿和键盘焦点。
- 切换深浅主题时纸面与导出效果保持一致。
- 关闭前能读清稿件名称与放弃的后果。

以下尺寸采用 egui 逻辑点。前置配置中的 px 供 Impeccable 等比例展示。

## Colors

**状态要能读出来。** 活动栏和文件树使用相邻的中性色。绿色用于当前选择、定位、就绪和主动作，红色用于错误与丢失内容的风险。配合动作名称、图标、底线或加减号。

默认浅色。正文、辅助文字和主色在浅色面板上的对比度约为 14.1、5.6 和 6.4，在深色面板上约为 12.4、6.9 和 9.5。排版纸面始终为白色，文字输入和候选预览使用深色墨迹。查找高亮绘制在文字下方，当前命中增加底线。

## Typography

**优先保持正文稳定。** Windows 界面使用 Segoe UI 和微软雅黑，标题优先使用半粗体。源码首选 Cascadia Mono，行高按字号的 1.48 倍取整。排版使用文稿字体，界面字体不替换论文中的字体。

设置标题 20，确认标题 19，正文和动作 14，辅助文字 13。默认组合键排成一个短语，只有可以修改的键位带操作反馈。

## Elevation

**只有浮层投影。** 窗格使用一条细分隔线。菜单向下偏移 5，模糊 22。模态窗口向下偏移 12，模糊 42，圆角 14。背景遮罩让当前决定突出，同时保留文稿作为参照。

## Components

- **工作区** 活动栏宽 52，菜单高 44，标签高 35。活动栏与文件树共用一个圆角外框，收起后小图标栏独立闭合。工作区两侧各留 5 点，外角半径 8。两栏之间的分隔线垂直贯通。
- **文稿标签** 选中项的顶角与工作区呼应，下缘用反向圆弧过渡到内容区。键盘焦点有独立轮廓。长文件名先缩短，空间不足时整行横向滚动，窗口缩放后保留选中项和关闭键。
- **排版工具栏** 翻页、定位、缩放和导出始终在文稿标签下方。预览宽度在 370 及以上时占一行，232 至 370 之间占两行，更窄时占三行。页数与编译进度变化不影响布局。
- **状态栏** 底部独占 28 点。左侧错误和警告各自计数，共用一个点击区域。点击任意位置均打开「日志 → 全部」，其他筛选留在日志页内。右侧按当前内容显示源码行列、编码、换行、文档类型或排版字数。换行格式取首个换行符，单行无换行符时省略该项。打开日志时复用现有窗格。
- **工程信息** 八项文稿统计用低对比度的圆角色块分组。块间距 8，随可用宽度在四列、两列和单列之间切换。工程路径过长时收短，指针悬停显示完整路径。
- **设置与模板库** 外框最大 936 × 666，最小窗口四边各留 18。设置索引宽 224，紧凑时 194。常规行高 48，紧凑时 42，行距 4。通过留白对齐标签和控件，指针悬停时只给当前行加浅底色。开关可视区域为 38 × 22，点击范围为 38 × 34。主题支持即时预览，按 Esc 恢复已保存的主题。
- **本机工具** 打开设置时自动检查 Git，LaTeX 工程同时检查所选引擎与 TeX Live。检查结果和版本显示在标题下，「重新检查」靠右。状态使用图标与文字，检测进行中为安装路径保留一行。
- **关闭草稿** 内容宽 394，内边距 24。名称与后果允许换行。放弃靠左，取消与保存靠右，间距 10。保存为绿色主操作。
- **错误恢复** 预览先显示具体诊断，原始日志可以展开。显示上次成功的页面时明确标记。

## Do's and Don'ts

### Do

- 用真实中文、英文、长路径和多页文稿核对边界。
- 用可见的按钮、菜单和快捷键提供相同的常用操作。
- 只在决定会影响文稿、账号或上游时保留必要的后果说明。

### Don't

- 不给每条设置附一行说明，不给每个外链加箭头。
- 不允许图标挤占文件名、提交标题或确认文字的宽度。
- 不让页数、编译状态或临时提示改变纸张上沿。
