# 代理工作规范：PR 粒度、测试边界与 token 预算

适用于在本仓库写代码、开 PR 的 AI 代理，以及给代理派任务的人。派任务时请在提示里引用本文件。

## 背景

2026-12-06 一天内，代理开了 477 个 PR，每个 PR 都是一次独立的 Cursor 代理运行；已合并的 474 个全部由 `app/cursor` 自动合并（从创建到合并中位 48 秒，无评审、无 CI）。

- #147 之后的 331 个 PR 里，281 个是测试 PR，50 个只是让首页多显示一个字段，`crates/` 的功能没有任何推进。
- 仅 5 条需求（App `C8` 间隔、`C10` 预设、`E7`/`H5` 上传队列；桌面 `C6` 直方图、`W3` 精度门禁）就被拆成了约 300 个 PR。
- 每次运行都要重新读上下文、编译、跑测试，再写一段中位 2,289 字符的 PR 描述，而 149 个 PR 的改动不超过 25 行。token 和机器时间主要花在了这些重复开销上。

## 1. PR 粒度

- 一个 PR 完成 `spec/` 里的一条需求，或同一模块内紧密相关的几条需求：实现、app 接线、覆盖该需求全部验收标准的测试，放在一起。
- PR 描述第一行写 `Spec: <端> <需求 ID>`，例如 `Spec: App C8`、`Spec: Desktop W3`。写不出需求 ID 的改动，默认不单独成 PR。
- 例外（每种都一次做完）：bug 修复（连同回归测试）、不改行为的重构、依赖 / 工具链 / CI / 文档。
- **判断标准：如果能预见下一个 PR 是"同样的改动，换一个字段 / 数值 / 序号 / 场景"，就把它并进当前 PR。**
- 小 PR 本身没问题，比如三行的 bug 修复。问题在于把一个完整改动切成一串近似复制的 PR。

本仓库的反例：

- 按数值：#171–#411（68 个，log2 直方图逐个像素数）、#415–#476（19 个，精度门禁逐个浮点值）。
- 按序号：#375–#475 `show one … twelve counted interval frames`；#363–#477 `after this second … seventh restart`。
- 按字段：`read the <field> after the preset` 16 个（#186 只调换了一行顺序）、`show the stored <field>` 9 个、`store <field> in a preset` 8 个、`read a sidecar <field>` 8 个、`filter an album by <field>` 7 个。
- 按组合矩阵：`another <setter> leaves cloudy and the fine tune` 一类 36 个，其中 #208/#276、#214/#266、#223/#255、#231/#262 标题完全相同。
- 重复：#113 与 #133 标题相同。

## 2. 测试边界：覆盖分支，不穷举数值

规则：**每个判断条件测"恰好在阈值上"和"刚越过阈值"两个点；每个浮点参数最多加一条 NaN；全部放进一个表驱动测试。** 用例数取决于分支数，不随数值范围增长，通常 5–10 行。

- 不逐个测 IEEE 754 自身的语义（`-0.0`、`f64::MIN` / `f64::MAX`、±∞），除非代码对它们有专门分支。NaN 例外：所有比较对 NaN 都返回 false，值得一条用例。
- 先测最内层的纯函数，端到端只留一条，用来证明"接上了"。
- 反例 1：`log2_histogram` 只有一行 `(count + 1).ilog2()`，#73 已用纯函数测试覆盖。#171–#411 又沿 1、3、4、7、8 … 67108864 逐个用真实尺寸图像做端到端测试，单个测试最多分配约 200 MB，`nx-render` 测试合计分配约 805 MB，跑一次约 98 秒。
- 反例 2：`passes_precision_gate` 只是 `rmse >= 0.0 && rmse <= 0.015 && psnr_db >= 37.0`，却有 21 个单断言测试。下面 8 条用例就够了：

  ```rust
  #[test]
  fn precision_gate_follows_w3_thresholds() {
      // (rmse, psnr_db, passes)
      let cases = [
          (0.010, 40.0, true),    // typical pass
          (0.0, 37.0, true),      // rmse lower bound, psnr threshold
          (0.015, 37.0, true),    // rmse cap
          (-0.001, 37.0, false),  // rmse below zero
          (0.016, 100.0, false),  // rmse over cap; high psnr does not help
          (0.015, 36.9, false),   // psnr below 37
          (f64::NAN, 37.0, false),
          (0.015, f64::NAN, false),
      ];
      for (rmse, psnr, want) in cases {
          assert_eq!(passes_precision_gate(rmse, psnr), want, "rmse={rmse} psnr={psnr}");
      }
  }
  ```

- 序列或状态机：用"步骤 + 期望"表或 helper 构造前置状态，不要复制上一个测试再多走一步（#472 的单个测试 3,469 行，变量一路命名到 `seventy_sixth`）。
- 组合矩阵：一个测试遍历 setter 列表，断言其余状态不变。
- 上限：单个测试分配不超过约 16 MB，长度不超过约 150 行；测试名不超过 80 个字符，不把数字拼成英文单词（现有最长的有 310 个字符）。
- 生产代码里不要为不同数值复制类或函数。`StoredIntervalTwoFrames` … `StoredIntervalTwelveFrames` 应合并为一个带参数的类型。

## 3. 不要延续坏先例

- 遇到近似复制的系列，不要"为了保持一致"再加一个。要么在当前 PR 里先参数化，要么在 PR 描述里提出来。
- #475 的 Tradeoffs 写的是 "One class per count matches frames 1 through frames 11. A shared counted-frames type would rewrite that series."，这正是要避免的推理。
- 清理历史遗留时，一个系列一个 PR，不要分批。

## 4. token 与时间预算

- 一次任务只开一个 PR，做完就停。后续想法写进 PR 描述的 `Follow-ups`，不要自己接着开 PR，也不要把上一个 PR 的系列再往前推一格。
- 不要通读大文件。`crates/nx-core/tests/behavior.rs`（约 7.9 万行、3.3 MB）和 `crates/nx-camera/tests/behavior.rs`（约 1.2 万行）只用搜索和按行范围读取相关部分。
- 只跑相关测试：迭代时用 `cargo test -p <crate> <测试名>`，提交前把受影响的 crate 完整跑一次。不要每轮都跑全量或 `nsh test`（#186 改一行，`nsh test` 跑了 6 分钟）。
- PR 描述的长度与改动成比例。没有内容的段落（Scope / Tradeoffs / Blast Radius）直接省略，几行的改动写几句话就够了。
- 开 PR 前先查重：`gh pr list --state all --search "<关键词> in:title"`。

## 5. 开 PR 前自检

全部为"是"才开：

1. 能写出需求 ID、bug 链接，或"重构 / 依赖 / 文档"这类明确类别吗？
2. 同类改动（换字段 / 数值 / 序号 / 场景）都已经在这个 PR 里了吗？
3. 它改变了行为、修了 bug 或完成了重构，而不只是给已通过的行为加一个变体测试？
4. 查过重了吗？
5. 测试是表驱动的，用例数不随数值范围增长？
6. 没有让 `cargo test` 明显变慢或明显多占内存？

## 6. 合并与语言

- 代理不合并自己的 PR（包括 `gh pr merge` 和开启 auto-merge），等人工评审。
- PR 标题、提交信息、代码和 PR 描述保持英文，与仓库现状一致。
