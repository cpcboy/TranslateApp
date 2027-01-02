# CHANGELOG

本项目的重要变更都记在这里。格式参考 Keep a Changelog，日期用 YYYY-MM-DD。

## [Unreleased]

## [0.1.14] - 2027-01-02

### 正式发布 · 2027-01-02 — GitHub Release `v0.1.14`

- 经负责人当次明确授权（「Push and publish」）。把 `6cd53da..c2931dc` 快进推送到 `origin/main`（未用 `--force`），在干净临时 worktree 内以 `release.sh --notes-file dist-release/notes-v0.1.14.md --publish --yes` 发布 **`v0.1.14`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.14`（标签指向 `c2931dc1b898b8244de4332cfe284bc38149351c`，发布时间 `2027-01-02T16:50:50Z`，全程无桌面弹窗）。
- 发布前终检（对象均为版本号升至 `0.1.14` 后的同一提交 `c2931dc`）：独立跨模型终检（`code-reviewer`，Gemini 4 Neon / Extra High）**PASS / NO_BLOCKERS**；独立质检（`verifier`，隔离副本）10/10 必检 + 8/8 `update-manifest.mjs` 探针 **PASS**（五处版本声明一致且零依赖漂移、`SENSE-v1.0/spec/` 与 `sense/src-tauri/src/` 零改动、更新安全开关与 `.pub` 公钥配对、`notes-v0.1.14.md` 427 字符与 `CHANGELOG.md` 核对、`tsc`、Vitest 54 文件 / 1250 用例、`npm run build`、`RUSTFLAGS="-D warnings" cargo check --lib --offline --locked` 0 警告、`cargo test --lib --offline --locked` 549 用例、双架构 `ocr.swift` macOS `13.0` 编译与 `arm64 --selftest` 全过，零密钥命中）。
- 发布脚本内 `tsc --noEmit`、Vitest 54 文件 / 1250 用例、`cargo test --locked` 549 用例全过；`darwin-aarch64`（`arm64`，`sense-ocr` minOS `13.0`）与 `darwin-x86_64`（`x86_64`，`sense-ocr` minOS `13.0`）双架构均以 `SENSE Dev`（`9F6C3A9CDDC20D25411694388609F1D87B3EA4F0`）签名并绑定版本 `0.1.14` 用更新私钥签名验签通过；线上 `latest.json`（版本 `0.1.14`，`pub_date = 2027-01-02T16:49:44Z`，2,417 字节 / SHA-256 `2cb95618d9de89339a8b16a585a69b29193b9619291d49a3e1a109a5b1ab7b10`）和两个安装包下载回来用应用内置公钥复验通过。`SENSE_0.1.14_aarch64.app.tar.gz` 7,204,277 字节 / SHA-256 `ad03cf5b354d4a4491cbef1d6580906ea5952f7f5f4fd9ce134ca2cdb128bf18`（`.sig` 444 字节 / `052638b6d8d7ed6bd042e021ff303378dce534becde2f87e86f618a550976bb5`）；`SENSE_0.1.14_x64.app.tar.gz` 7,904,760 字节 / SHA-256 `1022542b7f26cd1d0f9a4fb4728683c730b1b82c4ea37f70fb12c9b3fd72a52a`（`.sig` 436 字节 / `f5a413c14549bb7903b312252c4073060793dfa4e3cbe6c43ed89bfa0073c946`）。
- 遵循桌面不抢焦点规范，本次发布未强行杀掉并前台拉起本机 `/Applications/SENSE.app`（当前仍为 `0.1.12`，可通过应用内自动更新或在负责人确认后手动重装升级至 `0.1.14`）。
- 没验证：真机物理中文拼音输入法候选窗按键流、真实付费模型网关、真实 SQLite 写入、Intel 真机运行时执行、`0.1.12 → 0.1.14` 真机自动更新过程。

### 修复 · 2027-01-02 — 可编辑「原文」栏跟进评审全部 4 项问题（F1–F4）、IME 守卫收口与两轮复审阻断清零

**起因**：独立跟进评审（`SENSE-Editable-Source-Follow-Up-8525ac95.md`）确认上一轮（`6795de4` / `eb12ae7`）已闭环原 5 项复现，但仍存在 1 项 P1（`F1`）与 3 项 P2（`F2`–`F4`）及若干边界说明；本条目更正上一条「全部收口」的表述，并记录本次整改与最新验证边界。

**改了什么**
- **P1 · F1（切回历史页后再撤回成旧原文 A，挂起的 B 回显仍会覆盖 A）**：[store.ts](sense/src/lib/store.ts) 增加 `draftEditSeq`、`longDraftEditSeq`、`pendingInPlace` 与 `longInPlacePending`，在等待 `cancelTranslate` 期间即使文本改回旧原文 `A` 也保留带编辑序号的草稿；仅在回显确认该编辑或更新编辑时才清草稿，原地提交前先把同文本 `longDraft.pending` 置 `false` 防重复防抖。[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 接入 `inPlacePending`（`syncStoreDraft` 与挂载/更新 `useEffect` 均受其保护），并在 `handleStop` 先调 `onStop()`（并同步置 `inPlacePendingRef.current = false`）再调用 `syncStoreDraft`。
- **P2 · F2（短输入异步路由与左栏编辑乱序，含两轮 `code-reviewer` 阻断 #1/#2 及 P2 #3）**：
  - [store.ts](sense/src/lib/store.ts) 增加 `activeRouteSeq`、`routingPending` 与共享 `activeRouteWait` / `waitForActiveRoute()`（从 `empty` 中移出 `routingPending`，仅由 `routeInput`/`dropRoute` 维护，避免在途 `runLong` 清掉 `routingPending`）；`runLong` 增加 `auto` 标记，等待路由期间阻塞旧自动防抖，显式提交或外部换篇立即 `dropRoute()` 作废旧短输入；`stopLongIfBusy` 与 `listen` 返回后以及 `run(word)` 两处 `isSentenceReply` 回落前若仍有活跃短输入路由，均先 `waitForActiveRoute()` 再复检 `epoch`/`cancelledEpoch`（防止旧 `B` 或旧 `{"kind":"sentence"}` 抢跑或误杀新 `bonjour`）。
  - [LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 接入 `routingPending` 挂起/恢复防抖，并新增 `savedDraftRef` 与 `matchesPendingSubmit` 守卫，避免显式提交 `B` 取消旧路由后（`routingPending` 由 `true` 转 `false`）给已在等待取消的 `B` 重复补挂 800ms 防抖。
- **P2 · F3（并发划词乱序返回时旧回复覆盖新缓存答案）**：[reading.ts](sense/src/features/lookup/reading.ts) 抽取 `GlossCacheEntry<T>` 与 `upsertGlossCache`（按请求 `seq` 保护更新答案、保护已展示计入排行的条目不被收起后的迟到回复覆盖、保留单次收起缓存补记语义、仅新增键达 `50` 上限时淘汰）。[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 与 [HistoryTextReview.tsx](sense/src/features/history/HistoryTextReview.tsx)（保持只读）统一复用该函数。
- **P2 · F4（`760×720 @ 160%` 顶部 8 行输入把原文正文挤出可视区）**：[LookupView.tsx](sense/src/features/lookup/LookupView.tsx) 在阅读视图打开时将顶部输入框高度上限由 `200px` 收紧至 `88px`（仍完整容纳 3 行输入），并在外层滚动容器挂载 `readerScrollRef` + `ensureSourceVisible`（`onFocusCapture` / `onInputCapture`，按 `UiScaleContext` 换算 `zoom`），在重新聚焦或继续编辑时将左栏正文顶部带回可视区。
- **IME 守卫收口**：[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 在 `triggerTranslate`、`retryFromNotice` 与 `<textarea> onKeyDown` 统一检查 `composingRef.current`，拦截组字期间的「翻译」、报错「重试」、未完成「重新翻译」与未标记 `⌘Enter`。

**影响面**：涉及 5 个源码文件（`store.ts`、`reading.ts`、`LongTextView.tsx`、`HistoryTextReview.tsx`、`LookupView.tsx`）与 6 个测试文件（新增 `HistoryTextReview.runtime.test.tsx`）；不改 Rust 后端、不改 `SENSE-v1.0/spec/`、不改 SQLite 表结构、零新增依赖。

**Review 与验证**：
- 独立跨模型审查（`code-reviewer`，Gemini 4 Neon / Extra High）：Round 1 确认 F1/F3/F4/IME 洁净，检出 F2 两项 P1 阻断（`...empty` 覆盖 `routingPending` + 等待后抢跑；`isSentenceReply` 调 `dropRoute()` 误杀新路由）与 1 项 P2（`routingPending` 转 `false` 后给已提交 `B` 重复挂防抖）→ 全部修复；Round 2 锁定复审终判 **`NO_BLOCKERS`**。
- 独立质检（`verifier`）：Round 1 **PASS**（并确认 `ShortRouteExtra2.log` `dict-auto` 打印 `lookups: [null, null]` 属测试脚本读取 `c.args.word` 而非 `c.args.req.word` 所致，真实调用确为 `req.word === "charge"`）；Round 2 锁定质检 **PASS**（隔离克隆 `54/54`、`1250/1250`，JS bundle `799f48b5...` 逐字节一致，独立验证全部 12 组 Blocker #1 阶段组合、attempt 1/2 Blocker #2、P2 #3 同挂载/重挂载及 `B→B2` 恢复、F1 `restore-first`/`return-first`）。
- 终态实测：`npm run typecheck` 通过、`npm test` **54 文件 / 1250 用例全绿**、`npm run build` 通过（`index-BrmasMOY.css` 39.08 kB、`index-fGfH_SwZ.js` 597.63 kB）。
- 无激活离屏真 macOS `WKWebView`（`NSApplication.ActivationPolicy.prohibited`，零前台弹窗）：首轮跑通全部 18 项探针（含全部 7 项跟进探针、`ShortRouteExtra2.log` 与全部 9 项原始探针）并肉眼核验 7 张关键截图（`Overwritten-B.png` 现保留 `A`、`Earlier-route-wins.png` 现保留 `B`、`Reader-Reopened.png`/`History-Reopened.png` 均为 `NEWER-SECOND`、`Top-8-760.png`/`Tall-edit-760.png`/`Refocus-760.png` 均完整展示 `source: 192` 与 `glyph: [33, 33, true]`）；Round 2 后复跑 5 项 F1/F2 探针（`ShortRoute-r2`、`ShortRouteExtra-r2`、`Restore-r2`、`Timing-r2`、`Transitions-r2`）全部 `DONE` 零回归。
- **未验证与明确延后项**：未测真机物理中文拼音输入法候选窗按键流、真实付费模型网关、真实 SQLite 写入、Rust 测试（未改动）及已安装 `/Applications/SENSE.app`（当前仍为 `0.1.12`，避免前台弹窗未重装）；延后的非阻断产品选择项包括：① 点「停止」后同请求迟到成功是否完全冻结右栏显示（目前仍标 `不完整` 且零写库）；② 镜像层波浪线悬停 `title` 提示；③ 原文尾随空白与请求 `trim()` 分离存储；④ `HistoryTextReview` 继承的截断提示页脚在 `760×720 @ 160%` 下的高度表现（不改只读定位）。

**回滚方式**：仅回退本次跟进修复执行 `git revert dfd01f5`；若完整回退「可编辑原文」全部代码与文档，须按顺序回退完整提交链：`git revert c7557b9 dfd01f5 eb12ae7 6795de4 64e1c72 802b8a6`（无数据迁移，无 `spec/` 或 SQLite 变更）。

### 修复 · 2027-01-01 — 可编辑「原文」栏独立评审 5 项问题与三轮复审全部收口

**起因**：对照独立评审报告（`SENSE-Editable-Source-Review-8525ac95.md`）全部 5 项主要问题与 4 项低优先级建议逐条整改，并在三轮独立跨模型审查（`code-reviewer`）与两轮质检（`verifier`）中一并清零复审检出的全部阻断与残余缺口。

**改了什么**
- **P1 · 01（旧防抖定时器越过顶部新文章）**：[store.ts](sense/src/lib/store.ts) `runLong` 增加 `expectedSourceRev`，在递增 `epoch` 之前拦截过期原地请求；[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 的 `triggerTranslate` 与 `scheduleAutoTranslate` 绑定发起时 `sourceRev` 并透传给 `LookupView.tsx`。
- **P1 · 02（切走标签页丢失未发送草稿）**：[store.ts](sense/src/lib/store.ts) 新增 `LongDraft`、`longDraft`、`setLongDraft`（拒绝旧 `rev`）；[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 持久化/恢复匹配当前 `sourceRev` 的草稿，`pending: true` 恢复后 800ms 自动补发，清空或点「停止」后的草稿（`pending: false`）仅恢复内容不自动发请求。
- **P1-A / P1-B / P1-C（三轮复审阻断收口）**：
  - **P1-A**：[store.ts](sense/src/lib/store.ts) 在 `flush()`、`sense://longtext-delta` 监听及 `catch (err)` 全链路补齐 `my <= cancelledEpoch` 守卫，杜绝取消后的旧流残片/错误覆盖新状态。
  - **P1-B**：[store.ts](sense/src/lib/store.ts) 对外部换篇（`!inPlace`）先捕获 `wasBusy`，在 `await stopLongIfBusy(wasBusy)` 之前同步提交新 `sourceRev`、`longSource: D` 与 `longDraft: null`，确保等待取消期间点「停止」也不丢 `D` 且不会出现旧原文配新版本。
  - **P1-C（含 Round 2 残余）**：[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 在仍有挂起提交时（`A→B→A` 撤回）保持 `pending: true` 草稿不误清为 `null`，同 `sourceRev` 下若仍有 `savedDraft` 则视迟到回显为原地回显避免冲掉 `B2`；`handleStop` 先清空 `localSubmitsRef`；新增 `lastEffectSourceRef`，仅在 `source` 真正变化时才清掉已一致的 store 草稿，彻底修复 `A→B→A` 撤回后切页返回等待 `B` 回显时挂载 effect 误清 `savedDraft` 的路径（兼容 React 19 `<StrictMode>`）。
- **P2 · 03（`760×720` 且 `160%` 放大下输入区被压缩）**：[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 双栏容器加 `min-h-[192px]`、`Pane` 底部操作区限 `max-h-[30%]`、标题 `min-w-0 truncate`、紧凑头部间隙，并将 `@container` 从 `<header>` 上移至父 `<section>`（消除自查询死 CSS，按真 WebKit 容器宽度实测将断点设为 `@min-[340px]`：`760×720 @ 100%` 与 `960×900` 全档显示 `px-4`、` 返回`、` · N 字符`；`760×720 @ 150%/160%` 收缩为 2 行 `px-3` 零裁切）。
- **P2 · 04 & 迟到成功入库（停止后卡在「查询中」/ 仍落历史排行）**：[store.ts](sense/src/lib/store.ts) `cancelLong()` 同步置 `status: "done"`、`longBusy: false`、`longIncomplete: "你点了停止"`；`translateText` 返回后按 `my <= cancelledEpoch` 兜底标记 `incomplete`，且仅在 `!incomplete` 时写入历史与学习统计。
- **P2 · 05 & P2-1（划词缓存未计入排行 / 卸载迟到写入 / 并发乱序）**：[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx) 与 [HistoryTextReview.tsx](sense/src/features/history/HistoryTextReview.tsx) 缓存升级为 `{ data, recorded }` 并通过 `recordGlossOnce` 在真正展示时仅计入 1 次；卸载清理递增 `glossSeq.current`；并发乱序回复保留已有 `recorded` 状态且仅在 `!existing` 时执行 50 条淘汰。
- **低优先级确认项**：①「翻译」按钮在 `onMouseDown`/`onClick` 增加 `!composingRef.current` 保护；② 焦点不在原文编辑器时 `⌘⇧D` 不再重开旧选区；③ 清空原文后右栏标题标 `上一版 · `（停止/报错时复合显示 `上一版 · 不完整 · N 字符`）；④ 修正文档中的完整回滚说明（同时回退匹配文档提交）。

**影响面**：涉及 [store.ts](sense/src/lib/store.ts)、[LookupView.tsx](sense/src/features/lookup/LookupView.tsx)、[LongTextView.tsx](sense/src/features/lookup/LongTextView.tsx)、[HistoryTextReview.tsx](sense/src/features/history/HistoryTextReview.tsx) 及对应 5 个测试文件（共 9 文件）；不改 Rust 后端、不改 `SENSE-v1.0/spec/`、不改 SQLite 表结构、零新增依赖。

**Review 与验证**：
- 三轮独立跨模型审查（`code-reviewer`，Gemini 4 Neon / Extra High）：Round 1 检出 `P1-A/B/C` 与 `P2-1/2/3` → 全部修复；Round 2 检出 `P1-C` 挂载清草稿残余与 `@container` 自查询死 CSS → 全部修复；Round 3 锁定复审终判 **`NO_BLOCKERS`**。
- 独立质检（`verifier`）Round 2 **7/7 PASS**（含 `P1-A/B/C`、并发划词乱序、溢出 footer `footerRatio: 0.3`、`上一版 · 不完整 · 4 字符` 独立 WebKit 探针与 `DIST_BYTE_IDENTICAL` 核验）。
- 最新终态实测：`npm run typecheck` 通过、`npm test` **53 文件 / 1239 用例全绿**、`npm run build` 通过（`index-epz9qyQi.css` / `index-CJUZTmxr.js`）。
- 无激活离屏真 macOS `WKWebView`（`NSApplication.ActivationPolicy.prohibited`，零前台弹窗）全场景复演：6/6 `race`（700–788 ms / 0–50 ms 取消延迟）与 4/4 `external-vs-timer` 均仅发送/显示/保存 `D`；`历史`/`排行`/`设置` 三标签往返恢复打字与粘贴草稿、`empty` 与 `stopped-dirty` 不自动重发；停止于订阅前/取消中即刻退回非忙碌且迟到成功保持 `你点了停止` 零历史/排行写入；划词缓存命中计 1 次、卸载零迟到写入、空顶框 `⌘⇧D` 不弹窗；`760×720 @ 150%/160%` 与 `960×900 @ 100%/150%/160%` 实测并肉眼核验 `Zoom-edit.png`、`W-100-edit.png`、`W-160-edit.png`（`760×720 @ 160%` 全程 `pane: 192`、`header: 113`、`firstGlyphVisibleH: 33/33`；`960×900` 与 `760×720 @ 100%` 均 `padL: 16px` 严格左对齐）。
- 未覆盖：真机物理中文拼音输入法候选窗按键流、`/Applications/SENSE.app`（当前仍为 `0.1.12`）重装与前台实操、Rust 端（本次未改动）。

**回滚方式**：仅回退本次评审修复执行 `git revert 6795de4`；若完整回退「可编辑原文」全部代码与文档，须按顺序回退含文档提交在内的完整提交链：`git revert <本次docs提交> 6795de4 64e1c72 802b8a6`（无数据迁移，无 `spec/` 或 SQLite 变更）。

### 新增 · 2027-01-01 — 阅读视图左栏「原文」始终可编辑

**需求与口径**：阅读视图（`LongTextView`）左栏「原文」在任意状态（空闲、完成、报错、中断、流式生成中）均可直接点击编辑、粘贴与中文输入法组字；`HistoryTextReview` 保持只读。停止输入约 **800ms 自动重新翻译**，并支持 **`⌘Enter` / `Ctrl+Enter`** 与**「翻译」按钮**立即触发（普通 `Enter` 换行）；左栏继续保留鼠标划词与 `⌘⇧D` 查义浮层，开始打字或组字时**立即收起**。

**改了什么**
- **`sense/src/features/lookup/sourceEdit.ts`**（及 `sourceEdit.test.ts`）：抽取 `AUTO_TRANSLATE_DELAY_MS`（800ms）、`shouldAutoTranslate`、`isImmediateTranslateShortcut`、`shouldFocusTopInputOnWindowFocus`、`issuesStillRelevant`、`readTextareaSelection`、`mirrorSelectionRect` 等纯函数。
- **`sense/src/features/lookup/LongTextView.tsx`**（及 `LongTextView.test.tsx`、`LongTextView.runtime.test.tsx`）：
  - 左栏改为「波浪线镜像层 + 透明背景 `<textarea data-source-editor>`」，编辑时按词重叠度（`>= 1/3`）保留未改错误波浪线，全选粘贴无关文字或清空时立即清除；
  - 容器显式声明 `grid-cols-1`、镜像与输入框声明 `min-w-0` 防超长不断行 URL 横向撑爆，镜像层加 `[unicode-bidi:plaintext]` 与 `<textarea dir="auto">` 对齐多段 RTL/LTR 混排；
  - 区分外部换篇（`sourceRev` 递增，覆盖草稿并重置左栏滚动）与左栏原地提交回显（保持滚动且不冲掉继续输入的新字）；防抖定时器回调读取最新 ref 并在 `[source]` 变化时重新核对，防止尾随空格重复请求或 `A → B → A` 撤回导致两栏永久错位；
  - 划词浮层支持 `<textarea>` 选区与 `⌘⇧D` 定位，打字或组字立即关闭；将 `glossSeq.current` 守卫移到 `recordGlossStudy` 之前并在 `fresh` 分支同步递增 `glossSeq.current`，防止被取消/收起的划词写入 30 天排行榜；
  - 出错/不完整后若已清空原文再点「重试 / 重新翻译」，先把原 `source` 恢复进编辑器再重翻；`Esc` 分层为「关浮层 → 失焦原文编辑器 → 退回查词页」。
- **`sense/src/features/history/HistoryTextReview.tsx`**：同类路径修复——将 `if (my !== glossSeq.current) return;` 移至 `api.recordGlossStudy` 之前，确保已收起或切走的历史划词也不污染排行榜。
- **`sense/src/lib/store.ts`**（及 `store.test.ts`）：`runLong` 增加 `{ inPlace?: boolean }`、`longSourceRev` 与 `cancelledEpoch`；在等待 `stopLongIfBusy` 之前领号，点「停止」后阻塞仍在等待取消或订阅事件的 `runLong`，防止多发付费请求。
- **`sense/src/features/lookup/LookupView.tsx`**（及 `LookupView.test.tsx`、`wiring.test.ts`）：传递 `sourceRev` 与原地重翻回调 `onTranslate`；窗口重获焦点时若焦点仍在 `data-source-editor` 内不再抢回顶部输入框。
- **`sense/src/styles/index.css`**：`caret-color: var(--color-acc)` 扩展到 `textarea`。

**影响面**：仅改前端阅读视图、历史划词排行榜守卫与查询状态机；不改 Rust 后端、不改 `SENSE-v1.0/spec/`、不改 SQLite 表结构、零新增依赖。

**Review 与验证**：三轮独立跨模型审查（`code-reviewer`，Gemini 4 Neon / Extra High）与两轮独立质检（`verifier`）收口全部 6 项 P1（含 Round 2 检出的 2 处 `P1-6` 同类缺口），终判 **`NO_BLOCKERS` / `PASS`**。实测 `npm run typecheck` 通过、`npm test` 53 文件 / 1229 用例全绿、`npm run build` 通过；无激活离屏真 macOS `WKWebView`（`NSApplication.ActivationPolicy.prohibited`，零前台弹窗）实拍验证 `960×900` 与 `760×720` 下 `retune` 波浪线对齐、无幽灵滚动条、改字 800ms 自动重翻、划词弹窗与打字即收、`⌘Enter`、`IME` 组字延后、`Esc` 失焦、清空占位符、长文滚动保持、超长 URL 零横向溢出（`442/442`）以及阿语 RTL + 英文 LTR 多段混排对齐。本机 `/Applications/SENSE.app` 尚未重装（避免前台弹窗打扰）。

**回滚方式**：`git revert 802b8a6`（无数据迁移）。

## [0.1.13] - 2026-12-29

### 正式发布 · 2026-12-29 — GitHub Release `v0.1.13`

- 经负责人当次明确授权（「push and publish」）。把 `85451c2..78fad97` 快进推送到 `origin/main`（未用 `--force`），在干净临时 worktree 内以 `release.sh --notes-file dist-release/notes-v0.1.13.md --publish --yes` 发布 **`v0.1.13`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.13`（标签指向 `78fad97`，发布时间 `2026-12-29T16:12:16Z`，全程无桌面弹窗）。
- 发布前终检（对象均为版本号升至 `0.1.13` 后的同一提交 `78fad97`）：独立跨模型终检（`code-reviewer`，Gemini 4 Neon / Extra High）**PASS / NO_BLOCKERS**；独立质检（`verifier`，隔离副本）8/8 必检 + 15/15 对抗探针 **PASS**（五处版本声明一致且零依赖漂移、`SENSE-v1.0/spec/` 零改动、更新安全开关与公钥配对、`notes-v0.1.13.md` 312 字符与 `CHANGELOG.md` 逐项核对、`tsc`、Vitest 52 文件 / 1200 用例、`npm run build`、`cargo check --lib --offline --locked` 严格 `-D warnings` 0 警告、`cargo test --lib --offline --locked` 549 用例、`ocr.swift` 双架构 `arm64`/`x86_64` macOS `13.0` 编译与 `--selftest` 全部通过）。
- 发布脚本内 `tsc --noEmit`、Vitest 52 文件 / 1200 用例、`cargo test --locked` 549 用例全过；`darwin-aarch64`（`arm64`，`sense-ocr` minOS `13.0`）与 `darwin-x86_64`（`x86_64`，`sense-ocr` minOS `13.0`）双架构均以 `SENSE Dev`（`9F6C3A9CDDC20D25411694388609F1D87B3EA4F0`）签名并绑定版本 `0.1.13` 用更新私钥签名验签通过；线上 `latest.json`（版本 `0.1.13`，`pub_date = 2026-12-29T16:10:00Z`，2,042 字节 / SHA-256 `b9a60aabaec7db68ca9acf991f8c60a765d5fbfd67a98f2215bffe1ce78cca15`）和两个安装包下载回来用应用内置公钥复验通过。`SENSE_0.1.13_aarch64.app.tar.gz` 7,203,505 字节 / SHA-256 `fb6a9d4d0d1aae311e181aa1dcbe2b0a6dd7604421dd4dedce1195c782bc7057`；`SENSE_0.1.13_x64.app.tar.gz` 7,904,170 字节 / SHA-256 `75c73a04b2dfd9e7d50373bd94196112b32885ad9542c9881669aafbf9c0ec82`。
- 遵循桌面不抢焦点规范，本次发布未强行杀掉并前台拉起本机正在运行的 `/Applications/SENSE.app`（已装 `2f8ebe7` 同代码构建，可通过应用内自动更新或在负责人确认后手动替换并重启至 `0.1.13` 签名包）。
- 没验证：真实远端 `api.moonshot.cn` / `api.moonshot.ai` 付费 API Key 实测、真机从 `0.1.12` 自动更新到 `0.1.13` 的过程、物理人工点击 macOS 原生 `NSAlert` 弹窗与钥匙串对话。

### 修复 · 2026-12-29 — Kimi 复审 7 项整改（4 P1 + 3 P2）：旧版升级显式绑定、回退冲突防护、禁止认证重定向、草稿换号隔离与存储原子性

**起因**：对照独立复审报告（`SENSE-Follow-Up-Review-ef4390d7/Review.html`）逐条实测并确认全部 7 项剩余问题（4 项 P1 发布阻断 + 3 项 P2 修正），全部收口。

**改了什么**
- **P1 #1 旧版升级绝不向未确认地址转发旧 Key，损坏配置记录 fail-closed 不回退公网默认地址**（`sense/src-tauri/src/secrets.rs`、`providers/mod.rs`、`commands/settings.rs`、`src/lib/ipc.ts`、`src/features/settings/{form.ts,SettingsView.tsx}`）：
  - `secrets::resolve_bound_key` 彻底移除「无 `key_base_url` 时用已保存 `base_url` 猜测绑定地址」的推断：升级自 `v0.1.12`/`6105307` 且只有 `key_mask` 没有 `key_base_url` 的记录一律返 `BoundKeyError::UnconfirmedLegacy`（设置页标 `key_status = "legacy_unconfirmed"`，零自动拉模型请求），需用户核对 Base URL 后点击新增的「确认绑定至当前地址」（`confirm_legacy_api_key`）显式迁移并清理旧 `provider:<id>`，或直接「更换 Key」。
  - `providers::validate_provider_record` 与 `active_id_from_doc` 对 `settings.json` 做严格字段类型校验：遇到非对象 `providers`、`providers[id] = null`、字段类型错误（如 `"model": 2026`）或非法 `active_provider`（如 `123` / `null`）一律 fail-closed 报错并标记 `key_status = "damaged"`，绝不静默丢弃自定义网关覆盖而把凭证发往公网默认地址。
- **P1 #2 256-bit 凭证绑定指纹彻底拦截回退删改后复活/误用旧 Key，并补齐双备份回滚与重升说明**（`secrets.rs`、`commands/settings.rs`、`SettingsView.tsx`）：
  - 保存/确认 Key 时同步写入完整 256-bit SHA-256 指纹 `key_fingerprint`（绝不依赖 4 位掩码后缀判身份）；`resolve_bound_key` 在 `key_mask` 缺失时零钥匙串读取直接返回 `Missing`（杜绝回退旧版删 Key 后再升级复活残留端点条目），在存在旧 `provider:<id>` 冲突条目或 `key_fingerprint` 不一致时直接报 `BoundKeyError::AccountConflict`（设置页标 `conflict`，零自动请求，提示重新输入或删除旧 Key）。
- **P1 #3 全部认证 HTTP 客户端禁用自动重定向，杜绝同源 302/307 转发 `Authorization: Bearer`**（`lib.rs`、`providers/openai_compat.rs`、`commands/speech.rs`）：
  - `lib.rs` 中全部 4 个 `reqwest::Client`（`LOOPBACK_CLIENT`、`FRESH_LOOPBACK_CLIENT`、`FRESH_HTTP_CLIENT`、`HTTP_CLIENT`）统一设置 `.redirect(reqwest::redirect::Policy::none())`；`/models`、`/chat/completions` 与朗读对 `300..=399` 响应明确报错提示「禁止携带 API Key 自动跳转」，并补齐环回 302/307 到同源兄弟路径 `/team-b/` 零命中的集成测试。
- **P1 #4 更换临时 Key 或正式账号严格隔离旧账号私有模型，且不阻断同账号自定义模型**（`SettingsView.tsx`、`ModelPicker.tsx`）：
  - `ModelPicker` 新增 `onPick` 区分下拉点选与手填；`SettingsView` 引入四态 `ModelSelectionOrigin`（`saved` / `manual` / `carried` / `picker`）、`DraftKeyRef.prevOrigin` 与会话级 `unconfirmedSavedRef`（所有写/确认/提交/清 Key 路径均入集，仅在已绑定配置真正落盘/激活成功后移出）。
  - 更换临时 Key（换临时/换正式，含新目录离线失败）或从已保存账号下拉点选后切入草稿/换号，立即恢复基线模型并标记 `carried`；经区域往返、开关草稿、切页往返、Base URL 尾斜杠、恢复未缓存地址或 `commitDraftApiKey` 后 `saveProvider` 失败均不会洗白 `carried`，同账号已保存或手填的自定义模型仍正常放行。
- **P2 #5 跨未绑定区域放弃临时 Key 时同步恢复原可用地址与原模型，不破环当前配置也不报假成功**（`SettingsView.tsx`）：
  - 正在使用的服务商切至未绑定区域（如 `.ai`）测临时 Key（含期间在 `.ai` 手填自定义模型）后点「保存配置」→「放弃临时 Key，恢复原地址与模型」，同步恢复原已保存 `base_url` 与 `selected.model`、不再把未绑定 `.ai` 落盘为「配置已保存」；直接切回 `.cn` 时若草稿前模型与原模型不同亦标 `carried` 防静默覆盖。
- **P2 #6 `/models` 文本错误状态码与歧义状态拦截**（`providers/openai_compat.rs`、`commands/settings.rs`）：
  - `classify_status_field` 拒绝 HTTP 200 JSON 内的数字字符串非成功状态（如 `"status": "403"`）与错误词/子串（如 `"status": "unauthorized"`、`"permission_denied"`、`"rate_limited"`），将未识别的歧义状态字符串（如 `"status": "degraded_readonly"`）标记为 `status_ambiguous = true` → `test_connection` 返回 `ok: true, model_verified: false`（琥珀色未校验提示，绝不亮绿「连接正常」）。
- **P2 #7 存储失败与空/畸形 provider 节点保持设置与钥匙串严格一致**（`commands/settings.rs`）：
  - `clear_api_key_with_ops` 先严格校验节点形状并先写盘 `settings.json`（若 `settings.json.tmp` 被阻断或只读，零钥匙串删除、原 Key 完好可用），再快照并删除钥匙串条目，任一删除失败立即恢复已删钥匙串与原 `settings.json`。
  - `save_bound_key_with_ops` 先严格校验 `providers[id]`（拒收 `{"providers":{"kimi":null}}`、零钥匙串写入），写盘后回读核验并在 `delete_legacy` 失败时完整回滚 `settings.json` 与新写入钥匙串。

**影响面**：强化旧版升级、版本回退、同源重定向、账号切换模型隔离、HTTP 200 状态校验与磁盘/钥匙串事务一致性；新增 `confirm_legacy_api_key` Tauri 命令；不改 `SENSE-v1.0/spec/` 契约、不改 SQLite 表结构、零新增外部依赖。

**Review 与验证**：四轮独立跨模型对抗复核（`code-reviewer`，Gemini 4 Neon / Extra High）与四轮独立隔离质检（`verifier`）：第一轮放行全部 Rust 安全修复并定位 2 处 `SettingsView` 状态机 P1（已保存账号下拉点选泄漏入草稿、`saved` 与 `carried` 复用误拦同账号自定义模型）；第二、三轮逐一封堵 6 条 `carried` 洗白与跨区手填回写路径（`B1.1–B1.4`、`B2.1–B2.2`、未缓存目录放弃恢复与 `commitDraftAndRefresh` 漏入 `unconfirmedSavedRef`）；第四轮 `code-reviewer` **PASS / NO_BLOCKERS**、`verifier` **PASS**（`npm run typecheck` 0 错误、`npm test` 52 文件 / 1200 用例全绿、`npm run build` 通过、`cargo check --lib --offline --locked` 0 警告、`cargo test --lib --offline --locked` 549 用例全绿，且全部 7 项复审对抗探针与适配版 `ReviewProbes.test.tsx` 全绿）。

**回滚与重升说明（覆盖全部备份，含 P1 #2 更正）**：
- **退回 `v0.1.12`（`~/cpcsoft/SENSE-app-backups/SENSE-0.1.12-before-kimi-models.app`，提交 `85451c2`）**：
  1. 若当前 `active_provider` 为 `kimi`，**先在设置页切回 `v0.1.12` 支持的服务商**（DeepSeek / 通义千问 / OpenRouter / Ollama），或在还原后打开旧版设置页切回（无需删除 `settings.json`，快捷键与偏好保留）；
  2. 凡在新版中保存、更换或确认绑定过 Key 的服务商，其钥匙串条目已迁至地址绑定的 `provider:<id>@<hash>` 并清除了旧 `provider:<id>`，退回后需在旧版设置页重新输入一次该服务商 API Key；
  3. 还原旧包重启后，执行一次全新查词确认正常。
- **退回评审整改前本地包（`~/cpcsoft/SENSE-app-backups/SENSE-0.1.12-before-review-fixes.app`，提交 `6105307`）**：
  1. 该包虽已内置 `kimi`，但仍按旧账号名 `provider:<id>` 读取钥匙串。凡在本版（或 `8081d9b`）保存、更换或确认绑定过 Key 的服务商，**即使旧包设置页仍显示 `key_mask` 掩码，也必须重新输入并保存一次 API Key**，否则查词会因找不到 `provider:<id>` 报错；
  2. 还原旧包重启后，执行一次全新查词确认正常。
- **退回复审前本地包（`~/cpcsoft/SENSE-app-backups/SENSE-0.1.12-before-followup-fixes.app`，提交 `8bbe981`）**：
  1. 与本版共用 `provider:<id>@<hash>` 钥匙串布局，可直接退回重启验证。
- **若在回退旧版（`v0.1.12` 或 `6105307`）期间更换或删除过 Key，之后再次升级回本版**：
  - 删除过 Key：本版检测到 `key_mask` 缺失会直接按未设置处理（绝不复活残留旧 Key），重新点击「输入并保存 Key」即可；
  - 更换过 Key：本版检测到旧 `provider:<id>` 冲突条目或 256-bit `key_fingerprint` 不匹配会立即拦截并提示「钥匙串与配置冲突」，在设置页点击「更换 Key」或先点「删除旧 Key」再重设即可安全恢复。
- **代码回滚**：`git revert 2f8ebe7`（无 SQLite 数据迁移）。

### 修复 · 2026-12-29 — Kimi 交付评审 8 项整改：目标地址绑定密钥、原生安全弹窗、错误脱敏、并发竞态与 Kimi K3 兼容

**起因**：对照独立交付评审报告（`SENSE-Delivery-Review-ef4390d7/Review.html`）逐条核实并确认了全部 8 项问题（4 项 P1 + 4 项 P2），一次性彻底收口。

**改了什么**
- **P1 #1 目标地址严格绑定密钥，绝不把旧 Key 发往未确认地址**（`sense/src-tauri/src/secrets.rs`、`commands/settings.rs`、`commands/{lookup,longtext,reading,speech}.rs`、`capture.rs`、`src/features/settings/{form.ts,SettingsView.tsx}`）：
  - Keychain 账号升级为按规整目标 URL 哈希隔离的 `provider:<id>@<sha256_16>`，并在 `settings.json` 同步原子落盘 `base_url` + `key_base_url` + `key_mask`（`save_bound_key_with_ops` 先 fail-fast 读校验 `settings.json` 并快照同地址原值，写盘失败精确回滚原密钥而非丢失/残余；`clear_api_key_with_ops` 同样先 fail-fast 读校验再精确删目标地址条目）。
  - 所有查词、长文、阅读辅助、朗读、截屏与设置页拉模型/测试连接均改走 `secrets::key_for_app` / `secrets::key_for_target`：目标 URL 与已绑定 `key_base_url` 不一致直接报 `DestinationMismatch`，绝不读取钥匙串或转发凭证；`v0.1.12` 老用户保留 `key_mask` 时仅对已保存原地址兼容读取旧 `provider:<id>`（改过地址又改回时通过 `key_legacy_bound` 保持可用），重置/清空配置缺 `key_mask` 时绝不回退读取无地址绑定的旧 `provider:<id>`；`settings.json` 损坏时 fail-closed 报错；`normalize_base_url` 与 `validate_base_url` 统一剥离/拒绝 `#fragment`、拒绝非 ASCII/控制符 Key。
  - 设置页切换 Kimi「中国站 (.cn) / 国际站 (.ai)」时，若目标地址未绑定已保存 Key 则零自动请求并明确提示「当前地址未绑定」。
- **P1 #2 选模型的账号与实际运行的账号严格一致**（`commands/settings.rs`、`SettingsView.tsx`、`ModelPicker.tsx`）：
  - `set_active_provider` 在需要 Key 时强制确认目标地址已有已保存绑定 Key，未保存 Key 禁止激活（不再静默切过去首查报 `no_key`）。
  - 临时测试 Key 的目录单独存于 `draftCatalog`（按不透明 `draft_id` + `providerId` + `baseUrl` 隔离，并记录进入草稿前的 `prevModel`），已保存账号目录按 `accountRev` 隔离。切换服务商、修改地址、点「放弃临时 Key」均立即丢弃后端草稿并恢复 `prevModel`；带临时 Key 点「设为当前」或「保存配置」一律弹出明确确认（`保存临时 Key 并设为当前/保存配置` vs `放弃临时 Key，恢复原模型并切换/保存` vs `取消`），彻底杜绝草稿专属模型串入已保存账号触发 HTTP 403。
- **P1 #3 零 WebView 明文密钥架构与全路径错误脱敏**（`tools/ocr.swift`、`window.rs`、`secrets.rs`、`providers/openai_compat.rs`、`commands/settings.rs`、`lib.rs`、`src/lib/ipc.ts`、`SettingsView.tsx`）：
  - **彻底移除设置页 `<input type="password">` 与 `set_api_key` IPC**：新增原生 macOS AppKit 弹窗 `sense-ocr --prompt-key <服务商> <Base URL> <save|draft>`（`PasteableSecureTextField` 支持 `⌘V/⌘C/⌘X/⌘A/⌘Z/⇧⌘Z`、AppKit 标准 Edit 菜单、`Esc` 取消、空/非法字符校验、参数不足直接退出码 2），明文 Key 全程仅在原生子进程与 Rust 主进程管道间流转，直接写入 macOS Keychain 或 Rust 进程内存 `DraftKeyStore`（仅向前端返回 128-bit 不透明句柄 `draft_id` 与掩码 `sk-****abcd`）；`WindowState` 新增计数式 `MainModalGuard` 在原生弹窗期间暂停失焦自动隐藏与置顶遮挡，Rust 侧 `PromptSingleFlightGuard` 防止并发弹出重叠窗口。
  - `/models` 非 2xx 丢弃上游原始响应体改走受控分类文案 `map_models_status`；`/chat/completions` HTTP 错误、SSE 错误事件与网络错误全量走 `secrets::redact_secrets`（覆盖已知 Key 原文、大小写折叠、JSON 转义与 `\/` 斜杠转义、大小写 `%2F`/`%2f` 百分号编码、含制表符/引号的 `Bearer` 以及含 `:` 的 `sk-` 令牌，多字节 UTF-8/Emoji 安全）。
- **P1 #4 全面消除设置页异步竞态**（`SettingsView.tsx`、`ModelPicker.tsx`、`commands/settings.rs`）：
  - 任何保存/切换/测试/弹窗操作在 `await` 前同步推进 `modelsSeqRef` 与 `formRevRef`；`busyRef` 同步防重入并在操作期间禁用全部输入框、区域按钮、模型列表选项、服务商页签与「返回查词」；`mountedRef` 保证原生弹窗打开期间卸载设置页后晚到的临时 Key 立即调 `discardDraftApiKey` 销毁且不触发后台拉取；`testConnection` 与 `saveSelected/activateSelected` 校验 `formRevRef`、提交前预检非空模型、post-commit 失败仍 `refresh()` 保持 UI 同步。
- **P2 #5 Kimi K3 首请求免 400 与多轮思维链保留**（`providers/mod.rs`、`providers/openai_compat.rs`、`commands/{lookup,longtext,reading}.rs`、`capture.rs`）：
  - 新增 `providers::supports_custom_temperature`（Kimi `kimi-k3*` / `kimi-k2.5` / `kimi-k2.6` / `kimi-k2-thinking*` 首请求直接省略 `temperature`，不再先撞一次 400）；放宽 `looks_like_temperature_rejection` 匹配任意非上下文超限的英文/中文温度报错（如 `"temperature is not configurable on this model"` / `"温度参数不可修改"`）。
  - `ChatOutcome` 累积流式 `reasoning_content`，新增 `providers::preserves_reasoning_on_continuation`，长文多轮续译与多块滑动上下文在 Kimi K3 / K2-thinking 下自动在 `assistant` 消息中保留 `reasoning_content`。
- **P2 #6 `test_connection` 严格区分「连通」与「模型已校验」并拒绝假成功信封**（`providers/openai_compat.rs`、`commands/settings.rs`、`SettingsView.tsx`）：
  - `parse_models_response` 拒绝 HTTP 200 应用层错误信封（`error`、`success:false`、`ok:false`、非 `0`/`200` 的数字/字符串 `code` 与 `status`）、缺少 `data`/`models` 数组的未知 JSON 对象、以及非空数组却解析出 0 个合法模型 ID 的响应（合法空数组 `{"data":[]}` 仍允许）。
  - `TestResult` 新增 `model_verified: bool`：合法空列表返回 `ok: true, model_verified: false`，设置页以琥珀色提示（非绿字「连接正常」）明确告知服务端返回 0 个可发现模型、未能校验模型是否存在。
- **P2 #7 `ModelPicker` 隐藏搜索词防卡死**（`ModelPicker.tsx`、`ModelPicker.test.tsx`、`SettingsView.runtime.test.tsx`）：
  - 当模型列表从 `> 6` 收缩至 `<= 6` 隐藏搜索框时立即以 `activeFilter = showSearch ? filter : ""` 忽略并清空旧筛选词，保证全部有效选项立即可见。
- **P2 #8 修正跨版本回滚说明**：详见下方「回滚」与 `MAINTENANCE_RULES.md §2 / §3`。

**影响面**：设置页密钥输入全面迁移至 macOS 原生安全弹窗，明文 Key 与 WebView 物理隔离；不改 `SENSE-v1.0/spec/` 契约、不改本地 SQLite 表结构、零新增外部依赖。

**Review 与验证**：三轮独立跨模型对抗审查（`code-reviewer`，Gemini 4 Neon / Extra High）与三轮独立隔离质检（`verifier`）：前两轮共定位并关闭 7 项边界阻断（草稿模型在 active「保存配置」/ inactive 放弃草稿切换 /「放弃临时 Key」三条路径残留、同地址覆盖写盘失败与 `clear_api_key` 配置损坏 fail-fast、无 `key_mask` 场景下未绑定 legacy 密钥回退、原生弹窗并发单实例锁与卸载防草稿泄漏、`redact_secrets` 制表符/引号/斜杠/大小写编码、`parse_models_response` 数字 status 与无效 data 元素、`saveSelected` 空模型预检与 `effectiveModel` 学习笔记校验），第三轮 `code-reviewer` **PASS / NO_BLOCKERS**、`verifier` 8/8 **PASS**（`npm run typecheck` 0 错误、`npm test` 52 文件 / 1188 用例全绿、`npm run build` 通过、`cargo check --lib --offline --locked` 0 警告、`cargo test --offline --locked` 547 用例全绿、`sense-ocr --selftest` 通过）。

**回滚（含 P2 #8 更正说明）**：
- **若需将本机 `/Applications/SENSE.app` 回滚到 `v0.1.12`（`~/cpcsoft/SENSE-app-backups/SENSE-0.1.12-before-kimi-models.app`）**：
  1. 若当前 `active_provider` 为 `kimi`，**务必先在设置页切回 `v0.1.12` 支持的服务商**（DeepSeek / 通义千问 / OpenRouter / Ollama），否则回退后 `v0.1.12` 不识别 `kimi` 会在查词时直接报 `no_provider`（若已先还原了旧包，打开旧版设置页切回上述任一服务商即可恢复，无需删除 `settings.json`，快捷键与偏好完整保留）；
  2. 凡在本版中**保存或更换过 Key** 的服务商，其钥匙串条目已迁至地址绑定的 `provider:<id>@<hash>` 并清理了旧 `provider:<id>`，回滚到 `v0.1.12` 后需在旧版设置页为该服务商重新输入一次 API Key（本版未动过的服务商旧 Key 仍可直接复用）；
  3. 还原旧包并重启后，执行一次全新查词验证恢复正常。
- **代码回滚**：`git revert 8081d9b`（若连同前序 Kimi 接入一并回退，则 `git revert 8081d9b 8f5bc38`；无 SQLite 数据迁移）。

### 新增 · 2026-12-28 — 新增 Kimi AI API Key 接入与全服务商模型选择

**起因**：接入 Kimi AI（Moonshot AI）服务商并支持 API Key 管理，同时将设置页原本仅靠手动输入模型名的方式升级为可动态拉取并选择各服务商全部可用模型。

**改了什么**
- **Kimi AI 服务商预设与密钥管理**（`sense/src-tauri/src/providers/mod.rs`、`sense/src-tauri/src/commands/settings.rs`、`sense/src/features/settings/SettingsView.tsx`）：
  - 在内置预设中新增 `kimi`（展示名 `Kimi`，默认中国站 `https://api.moonshot.cn/v1`、默认模型 `kimi-k3.2-flash`，`requires_key: true`），API Key 仍只写入 macOS 钥匙串（service `com.sense.app`，account `provider:kimi`），设置页仅回显 `sk-****abcd` 掩码，明文 Key 永不进 React state / `settings.json` / 日志。
  - 在 `SettingsView.tsx` 为 Kimi 的 Base URL 栏提供「中国站 (.cn) / 国际站 (.ai)」一键切换并提示两站 Key 互不通用；同时在 `set_api_key` / `clear_api_key` 中补齐未知 provider ID 校验。
- **全服务商动态模型拉取与选择**（`sense/src-tauri/src/providers/openai_compat.rs`、`sense/src-tauri/src/commands/settings.rs`、`sense/src-tauri/src/lib.rs`、`sense/src/lib/ipc.ts`、`sense/src/features/settings/ModelPicker.tsx`、`sense/src/features/settings/form.ts`、`sense/src/features/settings/SettingsView.tsx`）：
  - 新增 `fetch_provider_models` Tauri 命令并在 `test_connection`（`TestResult.models`）中一并回传服务商 `GET /models` 的全部可用模型（`parse_model_ids` 兼容 `data[].id` 及 `models[].name`，去空、去重、大小写不敏感稳定排序，15 秒超时，复用 `validate_base_url` 严禁明文 `http://` 指向非环回地址）。
  - 新增内联展开式 `ModelPicker` 组件（遵循 `TargetPicker` 规范：禁用原生 `<select>` 防无边框窗口失焦自动隐藏、文档流内展开兼容 CSS `zoom`、自绘中文占位符兼容 WKWebView、超过 6 个模型提供实时搜索与常驻滚动条、展开时展示全部模型不被当前值过滤、保留手动输入自定义模型名）。
  - 支持已填 Key / 免 Key 服务商自动拉取、「保存 Key」后自动刷新、「测试连接」连通但模型不匹配时自动回填并展开列表、快速切换服务商或改 Base URL 时丢弃过期响应（防串台）、按 `Esc` 优先收起可见列表不退出设置页、`busy` 期间锁定页签防切页串态、以及选好新模型后直接点「设为当前」先保存再切换。
- **Kimi K3 / 全模型推理参数与固定温度兼容**（`sense/src-tauri/src/providers/mod.rs`、`sense/src-tauri/src/providers/openai_compat.rs`、`commands/{lookup,longtext,reading}.rs`、`capture.rs`）：
  - 新增 `providers::reasoning_fields_for(&provider.id, &provider.model)` 覆盖查词、长文、学习笔记/划词、截屏四处入口：Kimi K3 系列传 `{"reasoning_effort":"low"}` 压低默认 `max` 思考延迟，旧 K2.x 传 `{"thinking":{"type":"disabled"}}`。
  - 在 `openai_compat::stream_chat_adaptive_inner` 中将 HTTP 400 自适应降级重构为三轴正交循环（`max_tokens` 钳 4096、`temperature` 省略、`reasoning` 剥离），自动兼容 Kimi K3 / K2.5 及 OpenRouter 推理模型（如 `invalid temperature: only 1 is allowed`）并按 `(base_url|model)` 缓存 15 分钟，保留取消态语义且不毒化缓存、不对低于 4096 的 `max_tokens` 报错多发无效 POST。
- **Mock 与测试**（`sense/tools/mock-provider.mjs` / `.d.mts`、`src/lib/mockProvider.test.ts`、`src/features/settings/{ModelPicker.test.tsx,SettingsView.runtime.test.tsx,form.test.ts,ipcSettings.test.ts}`、`providers/{mod,openai_compat}.rs`、`commands/settings.rs`）：
  - `mock-provider.mjs` 新增 `MODELS` 环境变量 / `models` 参数支持多模型 `/v1/models` 模拟；新增前端 19 个与 Rust 9 个单元/运行时回归用例。

**影响面**：设置页新增 Kimi 预设与模型选择器，所有 5 家服务商均可拉取并切换全部模型；不改 `SENSE-v1.0/spec/` 契约、不改本地 SQLite 表结构、零新增外部依赖；深色/朗读（仅 DeepSeek TTS，切 Kimi 自动退回系统语音）无破坏。

**Review 与验证**：两轮独立跨模型对抗审查（`code-reviewer`，Gemini 4 Neon / Extra High）与两轮独立隔离质检（`verifier`）：第一轮发现 1 处 P1（`ipc.ts` 将显式空 `baseUrl` 强转为 `null` 绕过 `validate_base_url`）及 1 处空列表刷新残留隐形 `Esc` 监听、`openai_compat` 重构后的两处边界差异与 `busy` 切页竞争，全部修复并补回归测试后第二轮 `code-reviewer` **PASS / NO_BLOCKERS**、`verifier` 9/9 **PASS**（`npm run typecheck` 0 错误、`npm test` 52 文件 / 1183 用例全绿、`npm run build` 通过、`cargo check --lib --frozen` 0 警告、`cargo test --frozen` 538 用例全绿）。

**回滚**：`git revert 8f5bc38`（无数据迁移）。

## [0.1.12] - 2026-12-27

### 正式发布 · 2026-12-27 — GitHub Release `v0.1.12`

- 经负责人当次明确授权（「push+publish」）。把 `3a09a24..eabbd45` 快进推送到 `origin/main`（未用 `--force`），在干净临时 worktree 内以 `release.sh --notes-file dist-release/notes-v0.1.12.md --publish --yes` 发布 **`v0.1.12`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.12`（标签指向 `eabbd45`，发布时间 `2026-12-28T05:56:56Z`）。
- 发布前终检（对象均为版本号升至 `0.1.12` 后的同一提交 `eabbd45`）：独立跨模型终检（`code-reviewer`，Gemini 4 Neon / Extra High）**PASS / NO_BLOCKERS**；独立质检（`verifier`，隔离克隆）8/8 **PASS**（五处版本声明一致且零依赖漂移、`SENSE-v1.0/spec/` 零改动、更新安全开关、`notes-v0.1.12.md` 336 字符与 `CHANGELOG.md` 逐项核对、`tsc`、Vitest 49 文件 / 1164 用例、`npm run build`、重编 `sense-ocr --selftest`、`cargo check --lib --offline --locked` 0 警告、`cargo test --offline --locked` 529 用例含 31/31 真 Vision 回归且 0 跳过）。
- 发布脚本内 `tsc --noEmit`、Vitest 49 文件 / 1164 用例、`cargo test --locked` 529 用例全过；`darwin-aarch64`（`arm64`，`sense-ocr` minOS `13.0`）与 `darwin-x86_64`（`x86_64`，`sense-ocr` minOS `13.0`）双架构均以 `SENSE Dev`（`9F6C3A9CDDC20D25411694388609F1D87B3EA4F0`）签名并绑定版本 `0.1.12` 用更新私钥签名验签通过；线上 `latest.json`（版本 `0.1.12`，`pub_date = 2026-12-28T05:56:15Z`）和两个安装包下载回来用应用内置公钥复验通过。`SENSE_0.1.12_aarch64.app.tar.gz` 7,146,115 字节 / SHA-256 `d69988c6f2e76acdd0f2759d25a474a9d2725266a407dcf3d627a533c419d429`；`SENSE_0.1.12_x64.app.tar.gz` 7,845,915 字节 / SHA-256 `59b91cac9046b5815b1393fd0eb433ba5035db0f3bda150c4ab88af505f5cf77`。
- 同步将本机 `/Applications/SENSE.app` 更新为此次发布的 `0.1.12` 签名 `aarch64` 包（旧包备份于 `~/cpcsoft/SENSE-app-backups/SENSE-0.1.11-before-v0.1.12.app`），`codesign --verify --deep --strict` 通过、版本号 `0.1.12`、`sense-ocr --selftest` 通过、进程 PID `64819` 存活。
- 没验证：真实远端 `deepseek-flash` API 实测（未擅自动用生产 Key 计费）、真机从 `0.1.11` 自动更新到 `0.1.12` 的过程、物理桌面手拖小框截屏。

### 修复 · 2026-12-27 — 二轮审计整改：小选区紧贴数字/量词与多对象协议、`-iate/-uate` 词形还原、词典音标权威优先级与被动缩写语法

**起因**：对照第二轮独立交付审计报告（`deliverables_review_report_round2.md`）确认的 3 项 P1、3 项 P2 与 1 项 P3 问题逐项收口，消除发版 `v0.1.12` 前剩余的小选区误拒、词形截断与音标覆写漏洞。

**改了什么**
- **小区域截屏短数字徽章、多对象解析、覆盖层与 OCR 细节加固**（`sense/src-tauri/src/capture/screen.rs`、`protocol.rs`、`tools/ocr.swift`、`sense/src/features/capture/TranslateOverlay.tsx`、`TranslateOverlay.runtime.test.tsx`）：
  - `extract_strict_numbers` 守卫字母后紧跟句点（避免把 `No.5`/`No.1` 误解为 `0.5`/`0.1`），`is_valid_short_numeric_unit_translation` 支持无空格紧贴数字+单位徽章（`No.5 → 5号`、`No.1 → #1`、`2yr → 2年`、`3mo → 3月`、`5pts → 5分`、`3pcs → 3块`、`Size38 → 38号`）并补齐与 `flush_han` 撞字的常见 UI 量词组（`2 people / 10 users → 2人 / 10人`、`5 stars → 5星`、`2 devices / 3 machines → 2台 / 3台`、`3 points → 3点`），同时保持 `Score: 95 → 95点`、`No size38 → 38号`、`Max 5 stars → 5星`、`100/mo → 100月` 严格拦截。
  - `parse_reply` 仅在全文不含 `{` 时才把空数组 `[]` 当作顶层空结果，并在严格解析失败后从 `min(obj_pos, arr_pos)` 回退 `lenient_scan`，修复多对象/尾注内嵌 `[]`（`{"i":0,"t":"甲 []"}\n{"i":1,"t":"乙"}`）静默返回 `Ok([])` 及 NDJSON 两行裸对象、未转义引号单裸对象报错问题。
  - `TranslateOverlay.tsx` 将 `actionError` 纳入 `hasTopAlertBanner`，并对贴顶超矮选区（`stageRect.h < 68 && stageRect.y + stageRect.h + 8 < 44`）出现 `notice`/`saveToast` 时下推底栏，消除 8px 重叠且不改动借高选区布局。
  - `ocr.swift` 在单字汉字小选区兜底补齐 `!isExplainedByEnglishPass`、`padAndUpscaleForSmallCrop` 改用 sRGB 色彩空间，且当 1:1 裸扫低置信（`< 0.55`）夹带 1–2 个图标幻觉字母而补边 2× 结果高置信（`>= 0.85`）时允许采纳。
- **词形还原、词典音标权威优先级与被动缩写语法修复**（`sense/src-tauri/src/study_analyzer.rs`、`sense/src-tauri/src/cache/mod.rs`）：
  - `needs_silent_e` 修复 `-iate`/`-uate` 动词族（`!matches!(b[n-3], b'a'|'e'|'o')`，覆盖 `appreciated/evaluated/initiated/negotiated/associated/graduated` 等）并补全 `-os/-us(非-ous)/-as/-ced(非-ceed)/-ers/-urs/-ens/-aps/-u(非-au/-eu)/-queu` 规则与常见静音 `-e` 词干（`determined/examined/imagined/preceded/interfered/disclosed/choosing/alleged/intrigued/enqueued/overvalued` 等），全词典（`/usr/share/dict/words`）假补 `-e` 率压至 `0.09%`（0 常见实词误伤）；从 `strip_doubled_consonant` 移除 `enroll` 统一美式拼写，补全 `buses/gases/lenses/quizzes/died/lied/tied/agreed/disagreed/guaranteed`。
  - 抽取单一权威 `study_analyzer::has_phonetic_notation` 供 `study_analyzer` 与 `cache` 共用：拒绝内侧带空格多词性（`v / n / adj`）与纯 ASCII 方括号标签（`[formal]`、`[v]`、`[US]`），同时支持带 IPA 音节分隔点（`/ˈtʃɪl.drən/`、`[ˈtʃɪl.drən]`）及中文词典前缀（`英/ˈtʃɪldrən/`、`美[ˈtʃɪldrən]`）；`build_word_lookup_events` 对屈折词按 `·` 逐段过滤全部音标段并保留无音标多词性（`n. / v.`）；`cache/mod.rs` 在同日与跨日两条合并路径统一按 `word > sentence_word` 权威优先级合并，升级为 `word` 时无条件升级词头与完整释义且不丢已有真实音标。
  - `is_contraction_present_perfect` 排除 `He's told to wait.` / `She's asked to leave.` / `He's paid to do this.` / `He's known for his honesty.` 等被动不定式与介词结构，扩展 `HAVE_ADJECTIVAL_ED` 拦截 `They have closed doors.` / `She has proven results.` / `We have automated tests.`。

**影响面**：仅收紧小区域截屏质检/协议/覆盖层/OCR 与排行榜词形/音标/语法逻辑；不改表结构、不触碰 `SENSE-v1.0/spec/`、零新增依赖。

**Review 与验证**：独立对抗复核（`code-reviewer`，Gemini 4 Neon / Extra High）两轮：第一轮放行全部截屏改动并指出 3 条 P1（`cache/mod.rs` `word` 无音标升级时未覆盖 `sentence_word` 词头与简释；`has_phonetic_notation` 拒绝 IPA 音节点 `/ˈtʃɪl.drən/` 与中文前缀 `英/ˈtʃɪldrən/` 导致屈折音标回漏）及 1 条 P2（多 `·` 双音标段过滤），全部修复并补单测后第二轮 **PASS / NO_BLOCKERS**（0 P0 / 0 P1 / 0 建议）；独立质检（`verifier`，隔离克隆）两轮均全绿（第二轮 9/9 **PASS**：`npm run typecheck` 0 错误、`npm test` 49 文件 / 1164 用例、重编 `sense-ocr --selftest` 通过、`cargo check --lib --offline --locked` 0 警告、`cargo test --offline --locked` 529 用例含 31/31 真 Vision 回归且 0 跳过）。

**回滚**：`git revert e47e4c7 92a38a1`（无数据迁移）。

### 修复 · 2026-12-27 — 小区域截屏翻译失败：小图补边放大 OCR、品牌词防误判、短数字放行、单块 JSON 与覆盖层竞态

**起因**：负责人反馈框选小区域截屏翻译经常失败。实测复现定位到 5 处串联缺陷：① `ocr.swift` 对 `<= 1280×820` 小选区直接裸送 1:1 原图给 Vision、无补边放大且跳过阶段二补救，且 `hasRealWord` 漏判常用双字 UI 词、中文选优拒绝单字高置信汉字与带数字间隔词、低置信（0.3）汉字幻觉压过韩文小图；② `capture.rs` 把小段中文里夹带的单个首字母大写英文品牌词（如 `打开 Safari`、`Photoshop 打不开`）误判为混排（`zh → zh` 原样返回）；③ `screen.rs` 的 `is_untranslated_prose` 把短 `<数字> + <单位>` 合法译文（如 `2 years → 2年`、`Score: 95 → 95分`、`No. 5 → 5号`、`No. 1 → #1`）整条判为未翻译，单块小图直接红错失败；④ `protocol.rs` 拒收模型单块回复的裸 JSON 对象 `{"i":0,"t":"..."}` 与大写 ```` ```JSON ```` 围栏；⑤ `TranslateOverlay.tsx` 存在先拉状态后订阅的事件竞态（毫秒级小图可能卡在「识别中…」/「翻译中…」），且高度 `< 68pt` 的矮选区底栏 `z-30` 工具条会盖住顶部错误/空选区提示条。

**改了什么**
- **小选区补边放大 OCR 与中文/韩文选优修复**（`sense/src-tauri/tools/ocr.swift`）：
  - 对非分带小选区在裸扫为空、置信度 `< 0.85`、薄条（`<= 48px`）碎成多行或极小紧裁图（`<= 180×72`）时，自动按边缘背景中位色补边并 2× 放大重跑 Vision，再将识别框映射回原始像素坐标，保留原图用于前景/底色/留白采样。
  - 在 `hasRealWord` 中补入 29 个 Apple `NLTokenizer` 常拆成 1+1 的常见双字中文 UI 词（如 `我的`、`已选`、`更多`、`账单`）；在 `pickRecognitionChoice` 英文优先无可读字母时允许单字极高置信（`>= 0.99`）非方框/非星标汉字（如 `助`）及间隔/带数字汉字短语（`>= 0.5`，如 `第 1 步`），并排除星标/方框形近字占比过半的幻觉行；将 `chineseHanCount` 过滤为 `confidence >= 0.5`，使 0.3 置信度汉字幻觉不再压掉真实韩文小图（`팀 채팅`）。补充 `runSelfTest()` 回归用例。
- **中文小块单个品牌词防误判与真实 Vision 回归测试**（`sense/src-tauri/src/capture.rs`）：
  - `analyze_mixed_and_sample` 对块内含 `>= 2` 汉字且仅有 1 个孤立首字母大写英文品牌/产品词（前后不接其他拉丁词）的小块保持单语中文路由（`zh → en`），避免回落为 `zh → zh` 空转；新增路由单测与 5 组实拍小区域 Vision 回归测试（`助`、`我的`、`팀 채팅`、薄条英文与法文 `Déconnexion`）。
- **短数字+单位合法译文放行**（`sense/src-tauri/src/capture/screen.rs`）：
  - 在 `dst_is_bare_num` 拦截前新增 `is_valid_short_numeric_unit_translation`，严格按原始十进制数字与符号元组（`extract_strict_numbers`，规避 `f64` 精度丢失，拒绝前导 `.5`、非法千分位 `1,5`/`38,40`、吞掉 `/` 速率单位、吞掉负号与 `No size 38` 等否定词绕过）放行原子短 `<数字> + <单位/标签>` 译文（`年/月/分/号/块/#`），并补齐正反单测。
- **单块裸 JSON 与围栏解析加固**（`sense/src-tauri/src/capture/protocol.rs`）：
  - `strip_fence` 使用 UTF-8 边界安全的 `rest.get(..4)` 兼容大小写 ```` ```json ```` / ```` ```JSON ```` 及多字节非 ASCII 围栏头（不 panic）；`parse_reply` 对单块场景容忍裸对象或前缀包裹的 `{"i":0,"t":"..."}`（含译文内嵌 `[` / `[]` 的场景）。
- **覆盖层订阅竞态与矮选区横幅避让**（`sense/src/features/capture/TranslateOverlay.tsx`、`sense/src/features/capture/TranslateOverlay.runtime.test.tsx`）：
  - 在 `onCaptureUpdate` 订阅完成且仍非终态时补拉一次 `api.captureBlocks()` 关闭事件窗口竞态；选区高度 `< 68pt` 且工具条停底时自动下推底栏避开顶部告警/空选区/无变更提示条。

**影响面**：仅改进小区域截屏 OCR 兜底、语种路由、单块协议解析、短数字质检与覆盖层交互；大图（`> 1280×820`）分带/阶段二补救路径及既有 30+ 真实 Vision 夹具无回退；零新增依赖、不触碰 `SENSE-v1.0/spec/`。

**Review 与验证**：与下方排行榜审计整改同批完成三轮独立对抗复核（`code-reviewer`，Gemini 4 Neon / Extra High）与三轮独立隔离质检（`verifier`）：第一轮修完小图星标形近字绕过、大小写 JSON 围栏与内嵌 `[]`、数字小数/千分位/符号/速率/否定词边界 6 处 P1；第二轮修完 `strip_fence` 多字节 UTF-8 切片 panic（1 处 P1）；第三轮 **NO_BLOCKERS**（0 P0 / 0 P1 / 0 建议）且 `verifier` 全绿（`npm run typecheck` 0 错误、`npm test` 49 文件 / 1164 用例、`cargo check --lib --offline --locked` 0 警告、重编 `sense-ocr --selftest` 通过、`cargo test --offline --locked` 527 用例含 31/31 真 Vision 回归且 0 跳过）。

**回滚**：`git revert 487371a`（无数据迁移）。

### 修复 · 2026-12-27 — 学习排行榜审计整改：词形还原、查词归并、音标优先级、例句朗读与语法识别

**起因**：对照独立交付审计报告（`deliverables_review_report.md`）确认的 5 项缺陷（2 项 P1 + 3 项 P2）逐项整改，避免高频词榜出现断词假词干、变形查词未归并、音标重复或误覆盖、易错榜误挂朗读按钮及形容词 `-ed` / 缩写完成时语法误判。

**改了什么**
- **统一静音 `-e` 规则与词形还原修复（P1 #1，`sense/src-tauri/src/study_analyzer.rs`）**：
  - 重写 `lemmatize_en`，将 `-ed` 与 `-ing` 收敛到统一的静音 `-e` 规则（`needs_silent_e` + `SILENT_E_EXACT_STEMS` + `NON_SILENT_E_STEMS`），修复 `charged / shared / moved / saved / noted / based / improved / scheduled` 等不再截成 `charg / shar / improv`；补齐 5 字母 `-ed`（`added/erred/ebbed/arced`）、`-zes`/`-zzes`、`-ches`（去除误加的 `brooches`）、双写辅音回退门槛 `b.len() >= 4`（豁免 `boycott/butt/purr/readd`）及不规则项 `"putted" => "putt"`（同时保住 `putting → put`）。
- **查词卡单词词头词形归并与变形音标隔离（P1 #2，`sense/src-tauri/src/study_analyzer.rs`）**：
  - `build_word_lookup_events` 对单词查词卡词头按原词形还原归并（如 `charges / policies / children` 统一记到 `charge / policy / child`，专有名词如 `WeChat` 保持大小写）；发生词形归并时剥离变形词的音标（仅保留 `·` 后词性），避免把 `/ˈtʃɪldrən/` 写到 `child` 上。
- **音标识别收敛、释义去重与跨日升级对齐（P2 #3，`sense/src-tauri/src/cache/mod.rs`、`sense/src-tauri/src/study_analyzer.rs`、`sense/src/lib/rankings.ts`、`sense/src/lib/rankings.test.ts`）**：
  - `buildWordStudyInput` 不再把 IPA 重复拼入 `glossSummary`；`build_gloss_lookup_event` 将单字划词查义的 `display_label` 归一为词元（`received → receive`）。
  - `cache/mod.rs` 新增严格 `has_phonetic_notation`（要求成对 `/.../` 或 `[...]` 且内部非空、无 CJK、无句点、外侧非字母边界，不再被 `n./v.`、`利用/借助`、`[正式] 缓解` 误命中），在同日事务内读后更新与跨日 `meta_map` 聚合两条路径采用同一判定，并补齐跨日从非查词源升级为 `word` 时的 `display_label` 同步升级。
- **易错榜例句清理、朗读按钮收口、词边界匹配与历史回填语言修复（P2 #4，`sense/src-tauri/src/study_analyzer.rs`、`sense/src-tauri/src/cache/mod.rs`、`sense/src/features/rankings/RankingsView.tsx`、`sense/src/features/rankings/RankingsView.test.tsx`）**：
  - 查词拼写纠错不再给 `mistake_word` 写入冗余的 `"wrong → right"` 假例句，也不再把拼错词放进 `lookup_word` 例句（中译英如 `充电 → recharge` 照常保留）；`find_sentence_for_vocab` 改用 ASCII 词边界匹配（`contains_ascii_word_phrase`），避免 `cover` 误命中 `discovered` 或 `act` 误命中 `React`。
  - `backfill_rankings_from_history_once` 在中译英历史（`check == false`）回填时改为分析英文译文 `&result_text` 而非中文原文；`RankingsView` 在易错榜中禁止给含错误的 `ex.sentence_text` 或带 `"→"` 的对照行挂 `<SpeakButton>`，仅保留绿色正确写法与非易错例句的朗读按钮。
- **现在完成时 / 缩写完成时 / 关联连词语法规则加固与顶栏 160% 缩放收口（P2 #5，`sense/src-tauri/src/study_analyzer.rs`、`sense/src/App.tsx`）**：
  - `extract_sentence_grammar` 新增 `is_have_perfect_v3`（排除 `have limited time` / `has advanced skills` / `had mixed feelings` 等形容词 `-ed`，同时接纳句末不及物 `He has retired.`、代词/反身代词宾语 `He has fixed it.` / `dedicated herself` 与短语动词/介词延续 `broken down`）与 `is_contraction_present_perfect`（识别 `He's finished the report.`、`She's gone home.` 并区分被动 `It's designed by Apple.`）；`not only ... but` 与 `either ... or / neither ... nor` 增加先后顺序校验。
  - `App.tsx` 略微收紧顶栏间距与按钮内边距，确保 `760×720` 最小窗口叠加 `160%` 界面缩放时 4 个顶栏标签（`查词 / 历史 / 排行 / 设置`）仍完整容纳、不裁切「设置」。

**影响面**：仅收紧本地词形/语法分析、排行榜元数据合并、易错例句朗读与顶栏窄屏缩放间距；不改数据库表结构、不触碰 `entries` / `history` 数据、不改动 `SENSE-v1.0/spec/`。

**Review 与验证**：与上方小区域截屏修复同批完成三轮独立对抗复核（`code-reviewer`，Gemini 4 Neon / Extra High）与三轮独立隔离质检（`verifier`）：第一轮修完 `has_phonetic_notation`、`added/erred/ebbed/arced/clouded/synced/combated/murmured/brooches`、`is_have_perfect_v3` 不及物/代词/短语动词、变形词音标剥离与 `find_sentence_for_vocab` 词边界 8 处 P1；第二轮修完 `"putt"` 误伤 `putting → put` 回归（1 处 P1）；第三轮 **NO_BLOCKERS**（0 P0 / 0 P1 / 0 建议）且 `verifier` 全绿（`npm run typecheck` 0 错误、`npm test` 49 文件 / 1164 用例、`cargo check --lib --offline --locked` 0 警告、`cargo test --offline --locked` 527 用例）。

**回滚**：`git revert f343d30`（无数据迁移）。

### 新增 · 2026-12-27 — 顶栏「排行」入口：近 30 天滚动学习排行榜（高频查词、高频语法、高频易错）

**起因**：负责人要求在 SENSE 中增加近 30 天滚动学习排行榜：统计高频查词与高频语法（包含不同句子中反复出现的同一个词、同一种语法结构），同时统计经常输入出错的单词、语法、句型等易错榜；所有榜单按近 30 天滚动窗口每天自动更新排序，每榜上限 1000 条。

**改了什么**
- **本地词形/语法/易错抽取器（Rust，零新增依赖）**（`sense/src-tauri/src/study_analyzer.rs`）：
  - 实现句子切分（保护常见缩写、小数与 URL，单次提交上限 200 句）、英文实词提取与安全词形还原 `lemmatize_en`（含多字节 UTF-8 守卫、3 字母不规则动词表、例外词表与虚词过滤），将不同句子中出现的同一词形（如 `go / went / gone / going`、`received / receiving`）归并累加。
  - 内置 25 条确定性英文语法与句型规则（现在/过去完成时、进行时、被动语态、情态完成式、`used to / be used to`、动名词/不定式、虚拟语气、`if` 条件句、让步/原因/时间/定语/目的结果从句、`not only...but also`、`either/neither`、`It` 形式主语与强调句、`There be`、比较级与最高级等），支持跨句同语法聚合。
  - 将查词拼写/搭配纠错与学习笔记（`study_notes`）问题归类为 `mistake_word`（易错词）、`mistake_grammar`（易错语法，细分名词单复数/动词形式/代词/缺词等）与 `mistake_pattern`（易错句型，内置 `although...but`、`because...so`、`very like`、`There have`、`can to do`、`enjoy to do`、`discuss about` 等 7 类中式高频错型及归一短语模式）。
- **本地 SQLite 近 30 天滚动存储与每日自动更新调度**（`sense/src-tauri/src/cache/mod.rs`、`sense/src-tauri/src/commands/rankings.rs`、`sense/src-tauri/src/lib.rs`、`sense/src-tauri/src/capture.rs`）：
  - 在 `sense.db` 中严格按「只加不删」增量新增 `study_daily_stats`、`study_item_examples`、`study_ranking_meta` 三表与索引，不改动 `entries`、`clicks`、`history`；清榜不影响查词缓存与历史记录。
  - 统一基于本地日历（SQLite `date('now', 'localtime')` 与 `date(?1, '-29 days')`）维护近 30 天滚动窗口（`RANKING_WINDOW_DAYS = 30`、`RANKING_MAX_ENTRIES = 1000`），超期日桶自动清理并实时重排；启动时按 `history_backfilled_v1` 幂等从现有历史记录回填一次；后台每 15 分钟检查本地跨日（抗系统休眠），跨日自动刷新窗口并广播 `sense://rankings-updated`；查榜时亦做惰性跨日刷新兜底。
  - `record_study_events` 支持 `enrich_only` 仅在缺失字段时补齐释义/音标而不重复计数，且不覆写已有音标/释义；新增 8 个 Tauri 命令（`list_rankings`、`refresh_rankings`、`record_word_study`、`record_gloss_study`、`record_text_study`、`record_notes_study`、`delete_ranking_item`、`clear_rankings`），并在查词、长文、截屏、阅读/历史划词查义与学习笔记五条链路自动上报信号。
- **前端学习笔记去重上报与「排行」界面**（`sense/src/App.tsx`、`sense/src/lib/ipc.ts`、`sense/src/lib/rankings.ts`、`sense/src/lib/store.ts`、`sense/src/features/lookup/useStudyNotes.ts`、`sense/src/features/lookup/LongTextView.tsx`、`sense/src/features/history/HistoryTextReview.tsx`、`sense/src/features/rankings/RankingsView.tsx`）：
  - `useStudyNotes` 按条目指纹做 per-key 去重上报（`recordedNotes`），兼顾「初始失败重试恢复 / 部分成功补齐新错项时补记增量」与「相同结果重试绝不重复加次」。
  - 顶栏新增「排行」入口：提供 `高频查词 / 高频语法 / 高频易错` 三榜切换，易错榜支持 `全部 / 易错词 / 易错语法 / 易错句型` 细分筛选；顶部展示近 30 天起止日期、每日自动更新标识与 `共 N / 1000 条` 计数；内置 WKWebView 安全的自绘中文占位符搜索框（过滤时保留条目在全榜中的真实 `#排名`）、每页 100 条渐进加载（最高 1000 条）、展开查看最近真实例句或「错 → 正」对照（带朗读与「查词」跳转）、单条移除与两步内联确认「清空本榜」（`Esc` 优先取消清空确认再退回查词页）。

**影响面**：仅新增本地学习统计三表、排行榜 IPC 命令、上报钩子与前端「排行」视图；`SENSE-v1.0/spec/` 契约、`entries` 缓存表、`history` 历史表与既有查词/长文/截屏主流程无破坏性变更；零新增 npm/Cargo 依赖、零服务端成本。

**Review 与验证**：独立对抗复核（`code-reviewer`，Gemini 4 Neon / Extra High）两轮：第一轮指出 1 条 P0（`lemmatize_en` 对非 ASCII 多字节尾字按字节切片会 panic）、2 条 P1（① `w.len() < 4` 早于不规则词表导致 9 个 3 字母不规则过去式 `met/ate/won/...` 不可达；② `useStudyNotes` 仅在首次非重试分支上报，初始报错重试或部分成功重试恢复的新问题会被漏记）与 3 条 P2（纠错词未统一词形还原、`enrich_only` 可能用词性覆盖已有音标、`analyze_study_notes` 存在重复分支），全部修复并补回归测试后第二轮 3 片全绿 **NO_BLOCKERS**（0 P0 / 0 P1 / 0 建议）；独立质检（`verifier`，隔离副本）两轮均全绿（第二轮 9/9 **PASS**：`npm run typecheck` 0 错误、`npm test` 49 文件 / 1163 用例、`npm run build`、`cargo check --lib --offline --locked` 0 警告、`cargo test --offline --locked` 524 用例）。

**回滚**：`git revert 4c23734`（`sense.db` 中新增的三张 `study_*` 表为独立表，旧版本忽略它们，无数据迁移风险）。

### 新增 · 2026-12-27 — 顶栏「历史」入口：离线复习最近 100 条翻译与查词记录

**起因**：负责人要求在 SENSE 中增加「历史」按钮，点开后可回顾最近 100 条翻译记录与完整结果，便于日常学习与复习。

**改了什么**
- **本地 SQLite 增量建表与 100 条裁剪**（`sense/src-tauri/src/cache/mod.rs`、`sense/src-tauri/src/commands/history.rs`、`sense/src-tauri/src/lib.rs`）：
  - 在现有 `sense.db` 中严格按「只加不删」新增 `history` 表与 `idx_history_created(created_at DESC, id DESC)` 索引，不动 `entries` 缓存表与 `clicks` 表；清空历史不影响查词缓存，标废缓存不删历史。
  - 新增 6 个 Tauri 命令（`list_history`、`get_history_detail`、`save_history`、`update_history_study_notes`、`delete_history_item`、`clear_history`）并广播 `sense://history-changed`；写入时按「同类型 + 同原文 + 同目标语言」去重置顶（译文未变时自动保留已存学习笔记）并严格裁至最新 `HISTORY_MAX_ENTRIES = 100` 条。
  - 列表接口在无搜索词时仅取前 480 字折叠预览，避免把整篇长文拖过 IPC；搜索时对 100 条内完整原文、译文、词头做折叠空白 + Unicode 小写匹配（多行截图/文本用空格搜也可命中）。
- **三种翻译路径自动入历史与学习笔记回写**（`sense/src/lib/store.ts`、`sense/src/features/lookup/useStudyNotes.ts`、`sense/src-tauri/src/commands/longtext.rs`、`sense/src-tauri/src/capture.rs`）：
  - 查词成功（含缓存命中）、句子/长文翻译完整结束、以及截屏翻译（含重译）成功且有真实译出块时自动记入历史；失败、用户停止或异常中断的不写入；长文超限截断与截屏部分块失败均如实带 `truncated: true`，中文查词降级保留 `untranslated: true`。
  - `LongTextResult` 与 `capture::TranslateStats` 补充实际使用的 `model`，避免切模型竞态错归属；学习笔记异步生成或命中缓存时自动挂回对应文本历史记录（离线复看 0 额外请求）。
- **「历史」界面与离线复习视图**（`sense/src/App.tsx`、`sense/src/lib/history.ts`、`sense/src/features/history/HistoryView.tsx`、`sense/src/features/history/HistoryTextReview.tsx`、`sense/src/features/lookup/StudyPanel.tsx`）：
  - 顶栏导航新增「历史」标签；支持 `全部 / 查词 / 翻译 / 截图` 筛选、自绘中文占位符全文搜索框、计数 `共 N / 100 条`、单条删除与两步内联确认「清空历史」。
  - 点开任意记录离线复看完整结果：查词记录经严格 zod 校验后复用 `ResultCard` / `SenseCard`（含写法改正、朗读、展开义项与损坏降级提示）；文本与截屏记录复用双栏 `Pane` / `Prose`、同步滚动、朗读、划词查义与只读 `StudyPanel`（不触发自动学习笔记请求），支持「上一条 / 下一条」连续复习、「重新查词 / 重新翻译」跳回查词页，并恢复返回列表时的滚动位置；`Esc` 严格按「划词浮层 → 清空确认 → 详情回列表 → 历史回查词」分层处理。

**影响面**：仅新增历史存储、IPC 命令与前端「历史」视图；`SENSE-v1.0/spec/` 契约、`entries` 缓存表与既有查词/长文/截屏流程无破坏性变更；无新增依赖、无服务端。

**Review 与验证**：独立对抗复核（`code-reviewer`，Gemini 4 Neon / Extra High）两轮：第一轮指出 2 条 P1（① `parseSavedStudyNotes` 对数组与完整性标记使用 `.catch` 会在数据损坏时静默抹成「没发现错误」；② `HistoryView` 的 `selectedIdRef.current` 未同步更新且 `handleDelete` 读旧闭包 `selectedId`，删详情时可能与 `history-changed` 竞态）与 8 组 P2（截屏部分失败标 `truncated` 与模型归属、多行空白折叠搜索、查词历史外层严格 zod、`onHistoryChanged` 稳态订阅、报错态不叠空态、缺失态禁删、划词浮层同步状态与窄屏朗读按钮、`App` 全局 `Esc` 守卫），全部修复并补回归测试后第二轮 **NO_BLOCKERS**（0 P0 / 0 P1 / 0 剩余 P2）；独立质检（`verifier`）在隔离副本两轮均全绿（第二轮 7/7 **PASS**：`npm run typecheck`、`npm test` 47 文件 / 1153 用例、`npm run build`、`cargo check --lib` 0 警告、`cargo test` 513 用例）。

**回滚**：`git revert e82d630`（`sense.db` 中新增的 `history` 表为空闲表，旧版本忽略它，无数据迁移风险）。

## [0.1.11] - 2026-12-26

### 正式发布 · 2026-12-26 — GitHub Release `v0.1.11`

- 经负责人当次明确授权（「push and publish」）。把 `db2676c..ffab8d8` 快进推送到 `origin/main`（未用 `--force`），在干净临时 worktree 内以 `release.sh --notes-file dist-release/notes-v0.1.11.md --publish --yes` 发布 **`v0.1.11`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.11`（标签指向 `ffab8d8`，发布时间 `2026-12-26T18:00:05Z`）。
- 发布前终检（对象均为版本号升至 `0.1.11` 后的同一提交 `ffab8d8`）：独立跨模型终检（`code-reviewer`，Gemini 4 Neon / Extra High）**PASS / NO_BLOCKERS**；独立质检（`verifier`，隔离克隆）8/8 **PASS**（五处版本声明一致、更新说明与 `CHANGELOG.md` 事实核对、`tauri.conf.json` 安全开关、`tsc`、Vitest 1132、`cargo check --lib --offline --locked` 0 警告、`cargo test --offline --locked` 507）。
- 发布脚本内 `tsc --noEmit`、Vitest 45 文件 / 1132 用例、`cargo test --locked` 507 用例全过；`darwin-aarch64`（`arm64`，`sense-ocr` minOS `13.0`）与 `darwin-x86_64`（`x86_64`，`sense-ocr` minOS `13.0`）双架构均以 `SENSE Dev`（`9F6C3A9CDDC20D25411694388609F1D87B3EA4F0`）签名并绑定版本 `0.1.11` 用更新私钥签名验签通过；线上 `latest.json`（版本 `0.1.11`）和两个安装包下载回来用应用内置公钥复验通过。`SENSE_0.1.11_aarch64.app.tar.gz` 6,981,269 字节 / SHA-256 `43aa35b8b534ee8dca4459a137f1a2f82d31e5f392a6e724e32d730d8654e702`；`SENSE_0.1.11_x64.app.tar.gz` 7,662,081 字节 / SHA-256 `ce0ed24e0e04af3c27c89378c040d147967e5a20565da6fba531b3bd503b4032`。
- 同步将本机 `/Applications/SENSE.app` 更新为此次发布的 `0.1.11` 签名 `aarch64` 包（旧包备份于 `~/cpcsoft/SENSE-app-backups/SENSE-0.1.10-before-v0.1.11.app`），`codesign --verify --deep --strict` 通过、版本号 `0.1.11`、进程存活。
- 没验证：真实远端 `deepseek-flash` 超长文实测（未擅自动用生产 Key 计费）、真机从 `0.1.10` 自动更新到 `0.1.11` 的过程。

### 修复 · 2026-12-26 — 长文分块上下文对齐、接缝去重与 4K 上限网关兜底加固

**起因**：独立复核指出 `68c6515` 存在 1 项 P1 缺陷（单 `\n` 换行、超长单段或段落数不匹配时，`aligned_context_pair` 用独立字符窗口 `1200 / 1600` 分别截尾，在中英 3.5–4.5× 字符比下会造出严重错位的 1-shot 上下文示范）及 3 项 P2 边界缺口。

**改了什么**
- **严格对齐的滑动上下文（P1，`sense/src-tauri/src/commands/longtext.rs`）**：去掉会造出错位切片的独立字符截尾 `tail_window`，改为按估算自身 token 预算（`CONTEXT_TAIL_MAX_TOKENS = 1600`、`CONTEXT_WHOLE_MAX_TOKENS = 5000`）四级对齐：① 等数 `\n\n` 空行段落（末段过大时再尝试按末段内单 `\n` 行对齐）→ ② 等数单 `\n` 非空行（覆盖微信/钉钉/PDF 常见粘贴）→ ③ 预算内整块原文 + 译文完整传入（100% 语义对应）→ ④ 实在超预算且无法干净对齐则返回 `None`，绝不传错位示范。
- **续译接缝去重加固（P2，`sense/src-tauri/src/commands/longtext.rs`）**：`SEAM_DEDUP_WINDOW` 从 `64` 提至 `320` 字符以覆盖英文整句从头重说；新增 `suffix_allowed` 保护，避免 `"第一章 概述"` 后接新行 `"\n第一章 概述与背景"` 时误吞 `\n`；`meets_threshold` 改为统计真实 CJK 字符（汉字/假名/谚文 ≥ 4，其余 ≥ 8），不再把带弯引号/重音字母的 4 字符西文短词误判为 CJK。
- **4K `max_tokens` 网关 400 兜底（P2，`sense/src-tauri/src/providers/openai_compat.rs`）**：对拒收 `max_tokens: 8192` 的 4096 上限网关自动降为 `4096` 重试并按 `base_url|model` 缓存 15 分钟（`MAX_TOKENS_CAP_4096`），与 `reasoning` 400 兜底可任意顺序配合；明确排除上下文窗口/输入长度超限 400 防误缓存，取消中的重试不写缓存且统一返回取消结果。
- **围栏代码块完整保留与注释清理（P2，`longtext.rs`、`store.ts`）**：`parse_fence_line` 改为遵守 CommonMark 0–3 个 ASCII 空格缩进（不再把代码块内 4 空格/Tab 缩进的字面 ```` ``` ```` 误判为闭合）；完整围栏代码块在 `SINGLE_SHOT_EST_LIMIT`（3600 token）内不被劈成未闭合半截；同步更新 `sense/src/lib/store.ts` 里的旧注释。

**Review 与验证**：独立对抗复核（`code-reviewer`，Gemini 4 Neon / Extra High）两轮：第一轮指出 1 条 P1（`looks_like_max_tokens_rejection` 可能误伤上下文超限 400 污染 `MAX_TOKENS_CAP_4096`）与 2 条 P2（取消重试写缓存/露错、`parse_fence_line` 0–3 空格缩进），全部修复并补单测后第二轮 **NO_BLOCKERS**；独立质检（`verifier`）在隔离副本两轮均 7/7 **PASS**：`npm run typecheck`、`npm test`（45 文件 / 1132 用例）、`npm run build`、`cargo check --lib`（0 警告）、`cargo test`（507 用例，含 `longtext` 31、`openai_compat` 24）。

**回滚**：`git revert 972b35a`（无数据迁移）。

### 修复 · 2026-12-26 — 长文翻译自动分块与截断续译，不再触到输出上限

**起因**：负责人报告长文翻译会触发「译文触到输出上限，最后一段可能不完整。可以选中剩余部分再翻一次。」（`finish_reason = "length"`）。

**根因**：`sense/src-tauri/src/commands/longtext.rs` 以前整篇一次发、`max_tokens = 8192`（与 DeepSeek 非思考模式等主流接口上限一致）；一旦文章较长、中译英膨胀明显、或所用模型（如本地 Ollama）自身输出上限更低，单次输出超过上限就会被截断。

**改了什么**
- **按段无损分块 + 滑动多轮上下文**（`sense/src-tauri/src/commands/longtext.rs`、`sense/src-tauri/src/providers/openai_compat.rs`）：
  - 短中篇（保守估算输出 ≤ 3600 token）保持整篇单次发送，系统提示词与请求体逐字节不变，零额外开销。
  - 更长的文本按「空行（尽量不拆开 Markdown 围栏代码块）→ 换行 → 句末标点（保护小数、版本号与常见缩写）→ 子句 / 空格 → UTF-8 字符边界」层级无损切块，目标每块约 2400 token，极短尾段在安全阈值内自动合并。
  - 从第 2 块起，按标准多轮 `user` / `assistant` 对携带前一块末尾对齐的「原文 + 译文」上下文（受字符上限约束），保持术语、人名、指代与风格前后一致；每块仍经 `sense://longtext-delta` 全程流式推送，`StreamJoiner` 规整块间换行并保证所有增量拼合结果与终值 `LongTextResult.text` 逐字节一致，且块间分隔符只在下一块真正吐出内容前发出（停止或出错不留悬空空行）。
- **截断自动续译兜底**：即使单块仍命中 `finish_reason = "length"`（例如低上限本地模型或极端语种膨胀），自动发起多轮续译（每块上限 5 轮），经 `SeamDeduplicator` 实时剥离接缝处模型偶发的复读词句（CJK ≥ 4 字 / 纯 ASCII ≥ 8 字符，保护合法新段落 `\n\n` 与正常短词，出错断流前也会刷出缓冲中的非重复前缀），并加退化死复读检测（`is_degenerate_repetition`）防空耗。
- **绝不假装成功**：`openai_compat::stream_chat_adaptive_allow_empty` 向续译层保留真实的 `finish_reason` 与 `done`——只有明确 `finish_reason = "stop"` 的空续译才视作上一轮正好译到结尾；未收到 `[DONE]` 的提前断流按 `incomplete` 上报；无 `stop` 的空 `[DONE]`、续译耗尽或停滞则如实上报 `truncated = true` 并停止后续分块，绝不跳过缺失中段。
- **开发用 mock 同步**（`sense/tools/mock-provider.mjs` / `mock-provider.d.mts` / `mockProvider.test.ts`）：支持多轮上下文取最后一条 `user`、识别续译指令（`LONG_CONTINUE_MARKER`），新增 `LONG_LIMIT` 环境变量模拟单次输出上限截断，并由 `mockProvider.test.ts` 锁定标记同步。

**影响面**：仅长文翻译后端请求链路与本地 mock 工具；前端 `LongTextView` / `store.ts` / IPC 协议与 `SENSE-v1.0/spec/` 契约均未改动，无新增依赖，无数据迁移。

**Review 与验证**：独立对抗复核（`code-reviewer`，Gemini 4 Neon / Extra High）两轮：第一轮指出 1 条 P1（续译 `Err(ChatError::Empty)` 会伪造 `stop/done`，在提前空断流时违反「不许假装成功」）及 4 条可改进 P2（未 trim 尾部换行、`SeamDeduplicator` `\n\n` 标题碰撞与出错前冲刷、测试覆盖），全部修复后第二轮 **NO_BLOCKERS**；独立质检（`verifier`）在隔离副本实跑 7/7 全绿：`npm run typecheck`、`npm test`（45 文件 / 1132 用例）、`npm run build`、`cargo check --lib`（0 警告）、`cargo test`（502 用例，含 29 个 `longtext` 单测与本地假 SSE 集成用例）。

**回滚**：`git revert 68c6515`（无数据迁移）。

## [0.1.10] - 2026-12-25

### 正式发布 · 2026-12-25 — GitHub Release `v0.1.10`

- 经负责人当次明确授权（「Publish v0.1.10」）。把 `a2a60af..e50396a` 快进推送到 `origin/main`（未用 `--force`），再用 `release.sh --notes-file dist-release/notes-v0.1.10.md --publish --yes` 发布 **`v0.1.10`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.10`（标签指向 `e50396a`，发布时间 `2026-12-26T04:22:22Z`）。
- 发布前的检查，对象都是 `e50396a`：独立终检关口（`neon-gate-engine`，Gemini 4 Neon / Extra High）**PASS**，无阻断；`code-reviewer`（同一引擎）对最后一处改动 NO_BLOCKERS。在这之前关口拦下 3 次、复检拦下 4 次，都是学习笔记的问题：属实的逐条重现、改掉才发（见下面一条），有 1 次是送审时漏给了类型定义造成的误报。
- 关口留下的 1 条存疑，没有改：错误超过 20 处时，没列出来的那些也记着；把后半段单独贴出来，会照当时查过的改法列，不重新查。
- 发布脚本内 Vitest 1131 用例、`tsc`、`cargo test --locked` 479 用例全过；两种芯片签名、验签通过；线上 `latest.json`（HTTP 200，版本 0.1.10）和两个安装包下载回来再验签通过。`SENSE_0.1.10_aarch64.app.tar.gz` 6,954,988 字节 / SHA-256 `eb95d641...`；`SENSE_0.1.10_x64.app.tar.gz` 7,630,186 字节 / SHA-256 `dad2dbe2...`。
- 没验证：真 Tauri 窗口、别的模型、真机从旧版自动升级到 0.1.10 的过程（第一个两位数的补丁号；更新器按版本号大小比，0.1.10 大于 0.1.9）；最后几处改动之后没有在真模型上重跑。

### 修复 · 2026-12-25 — 照着学习笔记的改法改完，再查不会又说改错了

**起因**：负责人报告「I revise the original text according to the example it provides, send it to it for translation again, and then it says the grammar I changed is wrong」。学习笔记上线时没有用 DeepSeek 跑过，这次补上了。

**根因**（在 `deepseek-flash` 上重现：83 段新写的错文各跑两遍，照着全改完再发回去，165 次里有 35 次，21%，又来挑自己给的写法）
1. 只给一条条「片段 → 改法」，没人看过全改完是什么样。一处两个错只改一个：She don't know … since last week → doesn't know，下一次又说该用 hasn't known。
2. 几条改法互相打架：Our shop sell … since 2015 照着改完成了 Our shop sells … has sold … since 2015。
3. 把没错的也报出来（理由里自己写着「此处用法正确，无需修改」）。
4. 每次都从头挑，不记得自己给过什么改法。

**改了什么**
- 原文拆成编了号的句子送去，模型先写**改好的整句**，再列改了哪几处；几处合起来必须正好等于那一句，对不上就按整句重新比出来。温度从 0.3 降到 0，同样的句子给同样的说法。
- 说出口之前，把改好的全文自己再查一遍（最多两遍），又挑出来的并进这次的改法。这一遍没查成不影响已经有的。
- 给过的改法记着：照着改了的句子不再挑，只改了几处的只列剩下那几处。只在内存里，退出应用、换模型就没有了。按「重试」会重新看还没照着改的句子。
- 记的就是界面上最后列的那份，只在一处写（`useStudyNotes.ts` 的 `keep`）。发布前的关口拦下：原来新回复一到就记，按了「重试」、界面没采纳它时，记着的和看到的就不一样，下一次会漏掉没改的错、或换一种说法。同一个原因还有两种也改了：按「重试」去掉的误报，换一段文字又提起来；翻回以前查过的那段，照着它改，剩下的却按别处的说法列。
- 没照着改的那处，句首句末的引号、标点照用户现在写的：没句号的 I like apple 补了句号再发来，仍是 apple → apples，不会列成 apple. → apples、叫人把句号删掉。说不准的（整个词该删、又换了标点，改成的词只有标点）不认，重新查。
- 按「重试」时界面上列着、这次没再提的，才算去掉了；别处新挑出来的错误不受影响。
- 已知的取舍：模型要把改好的一句和前一句连起来时按「重试」，那两句会一起重新看；按「重试」去掉了改到一半的一句，又把最早的原文贴回来看一遍，再回到改到一半的那段，会按刚看到的原文那份列。
- 嘴上承认没错的（「虽不算错，但……更地道」）不列。
- 波浪线按位置定：前面有一样的字、又是对的，就带上旁边的词，不会标到对的那处。

**效果**（同样 83 段 × 2 遍）：又挑自己的写法 21% → 0%；改完还能再挑出点什么 42% → 2%；不靠记忆（相当于重启过）量了几轮，164 次里 0 到 4 次。60 次正确的文字没有一次误报（以前 40 次里 5 次）。错误漏掉的和以前差不多。

**代价**：有错的文字多发一两次请求，笔记晚约 0.8 秒出来（中位数 1.2 → 2.0 秒），译文不受影响。

**影响面**：学习笔记；`study_notes` 命令的参数和提示词变了，它不进本地缓存。查词卡的改正（`recieve` → `receive`）另外量过，90 次没有一次前后矛盾，没有改。契约没动，没有加依赖。

### 新增 · 2026-12-25 — 输入框旁的「取消」

打了字、正在查词时出现：清空输入框，丢下正在查的、刚提交还没开跑的，回到首页，焦点留在输入框里。阅读视图里开着一篇时只收走新打的草稿，那一篇有自己的「停止」「← 返回」。已经发出去的查词请求不会中断，只是结果不要了。`Esc` 照旧。

**验证**（两项一起）：`npm test` 45 文件 / 1131 用例、`tsc`、`vite build`、`cargo test` 479 用例全过；故意改坏 60 处，59 处被发现，剩下 1 处只影响重复词分不清时的取舍；用一个见什么都要挑的假模型来回跑了 1.1 万轮，照列出来的改正好是查过的那段，自己改过的句子一处没再挑（精简版在测试里）；`deepseek-flash` 上的数字见上；真 WebKit（不上屏、静音）里用真鼠标走过「改完再查」「只改一处」和「取消」的各种情形，最小窗口、160% 字号也放得下。改法那部分第一版按字符位置算，评审找出一串粘词、认不出的问题（删一个逗号成了 `I thinkthat`），改成按词算重写了一遍，评审又找出的几处也改了。关口拦下的那一处（记着的和界面上的不一样）先写出会失败的用例再改，评审又在这处改动里先后找出三处（重试把两句连成一句时、界面留着没列全的那份时，会清错；重试没等回来就换了一篇，翻回来误报又提起来），也改了；关口再审又先后拦下四处（上面讲标点、讲「界面上列着的才算」的两条就是），也改了；真的界面逻辑配一个乱挑、把句子连上拆开、断在半路、会断网的假模型，随便改几处、按重试、翻回去、走开又回来，跑了 9.6 万轮，没改的照旧，改了的没有再挑（精简版在测试里）；故意改坏 33 处，32 处被发现，剩下 1 处不影响结果；当初的、改成的、现在的引号标点挨个组合都对过；随便改几处、再随便动句首句末的引号标点，约 18 万次，照剩下的改完引号标点一个不丢；真 WebKit（不上屏、静音）里按重试的两种情形在改之前重现、改后消失。真模型的数字是这一处改之前量的，没有重跑。没验证：真 Tauri 窗口、别的模型。

**回滚**：改法 `git revert 3715685 0f45d8c 69eb928 b755ec1 f21eb1e 51e6d57`（按这个顺序），「取消」`git revert c1109b6`，互不影响，没有数据迁移。

## [0.1.9] - 2026-12-25

### 正式发布 · 2026-12-25 — GitHub Release `v0.1.9`

- 经负责人当次明确授权（「Publish v0.1.9」；审查没放行，把结果说明后再确认「Publish as it is」）。把 `a655564..3083d38` 快进推送到 `origin/main`（未用 `--force`），再用 `release.sh --notes-file dist-release/notes-v0.1.9.md --publish --yes` 发布 **`v0.1.9`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.9`（标签指向 `3083d38`，发布时间 `2026-12-25T16:34:25Z`）。
- 发布前的检查，对象都是 `3083d38`：独立终检关口（`neon-gate-engine`，Gemini 4 Neon / Extra High）**PASS**，无阻断；`code-reviewer`（同一引擎）第 4 轮 **BLOCKED**，就是下面三种已知问题，负责人看过后决定照发。
- **已知、没有改的三种选法**：笔记里或拉丁字母语言那一栏里不给读，`v0.1.8` 是读的；都是少一颗朗读按钮，不会念错，也不多花钱。① 漏选了开头的直引号，后面又有一对直引号（Здравствуйте, друзья": "你好，朋友们"）；② 漏选了开头的引号，合上的引号前面紧挨着括号（Здравствуйте, друзья (formal)"是什么意思呢）；③ 直单引号里以拉丁字母结尾，后面又紧贴着拉丁字母（'Подключиться к Wi-Fi'vs你好哪个更好）。①② 把引号选全就能读，③ 在 vs 前面空一格、或用双引号就能读。
- 发布脚本内 Vitest 1057 用例、`tsc`、`cargo test --locked` 479 用例全过；两种芯片签名、验签通过；线上 `latest.json`（HTTP 200，版本 0.1.9）和两个安装包下载回来再验签通过。`SENSE_0.1.9_aarch64.app.tar.gz` 6,951,032 字节 / SHA-256 `aa039e49...`；`SENSE_0.1.9_x64.app.tar.gz` 7,623,794 字节 / SHA-256 `4ba2a9a9...`。
- 没验证：真声音、真 Tauri 窗口里的划选和朗读、真机从旧版自动升级到 0.1.9 的过程。

### 修复 · 2026-12-25 — 俄文夹汉字不再用中文念；查不了也读不了时旧浮层会收起来

**起因**：`v0.1.8` 发布时记下的两处已知小问题，负责人要求都修掉。

**改了什么**
- 学习笔记里、英文这类拉丁字母语言的那一栏里，选中一段俄文、阿拉伯文，中间夹着汉字，以前会用中文念；现在不给读。外文字母比汉字多（一个汉字算两个字母）时，下面三种不当成中文：去掉引号、括号里的以后仍是外文开头的（Я работаю в 北京大学、Я работаю в “МГУ”, 北京大学）、只夹一个汉字的、外文字母超过汉字 5 倍的。其余和 `v0.1.8` 一样按中文念：引了一句外文的（“Здравствуйте”是什么意思、“Здравствуйте”（表示问候），各种常见的引号、括号，只选到半边的也算）、中文开头的（我爱吃Пельмени）。日语、韩语同理。
- 同时有几种别的文字时各比各的，不加在一起（非常感谢 спасибо شكرا 仍按中文）。
- 浮层开着时只用键盘把选区改成一段超过 60 个字符、又认不出语种的字，再按 ⌘⇧D，旧浮层会一直停在「查询中…」；现在收起来。

**影响面**：只有阅读视图里选中文字的朗读和浮层。中文、英文、日语、韩语的判定没变（和 `v0.1.8` 对比了 30 万段随机文字）。Rust、提示词、契约没动，没有加依赖。

**已知的取舍**：外文开头、没加引号的中文句子（Здравствуйте是什么意思）现在不给读，以前用中文念；汉字开头的俄文句子（北京大学 находится в Пекине）分不出来，仍用中文念。在中文那一栏里选中的仍按中文念，规矩是先看它在哪一栏。

**验证**：`npm test` 43 文件 / 1057 用例、`tsc`、`vite build` 全过；故意改坏，除一处不影响结果的以外全部被发现（六次代码提交分别 10、14、13、22、24、24 处）；真 WebKit（不上屏、静音）里两处在 `v0.1.8` 上重现、改后消失，两种窗口大小都跑过。前两次提交改得过严，`/code-review` 先后找出 3 条和 6 条，都改了，在真 WebKit 里重放过。发布前 `code-reviewer` 又拦下 2 条：引号紧挨着汉字的俄文句子仍用中文念，“Здравствуйте”（表示问候）不给读了；都改了，办法是先去掉引文再看是不是外文开头。复检又找出两处更少见的（词里的撇号被当成引号，紧跟在冒号后面的开引号被当成合上的），也改了；那次改得过窄，又把几种半截引文弄丢了，收回来，并把外文、引号、标点、中文挨个组合出约 10 万句已知答案的句子核对，一句不错（`v0.1.8` 错 4.6 万句），精简版放进了测试。改的时候在 WebKit 自己的引擎（`jsc`）里发现新写的正则几万字要卡几十秒，Node 里看不出来，换了写法，现在 4.8 万字最多三十来毫秒。没验证：真声音、真 Tauri 窗口。

**回滚**：`git revert 16046a9 0db59a9 8100327 ffb51f1 fa08e03 b041f14`，没有数据迁移。

## [0.1.8] - 2026-12-25

### 正式发布 · 2026-12-25 — GitHub Release `v0.1.8`

- 经负责人当次明确授权（「push this and publish it as v0.1.8」）。把 `68fb621..59ccaf0` 快进推送到 `origin/main`（未用 `--force`），再用 `release.sh --notes-file dist-release/notes-v0.1.8.md --publish --yes` 发布 **`v0.1.8`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.8`（标签指向 `59ccaf0`，发布时间 `2026-12-25T09:33:16Z`）。
- 发布前的检查，对象都是 `59ccaf0`：独立终检关口（`neon-gate-engine`，Gemini 4 Neon / Extra High）**PASS**，无阻断；`code-reviewer`（同一引擎）**没审完**——到时限时 16 片里审了 10 片，没有阻断，按规定不给 APPROVED，剩下的是没改过的 `speech.ts` 和测试；`verifier` 核对更新说明、本文件、版本号和用例数，只有 `sense/README.md` 两句和代码不符，已随本次记录改掉。
- 已知、没有改的两处小问题：① 笔记里或拉丁字母语言那一栏里，选中一段俄文这类文字、中间又夹着汉字，会用中文念；② 浮层开着时只用键盘把选区改成一段很长、又认不出语种的字，再按 ⌘⇧D，旧浮层不会关。
- 发布脚本内 Vitest 1053 用例、`tsc`、`cargo test --locked` 479 用例全过；两种芯片签名、验签通过；线上 `latest.json`（HTTP 200，版本 0.1.8）和两个安装包下载回来再验签通过。`SENSE_0.1.8_aarch64.app.tar.gz` 6,950,115 字节 / SHA-256 `f60bd84f...`；`SENSE_0.1.8_x64.app.tar.gz` 7,623,615 字节 / SHA-256 `6c584881...`。
- 没验证：真声音、真 Tauri 窗口里的划选和朗读、真机从旧版自动升级到 0.1.8 的过程。

### 新增 · 2026-12-25 — 原文、选中的词句、重点词汇都能朗读

**起因**：负责人要求「make the original text and selected vocabulary or sentences readable aloud」。原来阅读视图只有译文能读。

**改了什么**
- **原文**：左栏标题多一颗「朗读」，不用等译完。
- **选中的词、句子**：选中 60 个字符以内的，照旧弹出意思，旁边多一颗「朗读」，读的是选中的原字；更长的以前没有反应，现在弹出一颗「朗读」，不查意思、不发请求。
- **学习笔记**：每个重点词旁边一颗；笔记里选中的字（近义词、改法）也能读。
- **不点就不会出声**：DeepSeek 的声音按字数收费。浮层关掉、换一篇、收起笔记，正在读的就停。
- **选区只在一栏里**：拖到一栏外面才松手，以前会一路选进另一栏，连按钮上的字都带上；现在收回到这一栏里离松手处最近的字，标亮的就是要读的。
- 念哪种语言看它在哪一栏；对不上那一栏的，看以哪种文字为主（中文里夹的英文词按英文，英文里的汉字按中文、带假名的按日语、谚文按韩语）。认不出的不给读，只有标点、表情的什么都不弹。
- 没把握是英文的原文先按英文念；学习笔记回来说不是英文的，就不再给读。
- 没读成的说明：原文的在左栏底部，选中文字的在浮层里，其余在右栏底部，都不推动正文和按钮。
- 标题栏的字缩短：「← 返回查词」→「← 返回」，「复制原文」「复制译文」→「复制」（全名在提示里），复制好了打勾。不缩短的话，窄窗口里标题栏会多占一行；现在六种窗口和字号下都和 `0.1.7` 一样高。
- 顺带修掉：在译文栏的报错、说明上按 ⌘⇧D，不再把界面上的字当成上下文交给模型。

**影响面**：只有阅读视图和学习笔记面板。Rust、提示词、契约没动，没有加依赖。

**验证**：`npm test` 43 文件 / 1053 用例、`tsc`、`vite build` 全过。故意改坏 50 处，全部被测试发现。在真 WebKit 里（窗口不上屏、系统语音换成只记录）用真鼠标事件跑：拖选、连点两下三下、从按钮和滚动条开始、换一篇、按 Esc、断网的说明，760×720 和 960×900 各三种字号。独立代理用同样的办法找出 8 处问题（连点三下选最后一段会少半截、换一篇后还在读上一篇、说明落到窗口外面等），都改了，用它的脚本重跑通过。
负责人随后跑 `/code-review high`，要求修 6 条，都改了，逐条在真 WebKit 里重放过：同一篇重新翻译时正在读的原文会断；法语这类没把握的原文按英文念；英文栏里的日语用中文嗓子念；只选中标点也给朗读、还花一次查词请求；拖到一半语言才到，选中了却不弹；选中一整行改法会多念一个看不见的「改为」。按要求没有再跑评审。
**没验证**：真声音（测试时一律静音）、真 Tauri 窗口、早于 macOS 26 的系统；键盘不能直接触发朗读选中的字，⌘⇧D 打开浮层后要用鼠标点。

**回滚**：`git revert` 本次代码提交即可，没有数据迁移。

## [0.1.7] - 2026-12-24

### 正式发布 · 2026-12-24 — GitHub Release `v0.1.7`

- 经负责人当次明确授权（「Push and publish」）。发布前发现本机装的是未合并的学习笔记那一支，只发朗读会把它冲掉；负责人选了「Voices + study notes」，于是把 `claude/english-feedback-app-efa96b` 合并进来（`bd2ad4f`），一起发布。
- 把 `186c54e..a0669ac` 快进推送到 `origin/main`（未用 `--force`），再用 `release.sh --notes-file dist-release/notes-v0.1.7.md --publish --yes` 发布 **`v0.1.7`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.7`（标签指向 `a0669ac`，发布时间 `2026-12-25T06:16:11Z`）。
- 发布前的检查，对象都是 `a0669ac`：独立终检关口（`neon-gate-engine`，Gemini 4 Neon / Extra High）**PASS**，无阻断——第一次跑到一半因为用了不允许的命令而中断、没有给结论，不算数，写明限制后重跑才得到这个结论；`code-reviewer` 看学习笔记第三轮修复和合并，无阻断，它推翻了引擎投的 1 条（拉高窗口、左栏变得放得下时，右栏会回到开头），核实过 v0.1.6 就是这样，没有改；`verifier` 核对 9 项声明，8 项属实，更新说明里几处措辞不准，已改。
- 合并后重跑：真 WebKit 里学习笔记和朗读的说明同时出现，4 种窗口 × 长短两种文章，正文和按钮都没动；真 Tauri 应用的隐藏副本接假服务，3 处错误标着的同时能朗读。
- 发布脚本内 Vitest 1030 用例、`tsc`、`cargo test --locked` 479 用例全过；两种芯片签名、验签通过；线上 `latest.json`（HTTP 200，版本 0.1.7）和两个安装包下载回来再验签通过。`SENSE_0.1.7_aarch64.app.tar.gz` 6,949,005 字节 / SHA-256 `135497a4...`；`SENSE_0.1.7_x64.app.tar.gz` 7,621,742 字节 / SHA-256 `9641b614...`。
- 没验证：真机从旧版自动升级到 0.1.7 的过程；这一版应用整个接真 DeepSeek；声音像不像真人。

### 新增 · 2026-12-24 — 朗读换成真人声音

**起因**：负责人反馈「The voices are not like human, please use lifelike human voices」。

**根因**：朗读用的是 macOS 自带语音。这台 Mac 上装的全是苹果的基础版声音，没有「增强」「高级」版；应用也没法替用户下载它们，WebKit 还有「下载了也不列出来」的报告（WebKit 290497）。

**改了什么**
- 默认用 DeepSeek 的语音接口（`POST /v1/tools/tts`）：Stella 女声、Tide 男声，就用查词的那个 Key，不用另外注册。请求只由 Rust 发（新文件 `commands/speech.rs`），Key 不进前端；声音边合成边推给前端播放（`pcmPlayer.ts`），点下去 0.9–1.9 秒出声。
- 设置页新增「朗读声音」：Stella / Tide / 系统语音，可以当场试听。
- **要花钱**：按字数从 DeepSeek 余额里扣，标价每 10,000 字符 0.45 美元（当前限时五折），一个汉字算 2 个字符。省钱的两处：完整读过的留在内存里（约 36 分钟的声音，中文约一万字以内），再听不重复扣，放不下时从较早的一半里随便丢一段（丢最早的，按顺序重听时会一段接一段全部重新扣钱）；长文切成小段（英文约半分钟，中文快一分钟），快听完才取下一段。没下载完就停掉的那一段不留，再听要重新请求。
- 仍用系统语音的情况：选了它、当前服务不是 DeepSeek、没填 Key、DeepSeek 不会念的语言（法语、德语、西班牙语等）。设置里试听时，用不了选中的声音会说明原因。
- 还有几种是 DeepSeek **会念错、改写也救不了**的，整段换系统语音，并写明原因：只有汉字的日语（接口没有语言参数，`会議` 念成普通话）；带数字的越南语、泰语、阿拉伯语（数字念成英文）；印尼语里的百分号、范围、金额。
- 发给 DeepSeek 之前先整理文字（`speechText.ts` 的 `textForDeepSeek`，只影响发出去的，界面不变）：
  - 英文里的 `$200` 会被念成「200 美元」、`3-5` 念成「三减五」，所以**意思明确的**写成单词：金额（`$50+`、`US$20-US$30`、`$10~20 million` 也认；`2030 ~50%` 里的 `~` 是「大约」，不当范围）、百分数、带单位的范围（`3-5 business days`、`2-4 p.m.`、`December 24-26`、`1.5-2 kg`）、年份的范围、带量词的 `1/2`、两边有空格的 `&`。金额在修饰名词时单位用单数（`my $50 headphones` → my 50 dollar headphones）。
  - 其余原样发：没认全的金额（`€30 000`、`€5 bn`、`$1/2 million`）、`$1 to $2 billion` 这类第一个数借没借量级说不准的整句、光秃秃的 `12-24` 和 `9-11`、电话、型号、只有数字的算式。
  - 单独一个词写成一句（`Women.`），大写会变成别的词的（polish、august、sat……）除外。
  - 中文只改「8-9折」（会念成「八减九折」）；`199-299元`、`3-5天`、比分它自己念得对。韩语只把 `₩15,000` 写成 `15,000원`。日语不改。
- DeepSeek 没读成时不装作没事：一声没出（最多等 8 秒），换系统语音读并写明原因；长文中间一段没取到，趁前面的还没放完再试（最多两次），还不行就由系统语音从那一段接着读完；断在一段中间的，那一段由系统语音从头读，说明里会写「从这一段开头重读」。收到的放完了、后面的还没来，按钮重新闪起来，再等 4 秒没有就换系统语音。返回的不是说好的声音格式（比如网关的登录页）不播放；没收全的不存。
- 配置文件坏了、或 `speech_voice` 写了认不得的值，不会换成要花钱的声音。配置文件坏了时界面只说「设置文件坏了」，文件路径和原始报错只进日志。
- 说明写在固定的地方，冒出来时不推动正文：词卡在滚动区下面单独一行，阅读视图在右栏底部，设置里另起一行。
- 朗读也把连接的死活记进 `POOL_HEALTH`：不记的话，听完一个词、合盖再打开，下一次查词可能撞上死连接，干等 20–45 秒。读着读着断网、或者用户先按了「停止」也记：2 秒以上没收到东西就算可疑，下一次查词新建连接。

**影响面**：查词卡、阅读视图的朗读，设置页多一张卡片，`settings.json` 多一个可选的 `speech_voice`。**以前朗读时文字不离开电脑，现在默认会发给 DeepSeek**（和查词、翻译发给的是同一家）；不想发就选「系统语音」。没有动契约、提示词、词条缓存。`Cargo.toml` 直接写上了 `http-body`（reqwest 本来就依赖它，没有多下载东西）。

**验证**
- `npm test` 38 文件 / 910 用例、`tsc`、`npm run build`、`cargo test` 475 用例全过。
- **接真 DeepSeek** 的：① 真 Tauri 应用的隐藏副本（不弹窗口、不出声，Key 由本地转发程序加上）里点查词卡的词和例句、设置页试听 Tide，0.9–1.9 秒出声，各片之间没有缝——那是第一版代码，**现在这版应用没有整个接过真服务**；② 三轮直接调接口的念法测试（见下）。
- **接假服务**的（同一个隐藏副本，现在这版）：出声 1 秒后一直不来，按钮重新闪起来、约 4 秒后换系统语音；再点一次正常；带数字的越南语选 Stella 时说原因、选系统语音时不提；配置文件坏了只显示「设置文件坏了，这次用的是系统语音」。余额不足换系统语音、中途断开后重读、连点几个按钮、停止、还没出声就停、设置页两个声音也都对；四段的长文第二段失败一次能接上、没有缝，一直失败时系统语音从第二段接着读。跑完之后只再改过英文金额和 `~` 的几行规则，没有重跑。
- 说明的位置在真 WebKit 里量过：词卡在 5 种窗口 × 10 种字号下点每一个喇叭，一共 200 次，正文和按钮都一个像素没动（改之前词卡正文会下移 26–72 像素）。
- 声音念得对不对，用 DeepSeek 的语音识别听写来查（AI 听不了声音）：9 种语言代码 15 句，11 句文字一致，1 句只差繁简和「她 / 他」，3 句没对上——「不甚了了」、一句泰语、一句带 `$3.50` 的英文，由此查出英文里会冒中文。写成单词后重测 12 段全是英文；之后另测的 `10 to 20 dollars, up 3 to 5 percent`，男声那段听写成了「20区20」，是念错还是听写错没有查清。
- 单独的短英文词（she、me、lie、sun……）听写常写成汉字。拿同一个声音念真的汉字对照，英文 women、die、lie、can、bang 一次都没有变成那些字，说明念的是英文，是听写在猜。`you`、`hen` 和「有」「很」读音太近，分不出来。
- 二次评审后专门测了数字符号（两个声音各念一遍，再听写）：中文、日语的范围、百分号、金额都对，只有「8-9折」「7-11」念成「减」；韩语 `₩15,000` 4 次全念成怪音，写成 `15,000원` 就对；越南语、泰语、阿拉伯语的数字念成英文或念糊，写成单词也没用；印尼语 `12%`、`3-5` 念错；`会議`、`返品` 念成普通话。上面「哪些改写、哪些换系统语音」就是照这个定的，不再是猜的。
- 英文规则拿 121 处日期、比分、电话、算式和 336 处范围核对：前者一处没误改，后者改对 278 处（之前 162 处），没认出来的多半是 `3-5 new styles`、`2-3 kids` 这类没列进去的名词，原样发。这些句子是自己写的，不是用户的真实文本。
- 念法测试一共用了约 5,600 个计费字符，按标价约 0.25 美元。
- 评审：`code-reviewer` 对请求部分首轮 **BLOCKED** 1 条，修后 **APPROVED**；对英文整理审了五轮，前四轮 **BLOCKED**，第五轮它判 **APPROVED**，**但它用的审查引擎（Gemini 4 Neon）那一轮投的是 BLOCKED、列了 3 条，是它推翻的，本条最初没有写明**。随后负责人跑了 `/code-review max`（6 个角度、8 个核实员、1 次补查），列出 15 条：11 条确认、4 条可能，在 `5e1b725` 里全部处理。负责人又跑了一次 `/code-review max`，再列出 15 条（14 条确认、1 条可能），其中几条是 `5e1b725` 改英文规则时改窄了造成的；负责人决定「Test, then fix」，先用真声音测过再改，这一版全部处理。修完由 `code-reviewer`（引擎 Gemini 4 Neon / Extra High）复检三轮：首轮 **BLOCKED** 3 条，其中 `This is $50 cheaper` 被改成单数属实，已修；另外 2 条实测后判断不成立，**没有改**——「存不下时可能丢到最早的一段」照它的改法模拟过，重听要补的段数没有差别（7.5 对 7.6）；「设置页的说明会留到词卡上」在真 WebKit 里来回切换，每次都清掉了。第二轮 **BLOCKED** 1 条（`2030 ~50%` 被当成范围，是修第一轮时带出来的），已修。第三轮 **PASS**，引擎也投的无阻断。逐处故意改坏来验证测试管用：前端 36 处，漏掉 6 处；Rust 4 处，漏掉 1 处。漏掉的 7 处里 6 处补了用例，1 处是多余的判断，删了。

**没验证**
- 声音像不像真人、口音好不好听：AI 听不了，已把 4 段样音发给负责人。
- 现在这版应用整个接真 DeepSeek；用真接口连读一分钟以上；`$1 to $2 billion` 这类原样发的英文句子会念成什么样。
- 真扬声器、蓝牙耳机上的效果；真的合盖休眠（用拨时钟模拟的）；已安装的 SENSE.app（还没装）。

**知道、没有改的小问题**：中文里的店名 7-11 会念成「七减11」；在设置里飞快连点两个声音，可能存成先点的那个；系统语音也没读出来时，DeepSeek 失败的原因就看不到了；连读几个小时后内存最多会多占约 400 MB；`20€`、`3-5 new styles` 这类写法原样发；个别句子单复数会错（`She bought $200 shoes`；自拟的 201 句里错 7 句，金额都对；规则照着其中一部分调过，换一批句子可能错得更多）；试听存着的声音不管 Key 是不是换错了；Base URL 写成 `/beta` 时找不到朗读接口（会说明并用系统语音）；Tauri 的 `ipc://` 万一失败过一次，声音会变成杂音（没找到能触发的操作）；长文可能刚好在 `Dr.` 后面切开；`Part 1/2 of` 念成 one half；声音选项不能用方向键切换；升级上来的用户默认换成付费声音，只有设置页写了要花钱。

**回滚**：从新到旧依次退掉三个代码提交，`git revert 8eeb77a 5e1b725 18d929e`，没有数据迁移；只退最新一个会回到念法规则较窄的那版。只想不花钱，在设置里选「系统语音」。

### 修复 · 2026-12-24 — 学习笔记：第三轮代码评审确认的 15 处问题，和被认成荷兰语的英文错句

**起因**：负责人第三次跑 `/code-review max`，要求全部修掉（「Fix them all」「Apply these 15 code-review findings with the minimal edits. Don't re-run the review.」）。15 条里 11 条是上一轮修复（`2377f06`）带进来的。连着两轮都是修一处坏一处，所以这次「两份笔记怎么合」「哪些短句要查」「两栏怎么同步」三块各换成一条完整的规则，先在副本里拿成批的用例比过新旧，再改正式代码。

**改了什么**
- **「重试」真的不弄丢笔记了**：错误和词汇分开看。没写完的、一条都对不上原文的回复，换不掉列全了的那份（要换，得把原来那几条都带上、还更多）；词汇留多的那份，不会 7 个变 1 个。有一部分还是原来的，写「又查了一次」和原因，不再说成「没成」。
- **能走出来了**：第一次报的错对不上原文、之后每次都说没有错的，会变成「没发现错误」；原来没写完的，这次问全了就补上词汇、不再一遍遍问；一个词格式不对，不再让误报去不掉。
- **没按「重试」的自动重问，不会让列全了的错误变少**。
- **写错的短句**：中文括号、书名号、句点后面没空格、`EGGKA` 这样的长大写词、`<3`、国旗、`*` 开头的列表都查了。反过来，款号、运单号、哈希、CSS、带分号的 SQL 和 JS 又不查了（上一轮放进来的，每次白花 1 到 3 次请求）。
- **`I want open door.` 不再被当成荷兰语**：want、met、door、die、come、dont 从外语词表里拿掉，和英文撞形的词凑够两个就会把错句「确认」成外语，既不查也不说。
- **两栏不自己动**：重试换了内容、开语言选择器、输入框长高、拖窗口，栏高怎么变都一样，没人滚就不动；在两头附近滚一两个像素，对方也不会窜出去，错位边滚边补，两头仍然一起到。
- **不多花请求**：译成英文的外语，不再每译一遍都重问「是不是英文」；换了模型，旧请求不再重试；存满时先丢最久没用的；只是末尾多个斜杠、空格，不算换了地址。
- **不悄悄收走**：确认是英文的，停了翻译再重试，模型说不是英文也会写明没检查；两篇原文译成同一句英文、请求失败时写明没生成；旧的「重新检查没成」不再一直留着。
- 提示词：只要词汇时不判断是不是英文，译文里全是拼音的人名、菜名也不再报「把英文说成了不是英文」。

**更正上一条的说法**
- 「「重试」不再弄丢笔记」「这次按钮也算上了」：不对。原来那份是全的，就会被没写完的、对不上原文的回复整份换掉。
- 「两次问来的各取所长」：按「重试」时不成立，新的错误少，词汇也一起扔了。
- 「写错的短句又都查了」：不对，当时 94 句里还漏 50 句。
- 「再滚一点点，另一栏不会窜出去……这次补上了两头」：不对，两头反而更糟，滚 1px 另一栏动 152px。
- 「本地确认是英文的，写明没有检查」：停了翻译再重试时不成立。

**影响面**：学习笔记、两栏同步滚动、设置页保存配置，和**原文语种识别**（翻译和截屏翻译都用它）。语种识别的代价：每种语言 4000 条 macOS 界面短句里，有把握认出荷兰语的从 52.8% 降到 51.2%，意大利语 47.5% → 47.2%，其余 8 种不变；认不准的照样能译，只是标题写「自动识别」、可能多问一次。契约没动，没有加依赖，查词缓存不受影响。

**验证**：`npm test` 39 文件 / 838 用例、`tsc`、`vite build`、`cargo test` 462 用例全过。
- 短句：94 句典型错句，漏查从 50 句降到 0；另一批 99 句，65 → 0；自己又写的 100 句里漏 6 句改到 3 句。58 条单号、代码、表格，会去问的从 30 条降到 18 条。
- 语种：118 句日常错句里被认成外语的从 6 句降到 1 句（`Yang Yang is my son…`）。
- 状态：一个独立代理拿随机操作跑真的 hook（新旧各 4 万串），找出 6 处问题，其中 4 处是第一版修复自己带进来的（栏高变了没人说时会跳、分号收尾的句子不查、自动重问会让错误变少、几句说明不准），都改了；终版又跑了 7000 串，没有发现列全了的错误在没按「重试」时变少。
- 滚动：随机版式 9000 种加只改窗口高度的 6000 种，没有一次跳动，也没有一次没人滚却动了；约 3% 的版式第一次到头时两栏差一点，再来回一趟就齐。
- 改回旧行为 58 处，57 处被测试发现，剩下 1 处改了也看不出差别（不到 3px）。
- 浏览器里跑真前端（960×900，24 段长文）：靠近末尾重试、面板从 318 变 153，左栏停在 3520 不动（原来滑到 3653）；末尾滚 1px 对方动 3px（原来 152px）；开关语言选择器后滚 10px 对方动 3–4px。没写完的重试、断网的重试，3 处错和 3 条波浪线都在。
- 新提示词拿一个小型 Claude 模型试了 12 条：3 条全是拼音的译文都正常返回空词汇，4 条错句都指出来了，1 条正确的没有误报，拼音和法语的原文都认出不是英文。

按负责人的要求没有再跑评审。**没验证**：负责人实际用的模型、真窗口（WKWebView）和已安装的应用。

**已知、没改**：拼音人名（`Ma Na`、`Yang Yang`）仍可能让整句被认成外语；带表头的尺码表、CSV、`npm install foo` 这样的命令仍会各花一次请求；评审里另外 51 条较小的没有动。

**回滚**：`git revert` 本次代码提交即可，没有数据迁移。

### 修复 · 2026-12-24 — 学习笔记：第二轮代码评审确认的 15 处问题

**起因**：负责人对整个分支又跑了一次 `/code-review max`，要求修掉报告的 15 条（「Apply these 15 code-review findings with the minimal edits. Don't re-run the review.」）。其中 10 条是上一轮修复（`b015124`）带进来的，所以这次按一个整体改，没有逐条打补丁。

**改了什么**
- **写错的短句又都查了**：上一轮为了挡掉网址和代码，把带中文标点（`letter。`）、逗号后没空格（`Sorry,I`）、表情、`5km`、缩写（USA、PPT）的短句也挡掉了，而且不作声。
- **「重试」不再弄丢笔记**：重问的时候、没问成的时候，原来的笔记和波浪线都留着，并写明没问成；原来那份不全的，新的找得出至少一样多的错才换。每份笔记都有「重试」（「没发现错误」也可能是模型看漏了）。停了翻译之后再重试，失败也会说。
- **换了模型，旧模型的笔记作废**；只是去一趟设置不算。
- **回复全不全，看能不能只补括号读出来**：只是末尾括号写漏、写多，内容一个字不少，算写完；别的修补都标「没写完」。短句没有词汇、又漏了最后一个括号时，找出来的错不会再被扔掉。
- **两次问来的各取所长**：错误用找得出错的那次，词汇哪次有用哪次。同样的写法报了几次，只列一条、写明次数，不再把波浪线标到后面对的那句上。模型列满 20 条就提示后面可能还有，哪怕其中有略过的。
- **模型把英文说成不是英文**：本地确认是英文的，写明没有检查；自己译出来的英文，重试一次再报错。
- 提示词把名词单复数、代词、动词形式、缺词也算进错误，归到「语法」。
- 一栏停在头上时展开或收起笔记，两栏仍然能一起到头。小窗口、大字号下，首页标题不再被切掉。

**更正上一条的说法**：「重新翻译、点停止、断网时，已有的笔记和波浪线不收走」只对英文原文成立，译成英文的那种，重点词汇跟着译文走；「再滚一点点，另一栏不会窜出去」当时只在正文中间成立，这次补上了两头；「重试的回复没找出错误时，不再盖掉第一次的结果」当时只管自动重试，这次按钮也算上了。

**影响面**：学习笔记、两栏同步滚动、首页排版；设置页保存配置、切换服务时多做一步清理。学习笔记的提示词变了，它不进本地缓存。契约没动，没有加依赖。

**验证**：`npm test` 39 文件 / 814 用例、`tsc`、`cargo test` 461 用例全过。新增一个测试跑真的阅读视图，笔记回来了界面却不动、按钮没接上，都会红（以前测不出来）。在副本里把旧行为逐个改回去（43 处），40 处被发现；剩下 3 处，2 处补了用例，1 处是多余的代码，删了。
浏览器里跑真前端：`Sorry,I am late yesterday.`、`He live in USA.`、`I run 5km today.`、`My PPT is broke.` 都去问了，SQL 没有；断网时重试，3 处错和波浪线都在；换模型后重新问，没换只保存不问；960×900、24 段长文，一栏停在底部时收起，再滚 2px 另一栏动 4px（评审时量到的旧代码是 196px）；760×720、160% 字号下首页标题完整。
按负责人的要求没有再跑评审。**没验证**：真模型、真窗口（WKWebView）和已安装的应用。

**回滚**：`git revert` 本次代码提交即可，没有数据迁移。

### 修复 · 2026-12-24 — 学习笔记：代码评审确认的 15 处问题

**起因**：负责人对下面那次新增跑了 `/code-review max`，要求修掉报告的 15 条（「Apply these 15 code-review findings with the minimal edits. Don't re-run the review.」）。

**改了什么**
- **不多花请求、不丢笔记**：笔记改放在组件外面，按「哪一段文字」存（最近 20 段）。去设置页再回来、把同一段再译一遍、换一篇再换回来，都不重复请求；重新翻译、点停止、断网时，已有的笔记和波浪线不收走。出错的、不全的，再译一次时重新问，不全的旁边有「重试」。
- **不说错话**：重试的回复没找出错误时，不再盖掉第一次「有一处对不上」的结果；一个重点词格式不对，不再为它多发一次请求，也不影响「没发现错误」；模型正常写完、只是 JSON 末尾少个括号，不再说成「没写完」（Rust 把 `finish_reason` 一起带回来）；词没拿到时写「这次没能列出重点词汇」；错误列满 20 处写「至少 20 处要改」。
- **标对地方**：提示词要求片段在原文里只出现一次，免得波浪线标到前面那句对的上；同一个错在几段里各报一次，几段都标。
- **两栏不跳**：展开、收起笔记之后，再滚一点点，另一栏不会窜出去。
- **该问的才问**：没把握是英文的，只问短的、像一段话的；目标是英文、原文认不出语种时，改从英文译文里挑重点词汇。
- 小窗口、大字号下，学习笔记出错时的「重试」能滚到、能点到。

**影响面**：学习笔记和两栏同步滚动；查词、截屏翻译不变。学习笔记的提示词变了，它本来就不进本地缓存。契约没动，没有加依赖。

**验证**：`npm test` 38 文件 / 790 用例、`tsc`、`cargo test` 461 用例全过。在副本里把旧行为逐个改回去（22 处），21 处被测试发现；剩下那处是 React 的 key，测试环境看不出来，改在浏览器里看控制台，没有报 key 重复。浏览器里跑真前端：加载中去一趟设置、再来回三趟，始终只有一次请求；重译失败后 2 处波浪线还在；两栏停在 1000 / 609 时展开，再滚 2px，另一栏动 1px（评审时量到的旧代码是 75px 以上）；760×720、160% 字号下「重试」整个看得见、点得到。
按负责人的要求没有再跑评审。**没验证**：真模型、真窗口（WKWebView）和已安装的应用。

**回滚**：`git revert` 本次代码提交即可，没有数据迁移。

### 新增 · 2026-12-24 — 英文写错了会告诉你，译文下面列出重点词汇和近义词

**起因**：负责人要求「If the original text have a wrong grammar or vocabulary, the app should notes it, and give the right tip. It can supper me study English.」「The answer should provide same mains vocabularies and synonyms.」

**原来的问题**：阅读视图早有语法检查，但（1）只画波浪线，改法和原因要悬停才看得见；（2）不满 40 个字母、或本地没把握是英文的原文不查。拿 23 句典型的错句试，12 句「没把握」（`I recieve your letter.`、`He suggested me to go.`），最该挑错的正好被漏掉；（3）检查失败时悄悄当成没有错误。译文没有词汇；查词卡的近义词要点开才看得见；查一个拼错的词没有任何提示。

**改了什么**
- **学习笔记**：译完之后，两栏下面列出写错的地方（错在哪 → 改成什么、类别、原因）和重点词汇（词性、词义、近义词）。中文译成英文时，从英文译文里挑重点词汇。`check_grammar` 换成 `study_notes`，一次请求拿到两样。原文 400 字符以内直接展开，长文先收成一行。
- **短句、没把握的英文也查**，是不是英文由模型再认一次；不是英文就什么也不显示。
- **失败要明说**：格式不对降温重试一次，还不行写「没有生成」并给重试；有条目对不上原文、没写完，都写明，不说「没发现错误」。
- **查词**：英文写错了，卡片上方写明改成什么、为什么，卡片解析改正后的词；没加标点的英文句子（`he go home`）由模型认出来改走翻译；近义词直接显示。
- 原文标题栏不再出现「检查中…」（状态移到学习笔记里），`0.1.6` 记下的「语法检查开始时标题栏换行、译文可能动一次」少了一个起因。

**影响面**
- **英文查词的提示词变了，已缓存的英文词条失效一次**，再查时会重新请求；中文输入的提示词一个字节没动，缓存继续有效。
- 每次译完多一次请求（以前只有 40 个字母以上、确认是英文的原文才有）；没加标点的英文句子多一次很短的判断请求，和中文短句一样。
- 契约没动：`kind`、`correction` 是模型与前端之间的附加字段，不进词条。没有加依赖，没有数据迁移。截屏翻译不变。

**验证**（浏览器里跑真前端，Rust 一侧用垫片，请求用真的提示词文件发给 `tools/mock-provider.mjs`；没有弹窗口）

| 场景 | 结果 |
|---|---|
| `He go to the office and discuss about the budget. I recieve no reply.` | 三处都列出改法和原因，原文三处波浪线，3 个重点词带近义词，只发一次请求 |
| `recieve` | 卡片上方「写法有误 recieve → receive」和原因，卡片是 receive |
| `he go home`（没标点） | 改走整句翻译，并要了学习笔记 |
| 中文长句 | 只有重点词汇，取自英文译文，不挑错 |
| 法语短句 | 不显示学习笔记 |
| 回复不是 JSON / 没接入模型 | 前者重试一次、后者不重试；都写明「没有生成」，点重试能恢复，译文还在 |
| 24 段长文，原文停在 300、译文停在 120 | 笔记出现、展开、收起，都是 300 / 120 |
| 两栏长短不同、停在接近末尾时收起 | 译文不动；去掉认位置的那段代码，译文会从 2279 跳到 2292 |
| 笔记还在路上就换一篇 / 退出 | 上一份只有一次请求，不再重试 |

`npm test` 38 文件 / 768 用例、`tsc`、`vite build`、`cargo test` 460 用例全过。在副本里故意改坏 17 处，新测试全部发现。
提示词用一个小型 Claude 模型试过 14 段文字、16 个词：9 段错句都指出来了（其中一段漏了一处用词：price is very cheap），3 段正确的（含口语和英式拼写）没有误报，法语认出不是英文，1 段只要词汇的没有挑错，回复全部通过应用自己的校验。
独立评审（`code-reviewer`，Gemini 4 Neon / Extra High）三轮：首轮 BLOCKED，P1 2 条、P2 1 条，都改了——换了一篇之后旧请求仍会重试；有条目被略过时收起的标题栏看不出来；上一篇收起过，下一段短句也跟着收起。第二轮 BLOCKED 1 条：修法在开发模式（StrictMode）下会对同一份多发一次请求，已改并加了用例；第三轮 APPROVED。`verifier` 核对 6 条声明全部属实。

**没验证**：没有用负责人实际在用的模型（DeepSeek 等）跑过新提示词，挑错准不准、会不会误报还不知道；真窗口（WKWebView）和已安装的 SENSE.app 没有试（还没装）。

**回滚**：`git revert` 本次代码提交即可，没有数据迁移；英文词条的旧缓存会重新有效。

## [0.1.6] - 2026-12-24

### 正式发布 · 2026-12-24 — GitHub Release `v0.1.6`

- 经负责人当次明确授权（「push and publish」），把 `4a8b0fa..8e8cacc` 快进推送到 `origin/main`（未用 `--force`），再用 `release.sh --notes-file dist-release/notes-v0.1.6.md --publish --yes` 发布 **`v0.1.6`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.6`（标签指向 `8e8cacc`，发布时间 `2026-12-24T10:46:21Z`）。
- 发布前三道检查都过了，对象都是 `8e8cacc`：独立终检关口（`neon-gate-engine`，Gemini 4 Neon / Extra High）**PASS**，无阻断；初审（`code-reviewer`，同一引擎）**PASS**；`verifier` 只读核对 7 条声明全部属实。
- 发布脚本内 Vitest 718 用例、`tsc`、`cargo test --locked` 458 用例全过；两种芯片签名、验签通过；线上 `latest.json`（HTTP 200，版本 0.1.6）和两个安装包下载回来再验签通过。`SENSE_0.1.6_aarch64.app.tar.gz` 6,913,622 字节 / SHA-256 `a51e0a46...`；`SENSE_0.1.6_x64.app.tar.gz` 7,589,195 字节 / SHA-256 `39b30475...`。
- 已知但没改（关口提出，不阻断）：窗口宽度恰好卡在左栏标题栏一行 / 两行的临界处、原文滚到接近末尾而译文停在开头时，语法检查开始的那一下可能让译文动一次。
- 没验证：真机从旧版自动升级到 0.1.6 的过程。

### 修复 · 2026-12-24 — 读长文时，原文和译文不再自己滚动

**起因**：负责人反馈「Please do not let the original text and the answer scroll while I am reading long passages」。

**根因**：译文每来一段，`LongTextView.tsx` 就把右栏滚到底（2026-10-23 特意加的「自动跟到底」），两栏同步又把左栏原文一起带下去。报错或停止时也会再滚到底一次，为的是露出「不完整」的提示。

**改了什么**
- 去掉自动跟到底。译文边出边长、写完、停止、报错，两栏都停在用户滚到的位置。只有新开始一次翻译（换一篇、重新翻译）时回到开头。
- 生成过程中两栏不再同步：译文只出了一部分，按它算比例，右栏动一下左栏就会窜出老远。写完之后同步照旧。
- 「译文不完整」「触到输出上限」的提示改为钉在右栏底部、不随正文滚，不用滚动也看得见；一个字都没收到时，提示仍在正文的位置。
- `scrollSync.ts` 新增 `hold`：写完时光标撤掉，右栏会矮约 27px；用户正停在最底下时，浏览器会把它往回夹，冒出一个不是用户滚的事件，不认下来就会把左栏从开头带到底。

**影响面**：只有长文阅读视图。想看着译文一路往下出，现在要自己滚。没有动 Rust、契约、提示词、依赖和缓存。

**验证**（真 WebKit 跑真前端，视图放在屏幕外且全透明，没有弹窗口；译文由垫片逐段推送。数字是「原文 / 译文」的滚动位置）

| 场景 | 旧代码 | 修复后 |
|---|---|---|
| 不碰它，连出 14 段 | 5221 / 2130 | 0 / 0 |
| 译文读到 200，又出 6 段 | 490 / 200 → 5232 / 3306 | 0 / 200，不动 |
| 原文读到 500，又出 6 段 | 500 / 315 → 5236 / 4482 | 500 / 200，不动 |
| 中途停止 | 200 / 81 → 5222 / 2205 | 200 / 300，不动，提示可见 |
| 中途报错 | 735 / 300 → 5222 / 2205 | 0 / 300，不动，提示可见 |
| 停在译文最底下时写完 | 原文本来就被带到了底 | 原文不动（去掉 `hold` 会从 0 跳到 4467） |

另外确认：触到输出上限的提示不滚动也看得见（旧代码在视野外）；换一篇、生成途中换一篇、重新翻译都从开头显示；写完后滚一栏，另一栏比例一致（0.331 / 0.331），停手 1.5 秒不动。

`npm test` 34 文件 / 718 用例、`tsc`、`vite build` 全过（Rust 没有改，`cargo test` 这次没跑）。故意改坏 6 处，新加的测试全部发现。
独立评审一轮：APPROVED，P0 0 / P1 0 / P2 3，都是建议；其中建议实跑的几个场景已在上面的 WebKit 里跑过，另外 2 条影响可以忽略，没有改。

**没验证**：真机触控板的惯性滚动；已安装的 SENSE.app（还没装）；真模型没有跑，译文是模拟的。

**回滚**：`git revert` 本次代码提交即可，没有数据迁移。

## [0.1.5] - 2026-12-24

### 正式发布 · 2026-12-24 — GitHub Release `v0.1.5`

- 经负责人当次明确授权（「push and publish」），把 `315a8b7..31bfebc` 快进推送到 `origin/main`（未用 `--force`），再用 `release.sh --notes-file dist-release/notes-v0.1.5.md --publish --yes` 发布 **`v0.1.5`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.5`（标签指向 `31bfebc`，发布时间 `2026-12-24T09:18:14Z`）。
- **这次没有过 Codex 关口**：调用时 Codex 额度已用完（报错写明 2026-12-26 13:59 恢复），没有产生任何结论。停下汇报后，负责人明确豁免本次（「no wait for Codex, please push and publish now」）。只豁免 `v0.1.5`，规则没有改。
- 发布脚本内 Vitest 710 用例、`tsc`、`cargo test --locked` 458 用例全过；两种芯片签名、验签通过；线上 `latest.json`（HTTP 200，版本 0.1.5）和两个安装包下载回来再验签通过。`SENSE_0.1.5_aarch64.app.tar.gz` 6,916,163 字节 / SHA-256 `f9cc927f...`；`SENSE_0.1.5_x64.app.tar.gz` 7,589,934 字节 / SHA-256 `5ffb818f...`。
- 没验证：真机上从 0.1.4 自动升级到 0.1.5 的过程（本机装的是 0.1.4，等它自己发现更新）。

### 修复 · 2026-12-24 — 短句翻译与朗读：代码评审确认的 12 处问题

**起因**：对下面那条改动跑了 `/code-review max`（6 个角度找、8 个核实员逐条反证、再补查一遍），负责人要求把确认的都修掉。

**改了什么**
- **夹着英文名字的中文短句译反了方向**（`Photoshop 打不开了` 被当成英文、译成中文，等于原话还给用户）：`lang.rs` 新增 `plan_typed`，只给输入框用；截屏翻译共用的 `detect` / `plan` 没动。译文和原文一样时的提示，目标语言本来就是「自动」就不再叫人改回「自动」。
- **没填 Key 时短句提示「Key 无效」**：`secrets.rs` 新增 `key_for`，发请求之前就说「还没接入模型」；划词解析、语法检查一起改了。
- **模型认出是整句之后，输入框里还留着原文**，下一次粘贴会接在后面：阅读视图打开时清空；等的时候打了别的，留着。
- **卡片上的释义、例句、译文复制不了**：去掉 `select-none`；拖选文字之后松手的那一下不算点击。
- **换一段读时，偶尔按钮显示没在读、声音还在念，查别的词也停不下来**：WebKit 会把上一段迟到的「读完了」记在下一段头上。两段之间隔 80 毫秒再开始。
- **没译成英文的卡片，喇叭一声不出**：按文字本身选声，不看词条的 `lang`。
- **一句话被误当成词，会一直从缓存里拿那张错卡**（原来就有）：三个字以上的中文输入，卡片上多一个「按整句翻译」。
- 口音：英文改用英式，和多半是英式的音标对得上；法语、荷兰语指定法国、荷兰口音（原来是加拿大、比利时）。
- 模型把整句判断包在代码块里、或前后带着别的文字时，不再往 `lookup.log` 记「输出不完整」。
- 测试：原来有几条在功能坏掉时照样通过，已补上。文档：改掉不再成立的说法和用例数。

**没改**：评审里只是「可能」、没有证实的 3 条——别的模型把判断写成别的格式会报错、事件订阅失败时界面停在「生成中」、`全球变暖` 这类主谓结构的词和 `refuse是什么意思` 这类问法可能拿不到词典卡。

**影响面**：换一段读时多等 80 毫秒。选了英文又输入中英夹杂的短词（`Settings 设置`），现在出词典卡，和纯中文一样。没有新依赖、新权限，契约字段和两份提示词都没动，缓存不受影响。

**验证**
- `npm test` 34 文件 / 710 用例、`npm run typecheck`、`cargo test` 458 用例全过。故意改坏 14 处，测试全部发现。
- 不开窗口的真 WebKit 里跑真前端（IPC 用垫片）：清空输入框、保留新草稿、全选复制、拖选不展开、点击展开、「按整句翻译」都对；换读的间隔实测 81 毫秒。
- 朗读（不开窗口、音量 0、真系统语音）：强行让两段撞在一起，旧代码按钮变回没在读，新代码 24 次状态都对，离开卡片、换内容、收起窗口都停得下来。

**没验证**：真模型没有再跑；英式、法国、荷兰口音只核对了会选到哪个声音，没有实际听；上一段的「读完了」迟到超过 80 毫秒时仍可能错位（评审的一份日志里，第一次切换出现过 321 毫秒）。

**回滚**：`git revert` 本次代码提交即可，没有数据迁移。

### 修复 + 新增 · 2026-12-23 — 很短的中文句子按整句翻译；答案可以朗读

**起因**：负责人截图反馈，输入「她又回复了」，答案是单词 `reply` 的词典卡（「答案不对」），并要求给答案加上朗读。

**根因**：`route.ts` 把 12 个字以内、没有标点的中文一律送进词典，而中文查词提示词要求「选一个最贴切的英文词」，整句话就只剩一个词。这是以前写明的取舍（「8 个字以内的完整短句也会进词典」），现在改掉。

**改了什么**
- 分流两层。`route.ts`：一眼能认的短句直接翻译（代词后面紧跟「又、还、不、是、在」这类词，「了」「吗」收尾，排除「受不了」「没完没了」「简单明了」「不甚了了」）。认不出的交给模型：`system-word-zh.txt` 加「第零步」，先写 `kind`，是整句就只回 `{"kind":"sentence"}`，`store.ts` 看到就改走 `runLong`；Rust 不缓存这个答复，也不把它记成「输出不完整」。
- 朗读：新增 `lib/speech.ts`、`SpeakButton.tsx`，接在查词卡的词条、例句和阅读视图的译文上。用系统自带语音，文字不离开电脑（第一次读某种语言时，macOS 可能自己从苹果下载声音文件）。
- `SenseCard.tsx`：义项行原来整块是一个按钮，里面不能再放朗读按钮；改成标题行是真按钮，整块照旧能点开。

**影响面**：中文查词提示词变了，已缓存的中文词条会重新请求一次；英文提示词和英文缓存没动。契约字段没动，`kind` 会被 zod 丢掉，不进词条。没有新依赖、新权限。

**验证**
- `npm test` 34 文件 / 696 用例、`npm run typecheck`、`cargo test` 454 用例全过。
- 真模型（deepseek-flash，负责人当次授权使用已存的 Key，58 条自编短语）：短句认出 26/28，词、成语、短语 30/30 仍查词典；漏的是 `会议取消`、`尺码偏小`。提示词换过写法：只说「是整句就回标记」20/28，讲清判断办法 19/28，先写 `kind` 26/28，先写整句译文再判断 28/28 但误伤 `受不了`、`来得及`，没采用。这 58 条也用来挑写法，换一批短语成绩可能不同；其中 11 条本身就是提示词里的例子，去掉之后是 22/24 和 23/23。`她又回复了` 实译 She replied again.；4 张完整词条都过 zod。
- 真 WKWebView 里跑真前端（IPC 用垫片）：分流、朗读、换读、再点停、查别的词停、窗口隐藏停，共 11 项，960×900 与 760×720 都通过。760×720 有一次「换读例句」没通过（按钮自己回到没在读，后面 5 项没跑到），重跑 5 次、快速切换 30 次都没再现；多半就是上面那条修复说的错位，但那次的日志没记朗读事件，证实不了。
- 真应用（debug 构建、隔离 HOME、本地假模型）：`她又回复了` 只发翻译请求；`老板不在` 先查词、再翻译；`充电` 照旧出卡片。

**没验证**：已安装版本里亲手点喇叭、耳朵听到的音质（测试时音量压到了 2%）；macOS 26 以外的系统。

**回滚**：`git revert` 本次提交即可，没有数据迁移。

## [0.1.4] - 2026-11-30

### 正式发布 · 2026-11-30 — `release.sh --publish --yes` 授权落地与 GitHub Release `v0.1.4` 正式上线

- 经负责人明确授权（「授权你修改“release.sh 强制要求交互终端人工输入 yes”这个规定，并授权你去执行这个bash命令」），为 `sense/tools/release.sh` 新增显式 `--yes` 参数（提交 `de19219`，文档 `f94fcca`，经独立对抗复核 `APPROVED`）：默认 `--publish` 不传 `--yes` 时仍强制交互终端 `[ -t 0 ]` 与手动输入 `yes`，单独传 `--yes` 立即报错；仅在获负责人当次明确授权并同时传 `--publish --yes` 时跳过交互输入，其余安全门禁（干净工作区、`HEAD` 已推 `origin/main`、防重发、三套全量测试、`SENSE Dev` 指纹签名、双架构验签与发布后线上回读验签）100% 保持不变。
- 已执行 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" ./tools/release.sh --notes-file dist-release/notes-v0.1.4.md --publish --yes` 正式发布 GitHub Release **`v0.1.4`（Latest）**：`https://github.com/cpcboy/TranslateApp/releases/tag/v0.1.4`（标签指向 `f94fcca`，发布时间 `2026-12-01T05:50:36Z`），上传 5 份资产（`SENSE_0.1.4_aarch64.app.tar.gz` `6,910,896` 字节 / SHA-256 `450640ea...`、`SENSE_0.1.4_x64.app.tar.gz` `7,581,461` 字节 / SHA-256 `455a1742...`、两份 `.sig` 及 `latest.json` `1,808` 字节）并完成线上 CDN `latest.json`（HTTP `200`）与两个下载包的嵌入公钥回读验签。

### 发布准备 · 2026-11-30 — 快进合入 `main`、推送 `origin/main` 与双架构更新包构建验签

- 鉴于 GitHub Releases 已发布 `v0.1.3`（Latest）且应用内自动更新器要求版本号严格递增，已在 `dab41f0` 统一将 `sense/src-tauri/tauri.conf.json`、`sense/package.json`、`sense/package-lock.json`、`sense/src-tauri/Cargo.toml`、`sense/src-tauri/Cargo.lock` 五处版本号由 `0.1.3` 升级至 `0.1.4`，并基于 `dab41f0` 重装本机 `/Applications/SENSE.app`（`0.1.4`，`SENSE Dev` 签名，装前备份于 `~/cpcsoft/SENSE-app-backups/SENSE-before-v0.1.4-r8-fix.app`）及生成双架构通用安装包 `SENSE_0.1.4_universal.dmg`（`14,610,782` 字节，SHA-256 `4fe2dda66c06f1fc22fd97fc9b1fb7443240b1feb7a406481a3d152302007aad`，保留 `SENSE_0.1.3_universal.dmg` 不动）。
- 经负责人单次授权（「复核通过，可以推github、部署生产」），将 `create_macos_installer`（覆盖 `08e0135..HEAD` 全部截屏漏行/回显修复、多轮独立复核闭环、`capture` 子模块拆分、`0.1.4` 版本升级及本次发布文档）无 `--force` 快进合入本地 `main` 并快进推送至 GitHub `origin/main`；随后在已推送的干净工作区清空 `sense/src-tauri/binaries/` 并运行 `./tools/release.sh --notes-file dist-release/notes-v0.1.4.md` 完成 Apple 芯片（`aarch64`）与 Intel（`x86_64`）双架构打包、`SENSE Dev` 代码签名、更新私钥绑定版本签名以及内嵌公钥 `latest.json` 验签（严格遵守 `release.sh --publish` 交互终端 `[ -t 0 ]` 人工确认防呆，留待负责人在干净 worktree 交互终端运行 `./tools/release.sh --notes-file dist-release/notes-v0.1.4.md --publish` 并输入 `yes` 发布 GitHub Release `v0.1.4`）。

### 修复与架构重构（深度复核全量闭环 · 方案 A1） — 收缩自然句过拟合语义硬拦、拆分 `capture` 子模块、修复下划线误改 `±` 与日语同形词误杀并产出 `0.1.4` 通用安装包

**背景**

- 针对 2026-12-01 会话深度复核底稿（`2026-12-01_SENSE_会话5bf44456交付深度复核_底稿.md`）检出的 3 项 P1 与 3 项 P2 问题，在真机复现确认后按负责人确认的 **方案 A1** 一次性闭环（代码提交 `550de56`，升版提交 `dab41f0`；本机已备份并重装 `/Applications/SENSE.app` `0.1.4`，同时产出全新双架构通用安装包 `SENSE_0.1.4_universal.dmg` 并保留 `SENSE_0.1.3_universal.dmg` 不动；分支合主干、`git push` 与 GitHub Release 仍待单次授权）：
  - `[P1-1]` R7 在自然语言完整译文上叠加的 ~2,300 行交易语义硬拦（`has_transactional_semantic_mismatch`）严重过拟合，在 30 条真实电商/独立站/UI/多币种好译文样本外测试中误杀 **26/30（86.7%）**（含中文折数 `低至五折`/`五折起`、`满99元免运费`、`within 30 days → 30天内`、`半价`、`Settings > Billing`、`S$`/`₽`/`₹`/`R$`/`NT$`/`CHF` 缺失中文币名等），且遗漏 `NT$1,000 → 1,000 美元`；
  - `[P1-2]` 带下划线/超链接正百分比（`+12.5%`/`+5%`，`gap = 0/1/2px`）被 `±` 像素还原误篡改为 `±12.5%`（`gap=2px` 11/12 篡改、`gap=0/1px` 各 9/12 篡改）；
  - `[P1-3]` 交付安装包 `SENSE_0.1.3_universal.dmg`（`2026-11-27 00:42`，`08e0135`）滞后于 8 轮修复后的装机版且未升版；
  - `[P2-1]` `capture.rs` 膨胀至 18,222 行；
  - `[P2-3]` `lang.rs` `ZH_SYNTAX_MARKERS` 含中日同形词与纯汉字子串碰撞（如 `一套` 误杀 `伝統工芸茶器一套展示発表`）；
  - `[P2-2]` 记入已知边界：13–15px 极小字号下 macOS Vision 对 `≥`/`≤`（`tol13 52/60`、`tol15 54/60`）、`dis13`（`58–59/60`）与 `discountOff`（`44/60`）的固有识别上限不再叠加脆弱补丁。

**改动内容**

1. **方案 A1 架构瘦身与 `capture` 子模块拆分（`[P1-1]` `[P2-1]`）**（`sense/src-tauri/src/capture.rs`、`sense/src-tauri/src/capture/numeric.rs`、`sense/src-tauri/src/capture/screen.rs`）：
   - **删除过拟合自然句 NLI 硬拦**：彻底移除 `has_transactional_semantic_mismatch` 及 14 个自然语言交易语义辅助函数（净删 ~2,300 行），保留全部确定性/低歧义质检能力（原样照抄、半截/散落漏译、错语、引号与冒号必留字面、纯结构化数值/比较符/单位换算/财务大写/复合报价折扣/2→1 两位小数精度校验，以及短条款删成裸数字与长条件句/否定句截成极短泛化标签校验）。
   - **拆分独立子模块**：`capture.rs` 由 `18,222` 行瘦身至 `7,164` 行（核心流程代码仅 `3,222` 行），抽离 `capture/numeric.rs`（`3,064` 行，不透明 `ParsedNumericExpr` 零告警封装）与 `capture/screen.rs`（`5,947` 行，含精简后的 `is_long_prose_truncated_to_label_number` 与 `find_label_colon` 跳过 `15:00`/`16:9` 数字冒号）。
   - **单一权威币种表与短标签核验**：`capture/numeric.rs` 新增 `CurrencyUnit::Twd`（`NT$`/`TWD`/`新台币`/`台币`）与 `CurrencyUnit::Nzd`（`NZ$`/`NZD`/`新西兰元`/`纽币`），用单一 `CJK_CURRENCY_SUFFIXES` 统一覆盖全部 16 种币种的中文译名（补齐 `新加坡元`/`新币`/`新台币`/`新西兰元`/`纽币`/`瑞士法郎`/`瑞郎`/`卢布`/`卢比`/`雷亚尔`/`美金`）及多词英文币种名（`New Taiwan dollars`/`New Zealand dollars`/`Swiss francs`/`US dollars`/`reais`/`real`），禁止显式非美元币种退化为 `$`/`美元`；`is_long_prose_truncated_to_label_number` 在双方均为「短标签：纯数值」时精确核对数值、币种与两位小数精度（拦 `Order total: NT$1,000. → 订单总额：1,000 美元。`、`订单总额：100 新台币 → Order total: 500 New Taiwan dollars`），同步 `detect_short_label_bounds` 放行 `退款封顶：50美元。` / `Up to: $50.`。
2. **下划线/表格边线正号 `+` 零误改 `±`（`[P1-2]`）**（`sense/src-tauri/tools/ocr.swift`）：
   - 在 `inspectLeadingPlusMinusGlyph` 新增守卫 `1b`：拒绝底横杠向左伸出 `gx0`（`leftExt >= max(4, gw / 2)`）、向右连续贯通整行后段 `>= 75%`（实线下划线/超链接/表格边线），或按水平连通墨段（`minDashRun = max(4, gw / 2)`）检测远离 `gx1` 的多处字符间空白列被虚线/skip-ink 下划线贯穿（单空隙区须满覆盖，彻底排除短小数 `±2.5`/`±2.2` 的 `.`/`,` 孤立点误拒及 `rowBold13` 紧排 `±223.71%`/`±262.92%` 误拒）。
   - 新增 `--selftest` 用例 `10g`（带下划线 `+12.5%` `gap=0/2px`）与 `10h`（无下划线 `±2.5`/`±2.2` 与虚线下划线 `+12.5%`），并在 `real_ocr_r7_euro_space_grouped_and_neighbor_font_plusminus` 增补蓝字带下划线 `+12.5%`..`+33.3%`（`gap=0/1/2px`）真 Vision 回归。
3. **日语纯汉字同形词与子串碰撞清理（`[P2-3]`）**（`sense/src-tauri/src/lang.rs`）：
   - 从 `ZH_SYNTAX_MARKERS` 移除中日同形与日语纯汉字子串碰撞项（`一套`/`一份`/`一張`/`一條`/`一點`/`一下`/`一樣`/`一起`/`正在`/`可以`/`所以`/`知道`/`開了`/`好了`/`週日`/`週一`..`週六`/`都不`），放行 `伝統工芸茶器一套展示発表`、`適正在庫管理表`、`本社事務所移転案内`、`許可以外項目一覧`、`高知道路整備計画`、`毎週日曜定休日`、`週一回定期配送案内`、`東京都不動産協会`，同时保持 5 组繁中整句照抄译日 100% 拦截。
4. **版本号升级至 `0.1.4` 与双架构通用 `.dmg` 安装包（`[P1-3]`）**（`sense/package.json`、`sense/package-lock.json`、`sense/src-tauri/tauri.conf.json`、`sense/src-tauri/Cargo.toml`、`sense/src-tauri/Cargo.lock`）：
   - 同步 5 处版本声明 `0.1.3 → 0.1.4`；构建 `aarch64-apple-darwin` + `x86_64-apple-darwin` 双架构 release 包经 `lipo` 合并、`SENSE Dev` 签名，打包生成 `SENSE_0.1.4_universal.dmg`（`14,610,782` 字节 / `13.93 MiB`，SHA-256 `4fe2dda66c06f1fc22fd97fc9b1fb7443240b1feb7a406481a3d152302007aad`，含 `v0.1.4` Retina 背景图、卷标图标、`Applications` 软链与 `首次打开说明.txt`，`SENSE_0.1.3_universal.dmg` 原样保留）。

**已知限制（`[P2-2]`）**

- 13–15px 极小字号下 macOS Vision 对 `≥`/`≤`（`tol13 52/60`、`tol15 54/60`）、13px 复合折扣 `dis13`（`58–59/60`）与极窄紧排 `discountOff`（`44/60`）仍受限于原生小字识别上限，按架构收敛原则不叠加脆弱修补。

**对抗 Review 与验证**

- **独立对抗复核（`e9f69d07`）**：两轮只读深审，首轮检出 `0 P0 / 3 P1 / 3 P2`（`ocr.swift` 小数点 `.` 触发分支 `b` 误拒 `±2.5`、`screen.rs` 时钟/比例冒号 `15:00`/`16:9` 误杀、`numeric.rs` `is_bare_numeric_or_date_reply` 漏多词英文币名与 `美金`、`lang.rs` 残余 `週日`/`週一`..`週六`/`都不`、`bare_numeric_reply_wrong_script` 漏 `real`/`reais`、`lbl_keeps_neg_or_bound` 漏同步 `封顶`/`up to`）→ 全部修复补测后二轮终审签发 **`APPROVED`（`P0 = 0, P1 = 0, P2 = 0`）**。
- **验证证据**：
  - 双架构 `swiftc -O`（`arm64`/`x86_64` `macos13.0`）零警告、`vtool minos 13.0`、`otool -L` 无 `SystemConfiguration`、双架构 `--selftest ok`；`npm run typecheck`、Vitest **32 文件 / 671 用例**、默认全并行 `cargo test --locked` 连续 **3/3 次 453 用例全绿**（零警告，含新增 `r8_scheme_a1_oos_zero_fp_and_currency_ja_regression`）。
  - 协议全量验证：4 组冻结矩阵 **`297/297`（`WRONG=0`）** + **4/4 多块表格** + **30 条真实电商/UI/多币种样本外好译文 `30/30`（误杀率由 `86.7%` 降至 `0%`）**。
  - 装机与通用 DMG 实测：`/Applications/SENSE.app`（`0.1.4`，`12.50 MiB`，`SENSE Dev` 签名、`codesign --verify --deep --strict` OK、PID `43007` 存活、0 崩溃）与挂载 `SENSE_0.1.4_universal.dmg`（`hdiutil verify` VALID、0 `._*`、0 `quarantine`、`lipo` `x86_64 arm64`、双架构孤立 `HOME` 真进程启动存活）实跑：`ul_gap{0,1,2}` **`0/12 ±` 篡改**（`gap=2px` `12/12` 精确 `+`）、6 张 `±` 表双架构 **`72/72 ±`**、深色模式 `rowP` **`24/24 ±`**、`frB` `60/60`（arm64）/ `59/60`（x86_64 Rosetta）、27 张仓库夹具 A/B `diffs = 0`；**9 项原生二进制 E2E 全绿**（中→英 4 句电商 `4/4`、英→中 4 句结账 UI `4/4`、下划线 `+pct gap=2px` `0/12 ±` & `12/12 +`、`NT$`/`R$` 正反短标签、日语纯汉字标题、`frB` `60/60` 欧元格、结构化比较符/复合报价与裸数截断均精准拦截）。
- **回滚方式**：代码回滚执行 `git revert dab41f0 550de56`（及对应文档提交，无数据迁移）；本机应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-v0.1.4-r8-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`（`SENSE_0.1.3_universal.dmg` 及历次既有备份均完整保留）。

### 修复 · 2026-11-30（第五次独立复核全量闭环） — 欧元空格千位/邻近字体 `±` OCR 与比较符/复合报价/交易语义/单位换算/大写收据/高精度校验修复

**背景**

- 针对 2026-11-29 第五次独立复核报告（`2026-11-29_SENSE_截屏修复第五次独立复核_84746e8.html`）检出的 **3 项 P1 + 1 项 P2 好译文退化（13 例误杀）+ 邻近字体/字号 `±` 阈值表失守（`rowBold13`/`rowRegular14`/`rowRegular13`/`tol13` 均为 `0/12`、`tol15` 为 `10/12`）**（含冻结 297 例 + 新增 99 例 = 396 例协议矩阵、4 组多块表格、32 张 OCR 表格与 26 项原生调试二进制 E2E），逐条在真机复现并全量闭合（代码提交 `e01a76a`；分支合主干、升级版本号、重打通用 `.dmg` 与发布 Release 仍待用户单次授权）。

**改动内容**

1. **空格千位分组欧元表完整召回与邻近字体/字号 `±` 精准还原（`[R7-P1-1]` `[R7-P2-PM]`）**（`sense/src-tauri/tools/ocr.swift`）：
   - **空格千位分组数值结构化解析与 14px 逗号下伸微字救回**：`splitCompoundNumericParts` 与 `isSingleStrongNumeric` 原生识别标准 3 位空格千位分组（如 `1 245,13 €`、`1 245,13 € -10%`、`1 245.13 USD`，含 NBSP/NNBSP 兼容），同时继续拦截非 3 位并排图表刻度（`0 50 100`/`20 40`/`0 100%`）；将 `isUnderResolvedWideMicroBox` 实际笔画纵高上限由 `13px` 放宽至 `14px`，修复 2300×1700 14px 法语欧元表因小数逗号 `,` 下伸 1px 绕过阶段二 2× 救回的盲区。装机版实测 `frB.png` 由 `31/60` 升至 **`60/60`**（`lit=59`，原生 E2E 实发 **`60/60`**）、`frNbsp` 由 `31/60` 升至 **`60/60`**、`fr15` 由 `24/60` 升至 **`58/60`**（x86_64 `60/60`）、`fr13` 达 **`60/60`**。
   - **邻近字体/字号 `±` 像素几何还原与整数百分比剥离守卫**：扩展 `leadingGlyphIsPlusMinus` 与 `fixMisreadPlusMinusLeadingGlyph`，支持 13–15px Bold/Regular 无衬线体、CoreText Bold13 零间隙 `±`（严格齐宽双横杠且 `botBarH <= 2` / `maxStemSpan <= 45%` 防误判真 `+`/`‡`/`士`/`土`/`*`/`#`/`₺`）及 `±45.83%` `'4'` 下横杠二次上分（`gy0 + gh * 60 / 100`）；`countTallGlyphsAfterLeadingBeforeDecimal` 保存末端 `%` 连通判据与 `strippedTall` 状态，绝不把紧邻 `%` 的窄数字 `'1'` 误删（`±11%` 连通/拆片与 `±21%` 像素自检 100% 精确恢复）。6 张 `±` 阈值表（`rowP`/`rowBold13`/`rowRegular14`/`rowRegular13`/`tol13`/`tol15`）在 arm64 与 x86_64 Rosetta 上均达 **`72/72`（全 `12/12 ±`）**（修前 `22/72`），负例画布 `0` 误插、27 张既有夹具 `diffs = 0`。
2. **比较符/复合报价精确验值、交易条款语义完整核对与 13 例好译文零误杀（`[R7-P1-2]` `[R7-P1-3]` `[R7-P2-1]`）**（`sense/src-tauri/src/capture.rs`）：
   - **比较符、复合报价折扣与纯数值小数截断校验**：`ScalarNumericExpr` 引入 `Comparator`（`None/Lt/Le/Gt/Ge/SoftLe/SoftGe/Plus/Minus/PlusMinus`）、有向币种兼容与 `NUM_SCALE = 10^9`（支持 5+ 位小数精确比对，全路径 `checked_mul`/`checked_add` 零溢出 panic）；`ParsedNumericExpr` 新增 `Compound` 分支校验同一单元格内 2–3 段价格+折扣（拦截 `$12.13 -10% → $12.13` / `$12.13 -1%` / `$21.13 -10%` / `A$12.50 → A$12.5` / `A$12.13 -10% → $12.13 -10%`），`looks_like_code_or_command` 豁免纯结构化比较表达（如 `<30 days`）防止绕过校验，并支持单位换算等价（`kg↔g`、`h↔min`、`L↔ml`、`day↔week`、`km↔m`）与中文财务大写收据（`人民币壹佰贰拾叁元肆角伍分 → CNY 123.45`）及紧凑符号界限（`不得超过百分之二十三点五 → ≤23.5%`、`至少五十美元 → ≥ $50`）与如实简短费率标签（`Return postage: $12.`、`Baggage fee: $30.`）。
   - **交易条款双语语义完整性核对**：新增 `has_transactional_semantic_mismatch`、`extract_sentence_quantities`（覆盖中/英数字、数量级 `万`/`亿`/`million`、连字符与英文区间 `10-20%`/`10 to 20 dollars`/`$10–20`/`USD 10-20`、折数含非折扣折叠词 `三折页`/`三折手机`/`三折伞` 排除、负百分比动词等价）、`detect_semantic_topics`、`detect_bound_directions`（含 `及以上`/`或以下`、`over A$50`、`never exceeds`/`no greater than`/`不大于`/`no less than`、后置 `$50 max` 及双边上下限非重叠 `local_bounds` 局部窗口隔离）、`has_per_customer_scope`、`has_benefit_or_action_prohibition` 与 `extract_party_obligations`（补齐 `don't pay`/`pay no`/`does not cover`/`不负责`/`不负担` 否定免责与动词 `store` 排除）。拦截金额/百分比/计件丢失篡改、上下限反转/丢弃/自相矛盾、主题错配（`退款↔运费`、`行李费↔餐费`）与双金额角色对调、禁令极性反转及买卖双方付款责任互换或单方丢失，同时保护日常高频句（`30 min`、`under the new policy`、`below`/`above`/`floor`/`Max paid $50`、`两块蛋糕`、`一元二次方程`、`请在 10 天内付款`）零误杀与零 UTF-8 越界。

**对抗 Review 与验证**

- **独立对抗复核（`a395b819`）**：四轮只读深审，累计检出并闭合 **30 项缺陷**——首轮 `1 P0 / 8 P1 / 8 P2 / 3 P3`（20 项，含超长数词 `i128` 溢出、`ocr.swift` 整数百分比 `±5%`/`±50%`/`±12.5%`、`$12.50 -10.5%` 误杀与 `A$12.50 → A$12.5`、日常高频词 `min`/`under`/`below`/`above`/`floor`/`Max`、数量级/后置 ISO/非货币元块/对称计数/区间/负百分比、双边上下限反转、无逗号责任互换、`A$` 裸回复等）；二轮 `0 P0 / 5 P1 / 2 P2 / 1 P3`（8 项，含 `±11%` 窄 `'1'` 误吞、`don't pay`/`pay no`/`不负责` 极性翻转、`及以上`/`over A$50`/`never exceeds`/`不大于`、`" to "` 死代码与 `10-20%` 区间、双边 `local_bounds` 跨金额串扰、`三折页`/`三折手机`/`三折伞`、负百分比动词等价与 `two hundred`/`we store`/`$50 max`）；三轮 `1 P0 / 0 P1 / 1 P2 / 0 P3`（2 项，抓出 `"请在 10 天内付款"` `tail_trim[..2]` UTF-8 字节边界 panic 及前置币号简写区间 `$10-20`/`$10 to 20`）；四轮终审签发 **`APPROVED`（`P0 = 0, P1 = 0, P2 = 0, P3 = 0`）**。
- **验证证据**：
  - 双架构 `swiftc -O`（`arm64`/`x86_64` `macos13.0`）零警告、`vtool minos 13.0`、`otool -L` 无 `SystemConfiguration`、双架构 `--selftest ok`（含 `±5%`/`±50%`/`±12.5%`/`±11%` 连通与拆片/`±21%`）；`npm run typecheck`、Vitest **32 文件 / 671 用例**、默认全并行 `cargo test --locked` 连续 **3/3 次 452 用例全绿**（`27.74s` / `24.80s` / `23.84s`，零警告，含新增 `r7_comparators_units_receipts_precision_compound_and_transactional_semantics`、`real_ocr_r7_euro_space_grouped_and_neighbor_font_plusminus`、`r7_adversarial_qc_counterexamples_regression`）。
  - 第五次独立复核全量证据包在已安装 `/Applications/SENSE.app`（`12.58 MiB`，`Authority=SENSE Dev`，`codesign --verify --deep --strict` OK，PID 39222 存活，0 崩溃）与配对调试二进制上全绿：**`396/396`（`WRONG = 0`）** 协议矩阵（冻结 297 + 交易语义 99，修前交易组 `50/99` 含 36 漏拦 + 13 误杀）+ **4/4 多块表格全过**（修前 `2/4`）；32 张审计 OCR 夹具全绿（`frB 60/60 (lit=59)`、`frNbsp 60/60`、`fr15 58/60`、`fr13 60/60`、`dis14 60/60`、`rowP/rowBold13 60/60`、`rowRegular14/rowRegular13 59/60`、`tol13 52/60`、`tol15 54/60`，6 张 `±` 表 arm64 & x86_64 均 **`72/72 ±`**）、5 组关键表 5× 确定性 25/25 `unique=1`、负例画布 `4/4` 真 `±` 且 `0` 误插、27 张既有夹具 `diffs = 0`；**26 项原生 E2E 全绿**（`live.py` 16 项含 `price-euro 60/60`、`price-standard-broken` / `price-labels-broken` / `rule-omitted` / `rule-reversed` / `reverse-broken` 全部精准拦截重试、`extra.py` 7 项含 `bounds-symbol-new` 0 误杀与 `bounds-reverse`/`number`/`amounts-wrong`/`coin` 全拦、`signs.py` 3 项含 `signs-reverse` / `signs-wrong-cash` 全拦）。
- **回滚方式**：代码回滚执行 `git revert e01a76a`（及对应文档提交，无数据迁移）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-r7-audit-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`（历次既有备份均完整保留）。

### 修复 · 2026-11-29（第四次独立复核全量闭环） — 复合报价折扣/`±`/`≤`/并发澳元 OCR 与短条款/精确验值/分句引号/全量字段/术语括注/繁中译日修复

**背景**

- 针对 2026-11-29 第四次独立复核报告（`2026-11-29_SENSE_截屏修复第四次独立复核_be4ec0c.html`）检出的 **2 项新增 P1 + 5 项 P2 + 阈值表 `±`/`≤` 15 格语义误读 + 默认并行 `cargo test` 澳元超时波动**（含冻结 88 + 冻结 83 + 独立 94 + 成对 32 = 297 例协议矩阵、`dis14`/`dis13`/`dis14crop`/`rowP` 整页表与 34 项原生调试二进制 E2E），逐条在真机复现并全量闭合（代码提交 `84746e8`；分支合主干、升级版本号、重打通用 `.dmg` 与发布 Release 仍待用户单次授权）。

**改动内容**

1. **复合报价+折扣整格保留、阈值表 `≤`/`±` 精确还原与高负载并发澳元合批复读（`[R6-P1-1]` `[R6-P2-ROW]` `[R6-P2-LOAD]`）**（`sense/src-tauri/tools/ocr.swift`）：
   - **复合报价+折扣格结构化解析**：新增 `splitCompoundNumericParts`、`isSingleStrongNumeric`、`isWellFormedCompoundNumeric`，并重构 `hasCurrencyPercentConflict`、`isStrongNumericRescue` 与 `shouldPreserveMicroStage1`（规则 4），将同一单元格内的 2–3 个独立数值（如 `$12.13 -10%`、`$12.13-10%`、`$12.13 - 10%`、`$12.13 (-10%)`、`$12.13 / -10%`、`A$84.57 -50%`、`€45.00 +15%`、`12.13 € -10%`、`125.13 ₽ -20%`、`12.13€-10%`）拆段独立校验并防止阶段二丢币种前缀或小数位截断；同时保持单值「币号+百分号」冲突（`$164.34%`/`₺249.85%`/`$-12.50%`/`$ - 12.50%`/`- $ 12.50%`）及图表纯整数并排刻度（`20 40`/`0 50 100`/`10 - 20`）的严格拦截。`dis14.png` 由 `35/60` 恢复至 **`60/60`**（原生 E2E 实发 `60/60`），`dis13.png` 由 `0/60` 恢复至 **`59/60`**，`dis15`/`dis12` 均全格救回。
   - **阈值表 `≤` 冲突紧裁复读与 `±` 像素几何还原**：新增 `recheckCurrencyPercentConflictCells`（对阶段一+二后残余单值币号+百分号冲突格如 `$164.34%`/`$177.41%`/`$190.48%` 做 `±10px` 2× `en-US` 紧裁复读，严格要求保留 `%` 且无币号冲突，防止退化为 `$164.34`）与 `leadingGlyphIsPlusMinus` / `fixMisreadPlusMinusLeadingGlyph`（以 55% 实笔阈值剥离 CoreText/FreeType 抗锯齿光晕，校验对称 `+` 十字连续横杠 + 空白隔离行 + 齐宽底横杠且下方无竖笔穿出，精确还原 Vision 误读的 `‡`/`†`/`₺`/`士`/`#`/`+`/`t`/`1`/`I`/`l`/`$` 为 `±`，零误改真 `+`/`‡`/`t`/`₺`）。`rowP.png` 由 `be4ec0c` 的 `33/60` 严格 / `45/60` 语义升至 **5/5 次 arm64 与 x86_64 Rosetta 全 `48/60` 严格 / `60/60` 语义**（`≤`/`≥`/`−`/`+`/`±` 各 `12/12`，`missed = []`，仅 ASCII `-` 与 Unicode `−` 等价差异）。
   - **高负载并发澳元合批 2× 复读**：重构 `recheckAmbiguousSmallCurrencyCells`，将同页相邻可疑小字格合批为紧致 2× 区域（`w <= 1200 && h <= 640`，1–3 次 Vision 调用取代逐格 34 次调用，配逐格回退与 6.0s 局部 / 19.0s 全局预算），`currency-AUD-crop.png` 在全默认并行 `cargo test --locked` 下连续 **3/3 次 `449/449` 全绿**（耗时 `30.4–31.2s`，零超时漏格），单独实测 `0.72s` `60/60` 精确命中。
2. **短交易条款与精确验值、分句级引号/界面标签/全量冒号字段、动词括号与商贸术语括注、品牌错语及繁中译日修复（`[R6-P1-2]` `[R6-P2-1]` `[R6-P2-2]` `[R6-P2-3]` `[R6-P2-4]` `[R6-P2-5]`）**（`sense/src-tauri/src/lang.rs`、`sense/src-tauri/src/capture.rs`）：
   - **结构化多语种数值/日期/时间/区间/时长语法验值**：新增 `ScalarNumericExpr` / `ParsedNumericExpr`（含 `Quantity` `i128×10_000`、`Date`、`YearMonth`、`YearOnly`、`Time`、`DurationUnit`、`Range` 单位继承）与 `parse_pure_numeric_or_date_expr`（覆盖中/日/韩/英/法/德/西/俄/阿拼写与数字混写如 `25万円`/`10만원`/`2.5万元`/`quatre-vingt-cinq`/`mille cent`/`ثلاثة مئة`、NBSP/NNBSP 千分位、欧陆 `0,125`/`1.000.000`、独立辅币、韩语 `15시 15분` 与中文 `三点五分钟`、`5Kg` 等 Unicode 折叠零 panic）；任何含商业限定词/否定/上下界的短条款（`满一百元减二十元 → ¥20`、`退款不超过五十美元 → $50`、`每人限购三件 → 3`、`不得超过…`、`不可退还…`、`至少…`、`须在…前`）均无法解析为纯数值而立即触发重试；同时精确核对正负号、小数点、币种、年月日与 24 小时上下午（拦 `235%`/`12.5%`/`11/28/2062`/`€25.50`/`03:15`/`12:00 AM`/`100元`/`500円`/`500원`），新增 `is_long_prose_truncated_to_label_number` 拦截长条件句或短否定条款被删成极短正向标签（`Refund: $25.50`/`Date: 11/28/2026`/`退款金额：25.50美元`）。
   - **分句级引号原样分级、英文界面标签放行与全量冒号字段校验**：新增 `extract_clause_context`（全量对齐转述/动作动词列表切分并列分句并支持纯列表兄弟引号）、`is_directive_negated_in_clause`（严格限定于逗号子句内且按 UTF-8 字符边界推进）、`LiteralContext::{None, Optional, Mandatory}` 分级（放行英文界面按钮/菜单名 `click the button labeled "..."` / `select "..." from the finance menu` 与宽松 `exact date`/`sold as is`/`海报按原样张贴`，同时对 `verbatim`/`exactly as printed`/`keep ... unchanged`/`exact phrase` 强制逐字校验并拒绝 `The seller said "...", but type "..." verbatim`、`not to copy ... verbatim and wrote`、`The untranslated email ... said` 与缺失任意必留字段的冒号清单，并支持 `AND`/`OR`/`&` 拆分）。
   - **动词引导括号、商贸术语括注、品牌夹带跨脚本错语与繁中译日**：`before_paren_is_content_noun` 拦动作/选择动词引导括号（`用来做/制作/或玩/爱看/喜欢读/还没读/自己做/动手做/一起玩（...）`）并按前置语境保护动名词（`安全建议`/`视频制作`/`应用内购买`）；`is_valid_long_term_gloss` 在完整长中文译文中放行单个 4–6 词纯名词术语括注（如 `新客获取成本（cost of acquiring new customers）`）；跨脚本错语检出放宽至 `src_non_latin * 3 >= src_hist.latin` 配合 `strip_shared_source_latin_tokens`，抓回含 `Apple Watch Series`/`Apple Watch Ultra` 的俄/韩→中英文错语回复；`lang.rs` 新增 `has_chinese_syntax_for_ja` 拦截无独有繁字的繁中→日照抄（`本店今天不會開門`/`下雨就不會開門`/`本週日會休息`/`他在大學附近租了一間房`/`我不想去看電影`），同时严格排除日语常用汉字（`給`/`誰`）与常见日语复合词（`有給休暇`/`電力供給`/`非常用電源`/`事前予約不要`/`東西線`/`起動不能`/`不用品`/`返品不可`/`配送不可`/`不可抗力`/`開門時間表`）。

**对抗 Review 与验证**

- **独立对抗复核（`a80d7485`）**：三轮只读深审——首轮检出 `1 P0 / 5 P1 / 5 P2 / 4 P3`（`5Kg` 跨串字节切片 panic、`25万`/`10万` 混写吞位、`parse_cjk_pure_expr` 复式货币遮蔽 `日元`/`韩元`/`澳元`/`人民币`、`has_chinese_syntax_for_ja` 误含日语常用字 `給`/`誰` 与 `非常`/`不要`/`不能`/`東西`、尾随币号复合格 `12.13 € -10%` 拆错、年月/整点/区间/时长/欧陆格式/法西数词及过宽 Mandatory 引号/冒号条件、分句动词不全与 `no`/`without` 误否定、单字错脚本与上下午翻转、`recheckCurrencyPercentConflictCells` 缺 `%` 校验及 `$ - 12.50%` 空格冲突、短非拉丁品牌错语门槛、`喜欢读`/`自己做` 漏拦与动名词/12–14 词括注误杀及 4 项 P3）；逐条修复补测后二轮确认 `ocr.swift` 全部清零，并精准检出 `1 P0 / 1 P1 / 1 P2 / 0 P3`（`is_directive_negated_in_clause` 多字节 UTF-8 cue `pos + 1` panic、`lang.rs` 残留日语复合词 `不可`/`開門`/`時候`、韩语 `15시 15분` 与中文 `三点五分钟` 解析）；全部修复补测后三轮终审签发 **`APPROVED`（`P0 = 0, P1 = 0, P2 = 0, P3 = 0`）**。
- **验证证据**：
  - 双架构 `swiftc -O`（`arm64`/`x86_64` `macos13.0`）零警告、`vtool minos 13.0`、`otool -L` 无 `SystemConfiguration`、双架构 `--selftest ok`；`npm run typecheck`、Vitest **32 文件 / 671 用例**、默认全并行 `cargo test --locked` 连续 **3/3 次 449 用例全绿**（`30.96s` / `31.22s` / `30.44s`，零警告，含新增 `r6_numeric_qualifiers_value_check_quote_scope_fields_gloss_and_trad_ja`、`real_ocr_r6_compound_discount_table_and_threshold_plusminus_exact`、`r6_adversarial_qc_counterexamples_regression`）。
  - 第四次独立复核及历史全量证据包在已安装 `/Applications/SENSE.app`（`12.41 MiB`，`Authority=SENSE Dev`，`codesign --verify --deep --strict` OK，0 崩溃）与配对调试二进制上全绿：**`297/297`（`WRONG = 0`）** 协议矩阵（冻结 88 + 冻结 83 + 独立 94 + 成对 32）；`dis14` **`60/60`**、`dis13` **`59/60`**、`dis14crop` **`60/60`**；`rowP.png` 5/5 次 arm64 与 x86_64 Rosetta 全 **`48/60` 严格 / `60/60` 语义**（`≤`/`≥`/`−`/`+`/`±` 各 `12/12`）；**34 项原生 E2E 全绿**（`commerce dis14 60/60`、`dis13 59/60`、`threshold-table` 实发 `≤164.34%`/`≤177.41%`/`≤190.48%`/`±210.64%`、`r5_native_cases` 9/9、`locale_scenes` 4/4 含 `notice-echo` 5/5 全拦与 `gift-actions` 重试 `[5,15]`、`review_scenarios` 5/5、`related_cases` 5/5、`baseline/replay.py` 8 项 app/original + 6 项 OCR）；`r4_verify_all.py` 10 组 4K 位移表 `50/50` + 7 组报价表 `60/60` 精确（`audit-AUD-crop 0.72s`）；`r3_adversarial`、`r2_stress`（5/5 `--capture rc=0`）、6K XDR RGBA `21/21`（`RSS 478.7MiB / FP 337.9MiB < 08e0135 511.4MiB / 490.8MiB`）及 17 画布 + 27 夹具（`diffs = 0`）零退化。
- **回滚方式**：代码回滚执行 `git revert 84746e8`（及对应文档提交，无数据迁移）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-r6-audit-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`（历次既有备份均完整保留）。

### 修复 · 2026-11-29（第三次独立复核全量闭环） — 比较符百分比防退化与小字澳元 2× 复读、引号转述拦截、纯数值/无引号字段/散落变体/跨脚本错语与日语机构旧字体修复

**背景**

- 针对 2026-11-28 第三次独立复核报告（`2026-11-28_SENSE_截屏修复第三次独立复核_7be97c6.html`）检出的 **2 项 P1 + 5 项 P2 + 1 项澳元裁图缺口**（含冻结 88 例 + 新增 83 例 = 171 例协议验证集、`rowP.png` 比较符阈值表、`currency-AUD-crop.png` 与全套原生调试二进制 E2E），逐条在真机复现并全量修复（代码提交 `be4ec0c`；分支合主干、升级版本号、重打通用 `.dmg` 与发布 Release 仍待用户单次授权）。

**改动内容**

1. **比较符/正负号百分比防退化与小字单/双字母美元币号 2× 精准复读（`[R5-P1-1]` `[R5-P2-AUD]`）**（`sense/src-tauri/tools/ocr.swift`）：
   - **微字替换语义守卫**：新增 `hasCurrencyPercentConflict`、`extractLeadingComparator`（支持单字符 `≤≥±<>+-−≈≠` 与双字符 `<=`/`>=`/`!=`/`~=`）、`isWellFormedComparatorNumeric`、`extractWellFormedCurrencyMarker` / `isWellFormedCurrencyNumeric` 与 `shouldPreserveMicroStage1`，拒绝阶段二 2× 放大结果把阶段一已读对（含 `conf >= 0.5`）的比较符/正负号/完整币值单元格（含零小数 `¥1,234`、后缀 `125.13 ₽` 与括号负数）改成币号+百分号冲突（`$125.13%`/`₺249.85%`）、丢比较符（`2169.38%`）、丢百分号/小数点或丢币种前缀（`A$125.13 → $125.13`），同时保留阶段二对残缺/冲突框（`$164.34% → ≤164.34%`、`$125.13 → A$125.13`、`CS216 6* → C$216.62`、`Green coal → Green coat`）及 2560px QHD/4K 微字框的修复能力；`isStrongNumericRescue` 同步补齐双字符比较符、2 字母美元前缀与 `$−12.50`（U+2212）并硬拦截币号+百分号互斥冲突。实测 `rowP.png`（`2300×1700`）由 `7be97c6` 退化态 `26–27/60` 与旧基线 `29/60` 升至 **`33/60`**（单调零退化，5/5 次保住 `≥169.38%`/`≤125.13%`/`≥247.80%`、`bad = []`），QHD `2560×1440` 12px 混合表 `50/50`。
   - **小字澳元/多币种 2× 并行复读**：新增 `extractConfirmedDollarPrefix`、`parseAmbiguousDollarCell`（严格只取 `<prefix> + (S|5|[)` 后的尾部数字并保留负号/括号形态）、`matchesRecoveredCurrencyCandidate` 与 `recheckAmbiguousSmallCurrencyCells`（同页存在已确认 `<X>$` 时，对小字号疑似把 `$` 误读为 `S`/`5`/`[` 的格裁剪 `±10px` 放大 `2×` 走 `OperationQueue(4)` + `en-US` 真实 Vision 复读，封顶 64 格 / 2.5s 预算）。`currency-AUD-crop.png`（`650×390`）从 `51/60` 升至 **`60/60` 精确命中 `A$`**，同页真实 `AS`/`CS` 编号 `20/20` 零误改，27 张既有夹具 `diffs = 0`。
2. **普通顾客引语拦截、纯数值/日期双向边界、无引号冒号字段、散落变体、跨脚本错语与日语旧字体专名修复（`[R5-P1-2]` `[R5-P2-1]` `[R5-P2-2]` `[R5-P2-3]` `[R5-P2-4]` `[R5-P2-5]`）**（`sense/src-tauri/src/lang.rs`、`sense/src-tauri/src/capture.rs`）：
   - **同句局部原样语境门控与跨语短指令**：新增词边界 `contains_ascii_phrase`、同句上下文 `extract_sentence_context`、不可覆写不翻译指令 `has_unconditional_non_translate_directive`、转述动词否决 `has_reporting_verb_before`（拦截 `wrote`/`said`/`saying`/`described`/`complained`/`replied`/`told` 等顾客评价与客服回复，含 `not an exact match and wrote`、`was issued`、`has issues`、`color type`、`enter the return portal`、`in the box` 与跨句串扰）及一般字面指令 `has_literal_context_for_span`（支持 `«»`、最长 160 字、尾随句点移到引号外匹配、括号内 `(type "...")`、全块 `case-sensitive` 严格校验）；`outer_literal_shell_translated` 放行短拉丁指令（`Enter "..." → Saisissez "..."`）、简短中文指令（`输入"..."`）与外层合法品牌缩写（`GitHub`/`SQL`），同时拦截英文同义改写、无空格标点后残留指令词（`确认框中，enter`）与假 `译文：` 前缀。
   - **无引号冒号字段列表**：新增反向扫描多冒号的 `extract_unquoted_colon_literals` 与 `has_explicit_colon_verbatim_cue`（要求 `"unchanged"` 同句搭配祈使动作与字段名词，排除 `"The contract terms remain unchanged:"`），支持全角逗号 `，`、无空格中文 `和`/`或`、2 字母短字段名（`id`）及与普通引号共现（`For the "Orders" table, keep both field names unchanged: ...`）。
   - **纯数值/日期/金额双向边界**：新增 `has_substantial_non_numeric_prose`（覆盖简/繁/大写金融中文、连字符英文复合数词、`o'clock`、韩/日/西/法/德基础数词日期）、`is_bare_numeric_or_date_reply`（覆盖 `2026年11月28日`、`2026年11月28日 11时45分`、`Nov 28th, 2026`、`USD 25.50`、`25.50 dollars`、`25.50 美元`）与 `bare_numeric_reply_wrong_script`（拦截拉丁及非汉字目标残留 `>=2` 汉字或非拉丁目标残留英文拼写币词，保住 `2026年` 单汉字短标签）。
   - **散落漏译变体与跨脚本错语**：`before_paren_is_content_noun` 放行复合名词（`软件`/`组件`/`脚本`/`品类`/`行为`/`条款`）与闭合引号（`“黑天鹅”`）及 ASCII `(gloss),`/`(gloss).`，拦截数词+量词（`一套`/`一本`）与动词/举例引导括号（`比如`/`喜欢`/`读过`）；`has_untranslated_latin_span` 按行统计原文纯小写与句首大写词抓回首词大写、标题大写、无前置实词括号与句首散落短语（收紧 3 词独立句须以句读或块尾收尾并保护句首 `<Brand> <tech term>` 短语，并将长句连续英文漏译门槛下调至 `5 词且 >=22 字母`），同时扩展跨脚本错语检出 `ko`/`th`/`ar`/`ru`/`ja` → `zh` 含 `译文：` / `中文译文如下：` 前缀或半截英文正文而放行 `iPhone 16 Pro Max` / `MacBook Air`。
   - **日语机构正式旧字体名与常用汉字 `請`**：`lang.rs` 精调 `TRAD_NON_JP_HAN`（严不含现代日语常用汉字 `請`，保留 `國`/`學`/`會`/`關`/`慶`/`應`/`鐵`/`灣`/`榮`/`樂` 豁免以保护 `國學院大學博物館` 与 `慶應義塾大学病院`，同时保留 `與實數體醫藥圖條區號營廳縣` 拦截无句号繁体照抄），维持 `strip_short_gloss_parens(..., dst_hist.kana >= 6)` 堵住 3 假名包裹简体句绕过。

**对抗 Review 与验证**

- **独立对抗复核（`b024f659`）**：三轮只读深审——首轮检出 `0 P0 / 6 P1 / 7 P2 / 4 P3`（日语常用汉字 `請`、`A5156.31` 尾数含误读 `5`、`as is`/`type`/`copy` 词边界与转述绕过、`before_paren_is_content_noun` 复合名词误杀、数值/日期双向缺口、短拉丁/2 字中文外层拒收、QHD 微字门控与 `shouldPreserveMicroStage1` `0.5` 档/前缀退化、24 格上限与 2 字母前缀、繁体照抄与 3 假名绕过、`>=5` 汉前缀跨脚本错语、多冒号/无空格 `和`/`id`/共存引号、句首散落与 ASCII 括号标点、跨句串扰等）；逐条修复补测后二轮确认 `lang.rs` 清零、检出 `2 P1 + 3 P2 + 3 P3`（外层 `GitHub`/`SQL` 品牌误杀、`(type "...")` 左括号偏移、非汉字目标残留汉字、`$125.13 → A$125.13` 左补全、句首技术品牌短语与 3 词独立句尾界、负号形态对齐、5 单位中文时间戳与 `"exact match ... wrote"` 顺序）；全部修复补测后三轮终审签发 **`APPROVED`（`P0 = 0, P1 = 0, P2 = 0, P3 = 1` 非阻塞备注）**。
- **验证证据**：
  - 双架构 `swiftc -O`（`arm64`/`x86_64` `macos13.0`）零警告、`vtool minos 13.0`、`otool -L` 无 `SystemConfiguration`、双架构 `--selftest ok`；`npm run typecheck`、Vitest **32 文件 / 671 用例**、`cargo test --locked` **446 用例**（含新增 `r5_quoted_speech_numeric_unquoted_fields_scattered_variants_and_jp_names` 与真 Vision `real_ocr_r5_comparator_table_and_aud_crop_exact_cells`）零警告全绿。
  - 第三次独立复核全量证据包通过：冻结 88 例 **`88/88`** + 新增 83 例 **`83/83`** = **`171/171`（`WRONG = 0`）**；`rowP.png` 5/5 次 **`33/60`**（0 退化，4 格净改善，`≥169.38%`/`≤125.13%`/`≥247.80%` 全在、`bad = []`）；严口径 `r4_verify_all.py` 10 组 4K 位移表全 **`50/50`**、7 组币种/量纲表（含 `audit-AUD-crop`）全 **`60/60` 精确命中**；原复核原生 E2E（`review_scenarios.py`、`related_cases.py`、`threshold_app.py`、`replay.py ocr/app/original`）全部通过；QHD `2560×1440` `50/50`、`AS`/`CS` SKU 对照 `20/20` 零误改；R3 对抗、R2 压测（6K RGBA `n=21` RSS/FP 均低于 `08e0135`、5/5 `--capture` `rc=0`）与 17 画布 + 27 夹具（`diffs = 0`）零退化。
- **回滚方式**：代码回滚执行 `git revert be4ec0c`（及对应文档提交，无数据迁移）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-r5-audit-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`（或回退至历次既有备份）。

### 修复 · 2026-11-28（二次独立复核全量闭环） — 4K 位移表格与单字母币种/量纲 OCR、引号字面防误杀、散落漏译/专名/错语修复与文档口径勘误

**背景**

- 针对 2026-11-28 二次独立复核报告（`2026-11-28_SENSE_截屏修复二次独立复核_83dc836.html`）检出的 **2 项 P1 + 3 项 P2 + 2 项 P3**（含 88 条协议复现包与 4K 位移表/报价单复现包），逐条在真机复现并全量修复（代码提交 `7be97c6`；分支合主干、升级版本号、重打通用 `.dmg` 与发布 Release 仍待用户单次授权）。

**改动内容**

1. **4K 表格位置敏感与单字母币种/量纲漏检修复（`[R4-P1-1]` `[R4-P2-2]`）**（`sense/src-tauri/tools/ocr.swift`）：
   - **消除奇数行位移盲区**：`findUncoveredTextClusters` 扫描行步进由 `stepY = 2` 改为逐行 `stepY = 1`，消除奇数纵坐标位移导致单行漏扫。
   - **宽图 1× 低清微字框 2× 复核替换**：新增 `isUnderResolvedWideMicroBox`（仅对 `maxRegionCropW >= 2200` 宽图单区里 `w <= 140, h <= 40` 且实际笔画纵高 `4..13px` 的 1× 极小字框标记待阶段二 2× 复核），并在 `reconcileSuspiciousTallBoxes` 中以强纵对齐（`vOv >= 0.45*minH && midDiff <= 0.45*maxH`）、干净新框过滤（`!isSuspiciousTallColumnBox && conf >= 0.5`）及水平并集覆盖 `>= 70%` 或截断词展开（`hOv >= 0.55*line.w && r.w >= 1.1*line.w && len+2`）作替换守卫，既彻底修好 4K 平移表上的 `Green coal`→`Green coat`、`dres`→`Purple dress`、`CS216 6*`→`C$216.62`、`8$203 59`→`R$203.59`，又绝不因紧邻行擦边、局部碎片或低置信噪点误删合法阶段一行；同步补齐 `isSuspiciousTallColumnBox` 竖条幻觉规则（拦截 `MIlI`/`ПІШЕ`/`ПИЛИНІ`/`ШИННІ`，保护 CJK/谚文及 `Min`/`Max`/`Sum`/`USD`/`Line`/`Limit`/`Minimum`/`Million`/`Тонн`/`ТОНН`/`Линия`/`ЛИНИЯ`/`ЛІНІЯ`/`サイズ`/`합계` 等 15 类合法旋转轴标签）。
   - **单字母币种/量纲报价单全召回**：`isStrongNumericRescue` 补齐单字母美元/比索前缀（`A$`/`C$`/`R$`/`S$`）、单字母 SI/东亚货币单位后缀（`g`/`m`/`L`/`k`/`°C`/`元`/`円`/`원`）与多币种符号（`₽`/`₹`/`₩` 等）并追踪 `hadLeadingSign` 拦截双正负号（`--12.50`/`+-12%`/`-$+12`）；移除阶段二 `counts.all == 1` 过滤死区。实测 10 组 4K 位移/小字号商品表全部 **`50/50`** 零乱码，6 组 4K 报价表（`USD`/`AUD`/`kg(g)`/`CAD`/`BRL`/`HKD`）全部 **`60/60`** 精确命中币种/单位与数值。
2. **引号字面短语误杀、散落漏译、专名保留、错语回复与提示文案修复（`[R4-P1-2]` `[R4-P2-1]` `[R4-P2-3]` `[R4-P3-UX]`）**（`sense/src-tauri/src/lang.rs`、`sense/src-tauri/src/capture.rs`、`sense/src-tauri/src/capture/protocol.rs`）：
   - **原文引号字面短语对称剥离**：新增 `extract_source_quoted_spans`、`remove_verbatim_literal`（统一弯/直撇号与破折号，区分英文缩写撇号与闭合单引号）与 `strip_source_quoted_literals`，当外层正文实质（拉丁 `>=16` 字母或非拉丁 `>=6` 字符）且已真实译入目标语时，无论译文使用英文直引号、中文弯引号、反引号、`「」`/`《》`、括号或空格均一致放行（复核包 42 条引号变体 100% 通过），同时排除括号从句、`>64` 字符或带句末标点的整句对话绕过。
   - **散落普通英文短语与独立 3 词未译句**：`has_untranslated_latin_span` 聚合多处纯小写普通英文短语（精准检出用户原图 Block 5 `bead jewelry`/`sticker-by-number set`/`painting kit` 与 Block 15 `novel series`/`popular book` 的散落漏译），并结合 `extract_latin_spans_with_context` 独立分句标记检出 3 词未译英文句（如 `Bring photo identification.`、`Read the instructions.`，含俄/韩文后无尾句号与句首情形），同时豁免双语括号技术注释（`机器学习（machine learning）`）及句中/句末品牌修饰短语（`Next.js 支持 React server components 和 Tailwind utility classes。`）。
   - **专名保留、混排政策句、跨脚本/拉丁错语与删正文兜底**：`lang.rs` 拆分 `has_simp_chinese_only`（33 字经 JIS X 0208 核验的非日文简体字，移出常用汉字 `据`/`装`/`网`，补齐 `办换务费账项邮签购运联复载`）与 `has_trad_chinese_non_jp`（移出 `應` 保护 `慶應義塾大学病院`，且仅在原文含汉字且存在实质重合时触发），兼顾 `東京大学医学部附属病院`（裸写及 `「」`）放行与无句号简/繁照抄拦截；`strip_short_gloss_parens` 修复对称直引号未剥离时吞掉中间未译正文的奇偶错位，并放行中→英引号公司名 `“广州黑田贸易有限公司”`；`has_independent_untranslated_latin_sentence` 扩展至中/英前后顺序、分号与韩/俄 ASCII 句点混排；`strip_shared_source_latin_tokens` 按拉丁片段提取以支持无空格混排品牌列表译法语；拉丁与非拉丁目标均关闭保留少量原字（`200元`/`東京`/`Москва`/`上海市浦东`）时的错语回复死区，并拦截删光正文仅留 URL 或纯数字回复。
   - **诚实失败文案**：`Why::Untranslated::describe` 更新为「模型未完整译成目标语言」，避免对部分漏译、改写或错语回复误报成「原样返回了原文」。
3. **文档口径勘误（`[R4-P3-DOC]`）**（`CHANGELOG.md`、`sense/README.md`、`MAINTENANCE_RULES.md`）：
   - 修正上条记录中两处细节误差：复核包 6 张 4K 局部透明条 PNG（`alpha_{266,300,333}_{0,1}.png`）实际为**黑字**（本仓真 Vision 回归单测 `real_ocr_r3_...` 的局部透明条为**白字**）；窄于 `1400px` 多带切分（如 `1400×821`）的目标带高与代码 `ocr.swift` 一致为 **`640px`**（非 `540px`）；并明确区分真 Vision 旋转轴标题单测与 `--selftest` 真中文竖排保护测试范围。

**对抗 Review 与验证**

- **独立对抗复核（`3ad3c2fb`）**：三轮只读深审——首轮检出 `0 P0 / 7 P1 / 3 P2 / 1 P3`（日语常用汉字 `据`/`應` 与 JIS 非重叠简体字、对称直引号未剥离吞正文、括号/长对话/外层 `12..15` 阈值缝隙、英前中后/分号/韩俄句点、无空格混排品牌译法语、留少量原字错语死区、微字框 `0.25` 碎片/邻行/低置信误删、单弯引号弯撇号边界、双语括号注解与品牌技术短语误杀、旋转轴标签误判与双正负号）；全部修复补测后二轮确认 `ocr.swift`/`lang.rs`/`protocol.rs` 全清并检出 `capture.rs` `1 P1 + 1 P2`（句末 `。` 前 3 词品牌短语误杀、`5` 汉字/`5..7` 西里尔错语死区）；逐条修复补测后三轮终审签发 **`APPROVED`（`P0 = 0, P1 = 0, P2 = 0, P3 = 0`）**。
- **验证证据**：
  - 双架构 `swiftc -O`（`arm64`/`x86_64` `macos13.0`）零警告、`vtool minos 13.0`、`otool -L` 无 `SystemConfiguration`、双架构 `--selftest ok`；`npm run typecheck`、Vitest **32 文件 / 671 用例**、`cargo test --locked` **444 用例**（含新增 `r4_quoted_literals_scattered_leaks_proper_nouns_and_wrong_lang_guards` 与真 Vision `real_ocr_r4_shifted_4k_tables_and_single_letter_currency_unit_prices`）全绿。
  - 二次复核证据包全量通过：88 条协议矩阵 **`88/88`（`WRONG = 0`）**；10 组 4K 位移/小字号商品表全部 **`50/50`** 零乱码；6 组 4K 报价表（`USD`/`AUD`/`kg(g)`/`CAD`/`BRL`/`HKD`）全部 **`60/60`** 精确命中；复核员原脚本 `replay.py ocr`、`replay.py app`、`replay.py original` 全部通过；既有 R3 对抗矩阵、R2 压测（6K RGBA `n=21` RSS `475.4 MB < 旧版 492.2 MB`、5/5 `--capture` `rc=0`）与 17 画布 + 27 夹具 A/B 压测（`diffs = 0`）零退化。
- **回滚方式**：代码回滚执行 `git revert 7be97c6`（及对应文档提交，无数据迁移）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-r4-audit-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`（或回退至最初备份 `SENSE-before-ocr-missing-lines-fix.app`）。

### 修复 · 2026-11-28（独立复核与三审全量闭环） — 半截漏译/改写检测、4K 表列遮挡与报价单救回、聊天词防误杀、局部透明检测与短尾拼合修复

**背景**

- 针对 2026-11-28 两份外部独立复核报告（独立实战复核报告 `2026-11-28_SENSE_构建与截屏修复独立复核_5bf44456.html` 的 **2 项 P1 + 6 项 P2** 与外部 QC 三审报告 `qc_review_5bf44456_round3.md` 的 **1 项 P2 + 4 项 P3**），提取完整复核证据包在真机逐项复现并全量修复（代码提交 `83dc836`；分支合主干、升级 `0.1.4`、重打通用 `.dmg` 与发布 Release 仍待用户单次授权）。

**改动内容**

1. **未翻译正文检测升级：覆盖半截漏译、前缀照抄与整句改写，同步修正非 ASCII URL/路径、竖线正文与中→日漏译边界（`[HTML-P1-1]` `[HTML-P2-2]` `[HTML-P2-3]` `[R3-P3-3]`）**（`sense/src-tauri/src/lang.rs`、`sense/src-tauri/src/capture.rs`）：
   - **半截漏译 / 前缀 / 改写检测**：移除顶层 `is_echo` 短路限制，新增 `has_untranslated_latin_span`、`has_untranslated_chinese_for_ja`、`has_untranslated_foreign_latin_for_latin_target`（含单句内 `has_contiguous_foreign_src_run` 连续源词滑窗）与 `has_untranslated_non_latin_residual`；拦截「只译开头/结尾」（如 `一套手工材料 like bead jewelry...`、`商店明天会提早营业。 Please bring...`、`... 以便申请退款。`）、加 `译文：` 前缀、整句同语种英文改写、短句前缀改写及俄↔乌分句漏译，仅对失败编号定向补问 1 次并在持续失败时弹窗虚线明示；同时通过混排规则 6 守卫、`strip_short_gloss_parens` 括号专名豁免、Title Case / 驼峰保护与反引号/括号/引号附着句点内嵌 CLI 命令剥离避免合法译文误报。
   - **非 ASCII URL/本地路径与非拉丁数字**：`script_histogram` 仅统计 `ch.is_alphabetic()`，排除阿拉伯-印度数字（`+٩٧١ ٥٠ ١٢٣ ٤٥٦٧`）等脚本数字；新增 `is_url_or_path_token`（严格校验 RFC 3986 ASCII scheme 且拒绝内部含中日文句读的黏连正文）、`looks_like_spaced_local_path` 与保留中文括号/冒号分隔符的 `strip_urls_and_paths`，完整支持 `https://example.org/настройки`、`/Users/shared/商品图片归档目录/`、`/Users/shared/Application Support/商品图片归档目录/`、`https://example.org/帮助中心常见问题`、`https://uk.wikipedia.org/wiki/Налаштування_конфіденційності` 及中文句末/括号内 URL 原样放行。
   - **中→日漏译与竖线网页正文**：暴露 `lang::has_chinese_only`，检出中文→日语整句照抄、首词翻译、逗号半截及不含 65 字简体特征字的简/繁中文半截照抄，同时保护正常纯汉字日语标题/横幅（如 `個人情報保護方針`、`会社個人情報保護方針全面改定実施完了。`、`新製品発売記念特別価格実施中！`）；`looks_like_code_or_command` 用 `is_shell_pipe_or_type_union` 替换裸 `" | "` 一票否决（排除 `$50` 价格与普通英文词首段），使 `Please read our privacy notice | Terms and conditions apply.` 等网页竖线正文正常纳入未译检测。
2. **4K 表格可疑窄高框替换、高置信报价单救回、聊天词放行、局部透明条检测与水平短尾拼合（`[HTML-P1-2]` `[HTML-P2-1]` `[HTML-P2-4]` `[HTML-P2-5]` `[HTML-P2-6 / R3-P2-1]` `[R3-P3-2]`）**（`sense/src-tauri/tools/ocr.swift`）：
   - **可疑窄高列框防遮挡与防叠框**：新增 `isSuspiciousTallColumnBox`（识别 4K 密集表格整列误识出的 `П!!!!!!`、`ПП!!`、`.. ...` 等低置信/纯标点窄高框，同时保护高置信旋转轴标题 `Revenue` 与真竖排 CJK 正文）与 `reconcileSuspiciousTallBoxes`（阶段二扫描与去重改用 `trustedExisting`，救回 `>=2` 横排格或纯标点时移除旧框，单框重叠时择优替换绝不叠框）；`wordtable-3840x2160-13.png` 从 `30/50`（含 2 条乱码框）升至 **`50/50` 零乱码**，5 种规格商品表全部 100% 命中。
   - **结构化高置信金额救回与宽表合批**：新增 `isStrongNumericRescue`（放行 `conf >= 0.5` 且结构合法的金额/小数/货币/百分比/括号百分比/4+ 位编号，屏蔽 1–3 位纯整数图表刻度及 `..12`/`12.`/`///12///`/`(((($1))))` 杂点）；阶段二集群上限放宽至 `256` 并新增抗纵坐标 1–2px 抖动的 `mergeHorizontalBandClusters` 同带水平合批；对触发 `rejectedGibberish > 0` 的图表切片禁止泄出纯数字行；`compact_1280_920_11.png` `32/40 → 40/40`，4K `prices-currency.png` `0/60 → 60/60` 零 `.. ...` 杂框。
   - **聊天表达放行与严格子集定理**：`isLikelyGibberishRescue` 规则 1/2/3 引入多竖笔 `distinctStems >= 2`、双字母拉长叹词豁免与 `maxRun` 并列优先 `bhlid`，`isExtremeBarChartGibberish` 入口 `guard isLikelyGibberishRescue(text)` 数学保证严格子集并统一 `İ` 先折叠再小写；`titlewords.png` 恢复 **`12/12`**（保住 `Hahahahaha`、`Wooooooo`、`Hullabaloo`、`Hiiiiiii`、`Ohhhhhhh` 及罗马数字，仍 100% 拦截 `dolaoaohoh.`、`koooollll`、`hbhbhlhl.co` 等柱图幻觉）。
   - **大图局部透明条检测与水平短尾拼合**：`cgHasTransparentPixels` 对 `> 4MP` 改用 `256×256`（256KB）`.medium` 区域平均缩采样（`< 252`），`<= 4MP` 步长封顶 `min(16, max(1, dim / 256))`，6 张 4K 局部透明条复核图（`alpha_{266,300,333}_{0,1}.png`，透明条内为黑字）与本仓白字局部透明回归图、细长透明图全部 **100% 检出并读出**；`mergeRegionLines` 水平瓦片模式 `staggerMaxRatio` 由 `0.85` 放宽至 `1.0`（保留纵带 `0.75` 与拼接后 `>= 0.70` 去重兜底），修复 `SEAM 35.0` 丢尾词 `today`；`sliceEligibleForAuto` 改用 `trustedExisting.count < 4`。
3. **文档口径统一（`[R3-P3-1]` `[R3-P3-4]`）**（`CHANGELOG.md`、`sense/README.md`、`MAINTENANCE_RULES.md`）：
   - 明确收窄分带纵横比表述：仅对**宽栏（`cw > 1400`）在触发多带纵向切分时**严格保证每带纵横比 `<= 2.2`（本身扁长如 `3840×780` 保持单区不切，窄于 `1400` 的多带如 `1400×821` 按 `640px` 目标带高切分最大约 `2.95`）。
   - 统一 6K 内存指标口径：同时报告 `maximum resident set size (RSS)` 与 `peak memory footprint`，并注明画布规格（21 行 6K XDR `6016×3384` 不透明 RGBA：`OLD(08e0135)` `n=0, RSS 485.7–504.8 MiB, FP 471.1–486.6 MiB`；`R1(a7dbc1d)` `n=21, RSS 601–678 MiB, FP 604–729 MiB`；`NEW(83dc836)` `n=21, RSS 473.3–478.9 MiB, FP 345.2 MiB`；独立三审 40 行密集 6K 画布由 `993.4 MB` 降至 `589.3 MB`）。

**对抗 Review 与验证**

- **独立对抗复核（`c4f506a5`）**：四轮只读逐行对抗攻击——首轮检出 `0 P0 / 0 P1 / 8 P2 / 5 P3`（URL 黏连正文与反引号路径、竖线 `$50`/英文同形词、反引号/括号/句点 CLI、中→日纯汉字横幅与逗号/简繁半截、混排规则 6 与括号专名、短前缀改写与拉丁单句半截、窄高框叠框、宽表 1–2px 纵抖动合批及 `ocr.swift` 4 项 P3）；二轮 `ocr.swift` 清零，指出 `capture.rs` 2 项 P2（句末中文句号 URL、纯汉字日语比例门槛）与 2 项 P3；三轮静态推演提前抓出 2 项必红断言（`(42%)` 与无空格中文括号 URL）；全部修复实跑全绿后，四轮终审签发 **`APPROVED`（`P0 = 0, P1 = 0, P2 = 0, P3 = 0`）**。
- **验证证据**：
  - `swiftc -O`（`arm64` / `x86_64` `macos13.0`）零警告，`vtool minos 13.0`，`otool -L` 无 `SystemConfiguration`，双架构 `--selftest ok`；`npm run typecheck`、Vitest **32 文件 / 671 用例**、`cargo test --locked` **442 用例**（含新增 `r3_partial_prefix_paraphrase_urls_pipe_and_zh_ja_echo_boundaries` 与真 Vision `real_ocr_r3_wordtable_prices_chatwords_vertical_and_local_alpha`）全绿。
  - 完整复核证据包与对抗对照组全过：`wordtable-3840x2160-13` **50/50** 零乱码（全部 5 种规格商品表 100%）、`compact_1280_920_11` **40/40**、`prices-currency` 4K **60/60** 与 `prices-currency-crop` **60/60**、`titlewords` **12/12**、6 张 4K 局部透明条 **6/6**、旋转轴标题 `Revenue` + 窄侧栏 6/6 + 聊天词 6/6 零图表乱码；真实二进制 E2E（含复核员原脚本 `check_original.py` & `table_request.py`）全部通过。
- **回滚方式**：代码回滚执行 `git revert 83dc836`（及对应文档提交，无数据迁移）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-ocr-missing-lines-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`（或使用装前备份 `SENSE-before-r3-audit-fix.app`）。

### 修复 · 2026-11-27（外部 QC 二次复审闭环） — `--capture` 右底 `SIGBUS`、阶段一高置信防误杀、纵带重复行、6K 内存与混排补救修复

**背景**

- 针对外部 QC 二次复审报告（`qc_review_5bf44456_round2.md`）检出的 **3 项 P1 + 7 项 P2 + 4 项可执行 P3** 问题逐条复现并全量闭合（代码提交 `5b6384d`；分支命名与版本号 `0.1.3` 延续待用户单次授权）。

**改动内容**

1. **闭合 `--capture` `SIGBUS`、阶段一误杀与纵带重复行（3 项 P1）**（`sense/src-tauri/tools/ocr.swift`）：
   - **`[R2-P1-1]` 闭合交互截屏主入口 `SIGBUS`**：新增 `materializeCaptureCrop`（保留原色彩空间与 alpha、输出 `bytesPerRow == w * 4` 紧致位图，并校验 `CGRect` 有限值与边界）替换 `CaptureCoordinator.complete` 与 `runCaptureMode` 中的 `CGImage.cropping(to:)`；`materializeCrop` 与 `recognizeImage` 入口增加 `cgIsTightlyPacked` 步长守卫；`detectTextRects` 改用 `workCG`。实测 2K/4K RGB/RGBA 右底小/大选区 **5/5 退出码 0**（原 5/5 `rc=-10`）。
   - **`[R2-P1-2]` 消除阶段一多区误杀真实高置信正文**：`runVisionPass` 按置信度分层——低置信行（`< 0.85`）走完整 `isLikelyGibberishRescue`，高置信行（`>= 0.85`）仅拦截极端柱状图伪字 `isExtremeBarChartGibberish`；规则豁免裸域名（`2..6` ASCII 后缀且无柱图簇，如 `bilibili.com`）、含数字编号串（`1111 1111 1111`、`ID: 1111111111`）、`_`/`-`/`/` 标识符（`load_all_data`、`load-all-audio`）、德语三连字（`Ballladung`）、土耳其语 `ı`（`Alındı, halloldu`、`Adalı halı buldu`）与品牌重复词（`Bilibili Bilibili`），同时精准拦截 `dolaoaohoh.`、`lahanoollhh`、`dabohohnhohholhı`、`badodolhalohnh` 等图表幻觉。
   - **`[R2-P1-3]` 消除阶段一纵带 98% 重叠重复行**：`isStaggeredHorizontalOverlap` 增加最大水平重叠比上限（纵带合并 `<= 0.75`、水平瓦片 `<= 0.85`），并在 `stitchHorizontalLines` 后对未拼合且重叠 `>= 0.70` 的残留对做二次去重兜底。
2. **6K 峰值内存、图表耗时、混排补救、跨缝加权与分带纵横比收口（P2/P3）**（`sense/src-tauri/tools/ocr.swift`）：
   - **`[R2-P2-1]` `[R2-P3-1]`**：`cgHasTransparentPixels` 对 `> 4MP` 图像改用 64×64（16KB）RGBA 采样上下文，`recognizeImage` 入口一次性判定后向 `Raster`、`runVisionPass`、`rescueMissedLines` 全程透传 `hasTransparency: false`，6K 不透明 RGBA 峰值内存由 `992 MB` 降至 **`426 MB`**（低于旧版基线 `500 MB`）；同时对 `<= 1280×820` 小图真透明 PNG 也统一铺中性灰，确保黑/白字双显（`800×400` 透明图 `1/2 → 2/2`）。
   - **`[R2-P2-2]` `[R2-P2-3]`**：`rescueMissedLines` 改为按切片独立统计多字母非乱码产出（严格在 `letterCounts >= 2` 后计数，屏蔽图表数字刻度）与乱码拒收数，单切片图表乱码绝不全局否决同页外文卡片；统一在双语与单语补救路径下对未覆盖多行切片补跑 `auto: true` 并合并新增外文行（`EN 顶栏 + 1 行中文 + 11 行泰文` 卡片完整救回中文与全部泰文，2K 含图表页耗时压回 `0.73s`）。
   - **`[R2-P2-4]` `[R2-P2-5]` `[R2-P3-2]` `[R2-P3-3]`**：`stitchHorizontalPair` 策略 2/3 引入 CJK `2.0` 视觉宽度加权并清理跨 `seamX` 重叠词框；`planOcrRegions` 对 `> 1800`（`r.h >= minBandH * 2`）与 `1401..1800`（`minSplitH = (targetH - 64) * 2`）全宽度严格保证每带纵横比 `<= 2.2`（`3840×2800`、`1800×1200` 保持单区不坍塌），单区裁边 `< 4%` 时零拷贝直通；`batchUncoveredClusters` 允许宽批吸收左对齐段末短行；`horizontalTextValleys` 动态放宽空行跳变上限至 `min(14, max(6, rw / 32))` 兼容 5 列带竖线表格。
3. **代码/CLI 边界、俄↔乌回显与 `top` 停靠横幅避让**（`sense/src-tauri/src/capture.rs`、`sense/src/features/capture/TranslateOverlay.tsx`、`TranslateOverlay.runtime.test.tsx`）：
   - **`[R2-P2-6]` `[R2-P3-2]`**：将 `node`/`cargo`/`brew`/`yarn`/`curl`/`helm`/`bun` 移入参数/子命令条件组并收紧 `go get`；剥离空格包围的 ` >= `/` <= ` 与 UI 按钮 `[Save]`；补齐访问修饰符声明（`private let`、`static const`）与无分号 `return "..."` 识别；`ru`/`uk` 分支仅对 `>= 8` 西里尔字母正文调用 `lang::detect` 检出俄↔乌原样回显（保留 URL/路径/Title Case/单符号保护；同书写系统 `zh→zh-Hant` 暂不自动按脚本拦截）。
   - **`[R2-P2-7]` `[R2-P3-3]`**：`toolbarDock === "top"` 子栏下翻时，顶部 `error`/`empty`/`nothingToReplace`/`status` 横幅同步下移保持 8px 净间距；仅在底部侵入压窄选区余高（`< 48px`）时按视口余高传递像素 `noticeMaxHeight`（上限不越视口顶边），常规及 `top` 停靠模式维持选区内部滚动防上溢撞顶栏。

**对抗 Review 与验证**

- **独立对抗复核**：独立只读审查员（`26ec9cc8`）两轮逐行复核：首轮指出 `1 P1 + 5 P2 + 5 代码 P3`（`ru`/`uk` 无门槛 `lang::detect` 绕过保护、全局乱码计数误否决他片、`rawNonGibberish` 计入单字刻度、`1401..1800` `minSplitH` 仍超 `2.2`、策略 2 未加权宽字导致混排长重合被拒、`noticeMaxHeight` 在 `top` 模式上溢撞顶栏）；全部修完补测后二轮指出 2 条 7–8 种字母图表伪字边界并立即补齐，最终签发 **`APPROVED`（`P0 = 0, P1 = 0, P2 = 0`）**。
- **验证证据**：
  - `swiftc -O`（`arm64` / `x86_64` `macos13.0`）零警告，双架构 `--selftest ok`；`npm run typecheck`、Vitest **32 文件 / 671 用例**、`npm run build`、`cargo test --locked` **440 用例**（含新增 2 条 Round 2 QC 回归测试，覆盖 3 组 `--capture` SIGBUS、1500×1400 真实文本、混排中+泰与 800×400 透明底）全绿。
  - 专项压测与全量 A/B 压测全过：6K RGBA 峰值 RSS `426.0 MB`（低于旧版 `499.6 MB`）；`3840×2800` `36/36`（`regions=1`）；5/5 `--capture` 右底选区 `rc=0`；17 张对抗画布 100% 通过（`large_2560x1440_with_charts` `10/10` 零乱码）；27 张既有夹具 `diffs = 0`（`11.98s → 11.83s`）。
- **回滚方式**：代码回滚执行 `git revert 5b6384d`（及对应文档提交，无数据迁移）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-ocr-missing-lines-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`（或使用装前备份 `SENSE-before-r2-qc-fix.app`）。

### 修复 · 2026-11-27（外部 QC 复核闭环） — 宽屏无栏缝 OCR 退化、CoreImage SIGBUS、小图误识、跨缝丢字及原文回显/告警边界修复

**背景**

- 针对上一笔提交（`d0152b2`）的外部 QC 审查报告（`qc_review_5bf44456.md`，含 **1 P0 + 5 P1 + 5 P2 + 4 P3**），逐条在真机 Apple Vision、Rust 单测与真实 `WKWebView` 渲染环境下复现核实并全量修复（代码提交 `a7dbc1d`）；同时修复自测及压测中额外暴露的 CoreImage `SIGBUS`（Signal 10）与双轮独立对抗复核发现的边界问题。

**改动内容**

1. **OCR 宽屏无栏缝防退化、防崩溃与补救精度全面重构**（`sense/src-tauri/tools/ocr.swift`）：
   - **`[P0-1]` `[P1-2]` 宽屏无栏缝保基线与高屏不截断**：`planOcrRegions` 对宽屏（`cw > 1800`）且无真实垂直空白栏缝的画面保留整图全宽单区基线（2K/3K/4K/5K 满宽内容召回率 100%，不产生宽矮横带触发 Vision 坍塌）；超长无栏缝宽屏按 `minBandH = max(1200, (cw * 5) / 11)` 与 `r.h / minBandH` 切分保证纵横比 `<= 2.2`，并放宽单栏最大带数上限至 `bandedOcrMaxRegions = 12`。
   - **`[P0-SIGBUS]` `[P2-5]` 紧密位图拷贝与透明底统一处理**：新增 `cgHasTransparentPixels`（支持 `orderDefault`/`order32Big` 与 macOS `BGRA` `order32Little` 字节序，全不透明 4K/5K/6K RGBA PNG `<0.2ms` 零拷贝直通）与 `materializeCrop`（拷贝至紧密排布 `CGContext`，消除 `CGImage.cropping(to:)` 在右栏带底边裁剪触发 CoreImage `SurfaceApplyPlaneBlock` `SIGBUS` 崩溃；`scale=1` 上限支持 6K `6016×3384` / `40MP`，`2×` 放大超 `6000px` 自动优雅回退 `1×`）；透明底 PNG 统一铺中灰 `(0.5, 0.5, 0.5)`，同时保住白字与黑字识别。
   - **`[P1-1]` `[P1-3]` `[P2-2]` `[P2-3]` `[P2-4]` `[P3-2]` `[P3-3]` 阶段二精确门控、密排补救与跨缝拼接**：
     - 阶段二补救严格门控在 `needsLargePartition && thirdPassAllowed`（`<= 1280×820` 小图及 `SENSE_OCR_PASSES=2` 彻底零开销跳过）；细化 `isLikelyGibberishRescue` 拦截柱状图伪字幻觉同时保护 `Cloud Build`、`Bestellliste`、`#ffffff`、纯数字/价格等正常文本；多区直出仅过滤不含数字的 1–2 字符纯标点噪点。
     - `horizontalTextValleys` 以局部相邻步跳变（`colorDistance > 26`，容忍表格竖线与渐变）区分密排多行段落（`valleys >= 2`）与连续照片，`buildRescueSlices` 按山谷切为 `<= 240px` 子片（上限 24）并在 `h < 280` 时 `2×` 放大；`recognizeImage` 开放 `allowBilingual = !usedAutomatic && !chosenIsChinese`，支持空阶段一或「英文横幅 + 漏检中文卡片」场景的阶段二双语/自动语言补救。
     - `findVerticalGutter` 返回 `[start, end)` 精准栏缝区间并将横向重叠严格钳在栏缝内；`findUncoveredTextClusters` 活跃表退役时先验淘汰短噪点再计入 512 槽位（集群上限 48，仅 `rawClusters.count > 24` 时按 `<= 180px` 打包防超限截断）；`mergeRegionLines` 保护置信度 `>= 0.3` 完整长行与交错非包含跨缝尾段（`isStaggeredHorizontalOverlap`）；`stitchHorizontalLines` 改用严格弱序 `(x, y, text)` 并加固三策略拼接（策略 1 校验单词边界距离、策略 2 限非多词英文/CJK 并重建全宽词框、策略 3 仅双方多词框时走几何拼接而 CJK 走中点按比例切分）。
     - 用 `OperationQueue(maxConcurrentOperationCount: 4)` 替换全局 GCD 队列 `DispatchSemaphore.wait` 杜绝线程池死锁；浅灰文字笔画阈值 `36 → 26`；修复 `trimMargins` 彩色顶栏导致左右边距误截；扩充 `--selftest` 覆盖全部新增边界逻辑。
2. **全 22 语种原文回显检测与语法级代码/命令判据**（`sense/src-tauri/src/capture/en_wrap.rs`、`sense/src-tauri/src/capture.rs`）：
   - **`[P1-4]`**：`ScriptHistogram` 新增 `latin` 字段；拉丁语种（`en` 及全部 11 种拉丁目标语）基于剥离技术词后的 `ordinary_tokens` 走 `lang::detect` 抓回显（若源文含 `>= 2` 非拉丁字符且译文已清零则放行，避免「中文 + 英文品牌名」译成法/德语误报）；中/日/韩等非拉丁目标语拦截「带 1–4 个残留目标语字但主体仍为英文原文」（如 `"口 A craft kit..."`、`"EGGKA 团队: A LEGO Friends..."`）绕过。
   - **`[P1-5]` `[P3-1]`**：修复 `US$ 30` 漏判；`is_technical_token` 补齐 `@handle`、多字符短参数 `-rf`、`->`/`>=`/`<=`、`ident(`；`looks_like_code_or_command` 改为语法级判据（支持 Rust 宏 `!`、`await`、赋值 `ident = ...`、`throw`/`raise`、严格版 `let`/`import`/`export`/`return`/`from`/`SQL`/CLI 参数检查，并豁免 `[1][2]` 引用与 `Open Settings -> Privacy -> Screen Recording.` UI 面包屑、`>= 60%` 普通词占比放行含 1 个技术词的自然句）；`all-caps` 停用词拆分仅切撇号，修正 `CRÈME BRÛLÉE NOËL CAFÉ` 与 `CHECK-IN SIGN-UP PLUG-IN ADD-ON`。
3. **覆盖层贴底悬浮工具条与错误告警条防遮挡**（`sense/src/features/capture/TranslateOverlay.tsx`、`TranslateOverlay.runtime.test.tsx`）：
   - **`[P2-1]`**：新增 `toolbarInvadesChromeBottom` 与 `noticeBottomOffset`，当悬浮工具条停靠在截图底内侧（`inside-bottom`）或二级属性条向上展开时，自动将底部告警胶囊（`data-testid="capture-notice"`）抬升至工具条/属性条上方并保持 8px 净间距，补齐运行时回归单测。

**对抗 Review 与验证**

- **独立对抗复核**：由独立只读审查员（`07ebf049`）执行两轮对抗复核：首轮回报 `P0=0, P1=4, P2=4, P3=2`（`isLikelyGibberishRescue` 误杀正常短词与德语/CSS/数字、跨缝 `<342px` 短尾段被吞、英文顶栏锁死中文卡片补救、6K RGBA 超限、三策略拼接词框与字符误拼、UI 面包屑与少词自然句误判、中文+英文品牌名译法语误报、散行打包时机）；全部逐条修复补测后，二轮复核确认 **`P0 = 0, P1 = 0, P2 = 0, P3 = 2`** 放行，并在提交前顺手补齐 `[R2-P3-1]` `byteOrder32Little` 字节序适配。
- **验证证据**：
  - `swiftc -O -target arm64-apple-macos13.0` / `x86_64-apple-macos13.0` 双架构零警告通过，`vtool` 确认 `minos 13.0`，`otool -L` 无 `SystemConfiguration`，双架构 `--selftest ok`；`npm run typecheck`、Vitest **32 文件 / 670 用例**、`npm run build`、`cargo test --locked` **438 用例**（含新增 5 张 QC 对抗画布真 Vision 回归测试 `real_ocr_qc_adversarial_canvases_zero_regression_and_full_recall`）全绿。
  - 与修复前备份（`SENSE-before-ocr-missing-lines-fix.app`）全量 A/B 压测：17 张全宽/超宽/暗色/双栏/图表/透明底/密排画布 100% 召回且零图表乱码、零退化（`fw_3840x2160_18px` 28/28、`fw_3024x1964_16px` 26/26、`fw_5120x2880_22px` 30/30、`fw_3840x2160_zh_18px` 20/20、`wide_3840x780_notrim_15px` 14/14、`wide_3840x780_zh_15px` 10/10、`stage2_265x256_drop` 16/16、`small_1100x750_with_charts` 6/6 且 `rescued=0`、`large_2560x1440_with_charts` 10/10 零乱码、透明底黑+白字 4/4）；27 张既有夹具 **0 差异**（总耗时 19.43s → 19.52s）。
  - 真 `WKWebView` 实拍截图验收：`inside-bottom` 默认态 `notice bottom=700 vs toolbar top=708`（8px 净距）、二级属性条展开态 `notice bottom=663 vs subbar top=671`（8px 净距），零遮挡。
- **回滚方式**：代码回滚执行 `git revert a7dbc1d`（及对应文档提交，无数据迁移）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-ocr-missing-lines-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`（或回退至装前备份 `SENSE-before-qc-remediation.app`）。

### 修复 · 2026-11-27 — 截屏翻译结果残缺 / 大片英文未被翻译（大图 Vision 静默漏行 + 模型原样回显无重试无提示）

**背景与根因**

- 用户实测发现截屏翻译结果时常残缺、整片英文原文留在图上未译成中文，且界面无任何报错或虚线提示。结合用户对照截图与本机 Apple Vision（`VNRecognizeTextRequestRevision3`）复现，定位到两个叠加根因：
  1. **主因（OCR 漏行）**：Apple Vision 对整图做内部下采样；当用户通过窗口自动预选或大范围框选截取整窗画面（`> 1280×820`，如 1080p / 1440p / Retina / 4K / 5K）时，即使 `minimumTextHeight = 0`，清晰正文仍被大面积静默漏检（实测 2560×1440 漏 9/28 行，3840×2160 英文漏 26/28 行、中文漏 7/10 行），且保留下来的断行因缺失邻行无法合并成整句。
  2. **次因（原文回显静默吞掉）**：翻译协议仅校验编号缺失/空串/冲突，模型偶发将英文或外文正文原样照抄（或去掉行首项目符号/改弯引号/微调末尾标点）返回时，`protocol.rs` 直接当成 `Slot::Ok` 接受且零重试，`capture.rs` 标记为 `unchanged = true, translated = true`，前端覆盖层按「合法原样保留」直接跳过重画且不显示虚线或提示条，违背 `MAINTENANCE_RULES.md §2.2` 红线 4（不许假装成功）。

**改动内容**

1. **两阶段内容感知 OCR 分带 + 像素漏检补救**（`sense/src-tauri/tools/ocr.swift`）：
   - **阶段一（内容感知分带）**：`<= 1280×820` 选区走原有单区直出，零额外耗时并与全部 27 张既有夹具输出逐字段一致；超过 `1280×820` 时先构建一次 `Raster`，经 `trimMargins`（逐像素 `step=1` 裁纯色边距，保留 32px 安全留白，不裁贴边 1px 笔画）→ `findVerticalGutter`（仅在宽 >1400px 且存在 `>= 24px` 真正空白栏缝且两侧均有可见内容时最多拆 3 栏，带 `±48px` 共 `96px` 水平重叠，按列众数背景色偏离拒绝 1× 细字与实心粗块）→ 重叠横带切分（`targetH = 540/640`，上下各重叠 `64px` 共 `128px`，总区数封顶 12、共享 `DispatchSemaphore(value: 4)` 限并发）。跨区经 `mergeRegionLines` 丢弃切边残片、按单元素离散桶严格弱序 `(safe, strongConf>=0.5, widthBucket, confBucket, owner)` 优先保留完整行并按重叠去重（防高置信短片段吞掉完整长行）；同时修正 `canPreflightAutomatic` 避开分带选区，避免 `1400×160` 等扁长 `<= 0.25MP` 外文图跳过第三遍自动语言识别；`pickRecognitionChoice` / `chooseRecognitionChoice` 显式返回 `pickedChinese`；`runVisionPass` 透传底层 Vision `Error`。
   - **阶段二（未覆盖文字集群补救）**：`findUncoveredTextClusters`（线性扫描活跃表 + 512 上限，过滤大型方形高纹理配图、优先条状正文，最多 6 个集群）与 `rescueMissedLines` 仅用已选定的识别语言对未覆盖高对比度笔画行做定向裁剪识别（矮条自动铺白底 2× 放大映射回全图与逐词框），受 15s/20s 时间预算保护与质量门槛过滤；`SENSE_OCR_TRACE=1` 额外打印 `regions=` 与 `rescued=`。
   - **自检扩充**：`sense-ocr --selftest` 新增 `trimMargins`（含 `pad=0` 与奇数位 1px 细笔）、`findVerticalGutter`（96px 重叠、单栏右留白拒拆、12px 实心横条拒切）、`planOcrRegions`、`mergeRegionLines`（含 `conf=1.0` 短片段 vs `conf=0.5` 完整长行）、`chooseRecognitionChoice`、`findUncoveredTextClusters`（含方形配图排除）与 `upscaleCGImage` 自检。
2. **原文回显自动定向重试与可见告警**（`sense/src-tauri/src/capture/en_wrap.rs`、`protocol.rs`、`capture.rs`）：
   - `en_wrap.rs` 暴露单字停用词辅助 `is_prose_stop_word`（仅用于已过滤技术词后的普通词，防止 URL `.me`/`.in` 或参数 `-i` 泄漏）。
   - `protocol.rs` 新增 `Why::Untranslated`（「模型原样返回了原文，没有翻译」）与 `translate_all_streaming_checked`：首轮发现明显应译却原样回显的正文块时，仅重发那几个编号补问 1 次；补问译出即自动治愈，重试后仍照抄则保留原文、用虚线下划线标出并弹出底部提示条。
   - `capture.rs` 新增 `looks_like_echo`（容忍掉圆点、弯直引号转换、末尾标点微调与极少字符 OCR 纠偏）、专用 `looks_like_code_or_command`（排除 JS/TS/Py/Rust/SQL/CLI 且不误杀 `$20–$30`、`;`、`# 标题`、`> 引用`、`https://` 句子与全大写 UI 提示）、`TITLE_MINOR_WORDS`（放行 `"The Lord of the Rings"` / `"Microsoft Office for the Web"` 等 Title Case 专名）及译文本身脚本检查 `dst_hist`（避免含大量英文专词的已译完句子被误判）；流式预览同步过滤未译回显；`done` 与 `retranslate` 日志补打 `unchanged={}`。`capture_system_prompt()` 与 `SENSE-v1.0/spec/` 零改动。

**影响面、对抗 Review 与验证**

- **影响面**：仅改动 `sense/src-tauri/tools/ocr.swift`、`capture/en_wrap.rs`、`capture/protocol.rs`、`capture.rs`；不涉及前端、Keychain、`SENSE-v1.0/spec/` 或提示词契约。小图（`<= 1280×820`）单区直出，27 张既有夹具输出与二遍基准 100% 一致；大图识别耗时实测约 1.1–2.7s（含双遍/多区）。
- **独立对抗 Review**：独立只读审查员（`89462647`）三轮对抗审查：首轮回报 `P0=0, P1=6, P2=4, P3=4`（扁长 `<=0.25MP` 图跳过第三遍、`findVerticalGutter` 零重叠与细字/实心块误切、`mergeRegionLines` 短片段压制完整行、`chosenIsChinese` 相等反推失真、标点/圆点绕过与代码/SQL/Title Case 误报、`O(N³)` 集群合并与配图抢槽、1px 跳扫与测试覆盖缺口）；逐条修复后二轮检出 `capture.rs` 新引入 `P0=0, P1=1, P2=3, P3=0`（非中文目标分支未看 `dst_hist`、`//` 误杀 `https://`、裸大写 SQL 动词误杀全大写 UI 句、`lang::detect` 扫原始路径）；全部修复补测后三轮复核确认 **`P0 = 0, P1 = 0, P2 = 0, P3 = 0`** 放行。
- **验证证据**：
  - `swiftc -O -target x86_64-apple-macos13.0` 与 `arm64-apple-macos13.0`（`minos 13.0`）双架构零警告通过；`sense-ocr --selftest` 通过；`cargo test --locked` **437 用例**（含全部 27 张旧夹具、2560×1440 英文坐标/词框/颜色精度、3840×2160 4K 中文、1400×160 日文自动语言回归及 `Why::Untranslated` 单测）、`cargo build --locked`、`npm run typecheck`、Vitest **32 文件 / 669 用例**、`npm run build` 全绿。
  - 实测用户原图及各分辨率带边框整窗合成图召回率：`origEn-916×1024` **29/29**（1.26s）、`1920×1080` **29/29**（1.36s，原 25/28）、`2560×1440` **29/29**（1.52s，原 19/28）、`3024×1964` **29/29**（1.73s，原 26/28）、`3840×2160` 英文 **29/29**（1.54s，原 2/28，分带+补救 3 行）、`5120×2880` **29/29**（1.77s）、`3840×2160` 双栏 **58/58**（2.70s，0 重复）、`3840×2160` 中文 **10/10**（1.13s，原 3/10）。
  - 真实 `sense` 二进制（`SENSE_DEV_CAPTURE_PNG` 跑用户原图 + 隔离 `HOME` + 本地 mock 网关）：29 行稳定合并为 23 块；首轮故意回显 3 块（含原文、丢圆点、弯引号）仅定向补问 `[1, 5, 16]` 后治愈为 `translated=23 failed=0`；补问仍回显 2 块时准确落入 `failed=2 translated=21 unchanged=0 notice="有 2 块没能译出：模型原样返回了原文，没有翻译。那几块仍是原文，用虚线下划线标出。"`。
- **回滚方式**：代码回滚执行 `git revert d0152b2`（及对应文档提交，无数据迁移）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-ocr-missing-lines-fix.app /Applications/SENSE.app && open /Applications/SENSE.app`。

## [0.1.3] - 2026-11-22

### 发布准备 · 2026-11-22 — 升级版本号至 `0.1.3`、合并推送 `origin/main` 与双架构更新包构建验签

- 鉴于 GitHub Releases 已发布 `v0.1.2`（Latest）且应用内自动更新器要求版本号严格递增，统一将 `sense/src-tauri/tauri.conf.json`、`sense/package.json`、`sense/package-lock.json`、`sense/src-tauri/Cargo.toml`、`sense/src-tauri/Cargo.lock` 五处版本号由 `0.1.2` 升级至 `0.1.3`（`e807906`）。
- 经负责人单次授权（「合并到 main、推送至 GitHub 或准备新版本更新包」），将 `redesign_app_icon`（含新图标资产 `252107b`、图标文档 `e23cdb7`、版本升级 `e807906` 及本次发布文档）无 `--force` 快进合入本地 `main` 并快进推送至 GitHub `origin/main`；备份旧版至 `~/cpcsoft/SENSE-app-backups/SENSE-before-v0.1.3.app` 后通过 `./tools/install-app.sh` 重装本机 `/Applications/SENSE.app`（`0.1.3`，`SENSE Dev` 签名）；在干净 worktree 清空 `src-tauri/binaries/` 后运行 `./tools/release.sh --notes-file dist-release/notes-v0.1.3.md` 完成 Apple 芯片（`aarch64`）与 Intel（`x86_64`）双架构打包、`SENSE Dev` 代码签名、更新私钥绑定版本签名以及内嵌公钥 `latest.json` 验签（保留 `--publish` 供负责人在交互终端输入 `yes` 发布 GitHub Release `v0.1.3`）。

### 变更 · 2026-11-22 — 重设计 SENSE 应用图标为「折光之 S」并补全全分辨率资源

**背景与改动**

- 原图标沿用 Tauri 2 默认双环模板，且 `sense/src-tauri/icons/icon.icns` 仅内嵌单张 `512×512`，缺少 Retina 多档与小尺寸清晰度优化。经负责人从三套未来极简方案中选定**方案 A · 折光之 S（Obsidian Prism）**后，完成全套图标重构与替换（代码提交 `252107b`）：
  1. **源码与可复现脚本**（`sense/tools/generate-icons.py`、`sense/src-tauri/icons/icon.svg`）：以 `generate-icons.py` 为唯一几何与配色真相源（`icon.svg` 为其生成的 1024×1024 矢量副本），按 macOS 连续曲率圆角规范（`824×824 / 1024×1024`，`r=185.4, smoothing=0.6`）绘制深曜石玻璃基底（`#1B1B24 → #07070B`）与珍珠白/品牌朱砂橙（`#FF9C7B → #DF3110`）欧几里得双弧折光 S 徽标；全部产物先于临时目录生成校验再原子替换落盘。
  2. **全分辨率资产补齐**（`sense/src-tauri/icons/`）：重建 `icon.icns`（16px–512px@2x 共 10 档，由系统 `iconutil` 封装）、`icon.ico`（16/24/32/48/64/128/256 共 7 档 PNG-in-ICO RGBA）及全部 14 份 8-bit RGBA PNG（消除旧索引色 `P` 格式）；其中 `<= 32px` 尺寸采用专属光学微调 SVG（略宽折光缝 `slit_half=21` 与加粗笔画）由 Inkscape 原生矢量导出，确保 1x 屏幕、Finder 列表与 Spotlight 边缘锐利且无 Lanczos 负旁瓣残值。
  3. **工作区卫生**（`sense/.gitignore`）：补充 `__pycache__/` 与 `*.py[cod]`，避免运行工具脚本产生 Python 字节码污染工作区或触发 `release.sh` 干净树检查失败。
- **影响面**：仅变更应用图标资源、图标生成脚本与 `.gitignore`；不涉及 Rust/前端业务逻辑、`tauri.conf.json`、`SENSE-v1.0/spec/` 或用户数据。`icon.svg` 不在 `tauri.conf.json` 的 `bundle.icon` 中，不会打入 `SENSE.app`；完整 10 档 Retina `icon.icns` 体积为 ~1.09 MiB（旧单层为 98 KB），应用包净增约 ~1 MiB。

**验证与对抗 Review**

- 独立对抗 QC 审查员（`cc97c90d`）两轮只读复核：首轮回报 `P0 = 0 / P1 = 1 / P2 = 2 / P3 = 6`（工作区遗留 `sense/tools/__pycache__/`、`render_svg_png` 吞掉 Inkscape `stderr`、非原子覆盖写盘与 docstring 口径、CoreSVG 滤镜区微裁及小尺寸 Lanczos 负旁瓣）；逐条修复并复核后，二轮确认 **`P0 = 0 / P1 = 0 / P2 = 0`** 放行。
- 自动化与实测校验：`npm run typecheck`、Vitest **32 文件 / 669 用例**、`npm run build`、`cargo test --locked` **434 用例**全绿；`iconutil` 10 档解包、Pillow 7 档 ICO 像素对拍、WebKit/CoreSVG `qlmanage` 滤镜零裁切对照、AppKit `NSImage` 实测渲染及本机 `/Applications/SENSE.app` 重装验收均通过。
- **回滚方式**：代码回滚可执行 `git revert 252107b`（及对应文档提交）；本机已安装应用退出 SENSE 后执行 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-icon-redesign.app /Applications/SENSE.app && open /Applications/SENSE.app`（无数据迁移）。

## [0.1.2] - 2026-11-15

### 发布准备 · 2026-11-15 — 二次同步 `origin/main` 与 `v0.1.2` 终版双架构更新包构建验签

- 经负责人复核验收通过并单次授权，将 `main`（`e832f34..HEAD`，含覆盖层原生 `Reload` 右键菜单拦截与留白起笔修复 `eea4330`、已输入文字拖拽平移/字号缩放与矩形椭圆 8 控制点缩放 `3d890ee`、以及方案 A 连续多色批注/副键控制点防冒泡/多行大字所见即所得裁剪/贴边控制点内钳 QC 闭环 `f8fa0b0`）无 `--force` 快进推送至 GitHub `origin/main`，核验本机 `/Applications/SENSE.app`（`0.1.2`）已签名运行，并在推送后的干净提交上经 `./tools/release.sh --notes-file dist-release/notes-v0.1.2.md`（清空旧 OCR sidecar 缓存后现编双芯片 `macos13.0`）完成 Apple 芯片（`aarch64`）与 Intel（`x86_64`）双架构更新包打包、`SENSE Dev` 代码签名、更新私钥绑定版本签名以及内嵌公钥 `latest.json` 验签（保留 `--publish` 供负责人在交互终端输入 `yes` 创建 GitHub Release `v0.1.2`）。

### 修复 · 2026-11-15 — 截屏批注 QC 复核问题闭环（连续多色批注防误改、关工具清残留、副键拖控制点防冒泡、多行大字所见即所得与贴边手柄防削半）

**问题解决**

1. **`[P1-1]` 同工具连续换色/换粗细/换字号不再篡改上一条已落笔批注，关闭当前工具立即清除残留控制点与属性条**（`sense/src/features/capture/TranslateOverlay.tsx`）：
   - 按负责人选定的**方案 A**（与钉钉/微信截图一致）：`finishDraft`（画完矩形/椭圆）与 `flushTextDraft`（回车或点击别处提交文字）落笔后不再自动将刚完成的批注置为 `selectedAnnotationId`，方便在同一工具下直接点选新颜色、新粗细或新字号连续绘制下一处对比批注；需要调整某一处已有批注的尺寸、位置或样式时，点一下或直接按住其边框/文字热区即一步选中。
   - `handleSelectTool` 在再次点击已高亮的工具按钮主动退出工具态（`tool === "none"`）或切换工具时同步清空 `selectedAnnotationId`，使 8/4 缩放控制点与二级属性条立即收起，不再滞留屏幕。
2. **`[P1-2]` Magic Mouse / 触控板副键（`button === 2`）拖拽缩放控制点或描边热区正常生效且绝不衍生重叠新框**（`TranslateOverlay.tsx`）：
   - 将 `handleTransformMouseDown` 与 `beginAnnotationTransform` 的按键准入统一为 `(button === 0 && !ctrlKey) || button === 2`（与绘图起笔手势一致），并在函数入口无条件调用 `event.stopPropagation()`（含 `ctrl+click` / 中键等拒绝分支），根治副键拖拽控制点无响应且冒泡至底层 `<svg>` 重叠拉出第 2 个矩形的问题。
3. **`[P1-3]` 多行文字放大预览与 Retina PNG 导出 100% 所见即所得**（`TranslateOverlay.tsx`、`captureAnnotations.ts`）：
   - `<svg>` 新增 `<defs><clipPath id="capture-stage-clip"><rect x={0} y={0} width={stageRect.w} height={stageRect.h} /></clipPath></defs>` 包裹全部批注与草稿渲染层 `<g data-testid="capture-annotations-clipped">`，仅让命中热区与 `<g data-testid="annotation-selection-gizmo">` 置于裁剪组之外，彻底消除文字突破截图底边压在悬浮工具条上而导出图片被静默腰斩的视觉落差。
   - `applyTextAnnotationFontSize` 与 `resizeTextAnnotationFontSize`（四角 `nw`/`ne`/`se`/`sw`）在放大多行文字时按 `stageHeight` 动态封顶最大可容纳字号（顶底同时触边时停止继续放大，缩小字号始终放行，初始已超高文本点 `A+` 不反常缩小）。
4. **`[P2-1]`、`[P2-2]` 与 `[P2-3]` 边界体验与本地更新包刷新**（`captureAnnotations.ts`、`TranslateOverlay.tsx`、`sense/dist-release/`）：
   - 修改已选中的单个批注（四角缩放文字字号、`A-`/`A+`、`细/中/粗`、换色）仅作用于该选中对象本身，不再覆写后续新建工具的全局默认字号 `textFontSize`、线宽 `activeSize` 与颜色 `activeColor`；`computeTextBoxLayout` 在 `fontSize > 24` 时按 `measureFn("输入文字", fontSize)` 自适应向左借宽，消除 `62px` 大字在画布右侧 `110px` 内起笔被挤成单字竖列及回车跳变。
   - `clampGizmoHandleCenter` 将选中态 `8×8` 控制点钳在窗口可视内侧 `[4 - stageRect.x, effectiveViewW - 4 - stageRect.x] × [4 - stageRect.y, viewH - 4 - stageRect.y]`，修复 `image_rect.y === 0` 贴顶边时 `nw`/`n`/`ne` 控制点被根容器 `overflow-hidden` 削掉一半的问题。
   - 同步更新 `sense/dist-release/notes-v0.1.2.md` 并重跑本地 `./tools/release.sh`（不带 `--publish`），替换 `sense/dist-release/` 下旧归档产物。

**验证与 QC 审查**

- 独立软件产品 QC 代码审查员（`01300a53`）逐行对抗审查确认：**`P0 = 0, P1 = 0, P2 = 0, P3 = 0`**。
- 全量自动化套件通过：`npm run typecheck`、Vitest **32 文件 / 669 用例**、`npm run build`、`cargo test --locked` **434 用例**；本机 `/Applications/SENSE.app` 重装、本地双架构更新包重签验签及真机 `NSWindow + WKWebView` 对抗场景画面验收全通过。
- **回滚方式**：`git revert f8fa0b0` 并重装备份 `~/cpcsoft/SENSE-app-backups/SENSE-before-annotation-qc-fix.app`（无数据迁移）。

### 新增 · 2026-11-15 — 已输入文字拖拽移动与字号调节、矩形与椭圆框定区域边框尺寸缩放及平移

**新增功能与交互优化**

1. **已输入文字（`kind === "text"`）自由拖拽移动与字号缩放（`12px..72px`）**：
   - **拖拽平移与边缘重排**（`sense/src/features/capture/captureAnnotations.ts`、`TranslateOverlay.tsx`）：点击或按住已提交文字即可选中并在画布 `[0..stageW] × [0..stageH]` 内任意拖拽移动位置；贴近右缘平移时保持当前文本块宽度防挤压成单字竖列，将原本因靠近右缘自动折行的多行文字往左拖向宽敞区域时自动按新可用宽度展开重排。
   - **双通道字号调节**（`CaptureToolbar.tsx`、`TranslateOverlay.tsx`、`captureAnnotations.ts`）：选中已输入文字后，既可直接拖拽文字虚线选中框四角控制点（`nw`、`ne`、`se`、`sw`）按对角距离无级缩放字号（`12px..72px`），也可在二级属性条点击 `A-`（`减小字号`）/ `{fontSize}px` / `A+`（`增大字号`，步进 `±2px`）或 `细 (14px)` / `中 (18px)` / `粗 (24px)` 档位及 6 色圆点实时调整字号与颜色；正在输入中的 `<textarea>` 文字草稿同样支持点击 `A-` / `A+` / 档位实时调字号且保持输入焦点不丢失。
2. **已框定矩形与椭圆（`kind === "rect" | "ellipse"`）8 控制点边框尺寸调节与描边平移**：
   - 点选任意已绘制的矩形或椭圆边框，即显示带 **8 个缩放控制点**（四角 `nw`、`ne`、`se`、`sw` 双向缩放 + 四边中点 `n`、`e`、`s`、`w` 单边拉伸）的选中框，支持自由放大或缩小框定区域范围（带画布四边钳位与最小宽高 `8px` 防翻转坍缩保护），并可随时更换边框颜色与粗细。
   - 矩形与椭圆命中热区采用描边拾取（`pointerEvents="stroke"`，透明热区线宽 `>= 12px`），按住边框可整体平移，同时**保持框内中心区域点击透传**——用户仍可在已框定的矩形/椭圆内部直接点击输入文字说明或嵌套绘制子框。
3. **多步变换历史撤销、工具默认态隔离、分层 `Esc` 与 Retina PNG 导出**：
   - 引入 `undoStackRef` 多步快照栈：移动位置、缩放边框、调节字号与修改颜色/粗细均入栈，支持点击「撤销」或按 `⌘Z` 逐级回退；纯点击选中（零位移）不产生冗余撤销步；拖拽中途按 `Esc` 或 `⌘Z` 仅取消当前正在进行的移动/缩放并还原至拖拽前状态。
   - 彻底隔离图形默认线宽（`activeSize`）与新建文字默认字号（`textFontSize`），点选或平移旧文字批注不篡改后续新建工具默认值；有批注处于选中态时按第一次 `Esc` 先取消选中框，再按一次才关闭覆盖层；极窄视口（`< 368px`）文字属性条折双行时由 `ResizeObserver` 实测高度驱动向上避让并收起行首冗余分隔线。
   - `captureExport.ts` 精确按平移后坐标、缩放后宽高及自定义字号合成「保存带标注原图」与「保存翻译后图片」（Retina 分辨率），导出画面不含选中虚线框与控制手柄。

**验证与 QC 审查**

- 独立软件产品 QC 代码审查员（`01300a53`）两轮对抗审查：首轮回报 **`P0 = 0, P1 = 0, P2 = 1, P3 = 2`**（指出图形默认线宽 `activeSize` 与文字默认字号 `textFontSize` 串扰、批注选中态 `Esc` 直接关窗缺清选层级、以及 `< 368px` 极窄视口文字属性条双行高度与分隔线细节）；全部修复并补齐单测后二轮复核确认 **`P0 = 0, P1 = 0, P2 = 0, P3 = 0`**。
- 全量自动化套件通过：`npm run typecheck`、Vitest **32 文件 / 667 用例**、`npm run build`、`cargo test --locked` **434 用例**；真机 `NSWindow + WKWebView`（矩形 8 控制点缩放与描边平移、椭圆尺寸缩放、框内点击输入文字并拖拽移动位置 + 四角手柄/`A+` 放大字号、`撤销` 逐级还原及 Retina PNG 导出）画面验收全通过。
- **回滚方式**：`git revert 3d890ee` 并重装备份 `~/cpcsoft/SENSE-app-backups/SENSE-before-annotation-transform.app`（无数据迁移）。

### 修复 · 2026-11-15 — 截屏矩形等标注框选弹出原生 Reload 菜单中断与留白边缘起笔死区修复

**问题解决**

1. **`[P1]` 选中矩形等标注工具框选时频繁弹出 macOS `WKWebView` 原生暗色胶囊 `[ ↻ Reload ]` 右键菜单，打断框选甚至重载覆盖层**：
   - **真机日志与实操根因**：核查本机 `capture.log`（`gen=7` 在无重译操作下出现两次 `overlay fetched gen=7 rev=1 stage=Done`）并用原生 `NSWindow + WKWebView` 复现确认——此前覆盖层未拦截 `contextmenu` 事件。当用户在 Magic Mouse 右半侧搭放手指按下拖动、MacBook 触控板双指按压拖拽（触发 `button = 2` 副键按下）或误触 `Control` 点击，以及右键点到译文文字或工具条时，`WKWebView` 原生弹出 `[ ↻ Reload ]`（`WKMenuItemIdentifierReload`）与 `Look Up` 菜单，立刻切入 AppKit `NSEventTrackingRunLoopMode` 模态循环中断拖拽；若松手落在该胶囊上更会直接重载 WebView 页面，清空已画标注。
   - **修复**：在 `TranslateOverlay.tsx`（`window` 捕获阶段、`rootElRef`、`<svg>`、`capture-annotation-backdrop`）与 `CaptureToolbar.tsx` 全链路拦截非文字输入框的 `contextmenu` 默认行为（仅对 `<textarea data-testid="annotation-text-input">` 放行原生剪切/复制/粘贴菜单），根节点同步加 `select-none` 与非输入框 `onDragStart` 拦截；同时对图形拖拽工具（`矩形`、`椭圆`、`箭头`、`画笔`）兼容主键与副键（`button === 0 || button === 2` 及 `ctrlKey`）起笔并保持 `文字` 工具仅响应纯左键（`button === 0 && !ctrlKey`）。
2. **`[P1]` 窄截图四周透明留白起笔死区、穿透竞态与未激活窗口首击吞事件**：
   - **根因**：标准覆盖窗最小宽 `640pt`，而日常窄截图（如 `capture.log` 中 `284..512px` 选区）居中后左右存在 `64..178px` 透明留白。此前仅 `image_rect` 内的 `<svg>` 接收指针事件并计入 `hit_rects`；用户习惯从截图边缘外侧几像素起笔拉框包住贴边文字时，既落在 `<svg>` 外无响应，又被 Rust `25ms` 轮询 `set_ignore_cursor_events(true)` 判定为穿透区直点底层桌面导致覆盖窗失焦。
   - **修复**：当 `activeTool !== "none"` 时挂载全窗口捕获层 `<div data-testid="capture-annotation-backdrop" data-hit-rect="true">`（并在 DOM 首帧尚未量出节点时将 `setCaptureHitRects` 兜底扩至整窗 `{ x: 0, y: 0, w: effectiveViewW, h: viewH }`），从任意透明留白处按下即可顺滑向画面内钳位拉框（`clamp(0..stageW, 0..stageH)`）；取消选中工具回到 `activeTool === "none"` 后立即卸载该层，100% 恢复透明留白桌面穿透；在 `text` 工具且下拉弹层打开时点击留白仅收起弹层而不误生贴边空输入框。同时 `sense/src-tauri/src/capture.rs` `open_overlay_window` 启用 `.accept_first_mouse(true)`，并在切换任意标注工具时主动调用 `ensureOverlayWindowFocused()`，消除首击激活吞事件。
3. **`[P2]` 越出画布/窗口松手、`setPointerCapture` 抛错 `< 1` 帧间隙、多指误触与拖拽中途 `Esc`/`⌘Z` 收尾加固**：
   - 新增同步 `draftAnnotationRef` 与 `activePointerIdRef`，并在图形工具激活期间常驻 `window` 捕获期监听（`pointermove`、`mousemove`、`pointerup`、`mouseup`、`pointercancel`、`blur`）及根节点冒泡兜底：即使 `setPointerCapture` 抛错且同帧 `< 1 frame` 内松手、拖出 `NSWindow` 外松手或中途切窗 `blur`，均零丢失精确落盘且幂等只提交一次；过滤非活跃 `pointerId` 防触控板多指跳框；`pointercancel` 安全丢弃半成品而不被 `(0, 0)` 默认坐标污染；拖拽中途按 `Esc`、点「撤销」或按 `⌘Z` 仅取消当前正在拉的半成品框，不误关覆盖窗也不误删历史标注。

**验证与 QC 审查**

- 独立软件产品 QC 代码审查员（`01300a53`）两轮对抗审查：首轮回报 **`P0 = 0, P1 = 0, P2 = 1, P3 = 2`**（指出 `setPointerCapture` 抛错后被动 `useEffect` 存在 `< 1` 帧监听空窗、`<textarea>` 选区拖拽豁免与 `text` 模式弹层留白点击收起、以及 `< 1` 帧松手/`⌘Z`/真 DOM `data-hit-rect` 单测加固）；全部修复后二轮复核确认 **`P0 = 0, P1 = 0, P2 = 0`**。
- 全量自动化套件通过：`npm run typecheck`、Vitest **32 文件 / 663 用例**、`npm run build`、`cargo test --locked` **434 用例**；真机 `NSWindow + WKWebView`（右键/`Ctrl+左键`/译文块右键/工具条右键零弹出 `[ ↻ Reload ]`、Magic Mouse/触控板 `button=2` 副键拖框、窄截图留白 `x=90 < 113` 跨边拉框钳位落盘、`<textarea>` 右键保留原生编辑菜单及 Retina PNG 导出）实操画面验收全通过。
- **回滚方式**：`git revert eea4330` 并重装备份 `~/cpcsoft/SENSE-app-backups/SENSE-before-rect-reload-fix.app`（无数据迁移）。

### 发布准备 · 2026-11-15 — 同步 `origin/main` 与 `v0.1.2` 双架构更新包构建验签

- 经负责人复核验收通过并单次授权，将 `main`（`d7dd735..HEAD`，含 `0.1.2` 升级 `f449661` 及全部截屏交互/布局修复）无 `--force` 快进推送至 GitHub `origin/main`，确认本机 `/Applications/SENSE.app`（`0.1.2`）已签名运行，并经 `./tools/release.sh --notes-file dist-release/notes-v0.1.2.md`（清空旧 OCR sidecar 缓存后现编双芯片 `macos13.0`）完成 Apple 芯片（`aarch64`）与 Intel（`x86_64`）双架构更新包打包、`SENSE Dev` 代码签名、更新私钥绑定版本签名以及内嵌公钥 `latest.json` 验签（保留 `--publish` 供负责人在交互终端输入 `yes` 发布 GitHub Release `v0.1.2`）。

### 修复 · 2026-11-14 — 三次真机 QC 复核闭环：Dock 正上方矮选区下拉弹层防越窗截断、底边超 5 行文字批注零跳变

**问题解决**

1. **`[P1]` 在 macOS Dock 正上方截取单行/按钮矮选区（`space_below = 96..185pt`，窄屏 `128..217pt`）时，点开 `存为图片 ▾` 与 `译为 … ▾` 被 `NSWindow` 底边硬截断**：
   - **根因**：此前 `compute_capture_window_frame` 只要 `space_below >= toolbar_reserve`（`96pt` / 窄屏 `128pt`）就固定取 `win_y = sel_y, image_y = 0, win_h = sel_h + bottom_pad`（如 `1440×900` 上 `y = 774, h = 30` 仅生成 `126px` 矮窗，上方 `774pt` 空白 `0pt` 不借）；同时 `TranslateOverlay.tsx` 中 `popoverUp` 因 `spaceAboveBar (38) < spaceBelowBar (48)` 保持 `false` 向下展开，且 `popoverMaxHeight` 硬锁死最小下限 `Math.max(108, ...)`，导致 2/3 项保存菜单（`保存翻译后图片`）与目标语种网格直接冲出 `NSWindow` 底边无法点击。
   - **双层防裁切修复**：
     - `sense/src-tauri/src/capture.rs` 新增 `POPOVER_COMFORT_SPACE = 196.0` 与 `POPOVER_ABOVE_TARGET = 202.0`（窄屏 `< 616px` `extra_small = 300.0`）：当 `space_below >= toolbar_reserve` 但下方余量不足以完整展开下拉菜单（`bottom_pad < bar_h_est + 8.0 + POPOVER_COMFORT_SPACE`）且 `image_h < 202.0` 时，自动向选区上方借用透明空间（带 `menu_bar_guard` 避开主屏顶部 `38pt` 菜单栏夹紧带）使 `image_y + image_h >= 202.0`——既保持 `win_y + image_y == sel_y` 桌面原位像素零偏移、主工具条与二级属性条仍在选区下方不遮挡截图、上方借用透明区默认 100% 鼠标穿透，又使点开 `存为图片 ▾` / `译为 … ▾` 时 `spaceAboveBar >= 210px` 自动触发 `popoverUp = true` 完整向上展开（高度 `>= 200px`）。
     - `sense/src/features/capture/TranslateOverlay.tsx` 移除无视真实视口余量的 `Math.max(108, ...)` 硬下限，改为按真实边缘可用空间 `Math.max(24, Math.floor((popoverUp ? spaceAboveBar : spaceBelowBar) - 10))` 动态限高，确保极端矮物理屏幕（上方无可借空间）下菜单亦始终留在 `NSWindow` 内并通过 `overflow-y-auto` 内部滚动点选。
2. **`[P3]` 画布底边输入超过 5 行文字批注时，输入态 `<textarea>` 与回车确认后 `<svg>` 存在约 `41px` 纵向跳变**：
   - `sense/src/features/capture/captureAnnotations.ts` `computeTextBoxLayout` 将 `rows` 由硬封顶 `5` 行改为按舞台可容纳最大行数 `maxVisibleRows`（上限 `12` 行）动态展开，并按总文本高度 `Math.min(safeH, wrappedLines.length * lineHeight + TEXT_DRAFT_PAD_Y * 2)` 实时上推 `top`，使底边 `> 5` 行文字在输入期间即可完整浏览且与回车落盘后的 SVG `<tspan>` 首行 `y` 坐标严格相等（`0.0px` 跳变）。

**验证与 QC 审查**

- 独立软件产品 QC 代码审查员（`01300a53`）对抗审查：结论 **`P0 = 0, P1 = 0, P2 = 0, P3 = 0`**，并按测试覆面建议补齐窄屏 `400×332`（双行 `isCompact` + 向上借高）弹层渲染回归断言。
- 全量自动化套件通过：`npm run typecheck`、Vitest **32 文件 / 662 用例**、`npm run build`、`cargo test --locked` **434 用例**；真机多视口 `NSWindow + WKWebView`（Dock 正上方 `space_below = 96pt` 宽屏 `640×298` 与窄屏 `400×332` 下 0/1 标注保存菜单与语言菜单完整上翻并实点导出/切语种、`640×126` 极限矮屏内部滚动零越窗、`360×190` 舞台底边 7 行中文批注输入与提交 `0.0px` 跳变）画面验收全通过。
- **回滚方式**：`git revert 1cd324e` 并重装上一版备份 `~/cpcsoft/SENSE-app-backups/SENSE-before-above-dock-popover-fix.app`（无数据迁移）。

### 新增与修复 · 2026-11-14 — 截屏自动预选鼠标所在窗口 + 二次真机 QC 复核闭环（文字批注 `<tspan>` 基线对齐、贴底矮选区属性条防裁切）

**新增功能**

1. **截屏自动预选当前窗口（`sense/src-tauri/tools/ocr.swift`）**：
   - 按下截屏快捷键（`⌃⌥⌘X`）瞬间，无需先移动鼠标，即在创建全屏冻屏窗口前采集 `CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)` 窗口 Z 序快照（过滤 `< 0` 桌面小组件、`>= 20` `Dock` 全屏容器/系统菜单栏/状态栏、系统桌面宿主、透明幽灵窗、`< 24pt` 微型条以及本进程与宿主 `SENSE` PID），自动高亮预选当前鼠标所在的顶层软件窗口（框内 100% 原亮度，内缩 `#2E85FA` 蓝框 + 白色内框保证最大化贴边窗口四边可见，配尺寸气泡与防遮挡顶栏提示）。
   - 鼠标在冻屏上移往另一软件窗口时自动跟随切换预选框（支持跨显示器局部裁剪；修复多屏下 `keyWindow` 越界 `.mouseMoved` 钳位抢焦 `[P1]`）。
   - **单击左键（位移 `< 4pt`）**立即将当前预选窗口转为选定区域完成截图翻译；**按住左键拖动 `>= 4pt`** 立即无感切换为自由框选，完全不干扰自由选择任意截图区域（拖过 `4pt` 后若缩回 `< 12pt` 松手则留在冻屏重选而不会误截整窗；空白桌面无前置移动跳点按下时即时清空陈旧预选 `[P2]`）。

**问题解决（外部二次真机 QC 复核闭环）**

1. **`[P1]` SVG `<tspan>` 未显式声明 `dominantBaseline` 导致文字批注提交后上跳约 `17.41px`、顶边削头 80% 且与导出 PNG 错位**：W3C SVG 规范中 `dominant-baseline` 为非继承属性（`Inherited: no`），此前 `AnnotationShape` 仅在父级 `<text>` 上声明 `dominantBaseline="text-before-edge"`，导致子级 `<tspan x={...} y={...}>` 在 `WKWebView` 中退回 `alphabetic` 基线，整段文字画到 `item.y` 上方约 `17.41px`（超 5 行钳位至 `y = 3` 时首行落到 `-14.41px` 被画布顶边削掉 80%）。现为每个 `<tspan>` 显式设置 `dominantBaseline="text-before-edge"`，实测 `<textarea>`、终态 `<svg>` 与 Canvas Retina PNG（`ctx.textBaseline = "top"`）顶沿误差 `0.0px`。
2. **`[P2]` 紧贴屏幕底部框选单行矮截图（如 `h = 30px`）展开二级属性条时被窗口底边裁切 80%**：`sense/src-tauri/src/capture.rs` 将 `TOOLBAR_RESERVE` 由 `56.0` 上调至 `96.0`（窄屏 `< 616px` 双行预留由 `88.0` 上调至 `128.0`，`TOOLBAR_EXTRA_NORMAL` `100.0 → 104.0`，并同步 `default_hit_rects` 窄屏高度），使贴底矮选区优先借用屏幕上方空间走 `top` 停靠；`sense/src/features/capture/TranslateOverlay.tsx` 将 `subbarAbove`（阈值 `37px`）扩展覆盖 `inside-bottom`、`top`（`spaceAboveBar >= 37` 时向上展开，避免属性条向下反盖住底部 `30px` 矮截图本体）与紧底 `bottom`（`spaceBelowBar < 37 && spaceAboveBar >= 37` 时向上展开），同步 `setCaptureHitRects` 兜底 `y` 与依赖数组。

**验证与 QC 审查**

- 独立软件产品 QC 代码审查员（`01300a53`）两轮对抗审查：首轮指出 **`P0 = 0, P1 = 1, P2 = 1`**（多显示器 `keyWindow` 越界 `.mouseMoved` 钳回主屏边缘冲掉副屏预选、`mouseDown` 空白桌面跳点经 `?? hoveredWindowRect` 误恢复陈旧窗口）；逐项修复并在 `ocr.swift --selftest` 补齐双屏越界移动与空白跳点回归自检后，二轮复核确认 **`P0 = 0, P1 = 0, P2 = 0`**。
- 全量自动化套件通过：`swiftc`（`arm64`/`x86_64` `macos13.0`）+ `sense-ocr --selftest ok`、`npm run typecheck`、Vitest **32 文件 / 661 用例**、`npm run build`、`cargo test --locked` **434 用例**；原生 `SelectionWindow + FrozenSelectionView` 窗口预选/移窗切换/自由拖框覆盖及真机 `WKWebView`（`>5` 行钳位与顶边零跳变、贴底 `30px` `top` 停靠与 `640×90` 极限视口属性条零裁切）画面验收全通过。

### 版本升级 · 2026-11-14 — 升级版本号至 `0.1.2`

- 鉴于 `v0.1.1` 已发布且应用内自动更新器遵循严格递增版本号比较，统一将 `sense/src-tauri/tauri.conf.json`、`sense/package.json`、`sense/package-lock.json`、`sense/src-tauri/Cargo.toml`、`sense/src-tauri/Cargo.lock` 五处版本号由 `0.1.1` 升级至 `0.1.2`（`f449661`；已于 2026-11-15 经单次授权推送至 `origin/main` 并完成双架构更新包构建验签）。

### 修复 · 2026-11-14 — 外部真机 QC 复核闭环：四字语种与窄屏工具条自适应防裁切、画布右侧超长文字标注自动折行

**问题解决**

1. **`[P1]` 四字目标语种（如「译为 繁体中文 ▾」「译为 西班牙语 ▾」）及窄视口（`< 616px`，如 `580px` / `400px`）下工具条右侧被裁切**：此前 `TOOLBAR_MIN_WIDTH = 580.0`，而单行四字语种自然宽度约 `589.25px`（含「保存中…」约 `601px`），导致 `580px` 覆盖窗右侧「关闭」按钮右圆角被裁切；当视口窄于 `570px`（如 `400px` 窄屏）时，`capture-toolbar-main` 的 `flex-nowrap` 会把「存为图片 ▾」与「关闭」整颗推出窗口右边界完全不可见。
2. **`[P2]` 画布右侧边缘输入超长单行文字时被水平硬裁剪**：在 `360px` 画布右侧边缘（如 `x = 245`）点击输入超长单行文字（如 `右侧边缘超长中文批注测试会不会被裁剪`）时，原 `<textarea wrap="off">` 只在窄框内水平暗滚，回车提交后 SVG `<text>` 与 Canvas Retina PNG 导出均按单行绘制并在 `360px` 舞台右缘被硬截断丢失后半句。

**改动**

- **标准窗宽上调与窄视口双行自适应（`sense/src-tauri/src/capture.rs`、`sense/src/features/capture/CaptureToolbar.tsx`、`sense/src/features/capture/TranslateOverlay.tsx`）**
  - Rust `TOOLBAR_MIN_WIDTH` 由 `580.0` 提升至 `640.0`（四字语种 +「保存中…」单行完整放下且左右各留约 `19px` 呼吸边距）；当窄屏幕迫使 `win_w < 616.0` 时，`compute_capture_window_frame` 纵向预留自动升至 `88.0pt` 容纳双行工具条。
  - `CaptureToolbar` 新增 `maxWidth`（`effectiveViewW - 8`）与两级窄屏自适应且**保持 `overflow: visible`**（严禁 `overflow-x: auto/hidden`，避免按 CSS 规范连带裁剪绝对定位的语种/保存下拉菜单）：`maxWidth >= 608` 单行展开；`348 <= maxWidth < 608`（`viewW = 356..615px`）以 `flex-col gap-y-1` 将「视图切换 + 语言」与「标注工具 + 存为图片 + 关闭」排成均衡双行居中、隐藏簇间分隔线，并将语言下拉统一设为 `right-0`（在约 `345px` 宽双行主条内无论居中、贴左或贴右均保持左右不溢屏）；`maxWidth < 348` 极窄屏进一步隐藏第二簇内部分隔线防悬空并使语言下拉相对主条水平居中。
  - `TranslateOverlay` 通过 `ResizeObserver` 同步实测 `capture-toolbar-main` 的宽高（`toolbarWidth` 与 `toolbarMainHeight`），动态驱动 `toolbarDock`（`bottom` / `top` / `inside-bottom`）、`toolbarTop`、`popoverMaxHeight` 与 `setCaptureHitRects` 鼠标穿透热区高度。
- **右侧边缘超长文字四端一致自动折行（`sense/src/features/capture/captureAnnotations.ts`、`TranslateOverlay.tsx`、`captureExport.ts`）**
  - `captureAnnotations.ts` 新增 `wrapAnnotationText`（支持显式 `\n`、保留行内连续空格、CJK 逐字折行与超长无空格英文/符号按词+字符兜底切分，兼容代理对字符与极窄画布），并在 `computeTextBoxLayout` 中按 `maxLineWidth = Math.max(1, maxWidth - TEXT_DRAFT_PAD_X * 2)` 同步产出 `wrappedLines` 与自增高 `rows`（`1..5` 行）。
  - `TranslateOverlay.tsx` 新增复用离屏 2D Canvas 的 `measureOverlayAnnotationText`（与导出画布统一使用 `` `600 ${fontSize}px ${OVERLAY_FONT}` ``）；移除 `<textarea wrap="off">`，改为 `whiteSpace: "pre-wrap"` + `overflow-x-hidden overflow-y-auto`；`flushTextDraft` 提交 `layout.wrappedLines.join("\n")` 并在超 5 行时向上钳位 `committedY` 防越底；`AnnotationShape` 与 `captureExport.ts`（优先调用 `ctx.measureText`）共享同一 `stageWidth - item.x - TEXT_DRAFT_PAD_X` 折行宽度，确保编辑框、终态 SVG 与 2x Retina 导出 PNG 所见即所得、0 字符被裁。
**验证与 QC 审查**

- 独立软件产品 QC 代码审查员（`01300a53`）两轮对抗审查：首轮指出 **`P0 = 0, P1 = 1, P2 = 2, P3 = 2`**（`488..607px` 两行过渡区语言菜单仍走 `left-0` 致右溢、`<=355px` 极窄屏第二簇内部分隔线悬空、`ResizeObserver` 双行高度/`480..599` 区间/`ctx.measureText` 单测覆盖盲区、以及 Rust `win_w < 608` 与前端阈值微小缝隙）；逐条修复并补齐单测后二轮复核确认 **`P0 = 0, P1 = 0`**（前轮问题全部闭合，无新引入缺陷）。
- 全量自动化套件通过：`npm run typecheck`、Vitest **32 文件 / 660 用例**、`npm run build`、`cargo test --locked` **434 用例**；真机 `WKWebView`（`640px` 四字语种单行、`580px` 与 `400px` 双行工具条 + 弹层展开、`360px` 画布 `x=245` 右缘超长中文输入/提交/Retina PNG 导出）画面验收全通过。

### 修复 · 2026-11-14 — 截屏「文字」标注点击指定位置无法输入：兼容 `mousedown` 抢焦、覆盖窗焦点与中文 IME 防护

**问题解决**

1. **点击指定位置无法输入文字（同一次点击即失焦销毁）**：此前选中「文字」标注工具后点击画面，`<svg onPointerDown>` 只调用了 `stopPropagation()` 而未调用 `preventDefault()`。在 macOS `WKWebView` 下，React 于 `pointerdown` 阶段挂载并 `autoFocus` `<textarea>` 后，紧随其后的原生兼容性 `mousedown` 默认行为立刻将焦点拉回 `<svg>`/`<body>`，触发 `<textarea onBlur={flushTextDraft}>`，把刚创建的空白草稿当场提交丢弃，表现为“点哪都弹不出/瞬间消失无法打字”。
2. **重点击位置与迟到 `onBlur` / `compositionend` 串扰、切窗误关草稿**：在 A 点尚未提交时点击 B 点，复用无 `key` 的 `<textarea>` 使 `autoFocus` 不再触发、旧输入框迟到的 `onBlur`/`compositionend` 可破坏 B 点草稿；透明覆盖窗口从鼠标穿透状态切回时可能尚未成为 Mac Key Window；用户 `Cmd+Tab` 切窗或窗口失焦也会提前销毁正在输入的草稿。
3. **中文输入法（IME）误触发与 `WKWebView` 中文占位/多空格裁剪**：Pinyin 组合期间按 `Enter` / `Escape` 缺少 `isComposing` / `keyCode === 229` 守卫而误提交或关框；macOS `WKWebView` 原生 `<textarea placeholder="输入文字">` 无法渲染中文占位符；`computeTextBoxLayout` 硬编码 `260px` 上限且 `capture-stage` 外层 `overflow-hidden` 会裁剪长句；SVG `<text>` 默认折叠连续空格，与 `<textarea>` 和 Canvas 导出不一致。

**改动**

- **Rust 覆盖层主动获焦命令（`sense/src-tauri/src/capture.rs`、`sense/src-tauri/src/lib.rs`、`sense/src/lib/ipc.ts`）**
  - 新增带 `generation` 代数校验与 `overlay.is_visible()` 检查的 `focus_overlay` 命令（调用 `overlay.set_focus()` 将覆盖窗升为 Key Window）并在 `api.focusOverlay` 暴露给前端。
- **输入框焦点生命周期与防竞态状态机（`sense/src/features/capture/TranslateOverlay.tsx`、`sense/src/features/capture/CaptureToolbar.tsx`）**
  - `<svg onPointerDown>` 调用 `event.preventDefault?.()`（并补充 `<svg onMouseDown>` 兜底），从源头阻断兼容性 `mousedown` 回抢焦点；选中「文字」工具及点击画布时调用 `ensureOverlayWindowFocused()`。
  - 为 `textDraft` 引入单调递增 `id`（`textDraftSeqRef`）与 `<textarea key={draftId} ref={textInputRef} data-draft-id={...} data-hit-rect="true">`，切换点位强制重建输入节点并通过 `useEffect([textDraft?.id])` + `window` `focus` 监听恢复焦点与光标。
  - `flushTextDraft(expectedId?)` 与 `onCompositionStart`/`onCompositionEnd` 均校验当前 `draftId`，且在 `onChange`/`onCompositionEnd` 同步写 `textDraftRef.current`、`onBlur`/`flushTextDraft` 读取真实 DOM `value` 兜底，消除 React 19 批处理下先失焦后更新导致的丢字竞态；`genChanged` 分支同步清零 `isComposingText`。
  - 增加 `!document.hasFocus()` 失焦保活守卫、IME `isComposing || keyCode === 229` 键盘防护、自绘不拦截指针的中文占位符 `annotation-text-placeholder`（组合态自动隐身、极窄画布不换行不溢出）；将背景 `overflow-hidden` 下沉至背景封装层，SVG `<text>` 增加 `whiteSpace: "pre"`；在 `CaptureToolbar` 根容器补 `onMouseDown={(e) => e.preventDefault()}`，防止点偏到分隔线或边距缝隙抢走输入焦点。
- **动态排版与回归单测（`sense/src/features/capture/captureAnnotations.ts`、`captureAnnotations.test.ts`、`TranslateOverlay.runtime.test.tsx`）**
  - 扩展 `TextBoxLayout`（`width`、`minWidth` 与中英文宽字符估算 `estimateTextLineWidth`），放宽 `maxWidth` 至画布右缘，修复 `stageWidth = 0` 边界跳变并去掉 `<textarea>` 硬编码 `min-w-[96px]`；新增 10+ 项单测与运行时边缘测试（含动态扩宽、极窄/零宽/极扁/6 行截顶、重名导出留白、迟到 `blur`/IME 串扰、批处理即时失焦、切代复位、`Shift+Enter` 与连点 6 次）。
- **工具条下拉菜单层叠、属性条悬浮与防折行修复（`sense/src/features/capture/CaptureToolbar.tsx`、`TranslateOverlay.runtime.test.tsx`）**
  - 真机可视化 QC 实测（`qc-15-overlay-save-menu.png`）发现：`capture-toolbar-main` 与 `capture-subbar` 同用 `backdrop-blur-md` 各自生成层叠上下文且未设显式 `z-index`，当选中标注工具使属性条展开时，后渲染的 `capture-subbar` 会反压在「存为图片 ▾」/「译为 … ▾」下拉菜单文字上方，且窄屏下「撤销」竖向折行；第 3 轮对抗审查同时定位 `subbarAbove = true`（全屏 `inside-bottom` 与贴底 56–78px 选区）使用 `flex-col-reverse` 会把主工具条往下顶出窗口底边并被 `overflow-hidden` 裁切。
  - 修复：为 `capture-toolbar-main` 显式设置 `relative z-20`、`capture-subbar` 设置 `z-10`（使 `role="menu"` `z-30` 在 4 种展开组合下均稳定压在属性条之上）；去掉 `flex-col-reverse`，改为 `subbarAbove = true` 时由 `capture-subbar` 以 `absolute bottom-full left-1/2 z-10 mb-1.5 -translate-x-1/2` 向上悬浮而不推挤主条坐标；为工具条与属性条全部按钮/分隔线补 `shrink-0` / `whitespace-nowrap`，并为「存为图片」菜单补充 `maxHeight: popoverMaxHeight`、`overflow-y-auto` 与菜单项 `whitespace-nowrap`。

**验证与 QC 审查**

- 软件产品 QC 角色四轮独立对抗代码审查（`01300a53`）：一轮指出 **`P0 = 0, P1 = 4, P2 = 7`**（`genChanged` 漏清 `isComposingText`、旧草稿迟到组合事件缺 `draftId` 校验、React 19 异步 updater 竞态、`CaptureToolbar` 容器内缝隙防抢焦与测试缺口），二轮复核 **`P0 = 0, P1 = 0`**；真机画面验收回调后第 3 轮对抗审查指出 **`P0 = 0, P1 = 2, P2 = 2`**（`subbarAbove` 全屏底边裁切、全 4 组合/`inside-bottom` 单测与菜单限高防换行），全部修复并扩展回归单测后第 4 轮复核确认 **`P0 = 0, P1 = 0`**（无新增 P2）。
- 全量自动化套件通过：`npm run typecheck`、Vitest **32 文件 / 655 用例**、`npm run build`、`cargo test --locked` **434 用例**（真机 WKWebView 键鼠快照与实时全应用可视化 QC 验收结果见提交记录与 `MAINTENANCE_RULES.md §3`）。

## [0.1.1] - 2026-11-14

### 发布准备 · 2026-11-14 — 升级版本号至 `0.1.1` 并同步 `origin/main` 与双架构更新包

- 将 `sense/src-tauri/tauri.conf.json`、`sense/package.json`、`sense/package-lock.json`、`sense/src-tauri/Cargo.toml`、`sense/src-tauri/Cargo.lock` 版本号统一从 `0.1.0` 升至 `0.1.1`（`0ca4fb8`），快进合并并推送 `main` 至 `origin/main`，重装本机 `/Applications/SENSE.app`（`0.1.1`），并经 `./tools/release.sh` 构建及用内嵌公钥验签 Apple 芯片 + Intel 双架构更新包与 `latest.json`（保留 `--publish` 供负责人在交互终端输入 `yes` 发布 GitHub Release）。

### 修复 · 2026-11-14 — 四轮与五轮 QC 复审闭环：多显示器坐标解构、未回车文字保存菜单/两步撤销与贴顶窗口原点同步

**问题解决**

1. **`[R4-P1-1]` 外接副屏坐标契约解构回归**：`compute_capture_window_frame` 此前将 `screen_bounds: Option<(f64, f64, f64, f64)>` 误解构为 `(sx, sy, sw, sh)`，违背上游 `ocr.swift` / `monitor_under_cursor` / `shift_into` 的 **`(left, top, right, bottom)`** 四边界契约。在左侧负坐标副屏（`right = 0`）或上方负坐标副屏（`bottom = 0`）下会把屏幕宽高夹成 `1px`，导致选区覆盖层塌缩；在右侧/下方正偏移副屏下会把 `right`/`bottom` 当作宽高累加使工具条溢屏或贴底不向上翻转。
2. **`[R4-P2-1]` 与 `[R5-P2-1]` 未回车文字标注状态与撤销一致**：工具条按钮统一 `onMouseDown={(e) => e.preventDefault()}` 保焦后，在 `<textarea>` 输入文字未按 `Enter` 直接点「存为图片」不会触发 `blur`：此前导致弹出保存菜单缺「保存带标注原图」、「撤销」仍置灰、且「保存未翻译原图 / 翻译后图片」结果不一致；五轮自审同时指出已有标注时点击工具条打开空白文字框再点「撤销」会同时删掉前一条历史标注（`[R5-P2-1]`）。
3. **`[R4-P2-2]` 紧贴顶部菜单栏框选时覆盖层鼠标穿透坐标偏移**：`open_overlay_window_tracked` 仅记录建窗请求 `(x, y)`，当 `y < 菜单栏高度` 被 macOS AppKit 下推夹紧至菜单栏底边后（如请求 `y=8` 实际落位 `y=30`），`slot.win_origin.y` 偏小导致工具条下半部被误判穿透。

**改动**

- **多显示器四边界统一（`sense/src-tauri/src/capture.rs`）**
  - 修复 `compute_capture_window_frame` 按 `(left, top, right, bottom)` 解构 `screen_bounds`，推导 `sw = (right - left).max(1.0)`、`sh = (bottom - top).max(1.0)`，并修正 `None` 兜底右/下边界为 `(x + w.max(1.0) + 500.0, y + h.max(1.0) + 500.0)`；全仓核查 `ocr.swift` 与 `capture.rs`/`window.rs` 其余 `bounds` 均遵循四边界契约；新增左负屏、上负屏、右正偏移屏、下正偏移屏与 `None` 大坐标 5 组边界单元测试。
- **未回车文字草稿同步与两步撤销（`sense/src/features/capture/TranslateOverlay.tsx`、`TranslateOverlay.runtime.test.tsx`）**
  - 新增 `handleTogglePopover` 并将 `handleSelectLang` 调至 `flushTextDraft` 之后，点「存为图片」、语言下拉或切换目标语言前自动提交活跃文字草稿；计算 `effectiveAnnotationsCount` 将非空输入草稿实时计入工具条 `annotationsCount`，保证「撤销」实时可用与保存菜单三项语义一致；`handleUndo` 只要存在活跃 `textDraftRef.current`（含空白草稿 `[R5-P2-1]`）优先关闭当前输入框并 `return`，不再连带误删历史已提交标注；补齐 `[R4-P2-1]` / `[R5-P2-1]` 运行时全链路回归测试。
- **贴顶窗口实际原点异步校准（`sense/src-tauri/src/capture.rs`）**
  - 新增 `apply_actual_win_origin`、`sync_actual_win_origin_value` 与 `read_and_sync_overlay_frame`，改造 `start_passthrough_watcher -> u64` 与 `open_overlay_window_tracked`，在开窗后及 `finish_capture_blocks` 3 处阶段落定后通过 `watcher_seq` + `generation` 双重代次守卫异步回读 AppKit 真实窗口左上角写回 `slot.win_origin` 并即时刷新 `sync_overlay_passthrough`；新增菜单栏贴顶夹紧对齐及过期序号 / `NaN` 拒写单测。

**已知限制与系统约束**

- **`[R5-P2-2]` 贴菜单栏框选物理画面下移**：由于 macOS AppKit 限制 `NSFloatingWindowLevel`（`always_on_top(true)`）窗口覆盖系统菜单栏，框选顶边伸入菜单栏时窗口会被下推至菜单栏底边（约下移 22pt），此时覆盖层内容随窗口下移、鼠标穿透判定已按真实原点精确同步；此属系统保护边界。

**验证与 QC 审查**

- 软件产品 QC 角色五轮独立对抗审查及复核（`8cf9740c`）：初审 **`P0 = 0, P1 = 0, P2 = 2`**，修复 `[R5-P2-1]` 并确认 `[R5-P2-2]` 为系统边界后复核 **`P0 = 0, P1 = 0, P2 = 0`（代码零遗留）**。
- 隔离 `HOME` + `mock-provider.mjs` + `SENSE_DEV_CAPTURE_PNG` 端到端实测：`ocr-zh-en.png` 得 `mixed=true target=Some("zh") blocks=4 translated=4 target_win=(10.0,120.0,580.0x458.0) actual_win=Some((10.0, 120.0, 580.0, 458.0))`、`ocr-zh-paragraph.png` 得 `mixed=false target=Some("en") blocks=5 translated=5 actual_win=Some((40.0, 120.0, 580.0, 440.0))`、`sense-ocr --selftest ok`。
- `[R5-P2-1]` 终版代码全量通过：`npm run typecheck`、Vitest **32 文件 / 651 用例**、`npm run build`、`cargo test --locked` **434 用例**、`cargo build --locked`。

### 修复 · 2026-11-13 — 三轮与四轮 QC 复审闭环：中文界面混排防误判、窄选区居中与鼠标穿透、文字标注所见即所得及原图导出保护

**问题解决**

1. **`[R3-P1-1]` 中文界面含少量产品英文缩写/快捷键/路径时误判为混合语种并发生无翻译空转**：中文为主的 UI/文档截屏若包含独立缩写或品牌词（如 `SENSE`、`macOS`、`GitHub`）、快捷键（`Ctrl+C`、`⌘⇧Space`）、URL/路径/版本号或命令行片段，此前可能被误判 `has_mixed_languages = true` 甚至拉偏语种判定为 `Source=en -> zh`，导致全中文段落 100% `unchanged` 空转。
2. **`[R3-P1-2]` 窄选区覆盖层与工具条错位且周围透明留白拦截鼠标点击**：`image_w < 580` 时选区偏左上角与工具条偏移；工具条外透明区域拦截底层窗口点击、窗口失焦未收起下拉弹层。
3. **`[R3-P1-3]` 文字标注位置/边距跳变、点工具条失焦丢草稿及保存漏提交**：草稿 `<textarea>` 的边距与贴边钳位未按终态 SVG/Canvas 一致计算导致提交瞬间跳位；点击工具条/二级属性条按钮触发 `<textarea>` `blur` 清空未提交文字；点「存为图片」未先自动提交草稿。
4. **`[R3-P2-1]` 原图拉取失败无重试且导出退化为 `#16161b` 深灰底图**：首次 `captureOriginalImage()` 返回空或报错后被代数 ref 锁死无法重试；原图未就绪时保存菜单仍可点，且 `captureExport` 会兜底画 `#16161b` 深灰空图。

**改动**

- **中文界面混排防误判（`sense/src-tauri/src/capture.rs`）**
  - 新增 `analyze_mixed_and_sample`、`split_cjk_boundary_tokens`、`is_shortcut_line`、`is_non_prose_whole_line`、`is_technical_token`、`is_brand_or_acronym_word` 等过滤逻辑：跳过独立品牌缩写词（`SENSE`/`macOS`/`GitHub` 等）、技术 token（URL/路径/版本号）、快捷键行与命令行，同时保留真实行内中英混排或中外双语文块的 `mixed=true` 判定（`auto` 仍默认译 `zh`），并在 `capture_plan_with_mode` 与 `retranslate_capture` 中统一改用去噪后的自然文本样本送入 `lang::plan`。
- **窄选区水平居中与透明区域鼠标穿透（`sense/src-tauri/src/capture.rs`、`lib.rs`、`sense/src/lib/ipc.ts`、`TranslateOverlay.tsx`、`CaptureToolbar.tsx`）**
  - `compute_capture_window_frame` 在 `image_w < 580` 时按选区中心水平居中建窗并做屏幕边界钳位；`TranslateOverlay` 通过 `ResizeObserver` 将 `capture-toolbar-anchor` 水平居中对齐 `stageRect`，并在 `window` `blur` 时自动关闭打开的语言/保存弹层。
  - 新增 `set_capture_hit_rects` Tauri 命令与 25ms 轮询 watcher（`open_overlay_window_tracked` 在 `run_capture` 与 `finish_capture_blocks` 同步启停、`AtomicU8` 状态去重且在锁外调用 AppKit），结合 `[data-hit-rect="true"]` 仅对实心选区、工具条、弹层、横幅与拖拽/文字编辑期关闭穿透（`set_ignore_cursor_events(false)`），透明留白区域自动透传底层鼠标点击；已按四轮 QC 建议（`[R4-P2-1]`）将效应依赖收敛为布尔态 `isDraggingAnnotation` 与 `isEditingText`，避免拖画移动每帧重复同步 hit rect。
- **文字标注所见即所得（`sense/src/features/capture/captureAnnotations.ts`、`CaptureToolbar.tsx`、`TranslateOverlay.tsx`）**
  - 新增 `computeTextBoxLayout`（常量 `TEXT_DRAFT_PAD_X = 6`、`TEXT_DRAFT_PAD_Y = 3`），统一 `<textarea>` 贴边钳位、边框/内边距偏移与 SVG/Canvas 绘制坐标；工具条与属性条按钮统一 `onMouseDown={(e) => e.preventDefault()}` 保住焦点；`flushTextDraft` 改写为幂等提交，`handleSave` 保存前自动提交未落盘文字草稿。
- **原图就绪保护与防空图兜底（`sense/src/features/capture/captureExport.ts`、`CaptureToolbar.tsx`、`TranslateOverlay.tsx`、`captureExport.test.ts`）**
  - `fetchOriginalForGen` 在返回 `null` 或异常时重置代数允许重试；`handleSave` 保存前按需异步拉取原图；`!hasImage` 时禁用保存菜单全部 3 项（含「保存带标注原图」与「保存翻译后图片」）；移除 `captureExport.ts` 的 `#16161b` 深灰空图兜底，原图缺失或尺寸 `0×0` 时明确抛出异常，并新增 `captureExport.test.ts`（Retina 缩放、`unchanged`/未译块过滤、LTR/RTL、5 类标注与缺图抛错）。

**验证与 QC 审查**

- 软件产品 QC 角色四轮独立对抗审查完成（`5fcd7ee1`，判定：**`P0 = 0, P1 = 0, P2 = 1`**），并已当场修复 `[R4-P2-1]` 与补齐不刷屏回归断言。
- 隔离 `HOME` + `mock-provider.mjs` + `SENSE_DEV_CAPTURE_PNG` 端到端实测：`ocr-zh-en.png` 实测 `mixed=true target=Some("zh") blocks=4 translated=4`、`target_win=(10.0,120.0,580.0x458.0) image_rect=(110.0,0.0,360.0x190.0)`；`ocr-zh-paragraph.png` 实测 `mixed=false target=Some("en") blocks=5 translated=5`；`ocr-zh-sidebar.png` 实测 `mixed=false target=Some("en") blocks=19 translated=19`。
- `npm run typecheck`、Vitest **32 文件 / 650 用例**、`cargo test --locked` **432 用例**、`npm run build` 全绿零失败。

### 新增与修复 · 2026-11-13 — 混合语种截屏识别默认译中文 + 钉钉风格截屏后工具条

**问题解决**

1. **混合语种截屏翻译失效 / 目标语言倒转**：长混排截图（`> 10` 行，例如英文页夹中文标签或中英混排界面）此前容易被英文优先遍「解释」掉汉字遍；汉字与外文共存时可能错按纯中文默认译成「英文」、或手动选择中文仍被 `lang::resolve_target` 翻转成英文，且双语混排命中了纯中↔英长度比粗检导致误报。
2. **截屏后缺少后处理工具条**：此前覆盖层无工具条，无法在截屏后切换目标语言重译、对比未翻译原图、使用钉钉风格标注或将未翻译原图与翻译后图片分别保存到本机磁盘。

**改动**

- **混合语种整屏识别与默认译中文（`sense/src-tauri/tools/ocr.swift`、`sense/src-tauri/src/lang.rs`、`sense/src-tauri/src/capture.rs`）**
  - `ocr.swift` `pickRecognition` 增加对含 `conf >= 0.5` 且命中系统中文分词真词的混排选区保留中文优先遍（长选区同样生效），并保留对星级/方框图标误识的过滤与 `--selftest` 用例。
  - `lang::script_counts` + `capture::has_mixed_languages` 识别中英/中外文混排；纯中文页偶含产品英文缩写/图标字母（如 `SENSE`、`macOS`、`AI`、`B 首页`）仍判单语中文、`auto` 维持译「英文」；真混排截屏在 `auto` 模式下默认译「中文（`zh`）」、采用 `Direction::Other` 跳过纯双语长度比误报，且手动选 `zh` 不被反向翻转；`capture_system_prompt_for` 在 `mixed=true` 时补充规则 6（结合截图上下文语义识别所有语种后统一译成目标语言，保留 `MARKERS.capture` 与非混排黄金提示词逐字节一致）。
- **钉钉风格截屏悬浮工具条与原生导出（`sense/src/features/capture/CaptureToolbar.tsx`、`captureAnnotations.ts`、`captureExport.ts`、`TranslateOverlay.tsx`、`languages.ts`、`ipc.ts`、`capture.rs`、`lib.rs`、`ocr.swift`）**
  - **覆盖层全周期稳态视口**：`compute_capture_window_frame` 从 `Ocr` 阶段起即按工具条与下游菜单所需宽高一次建窗并携带 `image_rect`，消除工具条弹出/重译导致的窗口二次缩放；冻结原图在 `CaptureState.snapshot.original_png` 缓存并通过 `capture_original_image` 在全周期保留挂载，切语言重译时不透出背后动态桌面。
  - **目标语言切换**：工具条提供「自动识别（混合语种默认译中文）」及 22 种语言选择；调用 `retranslate_capture` 递增 `(translate_seq, revision)` 取消旧流式请求，前端按 `(generation, revision, stage)` 单调更新。
  - **显示原文 / 显示结果**：一键在冻结原图与原位译文之间切换，保留标注可见性；导出按实际是否存在原图与已译块合成 Retina 分辨率 PNG。
  - **钉钉风格图片编辑**：提供 `矩形`、`椭圆`、`箭头`、`画笔`、`文字`（支持 `Shift+Enter` 多行自增高输入框）、`撤销` / `Cmd+Z` 及 6 色 × 3 档线宽字号二级属性栏。
  - **存为图片**：支持将未翻译原图（零重绘原生 PNG 直出）、带标注原图、翻译后图片分别通过 `save_capture_image` + `ocr.swift --save-png` 拉起 macOS 原生 `NSSavePanel` 保存至本机（弹窗期间 `OverlayTopGuard` 临时取消覆盖层置顶以防遮挡）。
  - **显式退出**：点击画布或窗口失焦不再自动关闭覆盖层，需点击工具条「关闭」按钮或按 `Esc`（依次收起文字草稿 → 下拉弹层 → 退出整次截屏）。

**验证与 QC 审查**

- 软件产品 QC 角色独立对抗审查完成（`9c3d76b5`，判定：**`P0 = 0, P1 = 0`**），并顺手修复其 P2 建议（多行文字标注草稿输入自适应行数）。
- `swiftc` 双架构编译（`arm64` + `x86_64`，`macos13.0`）+ `sense-ocr --selftest` 通过；`sense-ocr --capture`（`SENSE_OCR_TEST_CAPTURE_PNG=tests/fixtures/ocr-zh-en.png` + `SENSE_OCR_CAPTURE_OUT`）核实混排 `360×190` PNG 导出与中英 4 行识别；隔离 `HOME` + `mock-provider.mjs` + `SENSE_DEV_CAPTURE_PNG` 真应用端到端核实 `mixed=true`、`target=Some("zh")`、`POST` 日志 `task=capture target=中文`。
- `npm run typecheck`、Vitest **31 文件 / 643 用例**、`cargo test --locked` **431 用例**、`npm run build` 与 `cargo build --locked` 全绿零警告。

### 修复 · 2026-11-13 — 截屏选区漂移、实时冻结屏、DeepSeek Flash 翻译延迟与 QC 二轮闭环

**根因定位**

1. **选区漂移 / 小框变大框**：原截屏链路依赖外部 `screencapture -i` 落盘 PNG，再由 Rust 按鼠标松手点（`anchor_point`）与图片像素尺寸反推选区位置和缩放；跨 Retina 屏幕、修饰键或窗口焦点切换时容易导致位置与尺寸估算失准。
2. **截图未锁屏**：调用 `screencapture -i` 时桌面背景与网页视频/动画仍在实时刷新，拖框期间画面变化会导致最终截出的内容与按下快捷键时刻不一致。
3. **DeepSeek Flash 翻译明显变慢**：
   - `screencapture -i` 先落盘 PNG 再冷启 `sense-ocr` 读取识别，且选区完成后串行等待完整 OCR、覆盖层建窗与整批翻译 JSON 全部结束才一次上屏；
   - `openai_compat::stream_chat` 复用可能已半开的 HTTP keep-alive 连接，且 `stream_chat_adaptive` 在收到 `reasoning_chunks > 0` 时调用 `forget_reasoning_rejected` 清空跳过缓存，使「不接受 `thinking` 参数却仍返回 `reasoning_content`」的服务端每两次请求就必吃一次 HTTP 400 再重试，拖慢一半请求；
   - 此外首轮修复中 `looks_like_reasoning_rejection` 曾带入宽泛词 `"invalid"`（会把网关偶发 JSON `invalid_request_error` 误记入 15 分钟 `NO_REASONING` 缓存导致恢复慢速思考链）以及 8s 等响应头超时重发非幂等 POST（可能造成慢 prefill 双倍计费），已在二轮 QC 中一并清除。

**改动**

- **静态冻结选区、刘海屏避让与焦点接管守卫（`sense/src-tauri/tools/ocr.swift`、`sense/src-tauri/src/capture.rs`）**
  - `sense-ocr` 新增 `--capture` 模式：按下快捷键时立即调用 `CGDisplayCreateImage` 截取按下瞬间的静态全屏图像（仅单屏 API 失败时在内部走非交互静态 `screencapture -x -R` 整屏快照兜底），盖上全屏无边框窗口 `SelectionWindow` + `FrozenSelectionView`，在冻结画面上直接按 `NSEvent` 逻辑坐标拖框与裁剪；宽高 `< 12pt` 的误触留在冻屏重选；`loadCGImage` 改用 `ImageIO` 避免大图 TIFF 内存膨胀。若 `--capture` 无法启动，直接返回错误文案并重置状态（不再保留 `screencapture -i` 交互选区回退与「不一定对准原文」路径）。
  - sidecar 直接输出两阶段 JSON 行事件：`{"event":"selected","x","y","w","h","scale","bounds"}` 与 `{"event":"ocr","lines":[...]}`，拖框期间后台并发预热 Vision，OCR 内部按 `DispatchQueue.concurrentPerform` 并发识图。
  - `bannerTopY(topSafeInset:)` 按 `max(20, safeAreaInsets.top + 10)` 避让 MacBook 刘海区；`CaptureCoordinator` 结合 `didBecomeActiveNotification`、`didResignActiveNotification` 与 `NSWorkspace.didActivateApplicationNotification`（前 250ms 忽略未激活前 `initialParentPid` / `priorFrontPid` 的常规交接）+ `+0.25s` 重试激活 + `+0.50s` `verifyActiveWork` 收紧为无条件 `if !app.isActive { self.cancel() }`，被抢焦点或首次激活被系统静默拒绝时均主动退屏并清理观察者，不留死锁遮罩。
- **两阶段多尺寸覆盖层、原位空识别与流式上屏（`sense/src-tauri/src/capture.rs`、`capture/protocol.rs`、`sense/src/features/capture/TranslateOverlay.tsx`、`sense/src/lib/ipc.ts`）**
  - `CaptureView` 新增精确窗口逻辑尺寸字段 `bounds: { w, h }`，前端以 `bounds` 为主数据源并辅以 `window` `resize` 监听与尺寸变化宽度/高度同步更新失焦宽限期，彻底消除同一 WebView 多阶段 `set_size`/`set_position` 时的 `innerWidth`/`innerHeight` 读旧错位与覆盖块被夹成 `0×0` 问题。
  - 参照 `window::apply_frame` 抽离 `apply_overlay_frame` / `plan_overlay_geometry_ops`：覆盖层二次调整（空白选区扩窗与 `Done` 阶段缩窗/扩窗）严格**先 `set_size`、后 `set_position`**，避开 macOS AppKit `[NSWindow setContentSize:]` 锚定左下角导致的顶左 `y` 垂直漂移；另设 `read_overlay_logical_frame` 在 `25ms` 主队列落定后回读 `outer_position`/`outer_size` 写入 `capture.log`。
  - `Ocr` 与 `Translating` 共用最小保底尺寸 `STATUS_MIN_WIDTH × STATUS_MIN_HEIGHT`（`164×40`，状态胶囊加 `whitespace-nowrap`），`Done` 阶段再按 `shifted_blocks` 缩回精确选区或右下角贴边告警扩窗至 `300×84`。
  - `CaptureState` 合并为单一 `Mutex<CaptureSnapshot>` 并在异常/空识别路径统一调用 `reset_capture_snapshot`；当 `lines.is_empty()` 且覆盖层已打开时，直接在覆盖层原位扩窗至 `300×84` 展示「没识别到文字 · 点击或 Esc 关闭」（`stage: Done`），不再突然弹回 960×900 主窗口。
  - `capture/protocol.rs` 在流式 SSE 中用逃逸感知的 `strict_closing_quote` 增量解析已完成译文条目（60ms 节流推送预览）；`PendingOcr::wait_ocr` 以 120ms/15ms 切片检查代数取消并 `kill_and_reap`。
- **连接池健康探活、防双发与防 400 中毒（`sense/src-tauri/src/providers/openai_compat.rs`、`sense/src-tauri/src/lib.rs`）**
  - 从 `looks_like_reasoning_rejection` 移除 `"invalid"` 等过宽泛词，改为要求含思考字段名或特定未知参数短语，防止网关通用 `invalid_request_error` 误伤 `NO_REASONING` 缓存；同时保留 TTL 内不清缓存修复隔次 400 振荡。
  - 主 HTTP 客户端启用 HTTP/2 keep-alive ping 与 20s 空闲池超时；新增 `POOL_HEALTH`（启动 `warmup` 3s GET `/models` 探活 + `SLEEP_WALL_DRIFT = 5s` 休眠时钟跳变绕过），云端首响头等待 45s、**仅在未发出请求体字节的 `err.is_connect()` 阶段**切换无池新连接重试一次，彻底杜绝等头超时重发非幂等 POST 造成的双倍计费。

**验证与独立对抗 Review**

- 外部 QC 复核后补齐全部 6 条 P1/P2 问题与 `TranslateOverlay.runtime.test.tsx` 状态层单测，并经独立对抗 Review 复核（二轮与三轮结论均为 **`P0 = 0, P1 = 0`**），已修完 `CaptureState` 单锁、状态胶囊不换行、`.catch` 复位、宿主要求退让过滤、`apply_overlay_frame` `set_size → set_position` 调序、主队列 25ms 回读与 AppKit 左下角锚点模拟单测。
- `swiftc` 双架构编译（`arm64` + `x86_64`，`macos13.0`）与 `sense-ocr --selftest` 通过（`selftest ok`）；`npm run typecheck`、`npm test`（**30 文件 / 635 用例全绿**）、`npm run build` 通过；`cargo test`（**428/428 通过**）与 `cargo build` 零警告通过。
- 真实调试窗口 + `mock-provider.mjs` 隔离端到端回读（`target_win` 对比 `outer_position`/`outer_size` `actual_win`，`≤ 1pt`）：
  - 小选区缩窗（`ocr-en-readme.png`，`rect=40,80,140,28`, `164×40 → 140×28`）：`target_win=(40.0,80.0,140.0x28.0)`、`actual_win=Some((40.0, 80.0, 140.0, 28.0))`（`0.0pt` 误差），仅 1 次 `POST` 完成 `3/3` 块翻译；
  - 空白选区扩窗（`blank.png`，`rect=60,80,80,24`, `164×40 → 300×84`）：`empty=true`，`target_win=(60.0,80.0,300.0x84.0)`、`actual_win=Some((60.0, 80.0, 300.0, 84.0))`（`0.0pt` 误差）；
  - 右下角贴边空选区扩窗（`ocr-en-readme.png`，`rect=500,420,140,28`, `164×40 → 300×84`）：`empty=true`，`target_win=(360.0,386.0,300.0x84.0)`、`actual_win=Some((360.0, 386.0, 300.0, 84.0))`（`0.0pt` 误差）。
- 提交后将快进合并至主仓库 `main`，备份后由 `./tools/install-app.sh` 重装 `/Applications/SENSE.app`。
- **未验证（已知边界）**：物理按键 `⌃⌥⌘X` 真人手拖框、物理刘海屏真机与线上 DeepSeek API 实测延迟仍待用户本机体验确认。

## [0.1.0] - 2026-11-01

### D1 · 2026-10-22 — 工程骨架与窗口

**新增**

- Tauri 2 + React 19 + TypeScript + Vite 8 + Tailwind 4 工程骨架
- 主窗口：680×520、居中、无边框、透明背景、置顶、不可缩放、启动隐藏
- `⌥Space` 全局显隐（Rust 侧 `tauri-plugin-global-shortcut` 注册，失败会打日志而不是静默）——同日因与 Gemini 冲突改为 `⌥⌘Space`，见下方「D1 补丁」
- 失焦自动隐藏，带 260ms 宽限期，避免呼出瞬间被误判
- `Esc` 隐藏窗口
- 设计 token 取自 `SENSE-v1.0/sense-proposal.html` 第 3 屏（`#08080A / #0F0F12 / #F2EFE9 / #FF5230`）
- 测试基座：Vitest（前端纯函数）+ `cargo test`（Rust 窗口逻辑）

**修复（review 后）**

- 快捷键注册失败时直接亮出窗口：原来只打日志，而 `⌥Space` 是唯一入口、又没有 Dock 图标，用户会以为应用没启动
- 失焦宽限期从「丢弃这次失焦」改为「延迟复查」：原实现会在呼出后 260ms 内切走时，把窗口永久压在其它 App 之上
- 中文输入法组字期间按 `Esc` 不再隐藏窗口（那是取消候选词）
- 呼出后重新聚焦输入框；补默认菜单，`⌘Q` 与输入框的 `⌘C/⌘V` 可用
- 窗口加入 `visibleOnAllWorkspaces`，全屏 App 下也能呼出
- CSP 由 `null` 收紧为显式白名单
- 移除未使用的 `zustand` / `zod`（D2、D3 真正用到时再加）

**变更**

- 包管理器由 pnpm 改为 npm：本机沙箱拦截 pnpm 创建 symlink（`CODEBUDDY_BROKER_DENY`），`pnpm add` 直接失败。`pnpm-lock.yaml` 未入库，改用 `package-lock.json`。

**已知限制**

- 输入框尚未接入查询，`lookup` 命令在 D3
- 全局快捷键的注册有日志证据，但物理按键需要人工确认一次（自动化脚本没有辅助功能权限）
- 全屏 App 下能否呼出依赖 `visibleOnAllWorkspaces`，需人工在全屏窗口中确认一次
- D2 开工前需要决定：模型流式文本进入卡片后，CSP 是否还要再收紧（当前 `connect-src` 已限定）

### 合并 · 2026-11-01 — 把「OCR 多语言」分支接到「多语言翻译」分支（已含 `main` `edfb682`）上

**为什么**：`ocr-multilingual`（日 / 韩 / 阿拉伯 / 泰文截图读得出来）切出时 `main` 还是旧的截屏翻译协议，而本机 `/Applications/SENSE.app` 已经是带编号协议的版本，直接装会把它换回旧协议。负责人决定先接上多语言翻译分支（它已经把 `main` 并进来了，见 §3），再一起装。**本条只是合并，没有新功能。**

**怎么合的**：`git merge refs/heads/claude/multilingual-translation-support-1a0803`（不 rebase，两边的提交哈希都保留：`6f27c62` / `d338a0d` 与 `a93c2d0` / `c4dc383` / `10eff0f` 都在）。五个文件有冲突：
- `capture.rs`：`run_with_image` 用同一个入口 `choose_target`——先 `capture_plan`（目标语言 + 对齐粗检的方向），再 `set_target_direction`（把目标语言的书写方向记到每块上）；这样两步不会被拆开，测试也走同一个入口（评审 A、B 的 P1：之前正式流程里这一步没有测试守着，删掉它 385 个用例全绿）。并块时 `room_left` 的合并与 `block_of[index] = position` 两句都留；`translate_blocks` 取多语言分支带方向的版本。
- `TranslateOverlay.tsx`：`data-anchor` 与 `data-untranslated` 都留。
- `MAINTENANCE_RULES.md`、`sense/README.md`、夹具 README：两边的条目都留，§3 只追加。
- `ocr.swift` 没有被合并碰过，第三遍的逻辑与 `6f27c62` 逐字一样；中、英文默认路径（前两遍、翻译方向、提示词）一个字没动。

**影响面**：合并后中、英文页面的识别输出仍与只做前两遍时逐项一致（`real_ocr_chinese_and_english_screenshots_come_out_exactly_as_with_two_passes`，在并入后的 27 张夹具上仍过）；法 / 德等非中英页面的对齐粗检仍然不开（`protocol::Direction`）。

**验证**：`cargo test --offline` 385 个全过（其中 21 个用真辅助程序：1 个自检 + 20 个真 Vision，都真的在跑，没有跳过）；`npm test` 452 个；`npm run typecheck`、`npm run build` 通过。真 debug 二进制 + 本地 mock 模型（带编号协议）：日文设置页 15 行 → 15 块，译文整页成功（15/15）；阿拉伯文页 15 行 → 15 块（15/15），译文贴着原文右边；英文 README 页 20 行 → 16 块（16/16，英文硬折行合并在起作用）。独立对抗评审两位：无 P0；P1 一条（上面的 `choose_target`，已修，并确认删掉 `set_target_direction` 现在会让 `every_block_records_whether_the_target_language_is_right_to_left` 失败）；P2：§3 里我那一行原文被改动了（已还原、哈希放进新行）、`merge_lines` 的说明不够准（已补）。

**已知局限**（评审提出、没改）：
- 一块里各行的 `rtl` 只取第一行的：一条被 Vision 拆成两段的视觉行、左半是英文右半是阿拉伯文时，整块按从左往右排（罕见）。
- 从 `choose_target` 返回的 `direction` 交给 `translate_blocks` 这一步，没有测试守着（要真发请求才走得到；方向对对齐粗检的影响在 `protocol.rs` 的用例里钉过）。

**未验证**：已安装版本里的真实框选与覆盖层点击；没有安装（装机要负责人另外点头，三个分支一起装一次）。
**回滚**：`git revert -m 1 <本合并提交>`（回到合并前的 `ocr-multilingual`，即 `d338a0d`）；整个分支都不要时直接丢弃分支，没有 push、没有安装。

### 新增 · 2026-11-01 — 截屏翻译：日文、韩文、阿拉伯文、泰文的截图读得出来（OCR 补第三遍），阿拉伯文原文的译文顶着右边起笔

**需求**：上一步「多语言翻译」（见下一条）让截屏翻译不再拒绝非中英文页，但 OCR（Swift 辅助程序，Vision）仍只读中英文——口径 8 留下的后续：让 OCR 读得出日、韩、俄、乌克兰、阿拉伯、希伯来、泰、越南、印地、希腊，以及法 / 德 / 西 / 葡 / 意 / 荷 / 波 / 土 / 印尼等拉丁语系的截图；
并核对覆盖层对从右往左的文字（阿拉伯文、希伯来文）、字号反推、折行合并判据在这些语言上的表现。

**结论先说**

留出的 1148 页测试页（同一个页面生成器、不同的字符串；2 倍图；19 种语言；字符错误率，真值已按评审意见修正，口径与数据见「验证」）：

| 语言 | 旧程序 | 新程序 | 怎么回事 |
|---|---|---|---|
| 日文 / 韩文 / 泰文 | 91.5% / 93.8% / 96.7% | **2.4% / 3.4% / 2.0%** | 旧程序读成乱码或丢掉；新程序在前两遍没读明白时补第三遍（自动识别语言） |
| 阿拉伯文 | 96.2% | **10.6%**（去掉两张渲染坏了的两栏页后 **7.0%**） | 同上；整页文字 6.6%，菜单 17.7% 最难 |
| 很小的选区：一个词、一个按钮（每种语言 120 张） | 读得出来（字符错误率 ≤ 20%）的比例：日 24% / 韩 0% / 阿拉伯 0% / 泰 1% | **59% / 69% / 83% / 84%** | 很小的图一律补第三遍；英 / 中 / 法 / 俄同样的 480 张输出一张没变 |
| 法 / 德 / 西 / 葡 / 意 / 荷 / 波 / 土 / 印尼 / 越南 / 俄 / 乌克兰 | 1.1%–5.4%（波兰文 12.8%：语料里几条超宽的串溢出视口，只算进「多读」；不含多读 2.3%） | **逐页输出不变**（只有俄文 2 页变了：页面里夹着外文词条的语言选择页，2.7% → 2.5%） | 旧的英文优先那遍就读得出来（与「该语言优先」那遍逐行相同），**不需要改** |
| 希伯来文 / 印地文（天城文）/ 希腊文 | 96.2% / 97.9% / 90.9% | 96.4% / 97.1% / 90.9% | **没解决**：Vision 的 `supportedRecognitionLanguages`（`VNRecognizeTextRequest`、新的 `RecognizeTextRequest`、`RecognizeDocumentsRequest` 三个接口给的是同一张 30 种语言的表）里没有这三种，传 `el-GR` / `he-IL` / `hi-IN` 会被静默忽略，读出来是形近字母的乱码 |

**中文、英文截图的输出与改动前逐项一致**（硬承诺）：4015 张控制组（真实网页 / PDF 截图与区域裁剪、SF Symbols 图标菜单、降质图、生成的英 / 中 / 繁体页）里 3987 张逐项相同（文字、位置、置信度、逐词框、底色与空白；只多了 `room_left`），
不同的 28 张全是页面里真有日 / 韩 / 泰 / 阿拉伯文词条的语言选择页；评审员 A 的 3652 张对抗图里 3644 张相同，不同的 8 张也是页面里真有外文（见「验证」）。

**为什么是「补第三遍」，不是别的办法**（先量后改；数据在下面）

- 实测（调参用的 666 页）：只有把该语言放在 `recognitionLanguages` 的第一位、或者打开 `automaticallyDetectsLanguage`，日、韩、阿拉伯、泰文才读得出来；两种办法的错误率几乎一样。
  一次 `perform` 里把 30 种语言都列进去不行——**只有第一个语言起作用**，后面的语言完全不起作用（`en-US,zh-Hans` 与 `en-US` 单独逐行相同，`zh-Hans,en-US` 与 `zh-Hans` 单独逐行相同；作者 5 页、评审员 B 在 36 页上都验证过）。
  所以**一遍 `automaticallyDetectsLanguage = true` 就能覆盖这四种文字**，不用先知道是哪种语言，也不用每种语言各跑一遍。
- 但不能无条件多跑一遍：补的这一遍很贵（见「验证 · 耗时」：真的外文页上比前两遍合起来还贵），而**绝大多数截图是中文、英文、拉丁语系、俄文，旧的两遍已经读得很好**。
  更不能换掉前两遍：「中、英文截图的输出必须与以前逐项一致」，而自动识别的输出与英文优先 / 中文优先并不逐字相同（同一批英文页 3.9% → 2.0%，是另一种读法，不是同一个读法）。
  所以：**前两遍原样不动；只在它们没把图里的字读明白时才补第三遍；补完只有读出了真的日文假名 / 谚文 / 阿拉伯文 / 泰文才改用它，否则 `chosen` 原样不动**，输出与改动前逐字节一样。
- **什么时候补**（`shouldTryAutomaticLanguage`）：
  - **很小的选区**（≤ 0.25 百万像素，约 500×500）一律补：补一遍只要几十到一百多毫秒，而前两遍的信号在这里最不可靠——检测器常常一块区域也找不到，英文优先会把 `ホーム` 读成置信度 1.0 的 `*-4`、把阿拉伯文读成置信度 1.0 的 `15, Lies`，被当成「读明白了」（评审员 B 的单词选区实验）；
  - 前两遍都什么也没读到；
  - 最终用的是英文优先那遍、读出 ≥ 4 行、其中置信度不到 0.5 的占 60% 以上：整页外文被英文优先读成乱码时行行都是 0.3，大图里「盖住的面积」判据会把它们当成读出来了（见下一条），一行读得很好的日期也不能把整页外文挡在门外；用中文优先那遍时不看这一条（带表情的中文菜单行行都是 0.3）；
  - 系统的文字区域检测器（`VNDetectTextRectanglesRequest`，几毫秒到几十毫秒、与语言无关；只在前几种情况没定下来时才跑）找到的文字区域，被前两遍读出的行盖住的面积不到 80%（不论哪一遍盖的：中文页是中文优先那遍盖的，英文页是英文优先那遍）。
    「盖住」只认置信度不低于门槛的行：读歪的乱码多半只有 0.3–0.5，算进去就把读不出来的文字当成读出来了。图不大（≤ 2.5 百万像素）门槛 0.5，大图 0.3（带图标、表情的中文菜单、很小的字本来就常常只有 0.3–0.5，大图里这样的行多，用 0.5 会白补很多遍）。
    检测器没找到区域时，前两遍读出的最高置信度低于 0.7 也补。
- **什么时候采信**（`hasForeignText`）：只看置信度 ≥ 0.5、框高 ≥ 7 像素的行；个数只数**不同的字母**（附在字母上的长音符 `ー`、延长符 `ـ`、声调与元音符号接着算一段、自己不算个数）：
  有一行连着 ≥ 3 个同一种文字的不同字母；或者连着 ≥ 2 个且置信度 ≥ 0.99（`설정`、`ホーム`：很短的选区，一个词就两三个字，置信度是满的）；或者至少有两段（每段连着 ≥ 2 个，可以在不同的行里）；
  **很小的图里**，韩文 / 阿拉伯文 / 泰文连着 ≥ 2 个、置信度 ≥ 0.5 也采信（一个词就两个字，第三遍给的置信度多半只有 0.5），但整张图里这几种文字的字母要占一半以上；假名不放宽。
  图标、符号、噪点被读歪时英文页和中文页里也会冒出个别假名 / 谚文 / 阿拉伯字母，过不了这一关；评审抓到的几类假的外文：
  - 把中文读成片假名：有十几个汉字长得和片假名一模一样（`力` `カ`、`才` `オ`、`八` `ハ`、`一` `ー`），很短的中文选区 `才一` 被读成置信度 1.0 的 `オー`——长音符不再算个数，并且读出的假名如果全是中文优先那遍在同一位置读出的汉字的形近字就不算证据（`isExplainedByChinese`）；
  - 小字被读成一长串同一个假名（真实网页 8 像素高的一行 → 17 个 `う`）：按不同的字母算，重复不增加个数；
  - 一行中文里夹着两个被读成谚文的杂点（`1102mm래퍼`）：很小的图里放宽的那条要求外文占多数；
  - 谚文兼容字母（`ㅡ` `ㅣ` `ㅁ` `ㅇ`，长得和横线、竖线、方框、圆圈一样）、阿拉伯文的装饰括号和货币符号、没有分配的码位：不认，字母与记号按 Unicode 的 general category 分。
- 试过没采用：
  - **补第三遍时关掉 `usesLanguageCorrection`**：四种文字的字符错误率不变，这一遍的耗时少四成以上；但 Vision 给的置信度整体低了一档（泰文置信度 1.0 的行从 88% 降到 11%），采信门槛 0.5 就会把少数真外文页挡在门外（留出的泰文页 60 张里 3–4 张）。要提速得连同门槛一起重调、重量，这次没动。
  - **补第三遍时把语言定死成检测到的那一种**（`ja-JP` 优先）：调参页上 7.1% 对自动识别 6.5%，没有收益。对「汉字多的日文短行」ja-JP 优先能读出自动识别丢掉的假名（评审员 B：`ja-sel-01`），但整体没有收益，没采用。
  - **每种语言各补一遍 / 按脚本逐个试**：耗时随语言数增长，而且一次 `perform` 里多放语言不起作用（见上）。
  - **用 `NLLanguageRecognizer` 判前两遍的输出是不是乱码**：日文页前两遍的输出（中文优先那遍读出的汉字）会被认成中文，把握中位数 0.91，韩文 0.74，与英文 / 中文 / 拉丁语系页（0.7–1.0）重叠，分不开。
- **时间上限**（评审员 A 指出「20 + 20 秒」的论证不成立）：前两遍用了 15 秒以上（慢机器、超大的图）就不补第三遍；补的时候到辅助程序启动后 40 秒还没出结果就放弃（第三遍放在后台线程里，超时留着，进程退出时一起结束），保留前两遍的结果——补第三遍是锦上添花，不能把已经读出来的结果搭进去，Rust 那边 OCR 的上限仍是 60 秒。
  检测器也只在需要时才跑（不再无条件跑）。

**覆盖层核对**（从右往左的文字、字号反推、合并判据；数据见下）

- **阿拉伯文、希伯来文原文：译文顶着笔画的右边起笔、往左边的空白里延伸**。以前译文一律从原文笔画的左边起笔、往右边的空白里延伸；阿拉伯文页的笔画顶着右边（容器的边），右边没有空白，译文只能缩小、截断（真窗口里侧栏的 `译文3…` `译文5…` `译文9…`），各行的位置也和原文对不上。
  现在：辅助程序多量一个 `room_left`（笔画左边的空白，和 `room` 对称，遇到竖分隔线停住），Rust 按文字的字母判每块是不是从右往左（`rtl`：阿拉伯文 / 希伯来文字母过半；夹着 `Wi-Fi` 这样的英文品牌名不影响），前端 `planBlock` 对 `rtl` 的块以笔画的右边缘为锚（文字框 `translateX(-100%)`、各行靠右），单行译文太长时往左延伸（不越过窗口的左边，和右边一样留 2 像素），多行的段落照旧按段宽折行。
- **译文每一行的排版方向由目标语言定**（评审员 A 的 P2-4）：目标语言是阿拉伯语 / 希伯来语时每行 `dir="rtl"`（Rust 的 `Block.target_rtl`、`lang::is_rtl`），其余 `ltr`；没译成、画的是识别出的原文时看原文的方向（`Block.rtl`）。
  第一版用 `dir="auto"`（按首个强字符猜），评审员 A 在真 WebKit 里复现：以 `Wi-Fi`、`iCloud` 这样的品牌名开头的阿拉伯文译文被判成从左往右，括号、句点跑到错的一边，同一块里各行的对齐也不一致；一行中文译文以阿拉伯文词开头会整行变成从右往左。
  **没做**：目标语言是阿拉伯语 / 希伯来语、而原文是从左往右的页面时，译文仍从笔画的左边起笔（行内方向对了，各行在块里靠右）。
- **字号反推**（`estimateFontSize`：对每个词量出「在哪个字号下恰好这么宽」，真 WebKit 的 canvas 量；页面真值字号来自 DOM。量的是「覆盖层字体量出来的字号」对「页面的 CSS 字号」，页面字体的字宽与覆盖层不同时 CSS 字号本来就不是唯一正确答案；没有量译文的视觉大小）：
  平均绝对误差 日文 0.5–0.7 px、中文 0.6–0.8 px、泰文 0.9–1.0 px、韩文 1.0–1.3 px，拉丁、西里尔文字 1.1–1.4 px（和英文一样；两套语料：折行段落页每种语言 9 页、全页型每种 68 页）；
  阿拉伯文页面用系统字体（`-apple-system`）时偏小 0.4 px（68 页 303 行，96% 在 ±20% 内），用 Damascus / Baghdad / Al Bayan 这几款老字体时偏小 3.4–4.3 px（24%–32% 在 ±20% 内）——字体和覆盖层的字体栈对不上，译文会比原文小一些。
  按字体拆：衬线体 Times New Roman 偏小约 2–3 px、Verdana 偏大 1–2 px，Georgia 与系统字体相近（评审员 B 拆的）。没做修正。
- **折行合并判据**（`merge_lines`）：**没改**，先量了（块编号真值；这一版的 OCR 输出在日 / 韩 / 泰 / 拉丁 / 俄的页面上与量折行时用的版本逐项相同，只有阿拉伯文 2 张按钮页多读出了字，所以数字没有重算）：
  - 拉丁字母、西里尔字母（法德西葡意荷波土印尼越 + 俄乌）：英文那条老判据照样起作用（下一行以小写字母开头 / 上一行以逗号连字符结尾时合并），合并率与英文相当（英文 27.5%、俄文 30.4%）；这些页上旧程序本来就在用，不是这次引入的。
  - **日文**：中文折行判据（`capture/zh_wrap.rs`）对日文照样起作用——68 页（各种页型）里 716 对相邻行合并了 51%，**0 次误合并**。评审员 B 复算时指出口径：这 716 对来自各种页型，折行段落页（9 页）是 198 对、合并约 70%；去掉 34 对「同一个视觉行被 Vision 切成两段」（永远不会被合并）后，折行对的合并率约 54%。
    日文的逗号 `、` 和中文的顿号一样不算正文标点，句中没有 `。` 的头一对常常合不上（夹具 `ocr-ja-paragraph.png` 里第一段只合了中间一对）。以前日文页读不出来，这条路从来没有走过；现在走通了，用夹具和测试钉住（「宁可漏合、不可错合」）。
  - 韩文 0.7%、阿拉伯文 0%、泰文 0.5%：没有大小写，也没有中文那样的句内标点判据，一行一块各译各的；每一行都译，译文可能不通顺——要不要放开另说，需要新的判据和新的评估（这次量出的基线：韩文 609 对、阿拉伯文 253 对、泰文 399 对相邻行）。

**做法**

- `tools/ocr.swift`：新增文字分类 `foreignGlyph`（按区块认文字、按 Unicode general category 分字母与记号）、`foreignRuns`（连着的不同字母数）、`isCoherentForeignLine`、`isExplainedByChinese`（形近字防线）、`hasForeignText`（采信条件）；`textCoverage` / `shouldTryAutomaticLanguage`（触发条件）；`canAffordAutomaticPass` / `finishesWithin`（时间上限）。
  入口在前两遍之后：（按需）检测文字区域（独立一次 `perform`，不碰前两遍）→ 判断 → 在后台线程里补第三遍（`automaticallyDetectsLanguage = true`，有期限）→ 采信才换。新增输出字段 `room_left`（可缺省）。
  环境变量（调试和测试用，应用本身不设）：`SENSE_OCR_TRACE=1`（stderr 打一行 `trace: rects=… triedAutomatic=… usedAutomatic=… timedOut=…`）、`SENSE_OCR_PASSES=2`（只做前两遍）、`SENSE_OCR_THIRD_PASS_BUDGET_MS`（改第三遍的期限）。自检新增约 130 处 `check(`（有的在循环里：每个文字区间的头尾码位、每个边界值）。
- `src/capture.rs`：`OcrLine.room_left`、`Block.room_left` / `rtl` / `target_rtl`、`is_rtl_text`、`choose_target` / `set_target_direction`；注释改成实情（`OCR_TIMEOUT`、`capture_target`）；`src/lang.rs`：`is_rtl`。
- 前端：`overlayLayout.ts`（`planBlock` 对 `rtl` 的块以右边缘为锚、用 `room_left`，`BlockPlan.anchor` / `dir`，`textDirection`）、`TranslateOverlay.tsx`（按 `anchor` 贴边、`dir={plan.dir}`）、`lib/ipc.ts`（`room_left` / `rtl` / `target_rtl`，可缺省）。
- 夹具与测试：`tests/fixtures/` 新增 11 张（日文设置页 / 单行按钮 / 折行段落、韩文聊天、阿拉伯文设置页、泰文菜单、俄文文章、法文表单，加三张很短的中文选区 `才一` `@力一` `力一 八一`；来源 HTML 在 `src/`，文字都是自己写的）；
  `capture.rs` 新增 15 个测试：用真 Vision 的 11 个（日文页、日文单行选区、日文折行段落、韩文、阿拉伯文 + `rtl` + 左边空白、泰文、俄 / 法补不补第三遍输出都一样、形近字的短中文选区、中 / 英文截图逐项一致、日韩阿泰确实采信第三遍、第三遍超时放弃）和 `room_left` / `rtl` / `target_rtl` / `is_rtl` 的 4 个；前端新增 14 个（`textDirection`、贴右边起笔的各个边界）。
- **没动**：前两遍的语言列表与挑选逻辑（`pickRecognition`）、中文折行判据、翻译提示词与协议、`SENSE-v1.0/spec/`、Key / 钥匙串、`OCR_TIMEOUT`（60 秒）。

**评审后改了什么**（第一轮两位独立对抗评审：A 查代码与测试、B 查评测方法与数字；P0 1、P1 7，全部处理）

第一轮（两位独立评审员各自造语料、自己重跑，不改工作区）：A 查代码、测试和「中英文逐项一致」——P0 1 / P1 2 / P2 4 / P3 8；B 查评测方法与数字——P0 0 / P1 5 / P2 8 / P3 12。

**P0 / P1（全部已修）**

1. **A P0-1　很短的中文选区被第三遍读成片假名**（已复现）：`才一` → 置信度 1.0 的 `オー`，`@力一` → `@カー`，翻译方向从「中→英」变成「日→中」；他的 500 张短选区图里 47 张输出变了（11 张旧输出是对的、19 张旧输出是空的）。
   根因：长音符 `ー` 算进了长度，`オー` 满足「连着 2 个且置信度满」；第三遍把长得和片假名一模一样的汉字（`力` `カ`、`才` `オ`、`一` `ー`）读成了假名。
   **修**：长音符接着算这一段但不算个数；读出的假名如果全是中文优先那遍在同一位置读出的汉字的形近字就不算证据；很小的图里假名不放宽。评审员的 7 张原图输出现在与旧程序逐项相同，三张做成了夹具。
2. **A P1-1　「中、英文截图逐项一致」没有任何自动化测试守着**（已复现）：他做了一个变异（每张图都补第三遍，只要「第三遍里没有汉字」或「中文页里有连续汉字」就采信），当时 15 个真 Vision 用例全部通过。
   **修**：辅助程序加仅供测试的 `SENSE_OCR_PASSES=2`（只做前两遍）；3 个新的真 Vision 用例——15 张中 / 英文夹具逐项比整个 JSON、俄 / 法同、日韩阿泰确实采信了第三遍；同一个变异现在被其中 3 个用例杀掉。
3. **A P1-2　耗时的说法与实测不符**（已复现）：「第三遍约是前两遍的一半到一倍，20 + 20 秒仍在上限之内」不成立——真的外文页上第三遍比前两遍合起来还贵 15%–41%，大尺寸英 / 中终端截图每张多花 2–3 秒。
   **修**：所有说法按实测改正（见「验证 · 耗时」）；前两遍用了 15 秒以上不补；第三遍放在后台线程、到启动后 40 秒放弃（保留前两遍的结果）；检测器只在需要时才跑；新增用例把期限改成 1 毫秒，走一遍「放弃」那条路。
4. **B P1-1　真值脚本把 CJK / 韩文 / 泰文每个折行的首字算进上一行**（已复现）：WebKit 对软换行后那一行的第一个字先给一个宽 0、落在上一行行尾的矩形；日 / 韩 / 泰的字符错误率被夸大 1.5–2.3 倍（日 6.7% → 2.9%）。方向对新程序不利，不推翻「新比旧好」，但绝对数不对。
   **修**：只认宽度 > 0 的矩形；留出集与调参集全部重新渲染（PNG 逐像素相同）、重新评分；评分口径也补了 NFKC、去掉不可见的方向控制符、弯引号并成直引号、去掉 `.strings` 的占位符 `^0`。本条目里的数字都是修正后的。
5. **B P1-2　阿拉伯文「多读约 3.7%」不是图标读成字母**（已复现）：93% 来自 2 张渲染坏了的两栏页（`dir="rtl"` + `column-count:2` 在 WebKit 里右栏被推出视口、英文词叠在阿拉伯字上）。**修**：数字按「含 / 不含这两页」都报，去掉「图标造成多读 3.7%」的说法（菜单、聊天页里的多读约 0.3 个点）。
6. **B P1-3　很短的选区（一个词）召回远低于报的 98%–100%**（已复现）：韩文 1/16、日文 3/16；`설정`（第三遍置信度 0.5）、`ホーム`（英文优先给了置信度 1.0 的 `*-4`，根本没触发）正是反例。
   **修**：很小的选区一律补第三遍；很小的图里韩文 / 阿拉伯文 / 泰文连着 ≥ 2 个、置信度 ≥ 0.5 也采信（外文要占多数），假名不放宽。短选区语料 1920 张：读得出来的比例日 24% → 59%、韩 0% → 69%、阿拉伯 0% → 83%、泰 1% → 84%；评审员 B 自己的 48 个单词选区：韩 16/16、阿拉伯 8/8、泰 8/8、日 5/16。
7. **B P1-4　大图里整页阿拉伯文不触发**（已复现）：`ar-news-04`（2 倍图，3.34 百万像素）英文优先读成置信度 0.3 的整页乱码，大图把 0.3 的行算「盖住」，整页输出拉丁乱码。**修**：最终用的是英文优先那遍、读出 ≥ 4 行、其中置信度不到 0.5 的占 60% 以上，也补；这页现在触发、采信。
8. **B P1-5　「误触发约 21%、平均多花约 20 毫秒」与数据不符**（已复现）：评审员用最终程序重跑第一批控制组 1447 张，误触发 25.9%、平均多花 77 毫秒，真实整页截图里触发的第三遍中位数 1.4–1.9 秒。**修**：数字换成实测（见「验证」），不再写「几十毫秒」。

**第二轮评审（A、B 各自重跑）又抓到的两处，都是上面放宽的那条引入的（P0 级，已修）**

- B：很小的中文选区 `品吕回` 被读成 `마음 미` 并采信；A：很小的英文选区 `nu` `nun` `unu` 被读成泰文 `ทน` `ทนท`（泰文 `ท` `น` 和拉丁小写 `n` `u` 几乎同形）。**修**：很小的图里放宽的那条再加两道：中文优先在同一位置读出的汉字不少于外文字母就不采信；英文优先在同一位置读出字母数相当的纯拉丁字母串就不采信。两张做成夹具（`ocr-zh-lookalike-4.png`、`ocr-en-lookalike-nu.png`），A 的 6 张 `nu` 类图与 B 的 `品吕回` 输出与旧程序逐项相同；代价：短选区韩文读得出来的比例 69.2% → 66.7%（调参 65.0% → 63.3%），其余不变。
- 其它第二轮意见：A P2（形近字防线、期限算式没有真 Vision 用例守着：变异 B20 / B16 / B19 能活下来）**没补**，写进已知局限；B P2-1（重复字母的词 `ここ` `ルール` `いいえ` 读不出）、P2-2（第三遍在不同进程里输出可能不一样）、P2-3（短选区「留出」被看过）、P3 措辞：已写进已知局限 / 已改。

**我自己做回归时抓到、也已修的两处**

- 控制组 4015 张重跑时有两张被改了（P0 级：中文 / 英文截图的输出变了）：`reg-en-k8s-concepts-col.png` 里一行 8 像素高的小字被第三遍读成 17 个 `う`；`crop-zh-pdf-progit-p5-12.png`（700×30 的一行中文）读出 `래퍼`。根源是「很小的图一律补」放大了采信那一关的暴露面。
  **修**：个数按**不同的字母**算（重复不增加个数）；很小的图里放宽的那条要求外文占多数。
- 评审员 B 的 `vi-sel-02.png`（选区切掉了上一行的一半，Vision 把剩下的半截读成一行拉丁乱码，碰巧夹着 3 个泰文字母 `เมา`）被采信。**修**：每一行要连贯——外文字母不少于其它字母（汉字不算）。

  这几处修完之后，留出集里采信的页逐页不变（只有 2 页希伯来 / 希腊文的乱码不再被采信，调参集 1 页），短选区里读得出来的比例变化不超过 1 个百分点（调参集日 65.0% → 64.2%、泰 85.0% → 84.2%）。

**P2 / P3**

- A P2-1 误触发的代价（大尺寸终端 / 方框线截图补一遍多花 1–3 秒）：**没改**，写进已知局限；A P2-2 采信几乎只靠 Vision 的置信度档位：**部分**——加了形近字防线、不同字母数、每行连贯、很小的图要求占多数，剩下的依赖写进已知局限；
  A P2-3 文字范围：**已修**（按 Unicode 的 general category 分字母与记号，去掉谚文兼容字母、装饰括号、货币与宗教套语符号，半角长音符归记号，按字母而不是码位数；自检把每个区间的头尾钉住）；A P2-4 `dir="auto"`：**已修**（按目标语言定）；
  A P3：注释与代码不一致、自检条数、§2 测试数、检测器不必要地跑、`roomLeft` 缺竖分隔线用例（补了，评审员的变异现在被杀）、RTL 贴左边留 2 像素：**已修**。
- B P2-1 ～ P2-4（自动识别逐行判语言，个别行判错；汉字多的日文短选区不触发；日文竖排读不出；中 / 英文页里夹一小块外文不触发）：**没修**，写进已知局限（实测数字在里面）；
  B P2-5 留出集不是严格独立：**措辞已改**（「同一个页面生成器、不同字符串的测试页」，常数是在调参集上选的）；B P2-6 语料代表性：写进已知局限；B P2-7 字号反推的阿拉伯文数字来自 3 页 1 倍图：**已按 68 页重量**；B P2-8「拉丁 / 西里尔页不补第三遍」不实：**已改**（很小的图一律补，这些页的按钮、小菜单也补了，输出不变）；
  B P3：十几处数字与措辞（「触发 98%–100%」、表里漏了波兰文、`.strings` 条数、base64 长串其实是波兰文 301 条 / 土耳其文 246 条超宽串、采信数与触发数写混、版本标签、关语言纠错的耗时与漏页数、折行对数的口径、口径让绝对数偏高的几处、印地文页采信乱码的副作用）：**已改**。

**验证**

**识别**（真 Vision，渲染出的页面逐行对 DOM 真值；macOS 26.6.2、Apple M4）

- **评分**：字符错误率 = (编辑距离 + 漏读 + 多读) / 真值字符数；OCR 行与真值行按空间位置配成连通分量，分量内拼起来比（NFKC、去掉不可见的方向控制符、弯引号并成直引号、去掉 `.strings` 的占位符 `^0`、去空白）；真值只留完整落在视口里的行。「核心」不含多读。
  语料：`harvest.py` 从本机各应用的 `.strings` 取各语言的界面文字（289,329 条），`genpages.py` 拼成页面（文章 / 设置 / 聊天 / 表格 / 文档 / 混排 / 菜单 / 按钮 / 表单 / 语言选择 …，本机几十种字体、浅 / 深色），WKWebView 渲染成 PNG 并读出真值。字符串按下标奇偶分给调参集和留出集（互不相交）。
- **留出集**（1148 页，2 倍图）：见开头的表。按页型（去掉两张坏的阿拉伯文两栏页）：整页文字 日 1.7% / 韩 2.6% / 阿拉伯 6.6% / 泰 1.8%（旧程序 92.0% / 94.2% / 96.3% / 96.5%）；菜单 22.6% / 27.2% / 17.7% / 10.3%（旧 103.8% / 109.3% / 106.1% / 101.6%）；按钮 9.4% / 4.8% / 5.5% / 2.9%（旧 85.0% / 99.7% / 98.5% / 99.5%）；语言选择页 15.2% / 25.2% / 14.9%（页面里夹着多种文字，旧 34.9% / 33.1% / 35.8%）。菜单和小按钮最难（图标被读成字母、字很小、置信度低）。
  拉丁语系与西里尔字母：新旧逐页相同，错误率 德 1.1% / 西 1.1% / 法 1.3% / 葡 1.3% / 印尼 1.4% / 意 1.4% / 荷 1.5% / 俄 2.7%→2.5% / 越南 3.1% / 乌克兰 3.5% / 土耳其 5.4%（核心 1.9%）/ 波兰 12.8%（核心 2.3%：语料里有几条超宽的串，被撑出视口的整行正文真值里没有、OCR 照读，算进「多读」）。
  「只有第一个语言起作用」「拉丁 / 西里尔英文优先那遍就读得出来」两个结论评审员 B 独立复验：36 页（日 / 韩 / 泰 / 阿拉伯各 9 页）上 `L`、`L` + 其余 29 种、`en-US`、`en-US` + 29 种、`en-US,L`、`L,en-US` 逐页逐行相同；他自己写的越南 / 波兰 / 土耳其 / 乌克兰文 28 页上 `en-US,zh-Hans`、`L,en-US`、`L` 单独三者逐页逐行相同。
- **调参集**（666 页，1 倍图；常数是在这里选的）：日 91.5% → 2.0%（31 页）、韩 93.0% → 2.7%、泰 96.3% → 1.6%、阿拉伯 95.6% → 11.9%（核心 7.1%）。
- **其它条件下**（评审员 B 的独立语料，修正后的真值）：JPEG 55、0.75 倍、模糊下日 / 韩 / 泰的触发、采信与干净图一样，错误率日 0.1%–0.2%、韩 0.8%–0.9%、泰 0.6%–0.9%；阿拉伯文 0.75 倍丢了一页（见已知局限）；带阴影圆角的窗口、壁纸、半透明毛玻璃侧栏下四种文字全部触发、采信，错误率 0%–1.3%。

**很短的选区**（一个词、一个按钮、一两行；新增语料，8 种语言 × 调参 / 留出各 120 张：按钮 / 标签 / 菜单项 / 选项卡 / 带图标的行 / 粗体 / 带角标 / 两行，3–5 款字体、12–16 px、1–2 倍、浅 / 深色；字符串来自 `.strings`，调参 / 留出按下标奇偶分开）。读得出来 = 字符错误率 ≤ 20%：

| 留出 120 张 | 日 | 韩 | 阿拉伯 | 泰 | 中 | 英 | 法 | 俄 |
|---|---|---|---|---|---|---|---|---|
| 旧程序 | 24.2% | 0.0% | 0.0% | 0.8% | 69.2% | 86.7% | 95.8% | 88.3% |
| 新程序 | **59.2%** | **69.2%** | **83.3%** | **84.2%** | 69.2% | 86.7% | 95.8% | 88.3% |
| 输出变了的张数 | 53 | 116 | 117 | 114 | **0** | **0** | **0** | **0** |

调参的 120 张：日 12.5% → 64.2%、韩 0.0% → 65.0%、阿拉伯 0.0% → 76.7%、泰 0.0% → 84.2%，中 / 英 / 法 / 俄同样 0 张变。变坏的（字符错误率升 5 个点以上）留出集里只有泰文 1 张，调参集里日文 2 张、阿拉伯 1 张。

**触发与采信**（最终二进制，`SENSE_OCR_TRACE=1`）

- 留出集日 / 韩 / 阿拉伯 / 泰：触发 62/62、62/62、61/62、60/60；采信 59、60、61、60 页（95.2% / 96.8% / 98.4% / 100%）。6 页没采信：3 个汉字多、假名很少的日文按钮（`映画の追加先:` 只有 1 个假名）、1 个韩文按钮（`백업 삭제`）、1 个韩文语言选择页，和 1 页没触发的阿拉伯文混排页。调参集 31/31、31/31、31/31、30/30 全部采信。
  希伯来文 / 印地文 / 希腊文页（Vision 读不了）：采信乱码 32/60、16/60、0/60，输出多半从一种乱码换成另一种乱码。
- 拉丁语系与西里尔字母页：触发 22%–33%（触发的 176 页里 164 页是没跑检测器就定下来的：很小的按钮页、小菜单一律补），采信 0——只有 2 页俄文语言选择页例外（页面里真有外文词条）。
- 控制组 4015 张：2105 张很小的图（≤ 0.25 百万像素）一律补，采信 0；1910 张较大的图补了 399 张（20.9%），采信 28 张，全是语言选择页。真实整页网页 / PDF 截图（66 张）补了 16 张（24%），采信 0。

**不退步**（硬承诺：中文、英文截图的输出与改动前逐项一致）

- 控制组 4015 张（上一轮评估留下的真实网页 / PDF 截图与区域裁剪、SF Symbols 图标菜单 240 张、降质图 160 张、生成的英 / 中 / 繁体页）：与旧程序逐项相同 **3987 张**（文字、位置、置信度、逐词框、底色、笔画框、空白，只多了 `room_left`）；
  不同的 **28 张全是语言选择页**（页面里真有日 / 韩 / 泰 / 阿拉伯 / 俄文词条）：英 / 中文部分读对了或略好（`Français`、`Tiếng Việt`、`Português` 不再丢重音），外文词条读得出来。评审员 B 在 26 张这样的页上拆开量：英 / 中文部分字符错误率 7.1% → 0.2%，外文部分 77.9% → 33.0%。
- 评审员 A 的 3655 张对抗图，其中 3652 张可比较（终端 / 方框线、表单控件、星级、表情、SF 字体、符号字体、二维码 / 条码、各种像素格式、1×1、纯色、噪点、5K / 6K 大图、竖排、低对比、反色，形近字两两组合 529、英文短词 1216、中文数字、很短的中文选区……）：3644 张相同；不同的 8 张页面里真有外文（2 张前端页夹着阿拉伯文、6 张中 / 英 / 日 / 韩混排页：外文行读出来了，中 / 英文行不变）；另外 3 张 1×1 / 2×2 的图新旧都被 Vision 拒绝（退出码 3，和以前一样）。
- 反向：评审员 A 的 P0 那批原图（8 张）、`才一` 等三张夹具、评审员 B 的 `vi-sel-02`、我抓到的两张（`う` ×17、`래퍼`）全部输出与旧程序逐项相同。
- 没有的：评审员 A 提到的草书 / 行楷 / 手写类中文字体（本机没装；平假名本来就是草书汉字变来的，这类图很可能也会读成假名，没量）。

**耗时**（Apple M4；同一个二进制，`SENSE_OCR_PASSES=2`（只做前两遍）与默认交替各跑 3 次取中位数，差就是「检测器 + 第三遍」的全部额外耗时；量的时候机器负载 6–7，别的会话在编译，所以只看差和比值）：

| 图 | 前两遍 | 默认 | 多花 |
|---|---|---|---|
| 中 / 英文整页（1180×780 ～ 5120×3343，不触发） | 0.8–1.7 秒 | 同 | +0 ～ 90 毫秒（检测器） |
| 真实网页截图 5 张（docker / GitHub / k8s / MDN / Next.js，不触发） | 1.0–1.3 秒 | 同 | +0 ～ 93 毫秒 |
| 很小的图：460×70 英文按钮页 / 日文单词按钮 | 0.29 / 0.27 秒 | 0.43 / 0.39 秒 | +0.12–0.14 秒（×1.5） |
| 日文 1180×780 / 韩文 2360×1560 / 阿拉伯文 2360×1560 | 0.95 / 1.02 / 0.89 秒 | 2.14 / 1.98 / 1.37 秒 | +1.2 / +1.0 / +0.5 秒 |
| 日 / 泰 / 韩 5120×3343 密集页 | 1.28 / 0.92 / 1.20 秒 | 3.16 / 2.20 / 2.72 秒 | +1.9 / +1.3 / +1.5 秒 |
| 误触发的终端 / 方框线截图 5120×2880、6016×3384 | 2.5 / 1.5 秒 | 3.9 / 2.6 秒 | +1.4 / +1.1 秒（×1.6–1.7） |

  真的外文页上第三遍的耗时约是前两遍合起来（一次 `perform` 跑两个请求）的 0.5–1.5 倍（评审员 A 单独量到 1.15–1.41 倍），不是「一半到一倍」；真实整页截图里约 24% 会补一遍（采信 0）；评审员 B 用较早的数据量到触发了的真实整页截图第三遍中位数 1.4–1.9 秒、最长 7 秒（两遍中位数 2.3–5.6 秒）。最坏情况由时间上限兜底：前两遍 ≥ 15 秒不补、第三遍到启动后 40 秒放弃。

**测试**

- `cargo test --offline` 239 个全过（含 `lang::is_rtl`、`target_rtl`、`room_left` / `rtl` 的 4 个新用例）；其中 19 个要用到编好的辅助程序：它自带的自检 1 个、用真 Vision 识别 `tests/fixtures/` 里 23 张截图的 18 个（新增 11 个：日 / 韩 / 阿 / 泰 / 日文单行 / 日文段落 / 俄法 / 形近字 / 中英逐项一致 / 确实采信 / 超时放弃）；`npm test` 444 个全过（新增 14 个）；`npm run typecheck`、`npm run build` 通过，`cargo build` 无警告；`sense-ocr --selftest` 通过。
- **变异检验**：Swift 93 个（文字区间的每个边界、类别、连续段、形近字防线、每行连贯、占比、采信的每个阈值与分支、触发的每个分支与阈值、时间上限、期限、`roomLeft`）：89 个被自检杀掉，4 个是等价变异（泰文区间多包一段没分配的码位 ×2——类别判断已挡掉；记号单独出现「起头」——此时一段是空的；`runs.longest >= 1` 的预过滤）；评审员 A 的变异 M15 被 3 个真 Vision 用例杀掉。
  前端 21 个：20 个被杀，1 个是「左边多留 4 像素而不是 2 像素」的外观变异。Rust 7 个（`is_rtl`、`set_target_direction`、`choose_target`）全部被杀。

**真应用**（debug 构建 + 真窗口 + `SENSE_DEV_CAPTURE_PNG` + 隔离 HOME + 本地 mock 模型 + vite 开发服务器，不碰已安装的那份；`screencapture -l` 只拍自己起的进程的窗口）：日文设置页 OCR 15 行 → 15 块 → 译成中文；韩文聊天 7 行 → 7 块；泰文菜单 8 行 → 8 块；阿拉伯文设置页 15 行 → 15 块，译文贴着原文笔画的右边；中文 `才一` 1 行 → 方向「英文」（不是「日→中」）；英文图标页 6 行 → 中文。
  中文折行段落页（偏好「阿拉伯语」）里行尾的 `，` 出现在行首（每行从右往左排）；偏好默认（译成英文）时仍在行尾。

**未验证**：已安装版本里真实的 `screencapture -i` 拖框与覆盖层点击（后台控制发不了系统选框的鼠标事件；发布版也关了 `SENSE_DEV_CAPTURE_PNG`；也还没部署）；慢机器上第三遍真的超时（只用 1 毫秒的期限走过「放弃」那条路）；其它 macOS 版本的 Vision（置信度档位随模型版本变，本次只在 26.6.2 上量）；真实的公开网页（抓取要先问用户，没抓）；真实的 Retina 缩放模式、壁纸、深色半透明菜单；泰文无圈字体与常见的阿拉伯文 web 字体；译文质量（用的是 mock 模型）。

**已知局限**

- **希伯来文、印地文、希腊文读不出来**：macOS 的 Vision 不支持，读出来是形近字母的乱码，翻译会照常往下走、译文是胡编的，目前没有提示。印地文 / 希伯来文页里第三遍会采信乱码（32/60、16/60），页面里原本读对的数字、英文行可能变好也可能变坏（评审员 B 的 `hi-news-01`：日期行被换成乱码）。后续建议：读出来是乱码时给提示（要先有判据）。
- **竖排文字读不出来**（日文竖排 2 页实测 0 行，还会白补一遍）。
- **自动识别语言是逐行判语言的，个别行会判错**：阿拉伯文带项目符号的行读成拉丁乱码（评审员 B 的 6 张新闻页里 2 张，页字符错误率 11% / 7%，正常页 2.4%）；汉字多的日文短行丢假名，输出看起来像通顺的中文（`ja-sel-01` / `-04`：丢的是 `が` `した` `は` `における`……；很小的选区现在会补第三遍，`-04` 读对了，`-01` 第三遍也照中文读、照样丢假名）。我们的日文语料来自界面文字，片假名外来语多，新闻 / 法律 / 公文这类汉字多的日文没有覆盖。
- **中 / 英文页里只夹一小块外文**（引文、评论、页脚的语言切换）不会补第三遍（评审员 B：整页 8 张 + 带页脚语言切换的整页 4 张全部没有触发），那一块仍读不出；只框这一小块时会触发、读得对。
- **触发靠前两遍读得怎么样判断，仍有漏法**：一行读得很好的数字 / 日期 + 检测器找不到区域的整页外文不会补（评审员 B 的 0.75 倍阿拉伯文新闻页：`rects=0`、英文优先读出 3 行，含一行置信度 1.0 的日期，整页乱码）。
- **很小的选区里**：只有 1 个假名的词（`戻る` `開く` `次へ`）、2 个假名且置信度 0.5 的词、以及重复字母的词（`ここ`、`いいえ`：按不同的字母数只算 1–2 个）读不出来；形近字防线与期限算式只有自检守着（评审员 A 的变异在真 Vision 用例里能活下来）（假名不放宽：长得像片假名的汉字最容易在这里冒出来）——日文单词选区约 6 成读得出来。
- **形近字**：整串由「长得和片假名一模一样的汉字」组成（评审员 A 造的 `工口力夕卜八二千三`），而中文优先那遍又没读出它们时，第三遍的片假名（≥ 3 个不同的字母，或 2 个且置信度满）仍会被采信；真实文字里没见到。中文页里夹着的日文商品名（`花王 メリーズ 纸尿裤`）第三遍也读不出来（假名被丢掉），补了、没采信，输出不变。
- **采信主要靠 Vision 的置信度**（≥ 0.5；很小的图和「两个字」还要看更高的档位）：档位随模型版本变，换系统后要重量（夹具 README 里写了怎么看）。
- **耗时**：很小的图一律补（+0.1 秒）；整个控制组 62.4% 补了第三遍（绝大多数是很小的图），较大的图约 21% 会补一遍，真实整页截图约 24%；大尺寸的终端 / 方框线截图补一遍 +1–3 秒；真的外文页上第三遍比前两遍合起来还贵。前两遍 ≥ 15 秒不补、第三遍到启动后 40 秒放弃，所以慢机器、或机器很忙（比如正在编译）时，日文 / 韩文的大图可能保持老样子（读不出来）；放弃后后台线程还会占着 CPU，直到辅助程序随后退出。
- **第三遍不保证每次输出相同**：Vision 那一遍在不同进程里偶尔不一样（评审员 B：同一张希伯来文页连跑 6 次采信 3 次）；前两遍是确定的。短选区表里「留出」那一半在开发中被看过（中间版本都跑过），所以不是严格没参与决定。
- **评测的局限**：语料是系统界面文字 + 自己写的页面渲染出来的，不是真实的公开网页；「留出集」与调参集共用同一个页面生成器，触发 / 采信的常数是在调参集上选的，评审员的独立语料里发现的问题都已修，修完之后没有第三套从没参与过任何决定的语料；没量：真实的 Retina 缩放模式、壁纸、深色半透明菜单、泰文无圈字体、常见的阿拉伯文 web 字体。
- **译文方向**：目标语言是阿拉伯语 / 希伯来语、而原文从左往右时，译文仍从笔画的左边起笔。
- **折行**：韩文、阿拉伯文、泰文一行一块各译各的（不合并），译文可能不通顺；日文只合并约一半（见上）。

**回滚**：`git revert` 本次的两个提交（代码、文档）；无数据迁移。回滚后日文 / 韩文 / 阿拉伯文 / 泰文的截图又读不出来，阿拉伯文原文的译文又从笔画左边起笔。已安装的版本见 §3。

### 发布 · 2026-11-01 — 全部分支并入 `main`、推送、本机安装

负责人要求合并所有未合并分支并推送、安装。`main` 现在含：带编号协议与它的后续修复、英文硬折行合并、多语言翻译（22 种目标语言）、截屏翻译读日 / 韩 / 阿拉伯 / 泰文、自动更新（Release 机制与应用内更新器）。已推送 `origin/main`（`65aa3f0..55354f3`，快进），已装到本机 `/Applications/SENSE.app`（装前备份在 `~/cpcsoft/SENSE-app-backups/SENSE-before-multilingual-ocr-update.app`）。**没有创建 GitHub Release**，应用内更新器要等第一个 Release 才有东西可更新。实测：前端 626、Rust 423 全绿。回滚见 MAINTENANCE_RULES.md §3 同日最后一行。

### 新增 · 2026-11-01 — 多语言翻译：自动识别原文语言，默认译成中文（中文则译成英文），可选多国语言

**需求**：「加入对多语言之间的翻译支持，自动识别原文语言，默认翻译为中文，如果原文是中文也默认翻译为英文，提供多国语言翻译选项。」

**之前 → 现在**：以前只有中 ↔ 英——长文翻译按「汉字 ×2 ≥ 拉丁字母」判方向（日语因为带汉字会被译成英文）；截屏翻译对日文、韩文、俄文页直接报「目前只支持中英互译」；没有选目标语言的地方；
法语、德语这类拉丁字母的外语单词会被当成英文送进英文词典。现在：自动识别 22 种原文语言，默认译成中文、原文是中文就译成英文，输入框右边的「→ 自动」可以改成别的目标语言，长文翻译与截屏翻译共用这个设置。

**口径**（需求 + 我定的，请负责人确认）

1. **自动识别原文语言**：本地规则，不发请求、不加依赖。先看书写系统（假名 → 日语、谚文 → 韩语、西里尔 → 俄 / 乌克兰语、阿拉伯 / 希伯来 / 泰 / 天城文 / 希腊文各一种；汉字圈对拉丁字母沿用截屏翻译一直用的「汉字 ×2 ≥ 拉丁字母就是中文」），
   拉丁字母再按各语言的高频虚词、问候词、特征字母（ß ñ ğ ł đ ơ…）打分。**有把握才报语种**（界面写「原文 · 日语」）；没把握（太短、没有证据）按「拉丁字母 = 英文」处理——和以前一样——但界面写「原文 · 自动识别」，不声称认出了英文。
2. **默认方向**：原文是中文 → 英文，其它 → 中文。**默认方向的提示词与改动前逐字节相同**（长文翻译、截屏翻译里写的仍是「中文」「英文」；单测把改动前的整段提示词原文钉着，评审员把 HEAD 与现稿的 `format!` 并排编译，中、英各 333 字节相同）。
3. **多国语言选项**：22 种（中文、繁体中文、英、日、韩、法、德、西、葡、意、俄、乌克兰、阿拉伯、希伯来、泰、越南、印尼、土耳其、印地、荷兰、波兰、希腊）。语言表只在 Rust 里（`lang.rs`）有一份，前端从 `translate_languages` 取，不另列。
4. **选的语言就是原文本身时退回默认方向**（译成自己没有意义）；简体 → 繁体不算同一种，照译。**只有"确认"是同一种语言才退回**——没把握的识别不推翻用户明确的选择（`Joyeux anniversaire` 没认出法语，选了英文就译成英文，不能当成"已经是英文"）。
5. **查词卡仍只做中 ↔ 英**：契约里词条的 `lang` 只有 `en` / `zh`（冻结，没动）。原文是别的语言、或者手选了别的目标语言，**一个词也走普通翻译**（两栏对照）；选了中文 / 英文、方向仍落在中英之间的，照走查词卡。
6. **偏好存 `settings.json` 的 `translate_target`**（`auto` 或语言代码，缺省 = `auto`，手改成认不得的值按 `auto`），Rust 持有；存不上时选择退回「最近一次确认存下的值」，并在面板里写出原因。
7. **中文句子里引一小段外文，按中文算**：`请把“よろしくお願いします”翻译成中文` 译成英文，不是「日语 → 中文」的空转。引文占大头的（`错误信息（Unable to connect to the server）`）、外面只是个人名或标签的（`村上春樹『ノルウェイの森』`）仍按整段判。代价见「已知局限」。
8. **这次不动 OCR**：截屏翻译的识别（Swift 辅助程序，Vision 的语言列表只有 `en-US`、`zh-Hans`）仍只读中英文——日文、韩文、俄文页的截图读不准，是另一个（要新夹具、新评估）的任务；翻译这边只做到"目标语言可选、不再拒绝非中英文"。**这个后续已经做了，见上一条（「新增 · 2026-11-01 — 截屏翻译：日文、韩文、阿拉伯文、泰文的截图读得出来……」）。**

**做法**

- `src-tauri/src/lang.rs`（新）：语言表、`detect`、`resolve_target`、`Plan::dictionary`。
  - 汉字圈里分中 / 日 / 韩：**日语** = 有假名，并且（没有汉字，或平假名紧挨着汉字——送假名和助词几乎总是这样，组合浊点 `で` = `て` + `゛` 不隔断——或假名有汉字的两倍）；**韩语** = 有谚文且（没有汉字，或谚文有汉字的两倍）。
    **有歧义时刻意偏向中文**，因为误判的代价不对称：把中文句认成日 / 韩，结果是"译成中文"的空转（最糟）；把夹少量汉字的日 / 韩认成中文，只是被译成英文（仍有用）。
    **中文独有的字**（们 这 说 请 译 吗 吧 你 您……约 60 个简体字，日语不用或写法不同）出现在引号之外，整句就是中文（`日语里的ありがとう是谢谢的意思`）。
  - **引号 / 书名号 / 括号里引的外文不决定整句**：外面是 ≥4 个汉字、其中有中文独有字的中文句子，引文又不压倒外面（引文字母数 ≤ 外面汉字数的 3 倍，其中拉丁字母 ≤ 2 倍——和「汉字 ×2」同一把尺，引英文时结果与原来的规则一样）→ 中文。
    引号只按成对的算，一长串没配上对的开括号不会让扫描变成平方（线性，有单测计时）。
  - 拉丁语系的词表**包含外语之间共有的高频词**（en / la / de / un……，给每个收了它的语言各加分，不影响外语之间的排名，却不让真正的那种语言被只收了这个词的邻居抢走），
    **只排除在英文里也高频的词**（no、do、war、to、as、com、eu、var、ben、over……；单测里有一张英文高频词表守着，外语词表里混进一个就变红）。
    英文表拆成**核心词**（2 分）和**软词**（in is no me as on an do to so was her will of he also back up use one had out…，在荷兰语、西班牙语、波兰语、德语里同样高频，只算 1 分）：英文要至少 1 个核心词才算"有把握"，门槛 3 分。
    有小写字母的文字里，**2–4 个字母的全大写缩写不当词**（`MIT` 不是德语的 mit；`DANKE`、`MERCI` 这类 5 个字母以上的大写词和整段全大写的标题照常匹配）。
  - 弱音符（à ê ô ò ã ç ä ö ü…，几种语言共用）每种语言**最多加 2 分**，单靠它们不会"有把握"；强证据（ß ñ ğ ş ł đ ơ ư、声调元音、葡语的 `ão` / `õe`）照常加分。
  - **分解形式（NFD，从访达 / 终端复制的文字常见）**：先按一张 501 项的组合表（用 Python 的 `unicodedata` 生成，二分查找）组合成预组合形式再打分。
  - 西里尔文字单独按特征字母和写法不同的虚词分俄 / 乌克兰语，没证据按俄语处理但不声称。只扫前 3000 个字符判语种（字母数整段数一遍，线性）。
- `commands/language.rs`（新）：`translate_languages`（当前偏好 + 语言表）、`set_translate_target`（只收 `auto` 或表里的代码，原子写、不冲掉别的字段）、`plan_translation`（这段输入认出什么、译成什么、走不走查词卡）。
- `commands/longtext.rs`：目标语言按偏好 + 原文语言取；开始翻译就 emit `sense://longtext-lang`（在读钥匙串、发请求之前，所以失败的翻译两栏标题也有语种）；结果里 `#[serde(flatten)]` 再带一份；提示词抽成 `system_prompt(target)`。
- `capture.rs`：`translate_target` 换成 `capture_plan(blocks, pref)`（返回目标语言和对齐粗检的方向；`capture_target` 只剩测试在用）；偏好是 `auto` 时中文、英文页的方向与以前逐例一致（单测里 11 处老断言原样保留，另有"新规则 = 老规则"的两千多例对拍）；识别出来全是数字、符号才拒绝。
- 前端：`lib/languages.ts`（偏好 store、`parsePair`、两栏标题）、`features/lookup/TargetPicker.tsx`（输入框旁一颗按钮 + 展开在输入框下面的面板。**没用 `<select>`**：系统下拉会让无边框窗口失焦，而失焦就自动收起；
  **也不是浮层**：展开在文档流里，不用管定位、界面缩放和点哪儿会关；面板最高占 60%，语言那一块自己滚动、滚动条常驻可见——macOS 的滚动条默认不显示，160% 字号下 23 个语言只看得到 8 个，用户不会知道下面还有；标题和错误提示在滚动区外面）、
  `features/lookup/inputFlow.ts`（输入框提交流程、选语言、选择器的 Esc 抽成无 React 依赖的纯函数，node 下就能测）、`LookupView.tsx`（选完收起、焦点回输入框；存失败时面板留着写出原因；选择器开着时 Esc 先收它，不把整个窗口收了；重试也走路由、但不清输入框里用户后来打的草稿）、
  `route.ts` 的 `routeOf` + `store.ts` 的 `routeInput`（带序号：连按两次回车，慢的那次作废）、`LongTextView.tsx`（两栏标题标语种；段落 `dir="auto"`，阿拉伯语 / 希伯来语从右往左；标题栏窄窗口下整块换行；
  **译文和原文一样时写一条说明**——写完、没出错、没中断、去掉空白后相等才显示；原文语言已确认就不说「原文可能本来就是目标语言」）、
  `reading.ts` 的 `shouldCheckGrammar` 新增 `sourceLang`——**语法检查是英语的，只对确认是英文的原文发**。
- `tools/mock-provider.mjs`：日志里每个请求多一行 `task=… target=…`（无 Key 的端到端验证靠它看发给模型的提示词里目标语言是什么），`mockProvider.test.ts` 拿 Rust 源码对拍提取目标语言的正则。
- `App.tsx`：仅 debug 构建的 `SENSE_DEV_LOOKUP` 改成走与回车同一条路由。

**影响面**：新增 `lang.rs`、`commands/language.rs`、`languages.ts`、`TargetPicker.tsx`、`inputFlow.ts`；改 `longtext.rs`、`capture.rs`（+ `zh_wrap.rs` 一行注释）、`lib.rs`（3 个命令）、`LookupView.tsx`、`LongTextView.tsx`、`store.ts`、`route.ts`、`reading.ts`、`ipc.ts`、`App.tsx`、mock 及其类型声明。
**没动**：`SENSE-v1.0/spec/`、查词提示词（`system-word*.txt`）与缓存 key、OCR 辅助程序、Key / 钥匙串、`settings.json` 里已有的字段。

**验证**

- 单测：Rust 176 → 224，前端 325 → 430（并入 `main` 之后合计 Rust 370、前端 438；这一行是并入前的数，括号里是当时的用例范围：识别器各语言的整句 / 一两个词 / 特征字母、英文句子绝不被认成外语、与老方向规则逐例对拍、日 / 韩 / 中的边界、引号与中文独有字、NFD 与 NFC 结论一致、取舍矩阵、查词卡分流矩阵、偏好读写与不冲掉别的字段、序列化形状、提示词逐字节不变、
  路由竞态、选择器的存失败 / 先发后到 / 存盘中再点同一个、语言事件按 request_id 过滤与订阅取消、订阅期间被取代不再发请求、语法检查只对英文、输入框提交流程与 Esc 的纯函数、选择器与标题栏与说明条的渲染、接线钉子（`wiring.test.ts`：源码片段匹配，盯 `LookupView` / `LongTextView` / `App` 里「有没有把纯函数接上」）、mock 对拍）。
  `npm run typecheck`、`npm run build`、`cargo build` 无告警。
- **变异检验**（改坏一处逻辑看测试红不红）：我自己的两套——Rust 42 个、前端 46 个，**最终全部被杀**（过程中有几个一开始存活，补了能区分它们的用例：弱音符加分封顶、西里尔特征字母、「先发的保存成功得晚」的竞态、引文规则的两条门槛、没有预组合形式的组合符号当分隔符、非拉丁文字引文的 3 倍上限；另有 9 个变异的匹配串在后来的重构里失效了——脚本只报一句「原文没找到」、不会变红——已按现在的代码重写并重跑，上面的数是重写之后的）。
  评审员 B 另做的 42 个前端变异：第二轮时 31 个里有 17 个存活（`LookupView` / `LongTextView` 的接线没有任何测试盯着），补了接线钉子与纯函数单测后第三轮只剩 6 个；这一轮把剩下的几处（`inputActions` 动作表的三项、回车的输入法判断、选择器按钮只开不关）也钉上之后重跑：**41 个被杀（其中 20 个只靠接线钉子），1 个存活——是等价变异**（没有语言时面板的显示条件：按钮本来就不渲染，打不开）。
- **真实语料校准**（本机 63000 条各语言应用界面串 + 3180 行英文技术文档；界面串里 en.lproj 混着中文、es.lproj 混着英文，所以只看"确认的结果"；最终代码上重测）：
  拉丁语系确认的结果里正确率 fr 98.0% / de 98.9% / es 99.0% / pt 98.8% / it 97.3% / nl 97.9% / pl 99.1% / tr 98.8% / vi 99.5% / id 98.8%（余下几乎都是应用里没翻译的英文串，不是误判；界面串很短，确认覆盖 26%–91%，其余按"没把握"处理）；
  **英文界面串 2916 条里 1 条被确认成外语**（`Maximal number of concurrent connections per proxy server for non-WebSocket requests` → 意大利语：per、non 都是意大利语虚词），**英文文档 3180 行里 2 条**（一行 `import …` 代码、一行带 ß 的人名署名）；
  真实英文句子（≥8 词、有句末标点）303 行里 299 行（98.7%）确认为英文，其中 8–12 词的 201 / 205（98.0%）；没确认的 4 行是一行代码、一行 emoji 开头的 markdown、一行只剩半句的、和 `Create a regular expression from a parsed glob pattern.`（只有一个核心英文词）。
  评审员另用一份英文散文语料量到 8–12 词约 92%（软词降级的代价：门槛比降级前高）。
  非拉丁文字（只算含该文字的串）：中 97.5% / 韩 97.3% / 阿 97.2% / 希伯来 96.9% / 希腊 98.1% / 印地 97.8% / 泰 98.0% 确认且正确、确认但认错 0 条（希伯来 1 条是夹着法文词的混排串）；日语 92.1%，认错的 7.0% **全部是被认成中文**——纯汉字的日语标签（`設定`）和汉字 + 片假名的短语（`文書作成サポート`，190 条），都是上面说的有意偏向；
  俄语 47%、乌克兰语 70.5% 确认、其余没把握（短词没有特征字母），**0 条确认但认错**。校准过程中先后修掉的真实缺陷：①拉丁语系互相串（我把 en / la / de / un 这类外语共有的高频词删了，西语、法语反被荷兰语 / 葡语抢走）；
  ②乌克兰语一律判成俄语且"有把握"（最高 48.9% 认错）；③越南语满篇 à ê ô ò ã 被逐个累加成法语 / 意大利语 / 葡语；④分解形式（NFD）的越南语被拆成碎片、命中别的语言的虚词。
  NFD 对照：整份 63000 条转成 NFD 后，拉丁语系和西里尔语 39000 条的结论与 NFC **逐项相同**；阿拉伯文 4 条、韩文 52 条不同，全是「一小段非拉丁文字 + 几个拉丁词」的混排串（一个谚文音节拆成 2–3 个字母、权重更大，由「没把握」变成「韩语」），没有一条从一种确认变成另一种确认。
  另做了 20 万个随机 Unicode 串（含引号、组合符号、代理区边缘）的模糊测试：不崩、输出 20 万行、「没有语种却确认」0 条；5 MB 量级的超大输入（拉丁文、汉字、500 万个没配上对的引号、250 万个组合符号、中日混排）逐个跑，整个探针进程（含读写整段文本）都在 0.6 秒以内、检测本身 < 60 毫秒，没有平方级的耗时。
- **真实二进制**（debug 构建 + 隔离 HOME + 本地 mock 模型，不碰你已安装的那份；debug 二进制读 `devUrl`，验证时在 1420 端口起了 vite 开发服务器，用完已关）：长文——自动·法语 → `target=中文`、中文 → `英文`、日语 → `中文`；偏好日语 + 英文单词 `charge` → 走翻译（`task=longText target=日语`），不查词卡；偏好 `zh-Hant` → `繁体中文`；偏好中文 + 中文句 → 回退 `英文`；
  偏好英文 + 英文句 → 回退 `中文`（并照常发语法检查）；偏好英文 + 没认出的法语短句 → 照选的译成 `英文`；偏好英文 + 西班牙语 `No he recibido el correo` → `英文`（不被当成英文）；自动·`charge` / `落实` → 仍走查词卡（`task=word`）；法语、日语原文**不发**语法检查。
  引文：`请把“よろしくお願いします”翻译成中文`、`请翻译下面这句话：“ありがとうございます”` → `英文`；`请翻译下面这句话：“Where is the station?”`、`提示：“Your session has expired. Please sign in again.”` → `中文`；`村上春樹『ノルウェイの森』` → `中文`。
  截屏（`SENSE_DEV_CAPTURE_PNG`，真 OCR → 真合并 → 真请求）：英文夹具自动 → `中文`、偏好日语 → `日语`；中文折行段落夹具（10 行 → 5 块，与改动前一致）自动 → `英文`、偏好中文 → 回退 `英文`、偏好法语 → `法语`。
  窗口截图里两栏标题是「原文 · 法语」「译文 · 中文」「原文 · 自动识别」「译文 · 日语」「原文 · 英文」，选了非默认语言时按钮高亮。
- **界面交互**（内置浏览器 + 构建产物 + IPC 垫片，前端是真实构建的那份）：点开选择器、选语言 → 面板收起、焦点回到输入框、垫片收到 `set_translate_target`；选择器开着按 Esc 只收选择器（`hide_window` 没被调用），收起后再按 Esc 才隐藏窗口；
  存失败（垫片抛错）→ 面板留着、按钮退回旧选择、面板里写出「没能保存这个选择：…」，下一次成功后错误清掉；回到「自动」后 `charge` 走 `plan_translation` → `lookup`；
  **最小窗口 760×720 + 界面字号 160%**：面板限高 319px，23 个语言芯片可视 6 个、其余靠面板内滚动可达，Tab 聚焦最后一个芯片只滚面板、整页不动、输入框始终在屏内；100% 字号下两栏标题栏仍是单行、「印度尼西亚语」放得下、按钮没有被挤成竖排。
  评审员 B 另在**真实的 WKWebView（系统 WebKit）**里复验了面板限高、滚动条常驻可见（10px 宽、与芯片不重叠）、失败后重试仍保留输入框里的新草稿并重新分流、阿拉伯语段落从右往左。
- **没验证**：真实模型的翻译质量（各语言的目标语言遵从率、译文语种是否真的是选的那种）——用的是 mock；已安装版本里的真实按键与鼠标点击（**还没部署**，需要你确认后装一次再点一遍）；非 Retina 之外的屏幕；22 种语言之外的语种。

**评审**（两位独立对抗评审：A 识别与方向逻辑（Rust），B 前端交互与状态；各自拿真实输入去复现，没动工作区；P0 / P1 清零才往下走）

- **评审员 A（Rust）四轮**
  - 第一轮：P0 无；**P1 两条**——①中文句里夹外文引文被「确认」成日 / 韩（`我喜欢看アニメ`、`日语里的“ありがとう”是谢谢的意思`），目标语言变成中文、译文空转；②汉字多、假名少的日语被确认成中文（`検索履歴を消去`）。P2：NFD 只补了越南语、英文软词（in / is / no / me）把荷兰语 / 西班牙语句子「确认」成英文、变异仍有存活（假名比例、弱音符封顶、西里尔平局）。
  - 第二轮：**P1 两条**——①（我上一轮的修法引入的）把英文门槛降到 3 之后，核心词里混着别的语言的高频词（of / he / also / back / up），`No he recibido el correo`、`Also was jetzt?` 被确认成英文；②含汉字 + 假名的日语引文仍把中文句拉成日语。P2：日语语料净 −7、全大写跳过让 `DANKE schön` 变没把握、NFD 对日语无效。
  - 第三轮：**P1 一条**（上一轮的修法引入）——引文规则把「中文标签 + 外文引文」也判成了中文（`提示：“Your session has expired. Please sign in again.”`、`村上春樹『ノルウェイの森』`）。P2：`「你好」は中国語です。`、繁体无引号夹日语。
  - 第四轮：**P0 / P1 清零**。三组探针：100 句「中文引外文」100 / 100 判中文；18 句「中文标签 + 外文」18 / 18 不再判成中文；26 句日语 20 / 26 判日语（余下 6 句是上一版就有的「汉字 + 括号里的假名」类，不是新回归）；2 万个合成页的方向与原规则 **0 差异**、6.3 万条界面串只在日语上有差异。残留 P2 两条：①外面有 ≥4 个汉字却没有中文独有字的中文包装句引「汉字 + 假名」（`老板刚才喊了一句“お疲れ様です”`）仍判日语——**接受，写进已知局限**（要放开就会把 `村上春樹『ノルウェイの森』` 判成中文）；②引的英文在外面汉字数的 2–3 倍之间时改判中文（`请翻译下面这句话：“Where is the station?”`）——**已修**：引文里的拉丁字母按 2 倍算，与原规则一致，补了单测与 3 个变异。
- **评审员 B（前端）三轮**
  - 第一轮：P0 无；**P1 两条**——①选择器面板不能滚动：760×720、字号 130%–160% 时 23 个语言只看得到 4–13 个，Tab 聚焦会把整页（含输入框）滚出视口；②目标选英文、输入一个没认出的英文短词（`take off`）走「英文 → 英文翻译」，没有词卡。P2：`choose` 的存盘状态（连点失败后按钮退回错了、存盘中再点同一语言面板收起）、重试绕过路由、阿拉伯语 / 希伯来语段落方向、窄窗口标题栏换行、订阅事件期间被取代后旧请求仍发出（`runLong`）、测试盲区（接线没有测试）。
  - 第二轮：①已修（真 WKWebView 里量：面板高度是父容器的 60%，滚动区 client 133 / scroll 523）；②**保留**——没认出的英文单词和外语短语在本地无法区分，评审员接受，但指出「最坏只是原样返回」说轻了（选英文后每个没把握的英文词都没有词卡），建议提示说明——已做成译文说明条；P2 大多已修。新发现：重试走 `submit` 会清掉输入框里的新草稿；`run()` 里也有和 `runLong` 一样的取代竞态；31 个变异里 17 个存活（接线没有测试）；160% 缩放下滚动区没有可见的滚动条。**全部已修**。
  - 第三轮：滚动条、说明条、重试不清草稿三项复验**通过**（真 WKWebView）；42 个变异剩 6 个存活，另有两条小问题（滚动条 thumb 对比度 2.93:1，不到 3:1；原文已确认是英文、模型原样返回时仍写「原文可能本来就是中文」，和标题「原文 · 英文」矛盾）。**已修**：thumb 不透明度 0.34 → 0.4；已确认的原文不再说那半句；补了 `inputActions` 动作表、回车的输入法判断（`isComposing` 与 WebKit 的 `keyCode 229`）、选择器按钮能开能关三处接线钉子。
- **怎么处理**：每一条我都先复现、写出在没修时会变红的测试再修；两条保留项（B 的 P1-②、A 第四轮的 P2-①）都写进「已知局限」，不是假装解决了。

**并入带编号协议后的补充（2026-11-01）**：本分支切出时 `main` 还是旧的截屏翻译协议，之后 `main` 合进了带编号的协议、宽松解析、英文硬折行合并和 OCR 分支，所以先把 `main` 合进来（两个合并提交，用合并不用 rebase，上面记的提交 hash 仍有效）再装机。冲突在 `capture.rs`、mock provider 和三份文档。做法：提示词一字没动（`capture_system_prompt` 本来就把目标语言当参数），默认方向（中文页 → 英文、英文页 → 中文）的请求与 `main` 逐字节相同；**对齐粗检的长度比只量过这两个方向**，别的组合（法语页 → 英文、日语页 → 中文、译成日语 / 繁体中文……）每个字符的权重不同，量不准、会把对齐的译文当错位，所以只在这两个方向开，其它不检——**宁可漏检，不误报**，漏检时译文错位到邻行没有提示（和 `main` 上英文 PDF 的已知限制同类）。新增 `protocol::Direction`。独立评审两轮：第一轮 P1 两条（合并基线过期；粗检按目标名判、对其它原文语言会误报）已修，第二轮 P0 / P1 为零。已知取舍：英文页若被确认认成别的拉丁语言（满篇法语 / 德语人名）粗检也关；中文页里夹大量俄文 / 日文且它们占上风时，方向由「去英文」改为「去中文」（这是本次多语言的预期变化，不是与 `main` 逐字节相同的那一类）。

**已知局限**

- 识别：纯汉字的日语（`東京` `設定`）、繁体中文认成简体中文（所以繁体输入选「中文」会译成英文，而不是转简体）；汉字 + 片假名 / 谚文混着的短语（`東京タワー` `文書作成サポート`）有歧义，偏向中文；
  没有特征字母、也不是问候词的单个外语词（`Einstellungen`）按英文处理，自动模式下走**英文**词典（不是翻译）——要当翻译，可以把目标语言选成别的语言；保加利亚语、塞尔维亚语等表外语言认不出，界面写「自动识别」；俄语 / 乌克兰语的短词常常没有证据，同样写「自动识别」。
  极度电报体的英文句子（只有一个核心英文词）没把握，语法检查不发（真实英文句子里约 1–2%）。个别英文句子会被确认成外语（见上面的校准，约 0.03%–0.06%）：标题写错语种、不发语法检查，目标语言仍按默认译成中文。
- **引号规则的代价**：外面有 ≥4 个汉字、但没有中文独有字的中文句子，引「汉字 + 假名」的日语（`老板刚才喊了一句“お疲れ様です”`）仍判日语——译成中文就是原样返回，译文栏会提示「译文和原文一样」，把目标语言选成英文即可；
  外面不到 4 个汉字的极短包装句（`“صباح الخير”怎么说`）按整段判成引文的语种；繁体中文里没有引号地夹日语词（`他說ありがとう`）判日语（中文独有字表是简体的）；
  外面只是个人名或标签的日文书名（`村上春樹『ノルウェイの森』`）——这条反过来是有意的：放开它们就会被判成中文。
- 选了英文、又输入一个没把握的英文短词（`charge`）：照选的译成英文（原样返回），不去查词卡——有意：明确的选择不被一个没把握的猜测推翻；译文栏会写明这是原样返回、想看义项卡先选回「自动」。
- 选了非默认目标语言后，查词卡对单个词不再出现（有意：契约只支持中英）。
- 阅读视图里换目标语言不会重译当前这篇，要重新提交。
- 截屏翻译：覆盖层不标翻译方向。（「OCR 只读中英文」这条限制已在上一条里解除：日文、韩文、阿拉伯文、泰文读得出来；希伯来文、印地文、希腊文 Vision 不支持，仍读不出来。）
- 语法检查只对英文；别的语言没有对应的检查。
- 译文语种由模型遵守提示词，应用不校验（和以前一样；长文翻译没有结构可校验）。

**回滚**：`git revert` 本次各提交；`settings.json` 里的 `translate_target` 旧版本直接忽略，留着无害（也可以手工删掉）；无数据迁移，缓存不受影响（查词提示词与缓存 key 没动）。
### 修复 · 2026-11-01 — 截屏翻译：宽松解析收下「最后一项只少了 `}`」的回复

**起因**：上一条（验证 · 2026-11-01 — 「缺末尾编号就整块重发」的缓解没有采用……）查原始回复时发现：`deepseek-chat`（= `deepseek-flash`，同一个模型）偶尔把最后一项写成 `{"i":7,"t":"……"` 就换行接 `]`——**译文是完整的，只漏了一个 `}`**。严格解析整段失败，宽松扫描又要求「引号 + 空白 + `}`」才算收尾，于是这一项被当成「没写完」丢掉，应用把它当「缺」、多补问一次。上一条写了这个「便宜的后续」，负责人回复「做，在这里」。

**改了什么**（`sense/src-tauri/src/capture/protocol.rs`）

- `lenient_scan` 对**最后一个**元素先看新函数 `unclosed_last_quote`，同时满足三条才把这一项收下（条目标 `lenient`）：① 区域去掉末尾空白后以 `]` 结尾；② `]` 前面（去掉空白）是一个没被转义的引号；③ 这个引号之前整段都是干净的 JSON 字符串内容——**没有没转义的引号**。没满足就照旧走 `closing_quote`（最后一个「引号 + 空白 + `}`」）。
- **仍然不收**：没到 `]` 的（被 `max_tokens` 截断、写到一半断了）；引号是转义的（字符串其实没闭合）；`]` 之后还有说明、多余的字段、认不出头的别的元素（它们里面总有没转义的引号——评审 A 构造出过一条会被错收的：数组后的说明碰巧以「引号 + `]`」结尾，译文里就会夹进说明，条件 ③ 就是为它加的）；不是最后一个的元素（后面跟的是 `,` 和下一个元素）；译文里带着元素碎片（`"i":`、`"},{`）的，照旧当没译成。被截断的回复照旧丢掉最后一项、补问——哪怕它碰巧写成了「引号 + `]`」的样子。
- **几乎只增不改**：新旧结果不同的，只有最后一项，而且只有三类：（A）以前被丢进 `dropped`、现在收下（这条规则本身）；（B）最后一项又少了 `}`、译文里恰好带着 `\"}`（比如一段 JSON 示例）：以前 `closing_quote` 把译文里的 `"}` 当成收尾，**取到半句话**（还带一个多余的反斜杠，`用 {"a":"b\`），现在取整句；（C）同（B），但整句带着元素碎片（`"i":`、`"},{`）：以前收下的半句是没有碎片的、被当成译文，现在整句带碎片，当没译成、补问——以前被接受、现在被丢，方向是好的（悄悄收错变成明说没译成）。条件 ③ 保证走到 `closing_quote` 之前的只可能是干净的「译文 + 引号 + `]`」。别的元素、别的形状的最后一项一个都不变（评审 A 用 40 万个构造回复、评审 B 用 18 万个变异核对过）。
- `sense/tools/mock-provider.mjs`（+ `.d.mts`、`mockProvider.test.ts`）：新开关 `UNCLOSED_LAST=1`（`createMock({ unclosedLast })`）：截屏翻译的**每个**回复（补问也是）里最后一项少一个 `}`、换行接 `]`——比真实模型狠得多，是用来看最坏情形的。

**效果（真实记录上很小，要说准）**

- 全部真实回复（18,611 条不同的原文，来自本轮、上一轮和兄弟会话的所有评测记录）里，新旧解析结果不同的只有 **20 条**：3 个输入（`gan-p1:col` 16、`gh-32838-s0:col` 2、`bahdanau-p3:col` 2）。全是 `deepseek-chat`、`finish=stop`、最后一项只少 `}`，读过，最后一项都是完整的句子；`deepseek-v4-pro` 的 3,026 条一个都没有。20 条**全出在整个输入只有一块的回复里**（评审 B 按出现次数数：带缩进排版的 flash 多元素回复，整个输入就是一块的 20 / 1,804；多块输入的最后一块 0 / 1,539，带后续上下文的块 0 / 1,238；紧凑写法的多元素回复 0 / 11,907，单元素回复 0 / 492）。但只有 3 个输入、16 条来自同一个，位置和输入分不开，**原因未知**，比率取决于有没有这种输入，**不能外推**（对照：flash 第一轮回复整体 16 / 5,124 ≈ 0.3%，带缩进多元素 20 / 4,581 ≈ 0.44%，单块输入 20 / 1,804 ≈ 1.1%）。
- 重放（现状流程 `id2@k30c2+ra`，旧解析器对新解析器）：**16 个请求从 2 次变 1 次**——没碰过的文本集 H 的 `deepseek-chat` 1,296 个请求里 8 个（0.6%），另一批 flash 数据（兄弟会话的合并评测）8 个；H 的 Pro 1,296 个请求、X + PILOT 的 136 个请求、上一轮旧格式记录里带编号方案的 8,320 条（按上一轮的 `finalize` 重放）一个都没变；除了 H 的 `deepseek-chat` 和兄弟会话的 `flash-U` / `flash-M` 这三个文件，其余所有记录里没有任何一条回复被新旧解析区别对待。**这 16 个请求的补问回复 16 / 16 写对了**，所以译出的块的集合不变，只是最后一块的译文来自第一轮而不是补问（评审 B 用 Rust `translate_all` 重放了 7,667 个场景，每个受影响的请求省一次补问；这些请求都只有一块，补问是串在第一轮之后的，所以省的就是一次补问的时间：平均 758 ms（第一轮平均 1,669 ms）、约 242 个输入 token、26 个输出 token——不是「整页省 758 ms」）。**好处是「少一次请求」，没有任何一块从「没译成」变成译文。**
- 真二进制 + mock `UNCLOSED_LAST=1`（每个回复都漏 `}`，补问也是；一屏 17 块）：旧 `requests=2 retries=1 failed=1`，覆盖层提示「有 1 块没能译出：模型的回复读不出来（译文里认不出带编号的条目）」；新 `requests=1 retries=0 failed=0`，没有提示。**这是最坏情形**：评测记录里，只有一个元素的 flash 回复漏过 `}` 的 0 / 492，所以这条提示在评测记录里没出现过。mock 不开该开关时新旧一样（1 次请求、0 块失败）。

**怎么验证的**

- 单测：Rust 248 → 258（解析层 7 个：收下的各种形状 / 不收的各种形状（截断、说明、多余字段、认不出头的元素、转义和裸引号、JSON 碎片）/ 译文还原 / 译文里的 `\"}` 不被当成收尾 / 完整的最后一项后面跟说明 / 只有最后一个元素可以 / 随机的 4,000 段译文 × 写完整和少 `}` 两种写法都要原样取回；整屏层 3 个：`translate_all` 一次请求不补问、少 `}` 与真缺的编号同在一个回复里分得清且补问只带真缺的、被截断的回复照旧补问），前端 332 → 333（mock 的 `UNCLOSED_LAST`）；`npm run typecheck` 通过。rustfmt、clippy 在这台机器上没装，没跑。
- 变异：手工做了 14 个变异（关掉修复、收尾引号自己是转义的也收、译文里有没转义的引号也收、先看「引号 + `}`」再看「引号 + `]`」、不限于最后一个元素、不标 `lenient`、收下的元素跳过 JSON 碎片检查、截断的回复不再丢最后一项、没有 `]` 也收、引号与 `]` 之间的空白不跳过、少认 `\t` / `\r`、反斜杠不转义、转义状态不复位），全被新单测杀掉。（第一版没有条件 ③、先看 `}`，当时对调顺序的变异存活；评审 A 指出后加了条件 ③，对调才有了意义——它会让译文里带 `\"}` 的最后一项取整句——并用一个用例钉住了。）
- Rust ↔ JS 参考实现逐位对拍（解析 + 对齐）：18,611 条真实回复 + 29 条手写 + 40,000 条随机变异（专朝新路径去：去掉最后一个 `}`、最后的引号前加反斜杠、`]` 后追加说明、多余的字段、夹着认不出头的元素、译文里带 `\"}`……），**0 处不一致**；8,027 个用例的结果被新路径改变。评审 B 另用一份独立重写的 Python 解析器对拍（三个种子共 180,000 条变异、28 种，另有 18,611 条真实回复），对旧版、上一版和最终版都是 0 处不一致；不变量（只要新旧不同，就只有上面（A）（B）（C）三类：旧结果的最后一个元素头从 `dropped` 进了 `entries`，或旧结果是错误而新结果恰好是那一项；旧结果是半句、新结果是整句；旧结果是半句、整句带碎片所以丢掉）0 处违反。**这证明实现与参考一致，不证明设计对。**
- 真二进制端到端：debug 构建、隔离的 HOME（`active_provider=ollama`，不碰钥匙串）、本机 mock、真 OCR（`SENSE_DEV_CAPTURE_PNG`），旧、新二进制各跑「mock 开 / 不开 `UNCLOSED_LAST`」，数字见上；加固之后的最终代码重跑一遍，数字相同。
- 评审（两位独立评审员，A 看代码 / 测试，B 看方法 / 数字；三轮）：
  - **第一轮**：A P0 0 / P1 0 / P2 2 / P3 7；B P0 0 / P1 0 / P2 3 / P3 5。A 的 P2-1（数组后的说明、多余字段、认不出头的元素会被错收）→ 加了条件 ③，并因此把 `unclosed_last_quote` 挪到 `closing_quote` 之前（B 的 P3-3 指出的旧隐患：译文里带 `\"}` 时取到半句）；A 的 P2-2 与 B 的 P2-1（「补问还会同样漏」与数据矛盾，补问回复 16 / 16 写对）→ 代码注释、测试注释、本条目都改成「真实的好处是少一次请求」；B 的 P2-2（重放漏了兄弟会话的数据：是 16 个请求不是 8 个，分母也混进了 Pro）→ 改成 16 个、H 的 `deepseek-chat` 1,296 个里 8 个；B 的 P2-3（界面提示只在每个回复都漏的最坏情形出现过）→ 都标成最坏情形；两位的 P3（`Entry.lenient` 与 `ask_round` 的注释、数字出处、「全是 `deepseek-chat`」的范围、被截断的保护没有真实记录、对拍只证明实现一致）→ 都改了。没做：A 的 P3-3（守卫 `index + 1 == heads.len()` 多余——留着，有用例钉住）、P3-7（空白字符集有三份、`answerFor` 位置参数多）。
  - **第二轮**：A P0 0 / P1 0 / P2 0 / P3 2（对调顺序没找到反例，40 万个构造回复里「对调前对、现行错」0 例；「几乎只增不改」漏了第三类变化 → 已补，并加了用例）；B P0 0 / **P1 1** / P2 1 / P3 5。B 的 P1：「20 条都出在一页的最后一块」的因果被数据反驳（20 条全出在整个输入只有一块的回复里，多块输入的最后一块 0 / 1,539，位置和输入分不开）——这句是我把 B 第一轮的观察写成了因果 → 删掉因果，改成「原因未知、不能外推」；B 的 P2（第三类变化）→ 同上；P3（分母按出现次数、「真实使用」改「评测记录」、8,320 的来源、补充限制、758 ms 不是整页）→ 都改了。
  - **第三轮**（只核对第二轮意见的修订）：B P0 0 / P1 0 / P2 0 / P3 3，**P0 / P1 已清零**。三条 P3——比率口径（「0.3–0.4%」对不上前面列的数）、变异种类数（28 种）与 §3 里没跟上的数、两个评审员没复现的数——都改了 / 如实标注：A 的 40 万个构造回复是 A 的数；8,320 条 B 数不出（他的口径不同），但「除这三个文件外没有任何回复被新旧解析区别对待」他复核成立。
  - 评审员与被测同一个模型家族；他们的复算脚本和报告原文在评测笔记目录（不入库）。

**已知限制 / 没验证**

- 只有 `deepseek-chat`（= flash）见过这种写法（Pro 的 3,026 条一个都没有），而且只在 3 个输入里、16 / 20 来自同一个——比率不能外推；通义千问、OpenRouter、本地 Ollama 的小模型没测。
- 最后一项的译文里有**没转义**的 `"}`（那本身就不是合法 JSON）时，仍然取到半句——这次只修了 `\"}`；收尾只认 ASCII 空白（空格、制表、换行、回车），NBSP、全角空格、U+2028 不认（真实回复里没见过）。
- 被截断（`finish=length`）的回复仍要补问，这一条靠单测和一个合成实验支撑（评审 B：在 15,548 条真实完好回复的最后一项里取 486,398 个截断点，新旧解析都没有一次把截断的最后一项当译文返回），**不是真实记录**——24,007 条真实回复全是 `finish=stop`。
- 端到端用的是 mock：最坏情形（每个回复都漏），回复的排版也不同（mock 是紧凑写法，真实是带缩进的整行排版），只验证了解析区域逻辑和二进制的行为，不是真实收益。debug 二进制，**没有重装 `/Applications/SENSE.app`**，已安装的应用还没带这个修复（要装：`cd sense && ./tools/install-app.sh`，需要负责人确认）；没拍界面截图（这次不涉及绘制，提示条文字取自应用自己写的 `capture.log`）。
- `Entry.lenient` 只在测试里读，界面上看不出哪条译文是这样收下的。

**回滚**：`git revert e6b7e40`（本次代码提交；文档提交另行回退）；已安装的应用不受影响。

### 验证 · 2026-11-01 — 截屏翻译：「缺末尾编号就整块重发」的缓解没有采用；没碰过的硬折行文本集上的静默错位率

> **合并说明（2026-11-01，把 OCR 分支合进 main 时加）**：本条评测时 main 里还没有下面同日的「修复」条目「按行硬折的英文段落合成一块再翻译」。下面的「现状」和各个静默错位率都是**没有那一层**时的数；合并之后的比率，那一条只在 `deepseek-flash` 上量过。两条的语料和模型不同，不能直接比。

**起因**：上一条（修复 · 2026-11-01 — 带编号的协议）留下两件事：① 「第一轮缺本块末尾一段连续编号 → 先整块带上下文重发，再缺就整块降级成『没译成』」只是想法，没评测；② PDF 硬折行英文上的静默错位率只在 ResNet 几页（已经用来选过方案）上量到，没有样本外的数：「同一模型约 3%、Pro 约 18%」是从 6 个因为出过问题才挑出来的输入上重跑来的，「这个信号只出现在 Pro 的 PDF 上」只数了确认集 C 与那次重跑。这一步补做这两件，**判定规则先写成文件、语料 payload 取 sha256 冻结，再第一次调模型**（`PREREG.md`、`FREEZE.txt`，在评测笔记目录里，不入库）。**数据不支持，没有改任何代码、提示词、测试。**

**结论（先说）**

1. **缓解没有采用，不改代码；但要读准——这批数据量不出它的好处，不是它有害。** 事先写好的判定规则（Pro 英→中硬折行组上「有效」「不拿干净的换」，其它几组上「没有附带伤害」，三条要同时满足）里，「有效」和「没有附带伤害」不成立：
   - **有效不通过**：`deepseek-v4-pro` 英→中硬折行（PDF + RFC 纯文本 + 评论串，38 个来源页、992 个请求）静默错位请求占比 3.8% → 3.4%（−0.4 点，按来源页聚类的 95% 区间 −0.9 ~ 0.0；按来源页配对的精确置换检验 p = 0.25，更少 3 页 / 更多 0 页 / 持平 35 页；要求降 ≥ 2 点且 p ≤ 0.05）。「重发但不降级」（V2）3.8% → 3.5%（p = 0.50）。**这个检验在这批数据的构成下不可能通过**：Pro 的 38 个静默错位请求里只有 8 个的错位块落在触发的分块里（分布在 5 个来源页），V1(1) 最多让 5 页变好，双侧精确检验的最小 p = 2 / 2^5 = 0.0625，绝对降幅的上限是 8 / 992 = 0.8 点，低于「≥ 2 点」的门槛。所以「不通过」说明的是**量不出来**，不是缓解没用；事先没算过检验力（当时不知道这个信号只覆盖一小部分静默错位）。
   - **没有附带伤害不通过，但原因在解析，不在缓解**：默认型号（`deepseek-chat`，是 `deepseek-flash` 的别名，同一个模型）英→中硬折行整次失败 0.0% → 0.4%（992 个请求里 4 个，全部是同一个输入 `en-pdf3-gan-p1:col`，一个 8 块的拖框区域）。查原始回复：8 遍里 6 遍第一轮的最后一项（`i = 7`）**写出来了**，只是回复以 `"` 加换行加 `]` 收尾，少了这一项的 `}`；宽松扫描要求「引号 + 空白 + `}`」才算收尾，于是把它当「没写完」丢掉，应用看到的就是「缺末尾」。V0 靠补缺把它要回来（评审没发现问题）；V1 的重发回复又少了同一个 `}`（6 遍里 4 遍），再缺就整块降级。H 的全部 3,445 个回复里，「最后一项没收尾」的有 12 个，**全是默认型号、全在 2 个输入里**（`gan-p1:col` 10 个、`gh-32838-s0:col` 2 个），Pro 一个都没有。默认型号 15 个「缺末尾」的分块里 8 个是这样、7 个是模型真没给（中文维基 PDF 6、RFC 1）；Pro 的 54 个全是真没给。事后加的变体 V1x（缺末尾的编号如果回复里写出来了、只是被丢掉，不算「缺」，其余同 V1(1)）：默认型号英→中硬折行的四个比率与 V0 完全相同（整次失败 0.0%、静默错位 0.7%；中→英上 V1x 等于 V1(1)，整次失败 1.3%，V0 是 2.0%），Pro 与 V1(1) 完全相同，「没有附带伤害」全部通过，「有效」仍不通过。（我第一次写这一条时以为是「模型把最后一个被裁断的半行并进了上一块」，是看着译文猜的，错了；评审 B 查原始回复发现的。）**（同一天后续：解析已经修了——最后一项只少 `}`、数组已经闭合的回复现在会被收下，见「修复 · 2026-11-01 — 截屏翻译：宽松解析收下『最后一项只少了 `}`』的回复」；这里的数字是修之前的。）**
   - 「不拿干净的换」成立（Pro：干净 93.1% → 93.1%），**但这个「净 0」不能读成「好处和代价大致抵消」**。请求级流向（Pro，V0 → V1(1)）：静默错位 → 干净 3、→ 部分失败 1；失败 → 干净 3（整次 2、部分 1）；干净 → 失败 6（整次 4、部分 2）；静默错位 −4，可见失败净 +4。**那 6 个「干净 → 失败」我用更严的口径逐个查了（评审 B 提出，我复核）：只有 2 个（`lora-p3:wide` 第 2、6 遍）是真的假触发**——V0 的译文对得上，V1 却整块降级或丢了一块；**另外 4 个 V0 的输出本来就有错位**：`rfc793-w2` 第 8 遍（严格口径连续 9 条错位，主流水线只标出 16 块、没有 4 条连续）、`lora-p1:col` 第 1、6 遍（4 条）、`gan-p1:wide` 第 2 遍（3 条）——被「连续 ≥ 4 条」的门槛放成了「干净」，V1 把它们变成了看得见的失败，这是暴露，不是代价。反过来，3 个「静默错位 → 干净」里有 1 个（`lora-p1` 第 6 遍）严格口径下 V1 的输出仍有 4 条错位。所以请求级的「净干净 0」有一部分是门槛造成的；Pro 上真正的代价是 2 个假触发（992 个请求的 0.2%）加上 token / 延迟的小增量。
2. **原因：这个信号只碰得到一小部分静默错位**（事后分析，探索）：Pro 的 38 个静默错位请求里，错位块落在「第一轮缺末尾编号」的分块里的只有 8 个（21%），默认型号 7 个里 0 个。其余 30 个里 27 个**一个编号都不缺**：模型把两栏交错的行、或 OCR 行序被打乱的文字重新排成通顺的句子，译文整体错开一两行（人工读过 15 个事件，见「怎么验证的」）。**在这个信号触发的分块里，缓解是有用的**（探索，更严的口径，表 4：Pro 54 个触发的分块里最终呈现的译文「连续 ≥ 4 条错位」12 → 5 个，整块没呈现 26 → 27 个），但这个好处集中在 4 个输入上（`rfc793-w2` 3 → 1、`lora-p1:col` 2 → 0、`yolo-p3:wide` 2 → 0、`rfc6455-w1` 1 → 0），这样的分块只占 3.3%，英→中请求里触发的占 Pro 5.4%、默认型号 0.9%（默认型号的 9 个里 8 个是解析丢掉最后一项，模型真没给的只有 1 个，约 0.1%），摊到全部请求上最多零点几个点。
3. **现状（`id2@k30c2+ra`）在没碰过的硬折行文本集上的静默错位率**（请求占比；「静默错位」= 评审标出、再经二次确认的**连续 ≥ 4 条**错位；评审是同一个模型家族，主流水线漏报，所以是下限，更严的口径见表 5）：

   | 模型 · 方向 | 类型 | 来源页 / 请求 | 整次失败 | 部分失败 | 静默错位（95% 区间，按来源页聚类） | 干净 |
   |---|---|---|---|---|---|---|
   | Pro · 英→中 | PDF 双栏（4 篇） | 8 / 192 | 2.1% | 1.6% | **15.6%**（6.0–27.7%） | 80.7% |
   | Pro · 英→中 | PDF 单栏（4 篇） | 8 / 224 | 0.0% | 0.9% | **0.9%**（0.0–2.0%） | 98.2% |
   | Pro · 英→中 | RFC 纯文本（4 篇） | 8 / 224 | 0.4% | 6.3% | **2.7%**（0.0–6.7%） | 90.6% |
   | Pro · 英→中 | 评论串（7 串） | 14 / 352 | 1.7% | 0.0% | 0.0%（0 / 352，只能给上界） | 98.3% |
   | Pro · 英→中 | 合计 | 38 / 992 | 1.1% | 1.9% | **3.8%**（1.3–7.3%） | 93.1% |
   | 默认型号 · 英→中 | PDF 双栏 | 8 / 192 | 0.0% | 0.0% | **3.6%**（0.0–7.8%） | 96.4% |
   | 默认型号 · 英→中 | PDF 单栏 | 8 / 224 | 0.0% | 0.0% | 0.0% | 100.0% |
   | 默认型号 · 英→中 | RFC 纯文本 / 评论串 | 22 / 576 | 0.0% | 0.0% | 0.0% | 100.0% |
   | 默认型号 · 英→中 | 合计 | 38 / 992 | 0.0% | 0.0% | **0.7%**（0.0–1.7%） | 99.3% |
   | Pro · 中→英（见下） | PDF（中文维基导出）/ 评论串（V2EX） | 12 / 304 | 0.0% | 0.0% | 0.0% | 100.0% |
   | 默认型号 · 中→英（见下） | 同上 | 12 / 304 | 2.0%（PDF 3.8%） | 0.0% | 0.0% | 98.0% |

   「中→英」按文件名前缀分组；其中 1 个来源页（V2EX 1253484 的第二个滚动位置，页 + 2 个区域，每型号 24 个请求）里拉丁字母多过汉字，应用的方向判定会把它译成中文，所以真正中→英的是 11 个来源页 / 280 个请求；这 24 个请求也都没有静默错位，不影响任何数。Pro 的 PDF **整页**静默错位 16.4%（21 / 128），拖框区域 3.8%（11 / 288）；≥41 块的整页（PDF + RFC + 评论串，18 页）18.1%。这些比率是**这 8 篇论文、这几页**上的比率，不是一般 PDF 的比率；静默错位集中在几个输入上（Pro 的 38 个里 27 个出自 5 个输入）。
   **对「连续 ≥ 4 条」门槛很敏感**：Pro 的 38 个里 18 个（47%）最长的错位段正好 4 条。门槛改成 ≥ 5：Pro 20 / 992（2.0%）、双栏 13 / 192（6.8%）；≥ 6：15（1.5%）、10 / 192（5.2%）；≥ 8：10（1.0%）、5 / 192（2.6%）。默认型号 ≥ 4 / 5 / 6 / 8：7 / 6 / 5 / 1。评审也不是单向偏：主流水线对 Pro 的 PDF 整页漏报约 3 / 23，默认型号用更严的口径多出 9 个（8 个是同一页，更像分句边界溢出，见表 5）。
4. **静默错位集中在双栏论文，但这批样本分不开版式、页位置和论文本身**：Pro 按论文——双栏 densenet 33.3%（16 / 48）、yolo 18.8%（9 / 48）、batchnorm 8.9%（5 / 56）、word2vec 0 / 40；单栏 lora 1.8%（1 / 56）、ddpm 1.8%（1 / 56）、unet 0 / 48、gan 0 / 64。双栏论文的首页（含它的区域）23 / 88，第 3 页 7 / 104。论文级 4 对 4 的精确置换检验 p = 0.14（最小可能 0.029）。读出来的事件里，模型都是把交错的两栏（或 RFC 里 OCR 行序被打乱的页脚、缩进段）按语义重新理顺，每一行的译文就错到邻行——这类错位**编号一个不缺**，不是协议这一层能靠「缺末尾」补的；下一步值得看的方向是 OCR 合并这一层怎么识别分栏、排阅读顺序（不在这一步的范围），但「主因是版式」这个因果还没有被这批数据证实。
5. **「缺末尾编号」在样本外页面上比旧数据里常见得多，也不只出在 Pro 的 PDF 上**：第一轮缺本块末尾 ≥ 1 个编号的分块——默认型号 15 / 1,648（0.9%）：英→中 PDF 6（全是上面那个少了 `}` 的 `gan-p1:col`）、RFC 1、评论串 2（`gh-32838-s0:col`，同样少了 `}`），中→英 PDF（中文维基导出）6；Pro 54 / 1,648（3.3%）：英→中 PDF 28 / 552（5.1%）、RFC 18 / 272（6.6%）、评论串 8 / 440（1.8%），中→英 0 / 384。旧数据（最终方案，S / C / R / R2 / X10）里默认型号 PDF 998 个分块 6 个、网页 1,700 个 0 个，Pro PDF 301 个 24 个、网页 582 个 0 个——**上一条写的「这个信号只出现在 Pro 的 PDF 上、同一模型一个都没有」只数了确认集 C 与重跑的 X10；把 R2（`adam-p1`）算进去，旧数据里默认型号的 PDF 也有 6 个，在这批样本外页面上它还出现在网页类输入和中文 PDF 上。** 触发的多数是一个输入反复触发（默认型号的 15 个里 `gan-p1:col` 6 / 8 遍、`zh-pdf3-wiki-internet-p3:wide` 6 / 8 遍），信号是输入决定的，不是随机的。
6. **缓解的代价**：整块重发代替了补缺，请求数不变（Pro 1.370 次 / 请求，两者相同，这是构造上相等），输入 token +0.9%、输出 token +1.4%，p90 延迟 7.3 → 7.5 秒；默认型号几乎没有差别。真正的代价是上面 1 里说的 2 个假触发（`lora-p3:wide`，992 个请求的 0.2%）；「干净 → 失败 6」里另外 4 个是 V0 本来就有错位、被门槛放过的请求。
7. **没测**：本机没有 Ollama、通义千问、OpenRouter 的 Key / 服务，**本地小模型和其余 provider 没测**——它们可能更常漏末尾几条，也可能不会，没有数据；模型不按编号回复时的表现、云端并行路径在真二进制上、真实限流下的「再问一次」都不在这一步。

**怎么验证的**

- **语料 H（样本外；入选只看输入本身——分块后 ≥ 3 块——不看任何模型输出）**：arXiv 上 8 篇没用过的论文（双栏 YOLO、BatchNorm、word2vec、DenseNet，单栏 GAN、DDPM、LoRA、U-Net，每篇第 1 页和第 3 页，`pdftoppm -r 110`）；4 个 RFC 纯文本（793、1035、6455、8259，每个两个窗口，在本地 WKWebView 里按浏览器看 .txt 的样子渲染——不是真浏览器的截图）；7 个长评论串（Hacker News 3、Lobsters 2、GitHub issue 2，每串两个滚动位置）；中→英：中文维基导出的 3 个 PDF（互联网、操作系统、人工智能，第 1、3 页；是维基媒体的无头 Chrome 导出，不是论文排版）、V2EX 3 个帖子（每帖两个滚动位置）。每个来源页 1 个整页 + 3 个真拖框区域（单栏 / 跨栏 / 小选区，同上一轮的 `make-regions.py`，按页名做种子），重新 OCR、用当前仓库的 `merge_lines` 分块，分块后不到 3 块的丢掉（38 个区域，其中 37 个是小选区）。共 **162 个输入**（50 页 + 112 个区域；英文 124 个来自 38 个来源页，中文 38 个来自 12 个）。不用 ResNet / Attention / Adam / BERT / ViT / Bahdanau / progit（`zh-pdf3-wiki-ai` 与旧集的 `page:zh-wiki-ai` 网页是同一主题，输入不同）。
- **请求**：照应用的做法（system = 应用的提示词，逐字节核对过与 `capture-prompt.to-{en,zh}.txt` 一致；user = 紧凑 JSON；temperature 0.2、max_tokens 4096、流式、`thinking: disabled`），`deepseek-chat` 与 `deepseek-v4-pro` 各 **8 遍**（1,296 个请求 / 型号，1,648 个分块，共发出 3,445 个 API 请求，0 次请求出错、0 次被截断）。**所有变体共用请求**：每个分块的第一轮回复、同一条消息的整块重发、补缺请求按消息内容去重，所以变体之间的差别只来自「后面怎么做」；每个请求里记着原始回复，任何变体都能离线重放。
- **V0 的重放与应用一致**：对上一轮旧记录（最终方案，2,317 个请求、62,602 块）与上一轮的 `finalize` 逐块 0 处不同；评审 A 另外把 H 的 2,592 个请求（55,088 块）和旧数据的 2,317 个请求喂给**真正的 Rust `translate_all`**（克隆里的临时用例），块结局与请求数 0 处不同；解析与对齐（H 全部 3,445 条回复）、粗检（3,016 组不同输入）0 处不同；在真实回复上注入请求失败（整块重发失败 48、补缺失败 63、全部块失败 150、第一次回复读不出来 150）也是 0 处不同。已对拍的分支里唯一的差别是评测里没有「第一次请求就失败、别的块成功时等 1.5 秒后整块再问一次」这一步；另外回复被 max_tokens 截断时 Rust 会丢掉被切断的最后一项、把它记成 Truncated，JS 没有这一步（对拍也没覆盖）。H 里没有请求失败、也没有截断，所以都没影响。
- **变体**（`variants.mjs`，镜像 `protocol.rs::run_chunk`，`run_chunk` 内至多 2 次请求——应用里一块最多 3 次，因为第一次请求就失败的块还会被整块再问一次；整块重发之后不再补缺）：V0 现状；**V1(m)** 第一轮末尾连续缺 ≥ m 个编号（「缺」= 解析 + 按编号对齐之后的 `missing`，不数空译文；被 max_tokens 截断的回复不算）→ 整块重发一次（同一条消息）、第二轮仍缺 → 整块降级，**主候选 V1(1)**；**V2(m)** 重发但不降级；V3(1) 不重发直接降级（探索）；V1(2)、V1(3) 敏感性；V1x 事后加的（见结论 1）。**m 只用旧数据选**（见表 7），冻结后才去 H 上跑一次。
- **指标**：每个请求归入 整次失败 / 部分失败 / 静默错位 / 干净；统计单位是来源页（页 + 它的拖框区域），变体之间按来源页配对，**精确符号翻转（置换）检验**（非零差 ≤ 22 个时枚举全部 2^m 种，否则 2 万次随机）；区间按来源页聚类 bootstrap。**静默错位** = 评审（`deepseek-chat`，关思考，温度 0）标出 ≥ 4 条连续对不上、再经二次确认（给这一段译文和前后各 3 条原文，让评审逐条选「它在译哪一条」，连续 ≥ 4 条选到别的才算）。评审的阳性对照（在没出错的回复上人为错一位 / 对调 / 轮转，**合成的错位**）：第一阶段每种 10 / 10 至少标出一处，逐条召回 92–100%；第二阶段整体后移、连续 6 条错位各 30 / 30 确认（两个型号的输出上都是；这一项只留了汇总，原始输出没落盘）。H 上审计 2,352 个不同的结果（含 80 个阳性对照）、二次确认 229 个连续段，**评审读不出来的 0 个**；同一个结果重复问评审（温度 0）82 个里 5 个的计数有出入（12 对 8、14 对 10），「≥ 4 条」的分类 0 个翻转（评审 B）。
- **人工核对**：Pro × V0 的静默错位事件，我读了每个有事件的输入的一个（13 个输入：`densenet-p1`、`densenet-p1:col`、`densenet-p3`、`densenet-p3:wide`、`yolo-p1`、`yolo-p3`、`yolo-p3:wide`、`batchnorm-p1`、`batchnorm-p3:col`、`ddpm-p3`、`lora-p1`、`rfc793-w2`、`rfc6455-w1`），评审 B 另外独立读了 5 个（其中 3 个与我读的是同一个请求：`ddpm-p3` 第 5 遍、`rfc6455-w1` 第 2 遍、`batchnorm-p1` 第 4 遍），**38 个里共读了 15 个不同的请求（同一输入的重复遍多半是同一位置的同一种错位，没有逐个读），全部是真错位，0 个误报**；默认型号 3 个输入同样。评审 B 还读了 4 个没被判静默错位的双栏整页，没发现 ≥ 4 条连续错位；表 5 里 Pro 严格口径独有的 3 个请求他读了 2 个，都是主流水线漏报。**评审会漏**：`yolo-p1` 第 2 遍有一段明显错位（第 18–27 块错开一两行）没被标出——第一阶段审计对「译文只重叠了邻条一部分」偏宽松。为了估这个漏报，对全部英文 PDF 整页的 V0 另做了一次**不经第一阶段审计**的逐窗核对（表 5）。
- **H 上没有调过任何东西**：阈值（m、窗口等）在 H 上没有调过；判定规则、分组、变体在第一次调模型前写成文件。试跑（4 个旧输入 × 4 遍，Pro）在冻结之后、正式批次之前跑过，只用来确认管线跑得通，没有改任何规则。事后加的探索性分析（已知有问题的旧输入重跑、更严的口径、人工核对、机制表、V1x）都标「探索」，不参与判定。
- **验证**：`cd sense && npm test`（332 个，17 个文件）、`npm run typecheck`、`cd sense/src-tauri && cargo test --offline`（248 个）——**没有改代码**，只是确认文档提交没有带进别的东西。

**偏离事先登记**（`PREREG.md` 要求单列）

1. **T(m) 的口径**：冻结的文字写「回复里根本没有出现（状态 `missing`）」，实现数的是「解析 + 按编号对齐之后的 `missing`」，两者在「最后一项写出来了、少了 `}`」时不同——宽松扫描会丢掉它，实现里它就算「缺」。这是结论 1 里「没有附带伤害」不通过的原因；V1x 是事后补的、按「写出来了就不算缺」重算的变体（不参与判定）。
2. **人工核对缩水**：冻结的写法是主比较组里所有静默错位事件逐个读、报「自动数 / 人工核实数」两个数；实际读了 38 个里的 15 个不同的请求（我 13 个、评审 B 另外 2 个），没有第二个数。
3. **并发**：冻结写 6；实际两个型号各一个进程、各 `--conc 5`，同时跑。只影响耗时的绝对值。
4. **语料**：冻结写「中文 PDF / V2EX 帖子 / 中文维基各若干」；实际是中文维基的 PDF 导出 3 个 + V2EX 3 帖，没有中文网页形态的维基页，也没有论文排版的中文 PDF；另有 1 个来源页的方向标签与应用的方向判定不一致（结论 3 下）。
5. **试跑**：见上，冻结之后在旧输入上跑过一次，没改规则。
6. **事后加的探索性分析**：已知有问题的旧输入重跑（表 6）、更严的口径（表 4、5）、机制表（表 3）、「21%」覆盖率、V1x、按论文 / 版式拆开的比率、对「≥ 4 条」门槛的敏感性。都不参与判定。
7. **检验力**：事先没算（见结论 1）。

**数据**

表 1 · 变体对 V0（H，英→中，硬折行合计 = PDF + RFC 纯文本 + 评论串；请求占比；token 与耗时是每个请求在各变体路径上的合计，耗时是两个型号各 5 路、同时跑的评测里的数，只作相对比较；V1(m) / V2(m) 的 m 是缺末尾几个编号才触发）：

| 模型 | 变体 | 整次失败 | 部分失败 | 静默错位 | 干净 | 请求 / 次 | token 输入 / 输出（次） | 耗时中位 / p90（秒） |
|---|---|---|---|---|---|---|---|---|
| Pro | V0 现状 | 1.1% | 1.9% | **3.8%** | 93.1% | 1.370 | 789 / 490 | 3.8 / 7.3 |
| Pro | **V1(1)** | 1.3% | 2.1% | **3.4%** | 93.1% | 1.370 | 796 / 497 | 3.8 / 7.5 |
| Pro | V1(2) | 1.3% | 2.0% | 3.6% | 93.0% | 1.370 | 792 / 493 | 3.8 / 7.4 |
| Pro | V1(3) | 1.3% | 2.0% | 3.6% | 93.0% | 1.370 | 791 / 492 | 3.8 / 7.3 |
| Pro | V2(1) 重发不降级 | 1.1% | 2.2% | 3.5% | 93.1% | 1.370 | 796 / 497 | 3.8 / 7.5 |
| Pro | V3(1) 直接降级 | 2.9% | 2.8% | 3.0% | 91.2% | 1.316 | 759 / 472 | 3.7 / 6.9 |
| Pro | V1x（事后） | 1.3% | 2.1% | 3.4% | 93.1% | 1.370 | 796 / 497 | 3.8 / 7.5 |
| 默认型号 | V0 现状 | 0.0% | 0.0% | 0.7% | 99.3% | 1.284 | 743 / 462 | 2.0 / 3.3 |
| 默认型号 | **V1(1)** | **0.4%** | 0.0% | 0.7% | 98.9% | 1.284 | 745 / 464 | 2.0 / 3.3 |
| 默认型号 | V1(2)、V1(3) | 0.0% | 0.0% | 0.7% | 99.3% | 1.284 | 743 / 462 | 2.0 / 3.3 |
| 默认型号 | V2(1) 重发不降级 | 0.0% | 0.4% | 0.7% | 98.9% | 1.284 | 745 / 464 | 2.0 / 3.3 |
| 默认型号 | V3(1) 直接降级 | 0.8% | 0.1% | 0.7% | 98.4% | 1.275 | 741 / 462 | 2.0 / 3.3 |
| 默认型号 | V1x（事后） | 0.0% | 0.0% | 0.7% | 99.3% | 1.284 | 744 / 462 | 2.0 / 3.3 |

表 1b · 同上，英→中按类型拆开（V0 / V1(1) / V2(1)；网页类 = RFC 纯文本 + 评论串）：

| 模型 | 类型 | 变体 | 来源页 / 请求 | 整次失败 | 部分失败 | 静默错位 | 干净 |
|---|---|---|---|---|---|---|---|
| Pro | PDF | V0 / V1(1) / V2(1) | 16 / 416 | 1.0% / 1.4% / 1.0% | 1.2% / 1.2% / 1.7% | **7.7%** / 7.0% / 7.0% | 90.1% / 90.4% / 90.4% |
| Pro | PDF 双栏 | V0 / V1(1) / V2(1) | 8 / 192 | 2.1% / 1.0% / 1.0% | 1.6% / 1.6% / 1.6% | **15.6%** / 14.6% / 14.6% | 80.7% / 82.8% / 82.8% |
| Pro | 网页类 | V0 / V1(1) / V2(1) | 22 / 576 | 1.2% / 1.2% / 1.2% | 2.4% / 2.8% / 2.6% | 1.0% / 0.9% / 1.0% | 95.3% / 95.1% / 95.1% |
| 默认型号 | PDF | V0 / V1(1) / V2(1) | 16 / 416 | 0.0% / 1.0% / 0.0% | 0.0% / 0.0% / 1.0% | 1.7% / 1.7% / 1.7% | 98.3% / 97.4% / 97.4% |
| 默认型号 | 网页类 | V0 / V1(1) / V2(1) | 22 / 576 | 0.0% | 0.0% | 0.0% | 100.0% |

中→英（真正中→英 11 个来源页 / 280 个请求，另有上面说的 1 个来源页 24 个请求方向不同；表里按标签算的 12 个来源页、304 个请求 / 型号）：Pro 六个变体全部 0 / 0 / 0 / 100%（第一轮一次末尾缺编号都没有）；默认型号 V0 整次失败 2.0%、静默错位 0.0%，V1(1) 整次失败 1.3%（重发救回 2 个被粗检整块降级的分块）、静默错位 0.0%，V2(1) 整次失败 0.3%、**静默错位 1.0%**（3 个请求，`zh-pdf3-wiki-internet-p3:wide`：重发回来的回复不缺末尾了，但错位）。

表 2 · 判定规则逐条（`decide.mjs` 的输出）：

| | V1(1)（主） | V2(1) | V1x（事后，只作参考） |
|---|---|---|---|
| (A) 有效：Pro 英→中硬折行静默错位降 ≥ 2 点，p ≤ 0.05 | **不通过**：3.8% → 3.4%，−0.4 点，p = 0.25（检验力不够，见结论 1） | **不通过**：3.8% → 3.5%，p = 0.50（只作描述） | 不通过（同 V1(1)） |
| (B) 不拿干净的换：干净 ≥ V0 − 1 点 | 通过：93.1% → 93.1% | 通过：93.1% → 93.1% | 通过 |
| (C) 没有附带伤害：默认型号英→中硬折行、Pro 评论串、两个型号中→英，静默错位 ≤ V0、干净 ≥ V0 − 1 点、整次失败 ≤ V0 | **不通过**：默认型号英→中整次失败 0.0% → 0.4%（解析丢了最后一项，见结论 1） | **不通过**：默认型号中→英静默错位 0.0% → 1.0% | **通过** |
| 结论 | 不采用 | 不采用 | 不采用（(A) 过不了） |

表 3 · 第一轮缺末尾编号的分块里发生了什么（机制，分块级）。V0 的结局：ok = 最终呈现的译文没发现问题；demoted = 粗检整块降级；silent = 被二次确认为静默错位；V1(1) 的结局：resolved = 重发的回复补全了末尾、之后没有问题；degraded = 重发后仍缺末尾 → 整块降级；silent-after = 重发补全了，但仍被确认为静默错位：

| 模型 · 类型 | 触发的分块 | V0：ok / demoted / silent | V1(1)：resolved / degraded / silent-after / demoted / gap |
|---|---|---|---|
| Pro · 英→中 PDF | 28 | 16 / 6 / 6 | 19 / 3 / 3 / 2 / 1 |
| Pro · 英→中 RFC | 18 | 2 / 14 / 2 | 1 / 14 / 1 / 2 / 0 |
| Pro · 英→中 评论串 | 8 | 2 / 6 / 0 | 2 / 5 / 0 / 1 / 0 |
| 默认型号 · 英→中 PDF + 评论串（最后一项少了 `}`，被解析丢掉） | 6 + 2 | 8 / 0 / 0 | 4 / 4 / 0 / 0 / 0 |
| 默认型号 · 英→中 RFC（模型真没给） | 1 | 1 / 0 / 0 | 1 / 0 / 0 / 0 / 0 |
| 默认型号 · 中→英 PDF（模型真没给） | 6 | 0 / 6 / 0 | 2 / 3 / 0 / 1 / 0 |

读法：英→中 PDF 上重发多数能把末尾补全（Pro 28 个里 25 个），其中 3 个原本是静默错位的被救回、3 个仍错位；但**重发后仍缺末尾而被整块降级的（默认型号 4 个——全是 `gan-p1:col` 的解析问题、Pro 3 个），原本最终呈现的译文在主流水线的口径下都没发现问题**（Pro 的 3 个是 `lora-p1:col` 第 6 遍（严格口径 4 条错位）、`gan-p1:wide` 第 2 遍（3 条）、`lora-p3:wide` 第 2 遍（0 条，真假触发）：前两个 V0 的译文本来就有错位、被「≥ 4 条」的门槛放过，见结论 1；`lora-p3:wide` 第 6 遍是丢了一块，不在这 3 个里）。RFC 纯文本和评论串上，缺末尾的 Pro 分块 26 个里 20 个本来就已经被粗检整块降级了，V1 只是把降级的原因换了个说法。

表 4 · 触发的分块里最终呈现的译文，**不经第一阶段审计**、直接逐窗核对（探索；同一个二次确认的提问；连续错位的最长段）：

| 模型 · 变体 | 触发的分块 | 整块没呈现 | 有错位 ≥ 1 条 | ≥ 2 条 | ≥ 4 条 |
|---|---|---|---|---|---|
| Pro · V0 | 54 | 26 | 18 | 15 | 12 |
| Pro · V1(1) | 54 | 27 | 12 | 5 | 5 |
| Pro · V2(1) | 54 | 24 | 14 | 7 | 6 |
| 默认型号 · V0 | 15 | 6 | 1 | 1 | 0 |
| 默认型号 · V1(1) | 15 | 8 | 0 | 0 | 0 |
| 默认型号 · V2(1) | 15 | 1 | 3 | 3 | 3 |

**触发的分块里，V1(1) 把「连续 ≥ 4 条错位」12 → 5、≥ 2 条 15 → 5**，整块没呈现只多 1 个——这是这个缓解真实的好处；好处集中在 4 个输入上，且只覆盖这 3.3% 的分块。主流水线的口径下（静默错位 = ≥ 4 条且经确认）这一组是 V0 8 个、V1 4 个，差别被评审的宽松吃掉了一部分。

表 5 · 主流水线漏掉多少（探索）：V0 在全部英文 PDF 整页（每型号 128 个请求）上，用同样的逐窗核对（不经第一阶段审计）数「连续 ≥ 4 条错位」的请求：Pro 18.0%（23 个），主流水线 16.4%（21 个，其中 20 个两边都有）；默认型号 12.5%（16 个），主流水线 5.5%（7 个）。**默认型号多出来的 9 个里 8 个是同一页 `gan-p3` 的一个分块（8 遍都恰好 4 条）**：人工读，更像分句边界的前后溢出（半句话被译进了邻条）而不是整体错位，所以 12.5% 是上界、5.5% 是下界。

表 6 · 已知有问题的 6 个旧输入（ResNet 三页、`attn-p1`，上一轮因为出过静默错位才挑出来的）重跑 10 遍（探索，不是样本外，**不能当成缓解有效的证据**——这些输入是按「出过问题」选的）：

| 模型 | 变体 | 整次失败 | 部分失败 | 静默错位 | 干净 | 第一轮缺末尾 | 整块降级 |
|---|---|---|---|---|---|---|---|
| Pro | V0 | 0.0% | 15.0% | **18.3%**（11 / 60） | 66.7% | 30.0% | 0.0% |
| Pro | V1(1) | **15.0%** | 16.7% | **5.0%**（3 / 60） | 63.3% | 30.0% | 20.0% |
| Pro | V2(1) | 1.7% | 21.7% | 13.3% | 63.3% | 30.0% | 0.0% |
| 默认型号 | V0 = V1 = V2 | 0.0% | 0.0% | 3.3%（2 / 60） | 96.7% | 0.0% | 0.0% |

这是缓解该有的样子：在信号很强的输入上，静默错位 18.3% → 5.0%，代价是整次失败 0% → 15%（约每 7 个请求里把 1 个变成「整块没译成」）——**换的是静默错位变成看得见的失败，不是变成译对**。要不要这样换是产品取舍；样本外的页面上触发这个信号的英→中请求只占 Pro 5.4%、默认型号 0.9%，所以没采用。

表 7 · 选 m 的依据（只用旧数据，最终方案 `id2@k30c2+ra` / `id2+ra` 的 S / C / R / R2 / X10；末尾连续缺 ≥ m 个编号的分块）：Pro PDF（301 个分块）m = 1：24 个触发（13 个最终静默错位 / 1 个粗检降级 / 10 个没问题）；m = 2：14 个（7 / 1 / 6）；m = 3：5 个（3 / 1 / 1）；m = 4：2 个（1 / 1 / 0）；默认型号 PDF（998 个分块）m = 1：6 个（0 / 4 / 2）；网页（Pro 582 + 默认型号 1,700 个分块）0 个。m = 1 触发的分块里最终静默错位的最多（13 个，m = 2 只有 7 个），误触发比例与 m = 2 相当（10 / 24 对 6 / 14），所以取 1；m = 2、3 在 H 上与 m = 1 同方向、同量级，没有更好（表 1）。（这里的 24 是「只数回复里没有这个编号」；上一条的 25 个是宽口径，多 1 个末尾是空译文的分块。）

**没采用，要留给后来人的几件事**

- **没采用的真实理由**：事先写好的采用门槛没过，而且在这批数据上过不了——(A) 的收益上限是 0.8 点（最小 p 0.0625）；默认型号上那个明确的坏处是解析造成的，不是缓解造成的。**不是**「缓解无效」也不是「代价大」：在信号触发的分块里它把「连续 ≥ 4 条错位」减了一半多（12 → 5），Pro 上请求级真正的代价只有 2 个假触发（0.2%）；它的好处小（≤ 0.8 点）、集中在少数输入上，值不值得做是产品取舍。
- **便宜的后续（一个单独的小改动，不在这一步）：让宽松扫描收下「最后一项写出来了、只少了 `}`」**——回复以 `"` 加空白加 `]` 收尾、没有被 max_tokens 截断时，把那一项的译文收下。H 上这样的回复 12 个（默认型号 0.7%，2 个输入），做了之后默认型号 15 个「缺末尾」里的 8 个、V0 里对应的 8 次补缺请求都会消失，也消掉了 V1(1) 在默认型号上唯一的坏处。要补的单测：这种回复被收下、被截断的回复不收、编号对不上不收。**（同一天后续：已做，见「修复 · 2026-11-01 — 截屏翻译：宽松解析收下『最后一项只少了 `}`』的回复」。V0 里对应的补缺请求少了——没碰过的文本集 H 里 8 个，与这里的预测一致，另一批 flash 数据里还有 8 个；收下的条件比这里写的多一条（收尾引号之前不许有没转义的引号），因为评审构造出了会把说明收进译文的反例。）**
- 如果要把「缺末尾编号 → 整块重发（再缺降级）」当作产品取舍采用（需要负责人定，建议用 V1x 的口径，并先做上一条；V1x 是看了 H 上的失败才设计的，「(C) 通过」是样本内的结果，采用前要在新数据上再验一次）：设计在评测笔记目录的 `variants.mjs`（`run_chunk` 内至多 2 次请求；整块重发代替补缺；第二轮仍缺末尾 → 整块降级，原因要新写一条「模型少回了这一段末尾的几条，译文可能错了位」）。**PREREG 没规定、采用时必须定的事**：重发请求失败时 V1 把这一块已有的译文全降级、而 V0 只丢缺的那几条；重发的回复读不出来时，会丢掉第一轮已有的好译文（现有整块重发分支就有这个行为，V1 让更多块暴露在它面前）；粗检触发的重发，第二轮缺末尾要不要降级。需要补的 Rust 用例：缺末尾 → 整块重发的是同一条消息；二次仍缺 → 整块降级；中间缺（不在末尾）不触发；空译文 / 截断 / 读不出来不触发；`TAIL_GAP_MIN` 常量钉住；mock 加「第一次漏、重发就给」的开关。注意评测的传输层会对 429 / 5xx / 断流自动重试至多 5 次，应用不会——「没有附带伤害」是在比应用更可靠的传输层上量的。
- **最大头的静默错位不在这条路上**（Pro 38 个里 30 个不在缺末尾的分块里，其中 27 个编号齐全）：模型把交错的行重新理顺。下一步该看 OCR 合并这一层怎么识别分栏、怎么排阅读顺序；对齐粗检把「≥ 4 条」当门槛，抓不到只错一两行的。
- **代码注释已过时**：`protocol.rs`（`run_chunk` 的注释）写「补缺之后才第一次可疑的块直接整块降级……评测记录里这条路径出现过 3 次，都不是最终方案的记录」。H 上 V0 有 12 个分块走这条路（默认型号 6，全是 `zh-pdf3-wiki-internet-p3:wide`；Pro 6），占 V0 补缺分块 63 个里的 12 个。再整块问一次（第三次请求）能否救回，没测。**没有为这句注释单开代码提交**，下次动 `protocol.rs` 时顺手改成引用这个数。
- **评审（审计、二次确认）与被测是同一个模型家族**，表 5 说明主流水线对「半句话部分重叠」偏宽松，所以所有「静默错位」的数都是下限（默认型号 PDF 整页的上界可能是主流水线的两倍多），对「≥ 4 条」的门槛也很敏感。

**评审**：两位独立对抗评审——**A**（代码、测试、评测脚本对应用代码的忠实度）与 **B**（评测方法、数字重算、文档口径）；与我同一个模型家族；都在 APFS 克隆里动手，没调模型、没读钥匙串、没碰工作区。
- **第一轮**：A P0 0 / P1 0 / P2 2 / P3 8；B P0 0 / **P1 1** / P2 5 / P3 8。B 的 P1：「没有附带伤害」不通过的原因写错了——不是模型把最后一块并进上一块，而是宽松扫描把「最后一项少了 `}`」当成缺末尾（我查原始回复、重数全部 3,445 个回复复核成立）；改写了结论并加了变体 V1x。B 的 P2：检验力（(A) 在这批数据上不可能通过）、「主因是两栏版式」因果过强、对「连续 ≥ 4 条」门槛敏感、缺「偏离事先登记」一节、旧文字没跟着样本外数据更新；A 的 P2：`protocol.rs` 的一句注释被 H 数据否定（H 上 12 次，只记入文档，不为一句注释单开代码提交）、变体参考实现的测试保护弱却被当规格（写进已知限制并补了用例）。
- **第二轮**：A P0 0 / P1 0 / P2 0 / P3 8（变异数不平、「唯一的差别」说过头、V1x 的范围与用例缺口……）；B P0 0 / **P1 1** / P2 0 / P3 8。B 的 P1：「假触发 6 个」「好处与代价大致抵消」站不住——6 个「干净 → 失败」里只有 2 个是真假触发，另外 4 个 V0 的译文本来就有错位、被「连续 ≥ 4 条」的门槛放过，V1 把它们暴露了（我用严格口径复核成立）；重写了结论 1、6 与「没采用的真实理由」。另：「人工读了 18 个」实为 15 个不同的请求。
- **第三轮**（只核对修订）：B P0 0 / P1 0 / P2 0 / P3 4（标签与范围的措辞、读过的事件清单落笔记、一处指代不明），已改。
- **两位评审：P0 / P1 均已清零。**

**已知限制**

- **语料是挑出来的，不是随机样本**：8 篇经典 arXiv 论文的第 1、3 页；RFC 4 个 × 2 个窗口、评论串 7 个 × 2 个滚动位置、V2EX 3 帖、中文维基 PDF 3 个。静默错位集中在少数几个输入上（Pro 的 38 个里 27 个出自 5 个输入），区间很宽；没有静默错位的类别（评论串、中→英）只能给上界。中→英只有 11 个来源页、没有论文排版的中文 PDF，样本小。
- 只测了 `deepseek-chat`（= `deepseek-flash`）和 `deepseek-v4-pro`；**本地小模型（Ollama）、通义千问、OpenRouter 没测**。
- **评测是离线重放**：V1 / V2 / V3 的流程按 `protocol.rs::run_chunk` 的写法重写（JS），**没有用 Rust 实现、跑过**；`variants.mjs` 只有 21 个合成用例；评审 A 对 `variants.mjs` 及相关脚本（另有 `proto.mjs`、`run3.mjs`、`mock-tail.mjs` 里约 9 个）共做了 76 个变异（含 V1x 的 16 个；用的是补 V1x 第二轮 3 个用例之前的 18 个用例）：单测杀 40、另有 10 个只被只管 V0 的 `validate-v0.mjs` 杀掉、等价 4、**22 个什么都没杀**（粗检触发的重发、最后降级、请求失败分支、m 的取值、记账都没有单测守着；V1x 第二轮与降级开关的 3 个用例是事后补的，没有重做变异）——Rust 实现以 Rust 用例为准，`variants.mjs` 不能当规格；V0 的重放则对着真 Rust 对拍过（见上）。对 V1–V3 来说，真二进制、云端并行路径、真实限流、请求失败后整块再问一次的路径都没有测（V0 的「云端并行路径」和「请求失败后整块再问一次」这两条分支，评审 A 在 Rust 里用记录的回复测过）。
- 评审是同一个模型家族（见上）；人工核对读了 38 个静默错位里的 15 个。
- 耗时是两个型号各 5 路、同时跑的评测里的数，不是低并发基准；耗时和 token 只作相对比较。
- 没有改任何代码，所以没有新的单测、变异检验；没有重装应用。

**回滚**：没有代码改动；回滚 = `git revert` 本次文档提交（和回填 hash 的提交）。评测材料（脚本、原始回复、评审记录、报告）不入库，在评测笔记目录里。

### 修复 · 2026-11-01 — 截屏翻译：按行硬折的英文段落合成一块再翻译

> **合并说明（2026-11-01，把 session-4 分支合进 main 时加）**：上面同日的「验证」条目（缺末尾编号的缓解没有采用）在**没有这一层**时，量了没碰过的硬折行文本集上的静默错位率（见它的结论 3）；本条只在 `deepseek-flash` 上量了合并之后的比率。两条的语料和模型不同，不能直接比。

**起因**：上一条（带编号的协议）量到：PDF 硬折行的英文文字里，模型会顺着句意把译文重新分配到各个断行上——编号对、内容错一格，应用还看不出来（静默错位；同一个模型约 3%、`deepseek-v4-pro` 约 18%，表 10、11、13）；对齐粗检几乎抓不到它。这一步的做法是让模型不再看到「半句话」：在 OCR 合并这一层把按行硬折的英文段落合成一块再翻译。现状的英文判据（`merge_lines` 里的 `joins_last`）只和上一块比、合并后用整块的高度比下一行，所以一段话只会两两合并；两栏的 PDF 页上，左右栏的行按 y 交替排，更是几乎合不起来：19 页英文论文 1227 行，合并后仍有 1024 块（最多 3 行一块）。**这一步量到的静默错位全部出在两栏版式上**（评审 B 逐个读了现状臂的 12 个事件：块是左右栏**交替**的行，模型把译文在相邻块之间重新分配）；单栏 PDF、等宽纯文本、网页在两臂里都是 0，没有改善可言。所以下面的效果对应「两栏页按栏合成段」，**不能外推**到单栏页。

**先说几件事（读数字之前）**

1. **模型效果只在 `deepseek-chat`（= `deepseek-flash`，同一个模型）上量了；`deepseek-v4-pro` 没有重测**——你（项目负责人）在评测前的提问里选了「只跑 flash，Pro 不跑」。上一条里 Pro 在出过问题的 6 个 PDF 输入上约 18% 的静默错位，**合并之后会不会降下来，没有数据**。本地小模型、通义千问、OpenRouter 同样没测。
2. **flash 上静默错位本来就少**（评测的 1153 个请求里 12 个，1.0%），统计力度有限：能说的是「评测口径下观察到的静默错位和整次失败在合并之后都没有再出现」，**不能说**「被消除了」。12 个事件集中在 4 页（3 篇论文）+ 1 个拖框区域（`densenet-p3` 一页就有 5 个），全是两栏版式。**p 值按聚类单位并列写**：静默错位按来源页 p = 0.0625（5 个簇全部变好，最小能到 2 / 2^5；按论文聚类只有 4 篇，p = 0.125）；「任何一种问题」p = 0.016（7 个簇）——它是静默错位单项不过线之后**事后**选的复合指标，没有预先登记、没做多重比较校正（只算 PDF 相关的 3 组 × 2 指标做 Bonferroni 是 0.094），去掉合并后只有 3 块的那个区域是 0.031，再去掉合并后只有 4 块的是 0.0625。**功效不足**：144 个 PDF 单元里只有 5 个簇出过事件，要在 p < 0.05 上有 80% 的把握约需 228 个 PDF 单元。
3. **评审（审计、二次确认）是同一个模型家族，而且对合并后的分块灵敏度更低**（评审 B 发现）。「静默错位」要求审计在译文里标出 **≥ 4 个连续块**对不上、二次确认也 ≥ 4 个连续块；合并后块变少变长，同样的错位落在更少的块上：现状臂 12 个事件里有 9 个，对应的原文行在合并臂的分块里只落在 2–3 个块上，**结构上够不到 4 个连续块**；n < 4 的请求（审计不可能出 ≥ 4 连续）占比 9.5% → 16.0%；审计把原文截到 400 字（二次确认 200 字），合并臂的 PDF 块有 9% 超过 400 字（现状 0%），评审看不全；也没有给合并后形状的块做阳性对照。**所以「12 → 0」里的 0 有一部分是尺子在合并臂看不见**：静默错位的数字是下限，不能当成「已降到 0」。为此加了一把**不依赖评审模型、也不依赖块数**的粗检（译文里的专名 / 数字落在本块还是邻块的原文里，见结论 4），方向一致。评审 B 建议的**重放评审**（放宽截断、更灵敏的口径、给两种形状的块补阳性对照；只调评审模型、不重跑翻译）我做了，结果在「怎么验证的 → 重放评审」：阳性对照里评审对两种形状的块都认得出（被改坏的块 96–100% 被标出，截断不是主要问题），**主要问题是「≥ 4 个连续块」这条规则本身**——它对局部对调几乎是瞎的（现状 10–15%、合并后 2.5% 检出），合并后更甚；换成更灵敏的口径，PDF 整页上的静默错位 27 → 6（8 页变好、0 页变差，p = 0.008），原口径 7 → 0。
4. **合并质量（误合并 / 漏合并）的真值是我自己造的合成页（DOM 真值）**，版式是我想得到的那几种；真实 PDF / 网页上没有真值，只能数行对、人工抽样看。**各数据集的来历和用法（按时间）**：设计集 D（合成 240 页）+ 上一轮的真实页面（C、R2）：设计判据、调阈值；验证集 T（合成 240 页）：定稿前看过汇总，**还用它选了行高差阈值（0.45 / 0.35 / 0.3）和亮度阈值（70 / 55），`ends_sentence` 的括号逻辑是看了 T 上的一个错合之后改的**——T 实际是第二个设计集，不是样本外；新集 H（8 篇 arXiv + RFC / PEP / 仓库自述）：设计冻结后才看，**但它不是「没碰过的」页面**——其中 7 篇 PDF 和 RFC 6455 与上一步（带编号协议）冻结的样本外集**逐字节相同**，上一步已在它们上跑过现状协议并逐条读过静默错位事件；本步现状臂在 H 页面上的 10 个静默错位里有 8 个落在这些页面上。所以 H 对**判据**是没调过的页面，对**问题本身**不是新页面。冻结后我看过 H 的块数汇总和第一段模型评测，然后才在非 H 页面上收紧两处（波及 H 的 19 个单元），之后才抽样核对；核对之后没有再改判据。
5. **判据定稿前又收紧了两处**，第一段模型评测用的是收紧前的版本，受影响的 36 个输入已用最终判据重跑（下面「怎么验证的」）。**评审之后又改了几处**（越界保护、`[` 开头只认引用编号、省略号收尾、CJK 范围），我对 1,122 页重新分块、与模型评测时的分块逐块比：只有 2 个合成页不同（`[UNK]` 和 `[img/sec/core]` 夹在句子中间），模型评测的 235 个单元没有一个受影响，所以模型评测的数字对最终代码仍然成立。
6. **请求形状也变了**：现状的 PDF 整页有 234 / 270 个请求是分块（> 30 块）并行，合并后有 166 / 270 变成一次整页请求；「合并」和「每次请求更短、少几条块边界」混在一起，没有对照（只有 `reg:en-pdf-resnet-p2:col` 一个单元两臂都是单次请求：7 → 3 块，2 / 10 → 0 / 10）。
7. **新判据没有保住老路合并过的每一对，也没有挡住老路的错合向后蔓延**：HEAD 合并的 8,343 个相邻行对里，143 个（1.7%）在最终代码里不再同块（见结论 2）；老路把「标题 + 小写开头的首行」错合之后，后面整段都会接进来（HEAD 里只有 2 行）——错合的行对数没变，**错块里的行数多了**：合成设计 / 验证集 76 → 123、116 → 176，评审 A 的 382 页对抗版式 699 → 863（+23.5%）。老路的错合在 T 上也多出 1 个。

**结论（先说）**

1. **英文硬折行合成整段**：每一行找「同列里紧挨在上面的那一行」，逐对判定——上一行被折断得有理由（写满了，或者下一行的第一个词放不下）、话没说完、下一行是它的下文、字色字号一样、都不像代码 / 键值 / 列表项；Vision 把一行拆成两段的，右半截跟着左半截走；连字符断开的词接起来不加空格（`inter-` + `national` → `inter-national`）。**宁可漏合、不可错合**：漏合通常只是回到以前的样子（例外：HEAD 老路合并过、新判据不认领的 1.7%，见第 2 条），错合是把标题、列表项、代码、表格行并进段落。中文折行的判据（`zh_wrap::wrap_links`）与英文那条老路的几何和文字条件一个字没动，新判据只认领**不含任何 CJK 字符**的行；周围改了三处：排序用全序比较、同一视觉行的右半截不走老路、连字符断词的拼接不加空格。
2. **合并质量**（合成页，DOM 真值；用 Rust 的最终分块和 HEAD 的分块重算——评审 B 指出初稿用的是 Python 原型的数；「同块」= 真值里同一个元素的相邻两行（竖直方向相邻、横向错位 ≤ 3 倍行高的那些）最终在同一块里；「错合」= 一块里相邻的两行属于不同元素）：

   | | 真值行对 | 现状（HEAD）：同块 | 现状：错合 | 交付：同块 | 交付：错合 |
   |---|---|---|---|---|---|
   | 设计集 D（240 页；调参用） | 12,781 | 2,837（22.2%） | 29 | 11,615（**90.9%**） | 24 |
   | 验证集 T（240 页；也调过参，见第 4 条） | 11,842 | 2,959（25.0%） | 55 | 10,639（**89.8%**） | 51 |

   - **错合**：交付的 24 / 51 个**几乎全是老路自己的**（「搜索结果的标题 + 小写开头的网址行」，上一轮就列为已知，且只出在网页列表这一个家族），T 上有 **1 个是新出现的**（`yes` ⏎ `no` 两个表格单元，`syn2-120`）：新判据把上一块变高了，老路面对的「上一块」变了，在另一个位置合上了它——所以**老路的错合不是一个没动**，D 上少了 5 个、T 上少了 5 个又多了 1 个。另有 26 对（D 14 + T 12）「标题以逗号结尾」被当成生成器假象（标题文字是从句子里截的）从错合里排除，算进去：D 现状 39 → 交付 38，**T 60 → 63（没有改善）**；其中 11 对是新判据新增的。只有网页列表一类有可复现的硬反例，「新判据自己 0 个错合」只在这一类反例上成立（原型上去掉老路后 D / T 各 0；Rust 里没有单独开关，无法复核）。**错块的「质量」涨了**：含 ≥ 2 个元素的块里的行数，现状 76（D）/ 116（T）→ 交付 123 / 176——老路把「标题 + 小写开头的首行」错合之后，后面每一行都是「同列上一行」，整段跟着进了标题那一块（HEAD 的老路只能两两合并，伤害限在 2 行）。
   - **对抗版式**（评审 A 造的 29 个家族 382 页：标题 + 小写首行、卡片、评论串、docstring、`ls -l`、kubectl、git oneline、日志三种、IRC、聊天气泡、字幕、诗、脚注、窄栏距、居中标题、FAQ、设置行、搜索结果、释义列表、发布说明……，渲染 → 真 Vision OCR → DOM 真值；用最终的 Rust 分块和 HEAD 对比）：真合并 1,232 → 2,080（+69%），漏合 1,363 → 516，**错合的相邻行对 347 → 344（持平）**，错块里的行数 699 → 863（+23.5%；评审指出 `[INFO]` 开头的日志被合成一块之前是 1,068）。变差的主要是 `heading_lowercase_brand`（错块行数 57 → 148）、`comments`（93 → 122）、`table_cells`（16 → 30，单元格是 6–14 个词的整句时）；变好的有 `release_notes_lower`、`chat_bubbles`。作者自己的版式家族里量到的「0 错合」覆盖不到这些。（对抗版式的数字不含 `narrow_gutter` 家族——Vision 自己把两栏读成一行；带上它，评审 A 的口径是错合行对 387 → 432、错块行数 778 → 1067。）
   - **漏合（交付，同口径，D / T）**：两栏论文 6.1% / 7.3%（现状同块 7.5% / 7.4%）；单栏论文 5.0% / 5.1%（47.8% / 48.6%）；**等宽硬折行 13.4% / 14.2%**（47.0% / 46.0%）；**网页文章 16.8% / 15.9%**（43.8% / 44.7%）；**网页列表 17.7% / 19.8%**（32.7% / 40.7%）。整体的 9.1% / 10.2% 是被两栏论文（占真值对的 60%）拉出来的平均，所以不是「8–10%」，而是 **5–20%，等宽和网页 13–20%**。漏掉的构成：句末标点收尾的行 29%（有意保守；两栏 43%、网页 14–15%）、下一行大写或数字开头 29%、上一行不足 4 个词 6%、其余 36%（列表项的续行、参考文献条目、被 OCR 拆坏的行……）。同一真值行被 Vision 拆成左右两半的「碎片对」没有算（D 185 / T 260 对，记为未知）。
   - **相对 HEAD 丢掉的合并**（评审 B 发现，我也独立数了一遍）：HEAD 同块相邻的 8,343 个行对（1,122 页）里，**143 个（1.7%）在最终代码里不再同块**（上一轮真实页 16 / 735、新集 18 / 597、合成 D 45 / 2,962 + T 41 / 3,113、本机文本页 23 / 936）；新增 20,206 个。合成页上这 86 个里 **72 个本来是对的合并**（真值同一元素的相邻两行）、10 个是错合（标题 + 网址）、4 个对不上真值；真实页面上 34 个几乎都是正确续行（`…we would use the whole set to nor-` ⏎ `malize activations…`；`…(images are resized such that the shorter` ⏎ `side is in (224, 256, 384, 480, 640}).`）。原因（按原型的判定轨迹分）：下一行找不到「同列上一行」39、没写满也不是放不下 35、字号差 23、像代码 13（man 手册里的 `re_format`、`command_file`）、上一行太窄 11、比整列宽 9、下一行大半是数字 8……机理：新判据先把前几行并成一块，块变高后老路用「整块高度比下一行」就不再认下一行；而新判据因为下一行的字母占比低（`side is in (224, 256, …` 约 26%）或字号 / 色差等自己的关卡不认领，**两条路都不要**。**对这些行对，现在比 HEAD 差**：HEAD 合了，现在各译各的（和这个功能不存在时一样），而且丢的恰恰是目标内容（连字符断词、段末续行）。净账是正的（多合 20,206 个、丢 143 个），但「漏合只是回到以前的样子」不成立。要补回来可以让新判据对「老路本来会合」的行对兜底——会把老路的错合一并带回来，**没做**（改了判据，模型评测就要重跑）。
3. **真实页面**（没有真值，数块数）：19 页英文论文（C 的 arXiv 页 + R2 的 4 篇论文）1227 行：**1024 块 → 557 块**，最长一块 3 行 → 16 行，多行块的中位数 2 行 → 4 行；57 个英文 PDF 拖框区域（名字含 `reg-en-pdf` 的）666 块 → 378 块（评审 B 按另一种划分数到 58 个、668 → 380，差一个 2 块的小区域）；新集 24 页 PDF 1374 → 672；新集 12 页等宽纯文本 428 → 361（RFC / PEP 的句子短、列表多，合并得少）；22 页英文网页 1340 → 1260。**新集抽样核对**：对新集（24 页 PDF + 12 页纯文本及它们的 108 个拖框区域）里新判据多合的 1,072（PDF）+ 112（纯文本）个行对，各按固定种子抽 60 个由我逐个读（上一行结尾 ⏎ 下一行开头）：**120 个里没有一个明显的错合**，1 个看不出来（RFC 9113 里下一行以 `|` 开头）。**这一项的局限**：抽样脚本和种子没有保留（只存了抽到的 120 个，`held-review-sample.json`），逐个的判语也没存；120 个里有 5 个是 Vision 拆开的右半截碎片，我按「索引相邻」列成了反序，一眼像「句号后接小写」的错合，实际不是；评审 B 独立读了同一批 120 个，另把证据最弱的 73 对（下一行大写 / 数字 / 符号开头）和英文网页上全部 82 个新增对都读了，同样没看到明显错合。0 / 120 的 95% 上限（三分法则）单侧约 2.5%、双侧 3.0%，只覆盖 PDF / 纯文本里**新判据多合的对**，不含网页，也不含上一条说的丢掉的合并。另按一个粗判据（上一行 ≥ 4 个词、不以句末标点收尾、下一行紧挨着对齐且小写开头）数「看上去该合却没合」的行对：PDF 173 对（已合 1,525）、纯文本 44 对（已合 238），抽样看是 ABNF 定义、整行是 arXiv 页边戳、被裁掉的区域边缘等，不都是真漏合（这个粗判据也没留脚本，评审 B 用相近的定义得 130 / 31）。
4. **模型效果**（flash，同一份 OCR 行、同一份最终提示词与代码，只有分块不同；按页 / 区域配对；表 A）：合并之后，**评测口径下观察到的静默错位（12 个请求）和整次失败（4 个请求）没有再出现**；失败三类、有译文块占比、重发、对齐粗检触发在 235 个单元上都没有变差（但 PDF 整页变慢，见第 5 条）；一阶段评审标出的块占比（软指标，噪声大）整体 9.1% → 9.2%，只有 PDF 整页降了（10.1% → 4.6%），PDF 区域 10.2% → 11.6%、等宽区域 12.6% → 15.4%、网页区域 7.9% → 11.4%，均不显著。上一轮出过静默错位的 6 个 PDF 输入各重跑 10 遍：现状里只有 `reg:en-pdf-resnet-p2:col` 复现了（2 / 10），合并之后 0 / 10——**那个区域合并后只有 3 块，审计够不到判静默错位的 4 块，这个 0 没有信息量**（评审 B 读了合并臂的两次回复，译文是对的，但不是审计看出来的）。表 A 里「整次失败 4 → 0」的 4 个是**应用自己的对齐粗检**把整块降级，不是接口 / 解析失败。**这不是「静默错位被消除了」的证据**：flash 本来就少，评审对合并后的分块又更迟钝（先说几件事第 2、3 条）。**不依赖评审模型、也不依赖块数的粗检**（译文里的专名 / 数字更像落在本块原文里，还是邻块 ±2 的原文里；评审 B 写的脚本，我用同一份脚本复现了；粗检本身有噪声，只当方向的旁证）：含至少 1 个「落在邻块」的块的请求，现状 9.5%（109 / 1153）→ 合并 3.7%（43 / 1153），至少 2 个的 4.0%（46）→ 0.7%（8）；按单元配对，至少 1 个：25 个单元变少、5 个变多（符号检验 p ≈ 0.0003），至少 2 个：10 个变少、1 个变多（精确符号翻转 p = 0.005）；评审 B 加了「同一单元各遍里不恒定才算」的过滤，得 21 : 4（p ≈ 0.0009）。方向一致，这把尺与块数无关，真实差距可能比「12 → 0」更大。**重放评审**（更灵敏的口径，见「怎么验证的」）：PDF 整页上静默错位 27 → 6 个请求（8 页变好、0 页变差，p = 0.008），原口径 7 → 0；但**合并后仍有局部错位**——主要是被拆成两行、没有合并的短标题，模型把词序在两行之间调换（`3 Normalization` ⏎ `Mini-Batch` → `3 小批量` ⏎ `归一化`），所以只能说「大幅减少」，不是消除。
5. **代价**：token 与调用更省，**PDF 整页更慢**——每次请求的块数均值 27.7 → 17.2，输入 token 959 → 773、输出 token 619 → 486，每次请求的 API 调用 1.54 → 1.21，有重发的请求 2.0% → 0.2%；全部请求的耗时中位数 2.2 → 2.1 秒（p90 3.4 → 4.5 秒），但 **PDF 整页** 270 个请求中位 3.27 → 4.19 秒、p90 4.00 → 5.32 秒，按页配对中位差 +0.84 秒、35 / 43 页变慢：合并后很多页 ≤ 30 块，由「分块并行」变成一次串行请求（合并臂 61% 的 PDF 整页是单次请求，现状 13%；单次请求中位 4.60 秒，分块并行 3.3–3.5 秒）。36 个单元的合并臂来自单独时段的重跑（没有另一臂同时跑），耗时的条件不完全相同。分块阈值（30 块）是否该随合并调整，没有评估。**错合的代价**（真窗口里看过，见「怎么验证的」）：两行不相干的文字被合成一块，译文会变成**一段**盖住两行，字号按这一块的逐词框反推；合并成段的块只放原来那么多行，译文比原文长时更容易被缩小 / 截断（上一条已知，没动）。

**判据**（`sense/src-tauri/src/capture/en_wrap.rs`；尺寸都以行高 h 为单位，1 倍图与 2 倍图通用；每一条的边界在单测里钉住）

| # | 条件 | 数值 |
|---|---|---|
| 0 | 哪些行走这条路 | 不含任何 CJK 字符（汉字含扩展 B 以后、假名、谚文字母与音节、CJK 标点、全角形式）；至少 3 个英文字母；框是有限数、宽高为正 |
| 1 | 同列里紧挨在上面的一行 | 竖直间隙 [−0.25h, 0.55h]；行高差 ≤ 较大者的 45%（Vision 的框高抖动大：同一字号的两行常差 14 / 16 / 18）；左缘差 ≤ 0.6h；首行缩进：这一列的第一行可以比下一行靠右 ≤ 3h；列表项悬挂缩进：上一行以项目符号 / 序号开头时，下一行可以比它靠右，最多 3h（靠右 0.6h 以内本来就算对齐）；每一行最多有一个下文。下一行以项目符号、序号、字母序号、`[n]`、节号（`7.2 Title`）、代码注释符（`//` `/*` `#` `--` `%`）开头的不当下文 |
| 2 | 同一视觉行被拆成几段 | 右边那段的左缘离左边那段的右缘 ≤ 0.6h（重叠 ≤ 0.3h）、行高比 ≤ 1.5、竖直重叠 ≥ 0.6 倍较矮者；先拼成一行再判；**只有这一行自己在某条折行链里**才真的并（导航栏里相邻的两项不拼） |
| 3 | 列的右缘 R | 这一列各行右缘的 0.9 分位（先排除比中位宽 1.5 倍的行：Vision 偶尔把左栏一行和右栏同一高度的一行读成一条）；比 R 还宽出 2h 的行不参与 |
| 4 | 被折断得有理由 | 上一行 ≥ 7h 宽，并且：右缘离 R ≤ 0.5h（成段之后 0.75h）；**或者**（参差右缘：网页、等宽文本）上一行 ≥ 半栏宽、且 R − 右缘 − 0.2h < 0.3h + 下一行第一个词的宽（那个词放不下） |
| 5 | 下一行不是新的一段 | 不比上一行靠右 > 0.6h（缩进着起头）——上一行是列表项第一行时除外 |
| 6 | 字色、字号一样 | 亮度（`0.2126 R + 0.7152 G + 0.0722 B`）差 ≤ 55，只比亮度不比色相（引用链接是蓝色，整行蓝色的引用行与黑色正文只差十几）；每个字母的平均宽度（词框宽 / 字母数，不含词间空格——两端对齐会把空格拉宽；词框不够 8 个字符时退回整行宽度 / 字符数，含词间空格）上 / 下的比值与 1 相差 ≤ 18%（不对称：下一行字大 20% 还在内，字小 20% 不在），两行都 ≥ 20 个字符才比 |
| 7 | 都不像代码 / 键值 | 符号（花括号、方括号、尖括号、`=` `_` `;` `^` `~` `@` `#` `$`、竖线、反斜杠、反引号）占非空白字符 ≤ 5%（引用编号 `[12]`、`[CLS]` 不算）；没有 `->` `::` `=>` `()` `a_b` `--x`、行首 `$ ` `# ` `> `；两行不同时带「标签: 值」 |
| 8 | 上一行没说完 | 以句末标点（`.!?:;` 和省略号 `…`（被截断的摘要），可后跟收尾引号 / 括号）收尾的不并；缩写（`et al.` `e.g.` `Fig.` `w.r.t.`、单个大写字母 `J.`）后面的句点不算收尾；圆括号 / 方括号没合上也不算说完（`(Bowman et al., 2015;`） |
| 9 | 有证据说下一行是它的下文 | 下一行小写开头（或左圆括号 / 引号 / 引用编号 `[16],` 开头；`[INFO]` `[10:31:46]` `{…}` 这样的标签不算）**且第一个字母串像词**（≥ 3 个字母，或 `of` `to` `as` 这类常见短功能词；伪代码里的变量名 `vo + 0 …` 不算）；**或者**上一行断在 `,` `-` `—` `(`、连接词（`a` `the` `of` `in` `than` …）、没合上的括号上；**或者**这一段已经成立并且上一行真的写满。**没有任何证据就不合**（下一行大写 / 数字开头、上一行以实词结尾、这一段还没成立）：试过加一档「双方都像句子才合」，只多合 0.3% 的真折行，却在真实页面上错合了 Go 之旅侧栏里两条不相干的菜单项，去掉了 |
| 10 | 够像正文 | 上一行至少 4 个词、字母占非空白字符一半以上；下一行字母占一半以上，或不超过 3 个词（尾行） |

`merge_lines` 里的取舍：**英文那条老路先走（判据一个字没动）**，其次是中文折行（没动），再其次是这条新判据（把这一行并进「同列上一行」所在的块，不一定是最后一块）；同一视觉行的右半截不走老路，紧跟着左半截。**所以老路合并的大部分东西保留了，但不是一个没少**：老路比的是「上一块」，新判据把前几行并成一个更高的块以后，老路对下一行的高度比（整块高度比这一行）就不再成立，而新判据又不认领它的话，两条路都不要——HEAD 合并的 8,343 个相邻行对里有 143 个（1.7%）因此不再同块（结论 2）。老路的已知错合（标题 + 网址行、逗号 / 连字符 / 小写开头的独立短行）没有改判据，但也因为「上一块」变了而有进有出（合成页上 D 少 5 个、T 少 5 个又多 1 个）。

**怎么改**（`sense/src-tauri/src/`）

- 新增 `capture/en_wrap.rs`：纯函数，不碰 OCR / 窗口。`wrap_links`（拼碎片 → 找上一行 → 逐对判定）、`fragment_heads`、`build_rows`、`row_links`，以及判据里每一个小函数（`starts_with_marker`、`starts_with_citation`、`ends_sentence`、`codeish`、`weak_prose`、`starts_with_a_word`、`has_inner_colon`……）。变异检验找出三处死代码（悬挂缩进的下限 `HANGING_MIN`、碎片的竖直中心差、与「同列上一行」逐字重复的缩进关卡）已删掉，行为不变。
- `capture.rs`：`merge_lines` 多算一份 `en = en_wrap::wrap_links(..)`；处理顺序里右半截紧跟左半截；`target` 的选取顺序：右半截 → 老路（上一块）→ 中文折行 / 英文硬折行。**顺手修了一个已有的崩溃**：`sorted.sort_by(a.y.partial_cmp(&b.y).unwrap_or(Equal))` 在 `y` 是 NaN 时不是全序，标准库的排序会 panic；改成 `total_cmp`（有限数上排出来一样；只有 +0.0 与 -0.0 并列时 `total_cmp` 把 -0.0 排在前面，实际几乎不会出现）。新的随机版面测试（含 NaN）会让它红。Vision 不会给出 NaN，所以这是防御性的修复，不是用户遇到过的问题。**评审 A 构造出一个会让应用退出的输入**：同一视觉行被拆成高度逐段变大（8 / 12 / 18 / 27，相邻比值 ≤ 1.5 都算同一行的碎片）、底边对齐的几段，紧接着有一行更高、顶比最左碎片还高的——最左碎片（行头）按 y 排在这一行后面，处理这一行时它的「上一行」还没有块，`block_of[上一行]` 是哨兵值 `usize::MAX`，`blocks[usize::MAX]` 越界 panic（release 配置是 `panic = "abort"`，整个应用退出）。现在取块时检查哨兵，还没处理的上一行就当没连上（这一行自己起一块）。可达性：自然生成的页面一次都没撞上（评审 A 的 6 万页恶意版面 + 30 万次定向搜索；我的 400 万页碎片版面，都是 0 次），只有手工排出来的才会；一张精心排版的网页被截屏翻译就能让应用退出，所以按 P0 修。
- `capture/zh_wrap.rs` 的 `join_lines`：英文单词被连字符断开的（字母 + `-` 结尾、下一行小写字母开头）拼接时不再隔空格——**这也改变了老路合并两行时的文字**（以前 `inter- national`，现在 `inter-national`）；汉字之间、其余情形一个字没变。
- `tests/fixtures/ocr-en-paper.png`、`ocr-en-readme.png` 与来源 HTML（`tests/fixtures/src/`）：两栏论文页（两端对齐、连字符断词、引用链接、列表项、图注）和等宽硬折行的 README（列表项悬挂缩进、代码行、表格），用真 Vision 守着。
- **没动**：前端、spec、提示词、协议（`protocol.rs`）、OCR、查词与长文。

**怎么验证的**

- **测试**：Rust 248 → 311 个（`en_wrap` 44 个：每条判据的边界与反例、每个小函数、碎片、2 倍图、非有限数，以及变异检验和评审补的边界；`merge_lines` 层 68 → 86：一整段论文、2 倍图与输入顺序无关、两栏 + 竖排戳、被拆开的行与右半截先排序的情形、标题 / 列表项 / 代码 / 表格 / 菜单不被拉进段落、含 CJK 标点或中文占多的行仍走中文那条路、并集的几何与样式、两张真 Vision 夹具、一个固定种子的 3000 页随机版面（不 panic、行数守恒、框是有限数、与输入顺序无关），评审之后又加了 8 个：越界 panic 的复现、4000 页含碎片串的随机版面（去掉越界保护会红）、`[INFO]` 日志各自一块、一行拆成三段按左中右拼、英文判据的字色、2 倍图与词框除以倍数、两个「已知的取舍」的特征用例（固定住当前行为，改了要同时改文档）；`zh_wrap` 1 个：连字符接缝）；原有的两个英文老路的用例（`english_merging_is_exactly_what_it_was`、`each_condition_of_the_english_rule_is_pinned_one_by_one`）按新行为改写（前者：四行逗号结尾的段落现在合成一块；后者：第一行改成两个词，让新判据不插手、只守老路自己的子条件）；**中文夹具与 `zh_wrap` 原有的全部用例原样通过**。前端 332 个、`npm run typecheck`、`cargo build` 无警告。
- **与 Python 原型逐页对拍**（原型是设计判据的工具，Rust 是移植）：968 个不含 CJK 的页（真实页面 / 合成页 / 本机文本页 / 新集）里 957 页的分块（块数、每块行数、每块文字）与原型完全一致；另 8 页只是同 y 的块顺序不同，3 页是 `serde_json` 解析浮点数时差 1 个 ULP、落在老路「行高差 < 40%」的边界上（合成的标题 + 网址页上两个高度恰好差 40%）。
- **中文行为没变**（对 1,122 页的 HEAD / 最终分块逐块比）：1,122 页里 154 页含带 CJK 字符的块，其中 153 页的这些块（文字逐字一致）HEAD 与最终完全相同；差的 1 页是 `en-wiki-tokyo`——英文页上一行 `of 2025.［13］` 含全角方括号，被当作 CJK 行、不归新判据，HEAD 的老路合并过它（见已知限制）；另有 2 页中英混排（`zh-gitee-mindspore` 及其区域）新增的合并全是纯英文行。评审 B 独立核对过「中文行为没变」（它数的是新增的合并，没数丢掉的）。评审 A 的核对：没有任何一行被英文判据认领的页面（真实 301 页、3,000 页随机中英页、6 万张恶意几何页——其中 40% 夹了中文行、3.5 万张无认领），输出与 HEAD 逐字段一致；`join_lines` 200 万对随机串只有预期的连字符差异（844 对，0 个意外）。**但「中文判据没动」不等于「中文行的分组不会变」**：有英文行被认领的混排页上，英文行并进更早的块以后不再「抢」最后一块，老路看的 `blocks.last()` 不同，右栏的中文行可能被老路接上——最小例子：左栏三行英文段落、右栏三行都没写满的中文，行按 y 交替，HEAD 中文 2 块（1 + 2 行），现在 1 块（3 行，和这三行单独成页时一样）。随机 6,000 个混排页里 1,212 页有 1,469 个中文行对「新合上」、3 对「新拆开」；真实语料里没有。
- **模型效果**（flash；`deepseek-chat`，关思考，温度 0.2，流式，同应用）：臂 U = 现状（HEAD `9839f34` 的 `merge_lines`），臂 M = 本次；**同一份 OCR 行**（上一轮的语料 + 新集），只有分块不同；每个单元按它在这一臂里的块数选方案（≤ 30 块整页一次发，> 30 块分块，和应用一致）；评审（`deepseek-chat`，温度 0）逐条审计 + 二次确认，沿用上一轮的脚本与提示词（原文截到 400 / 200 字、译文截到 600 / 300 字；「静默错位」= 审计标出 ≥ 4 个连续块对不上、二次确认也 ≥ 4 个连续块——这把尺对合并后的分块灵敏度更低，见先说几件事第 3 条）。分块在两臂上相同的单元不参与比较（282 个；其中 7 个是收紧判据后才变得相同的）。比较的单元 235 个：PDF 整页 43、PDF 拖框区域 101、等宽纯文本整页 10 + 区域 21、网页整页 17 + 区域 41、中→英 2（中文页里夹着英文段落）。页面 6 遍（PDF / 纯文本）或 4 遍（网页），区域 5 / 3 遍；上一轮出过静默错位的 6 个输入各 10 遍。1153 个请求 × 两臂。统计单位是单元（区域按来源页聚类），精确的符号翻转检验（只算有差异的单元）。

  表 A · 按分组（请求占比，现状 U → 合并 M）：

  | 分组 | 单元 | 整次失败 | 部分失败 | 静默错位 | 干净 |
  |---|---|---|---|---|---|
  | PDF · 英→中 · 整页 | 43 | 0.0% → 0.0% | 0.0% → 0.0% | **3.7% → 0.0%** | 96.3% → 100.0% |
  | PDF · 英→中 · 拖框区域 | 101 | 0.8% → 0.0% | 0.0% → 0.0% | 0.4% → 0.0% | 98.8% → 100.0% |
  | 等宽纯文本 · 英→中 · 整页 / 区域 | 10 / 21 | 0 → 0 | 0 → 0 | 0 → 0 | 100% → 100% |
  | 网页 · 英→中 · 整页 / 区域 | 17 / 41 | 0 → 0 | 0 → 0 | 0 → 0 | 100% → 100% |
  | 网页 · 中→英（英文夹在中文页里） | 2 | 0 → 0 | 0 → 0 | 0 → 0 | 100% → 100% |
  | 全部（1153 个请求 × 两臂） | 235 | 0.3% → 0.0% | 0.0% → 0.0% | **1.0% → 0.0%** | 98.6% → 100.0% |

  按单元配对（现状 − 合并；表里的百分比是请求占比，配对差是单元的平均，所以 PDF 整页 3.7% 对应 +3.88 点——3 个页各跑 10 遍，权重不同）：PDF 整页的静默错位 +3.88 点，区间 [+0.39, +8.91]（4 个页有变化、全部变好，p = 0.125）；PDF 整页 + 区域按来源页聚类 +1.34 点 [+0.25, +2.97]（5 个簇变好、0 个变差，p = 0.0625；按论文聚类只有 4 篇，p = 0.125）；PDF 区域单看：静默错位 1 个簇（p = 1）、看得见的失败 2 个簇（p = 0.5）、任何一种 3 个簇（p = 0.25）；**任何一种问题**（整次 + 部分 + 静默）PDF 整页 + 区域 +1.96 点 [+0.54, +3.82]，7 个簇变好、0 个变差，p = 0.016——**事后选的复合指标，没做多重比较校正**（先说几件事第 2 条）；这些区间只靠 4–5 个有差异的簇，偏乐观（PDF 整页的区间 [+0.39, +8.91] 配的是 p = 0.125）；其余分组没有任何有差异的单元（p = 1）。**12 个事件集中在 4 页 / 3 篇论文 + 1 个区域**，`densenet-p3` 一页占 5 个（42%），H 页面贡献 10 个。

  表 B · 上一轮出过静默错位的 6 个 PDF 输入，各 10 遍（flash）：

  | 输入 | 块数 U → M | U：整次失败 / 静默错位 / 干净 | M：整次失败 / 静默错位 / 干净 |
  |---|---|---|---|
  | `page:en-pdf-attn-p1` | 47 → 34 | 0 / 0 / 10 | 0 / 0 / 10 |
  | `page:en-pdf-resnet-p1` | 82 → 33 | 0 / 0 / 10 | 0 / 0 / 10 |
  | `page:en-pdf-resnet-p2` | 103 → 30 | 0 / 0 / 10 | 0 / 0 / 10 |
  | `reg:en-pdf-resnet-p1:wide` | 35 → 10 | 0 / 0 / 10 | 0 / 0 / 10 |
  | `reg:en-pdf-resnet-p2:col` | 7 → 3 | 0 / **2** / 8 | 0 / 0 / 10 |
  | `reg:en-pdf-resnet-p4:col` | 11 → 8 | 0 / 0 / 10 | 0 / 0 / 10 |

  表 C · 成本（同一批 1153 个请求；输入 / 输出 token 按每次请求平均）：块数 27.7 → 17.2；输入 959 → 773；输出 619 → 486；API 调用 1.54 → 1.21 次；有重发 2.0% → 0.2%；耗时中位 2.2 → 2.1 秒，p90 3.4 → 4.5 秒（并发评测里量的）。

  **收紧前后的两个版本**：第一段评测（1183 个请求 / 臂）用的是收紧前的判据；收紧（去掉「没有任何证据」那一档、小写开头的证据要求第一个词像词）改变了 36 个单元的合并分块，这 36 个单元的合并臂用最终判据重跑并重新审计，其余 199 个单元的合并分块在收紧前后完全相同，沿用第一段的记录。
- **真窗口**（debug 构建 `target/debug/sense` + 隔离 `HOME`（`active_provider = ollama`，不碰钥匙串）+ 仓库的 vite dev server + 一个按原文长度造中文占位译文的本地假服务 + `SENSE_DEV_CAPTURE_PNG`；**只用 `screencapture -l <窗口号>` 拍这个进程自己的覆盖层窗口**，窗口号按进程号找；再把覆盖层截图叠到原图上看；对照是 HEAD 的 debug 构建）。两栏论文夹具：现状 22 个 OCR 行画成 22 条单行译文，合并后 10 块，每段译文按原来的行距整段画在原位置、字号与底色跟着这一块（原图是白底，覆盖层的填充也是白）。**一次真实的错合**：Adam 论文第 2 页的算法框（`t ← 0 (Initialize timestep)` 与 `while θₜ not converged do` 这两行伪代码被并成一块，OCR 把 `←` 读成了 `+`）：译文成了**一段**，起笔在第一行、盖住两行、字号取这一块的逐词框；同一个框里原来被老路并在 `while …` 后面的 `t ← t+1`（OCR 读成 `t+t+1`，一个 5 个字符的词框）现在单独一块，字号按那一个词框反推、画得比邻行大约一倍——这是覆盖层从单个词框反推字号的老毛病，老路把它和邻行并在一起时碰巧掩盖了。覆盖层里偶尔多折一行、压住下一块（前后两个版本都有）是覆盖层已有的行为（画布量字与实际渲染的差），这次没动。**没有看**：已安装的发布版、真实的 `screencapture -i` 拖框、Retina / 多屏、真实模型的译文长度。
- **重放评审**（评审 B 的 P1-2；你在对话里批准读一次钥匙串，只调评审模型 `deepseek-chat`，不重跑翻译；`tools/merge-replay.sh`）：对现状 / 合并两臂已有的同样 1153 个请求（235 个单元）重新审计——原文 / 译文截断从 400 / 600 字放宽到 2000 / 2400 字，二次确认从「连续 ≥ 4 个」放宽到「连续 ≥ 2 个」、截断 600 / 900；每臂另造阳性对照（整体后移 / 3 处相邻对调 / 局部 3 条轮转 / 连续 6 条错一位；现状 80 个、合并 160 个），并用旧截断再审计一遍同样的对照。归类口径三种：`v4` = 原口径（≥ 4 个连续块）、`v2` = ≥ 2 个连续块、`l6` = 对不上的连续段覆盖 ≥ 6 个 OCR 行。**用旧数据校验过归类脚本**：`v4` 在旧的审计 / 确认上复现 12 / 0。

  阳性对照（被改坏的块里被评审标出的 / 请求级检出 ≥ 2 个连续块 / ≥ 4 个连续块）：

  | 臂 | 对照类型 | 新截断：块标出 | 旧截断：块标出 | ≥ 2 块检出 | ≥ 4 块检出（新截断） |
  |---|---|---|---|---|---|
  | 现状（一行一块） | 整体后移 / 3 处对调 / 局部 3 条 / 连续 6 条 | 100% / 93% / 100% / 99% | 100% / 95% / 100% / 99% | 20/20 全部 | 20/20 / 2/20 / 3/20 / 19/20 |
  | 合并后 | 整体后移 / 3 处对调 / 局部 3 条 / 连续 6 条 | 97% / 97% / 98% / 99% | 96% / 98% / 98% / 97% | 40/40 全部 | 40/40 / 1/40 / 1/40 / 39/40 |

  没改坏的块被误标：现状 2.0–5.4%、合并后 1.1–1.4%。**截断不是主要问题**（块级召回新旧截断都在 93–100%），主要问题是 ≥ 4 个连续块这条规则：局部对调在两臂上都几乎检不出，合并后更甚。

  真实请求上三种口径下有静默错位的请求（现状 → 合并；按单元配对、区域按来源页聚类，精确符号翻转检验）：

  | 分组（单元 / 簇） | `v4` 原口径 | `v2` ≥ 2 个连续块 | `l6` ≥ 6 个 OCR 行 |
  |---|---|---|---|
  | PDF 整页（43） | 7 → 0（3 页变好 / 0 变差，p = 0.25） | 27 → 6（**8 / 0，p = 0.008**） | 7 → 0（3 / 0，p = 0.25） |
  | PDF 整页 + 区域（43 簇） | 9 → 0（4 / 0，p = 0.125） | 31 → 11（10 / 1，p = 0.047） | 10 → 0（5 / 0，p = 0.0625） |
  | 非 PDF（等宽 + 网页 + 中→英，44 簇） | 0 → 0 | 6 → 8（4 / 3，p = 0.39） | 0 → 0 |
  | 全部（87 簇） | 9 → 0（4 / 0，p = 0.125） | 37 → 19（14 / 4，p = 0.64） | 10 → 0（5 / 0，p = 0.0625） |

  **读这张表的注意事项**（评审 B 第 2 轮）：`v2` 在 PDF 整页上的 27 → 6（p = 0.008）是表里最好看的一格——同一口径的其它格是 4 → 5、31 → 11（p = 0.047）、6 → 8、全部单元 37 → 19（p = 0.64）；把 8 个变好的页合并成 5 篇论文，精确符号翻转 p = 0.0625；去掉两臂都有的 `page:en-pdf2-bahdanau-p1`（标题两行语序颠倒）后是 21 → 0，所以「不是消除」的证据其实主要就是这类标题。`l6` 在 PDF 整页上与 `v4` 逐格相同，不是独立的第二条证据。阳性对照量的是整条译文互换，不是真实错位的形状（评审提示词明说「多译了邻条的一点片段」不算，真实错位是邻块的半句话漏进来，合并后的长块更容易落在这条豁免里）：同一条 `v4` 规则下，12 个已确认的真实事件在重放里只复现 9 个，所以对照的 93–100% 是上限，合并臂的 0 不能直接当成真的少。重放里**没被审计**的请求（有译文的块太少）现状 67（5.8%）→ 合并 119（10.3%），合并后 PDF 区域里有 70 个请求只有 1 块。`reg:en-pdf3-bn-p3:col` 在 `v2` 下合并 5 / 5、现状 1 / 5，是唯一明显变差的单元，机理没有查清（读到的是 `3 Normalization` ⏎ `Mini-Batch` 的语序调换）。「错块里的行数」的口径是含 ≥ 2 个真值元素的块里的行数（评审 B 用另一种对齐数得 78 → 125、120 → 180，方向一致）。

  「任何一种问题」（含可见失败）：`v4` 全部 6 / 0（p = 0.031）、`l6` 7 / 0（p = 0.016）、`v2` 16 / 4（p = 0.43）。9 个原口径的 U 事件比第一次的 12 个少 3 个：评审在更长的截断下对同样的译文判得略有不同，评审本身不是完全稳定的。**合并后 `v2` 的 19 个请求集中在 6 个单元**（`page:en-pdf2-bahdanau-p1` 6 / 6，两臂都是；`reg:en-pdf3-bn-p3:col` 5 / 5，现状 1 / 5；`page:en-k8s-concepts` 3 / 4……），我读了其中两个：都是**被拆成两行、没有合并的短标题**，模型把词序在两行之间调换（`3 Normalization` ⏎ `Mini-Batch` → `3 小批量` ⏎ `归一化`；`Historical context for` ⏎ `Kubernetes` → `Kubernetes 的` ⏎ `历史背景`），评审把它们记成对调——这是同一类「顺着句意在断行之间重新分配」，只是发生在短标题上、危害小，新判据不合并标题。
- **复现**：评测的载荷、原始记录、审计、HEAD / 最终两份分块转储、合成页真值和全部脚本在本机笔记目录（`~/Library/Application Support/Claude/side-session-notes/local_ba598826-a4ca-433d-9dfa-566f6a7a2e23/`，不入仓库），`tools/README-merge-eval.md` 写了目录和命令；评测归类（`report-rows.mjs`）和配对汇总（`analyze_pair.py`）可离线重放，评审 B 用自己的参数逐字节复现了归类。**没有保留**：新集抽样的脚本、种子和逐个判语，「看上去该合却没合」粗判据的脚本；「新判据单独」（去掉老路）的合并质量只在 Python 原型上量过，Rust 里没有开关。
- **变异检验**（`en_wrap.rs`，在 APFS 克隆里每次改一处、跑全部 `cargo test --lib`；脚本 `tools/mutate_en.py`）：**第一轮**（补测试之前）74 个变异——每个浮点常量 ±15%（`GAP_MIN`、`LUMINANCE_DIFF_MAX` 用绝对偏移）、`CHAR_WIDTH_MIN_CHARS` / `WEAK_MIN_WORDS` ±2、30 个「去掉一道关卡 / 改一个条件」；59 个被杀、17 个存活、3 个因变异脚本把浮点常量写成整数字面量没编译（已修）。17 个存活的逐个看了：**4 个等价或死代码**——`HANGING_MIN`（0.5h 比左缘容差 0.6h 还小，下限永远用不上）、`FRAGMENT_CENTER_DIFF`（高度比 ≤ 1.5 加竖直重叠 ≥ 0.6 倍较矮者，已把中心差限制在较高那段的 0.43 倍以内，查 0.5 倍永不触发）、「下一行不能缩进着起头」那道关卡（与「同列上一行」里的左缘判据逐字重复）这三处已**删掉**；`FULL_FIRST` 下调（起手一对写满的 0.5h → 0.425h，中间的距离全被参差右缘那一条接住）留着、标等价。**其余 12 个是测试缺口**（`FULL_NEXT` 上调、`RIGHT_QUANTILE` / `RIGHT_OUTLIER` 下调、`FRAGMENT_OVERLAP_MAX` ±（探针放得太远）、`CHAR_WIDTH_MIN_CHARS` ±、去掉「每行至多一个下文」、去掉「像代码」关卡、括号没合上的证据、「下一行大半是数字」），补了用例。**最终代码上全部重跑**（评审之后加了引用编号 / 省略号 / 引号三个逻辑变异，共 76 个，两个分片并行）：**75 个被杀、1 个存活（`FULL_FIRST` 下调，等价）**。评审 A 独立做的 832 个变异（数字末位、比较取反、`&&`↔`||`、删每个 `continue`、词表逐个删词、字符集逐个删字……）里第 1 轮时有 379 个存活（词表 201 / 206、字符集 52 / 103 为主），已并入它的 15 个用例；词表 / 字符集的存活变异没有逐个处理（改一个功能词不会让某个具体判定变化，靠语料上的量而不是单测守）。

**评审**（两位独立对抗评审：A 代码与测试，B 评测方法 / 数字重算 / 文档口径；各自在 APFS 克隆里工作，没动工作区、没读 Keychain、没调模型；简报与报告在笔记目录 `reviews-merge-en/`）

- **评审 B 第 1 轮**：P0 无；P1 三条、P2 九条、P3 八条。数字几乎都对——表 A / B / C、p 值、块数、测试数从原始记录独立重算，评测归类 1183 + 1183 + 196 个请求 0 处不同，`report-rows.mjs` 重放逐字节一致；问题在口径、没披露的偏向和几句过强的话。**P1（三条都成立，已改）**：① 「新集 H = 8 篇没碰过的论文」说错了——7 篇 PDF 和 RFC 6455 与上一步的样本外集逐字节相同（改写「先说几件事」第 4 条并写明时间线）；② 「静默错位」这把尺对合并臂灵敏度更低，「12 → 0」和各 p 值被抬高（披露；加了不依赖评审、不依赖块数的粗检；第 2 轮前已按其建议重放评审，见「重放评审」）；③ 「老路合并的东西一个也没少」不成立——143 / 8,343 个老路合并对不再同块（改写，我也独立数了一遍，见结论 2）。**P2 / P3（已改或写进已知限制）**：PDF 整页变慢（结论 5 分列）、p 值并列写出聚类单位与「事后复合」（先说几件事第 2 条）、请求形状与两栏版式的混杂（第 6 条、起因）、合成页口径改用 Rust 分块重算并分家族列漏合率（结论 2）、T 与 H 的使用时间线（第 4 条）、复现性缺口（`tools/README-merge-eval.md`；抽样脚本 / 种子 / 逐个判语找不回，已写明）、变异检验与「边界钉住」的矛盾（见变异检验）、软指标与效果集中度、措辞（「根治」、簇与单元、单侧区间、区域数、`total_cmp` 与 ±0.0）。评审 B 另外独立读了 120 个抽样（外加证据最弱的 73 对、英文网页上全部 82 个新增对）：没有明显错合；读了现状臂全部 12 个静默错位：全是真的。
- **评审 A 第 1 轮**：P0 一条、P1 四条、P2 五条、P3 若干；没有 en_wrap 认领任何行的页面（真实 301 页、随机中英页、6 万张含汉字的恶意几何页）输出与 HEAD 逐字段一致，`zh_wrap` 只改了 `join_lines`。**P0（成立，已修）**：构造得出的 5 行输入让 `merge_lines` 越界 panic（见「怎么改」），加了越界保护 + 复现用例 + 去掉保护就会红的 4000 页碎片版面。**P1-1**「老路合并的东西一个也没少」不成立——成立，评审 A 数到 116 页 144 对（我数到 143 对），文档已改并量化（结论 2）；代码**没改**：原型上「并上 HEAD 的相邻对」（取并集）在合成设计 / 验证集上只多合 32 / 31 个真折行（约 0.25%）、多出 5 / 5 个错合，在对抗版式上多合 30 个真折行、多出 43 个错合，不值得。**P1-2** 以 `[…]` / `{…}` 开头的独立行（日志、聊天）被合成一块——成立，已修：`[` 只认引用编号（`[16],`），`{` 不认；评审 A 的三个日志家族错合 43 + 42 + 35 → 0 + 1 + 0，合成设计 / 验证集上只少合 4 / 1 个真折行；第一次改成「`[` 和 `{` 一律不认」时在真实 PDF 页上把 `…the foundation of the Extended Neural GPU` ⏎ `[16], ByteNet [18] …` 这样的引用开头的续行拆开了（8 页，其中 3 页是真实 PDF），所以加了引用编号的例外；最终与评测时的分块相比只有 2 个合成页不同。**P1-3** 老路错合之后整段被拉进来——成立，量化后写进文档（错块里的行数 +23.5% 到 +60%）；代码**没改**：试过「老路单独合上的对不让后面的行再接进来」，错块行数在合成设计 / 验证集上少三到四成、对抗版式上少一成多，但在 488 页真实页面上多丢 84 对（1.7%）、几乎都是真折行（`…multi-head` ⏎ `attention over the output…`），得不偿失。**P1-4** 测试守不住宣称守住的东西——成立：评审 A 的 832 个变异里 379 个存活（词表 201 / 206、字符集 52 / 103 为主）；我并入了它的 18 个用例里的 15 个（其余 3 个和我自己补的重复）、补了接线层的用例（一行拆成三段按左中右拼、字色、2 倍图 + 词框、`5-` + `year`），重跑变异检验（见上）。**P2**：混排页上中文行的分组可能变（写进「中文行为没变」）；`ocr-en-readme.png` 夹具的断言对 ±1 px 抖动敏感（已改）；「0 错合」只在作者的版式家族上成立（写进结论 2）；死代码（已删或写明是防御）；`block_of` 哨兵（P0 同源）。**P3** 的措辞和遗漏（省略号收尾、`has_cjk` 的谚文字母区与扩展 B、字号关的不对称、`merge_lines` 注释）已改。
- **第 2 轮**（评审 A 在克隆里加 56 个门控用例，367 个全过；评审 B 新开一位，重跑了全部转储与统计）：**P0 / P1 均已清零，没有新的 P0 / P1。** 评审 A：越界 panic 修好了（复现用例不再 panic，去掉保护会红，10 万页恶意几何 + 30 万次定向搜索 0 次）；日志三个家族错合回到 HEAD 水平；三处死代码各自单独删 15 万页 0 差异；对抗版式的数三个独立重算差 ≤ 3；832 个变异（现 811 个）475 杀 / 326 存活，非词表存活里能区分的只剩 `codeish` 里 `a_b` / `--x` 窗口的 5 个（等价性很强，没补）；接线层 5 个变异被杀；对「不取并集、不否决，只如实写」表示接受。新的 P2：`(INFO) …` 仍被合成一块（已写进已知限制）、对抗版式不含 `narrow_gutter`（已注明）。评审 B：在自己的克隆里用当前代码重新转储 1,122 页，与最终转储逐字节一致，235 个评测单元的载荷与最终分块逐块一致，重放评审的表逐格复现；P1-2 清零。新的 P2：「27 → 6」是 12 个格子里最好看的一格（按论文聚类 p = 0.0625，全部单元 p = 0.64，去掉两臂都有的标题页后 21 → 0）、阳性对照量的是整条译文互换而不是真实错位的形状（12 个真实事件在重放里只复现 9 个）、重放里没被审计的请求合并臂更多（5.8% → 10.3%）、README 的限定词——都已写进上面的表后注释和 README。

**已知限制**

- **模型效果只在 flash 上量了，Pro 没有重测**（见「先说几件事」）；flash 上静默错位本来就少，统计力度有限（功效约 38%：要在 p < 0.05 上有 80% 把握约需 228 个 PDF 单元，现有 144 个）。上一条里 Pro 在 PDF 硬折行上约 18% 的静默错位，合并之后没有数据；本地小模型、通义千问、OpenRouter 没测。
- **评审的「≥ 4 个连续块」规则对局部错位是瞎的，对合并后的分块更甚**（评审 B 发现，重放评审证实）：现状臂 12 个事件里有 9 个，合并后对应的原文行只落在 2–3 个块上，够不到 4 个连续块；n < 4 的请求（审计不可能出 ≥ 4 连续）9.5% → 16.0%；阳性对照里 3 处相邻对调 / 局部 3 条轮转按这条规则只有 2.5%（合并后）和 10–15%（现状）被检出。重放评审里换成「≥ 2 个连续块」后检出 100%，但这个口径噪声更大（把短标题的词序调换也算进去），在非 PDF 的单元上两臂没有差别（6 → 8，p = 0.39），全部单元上 37 → 19 的差异不显著（p = 0.64）。**所以对「大幅减少」有三条互相独立的证据（原审计、重放审计、不依赖评审的粗检），对「消除」没有。**
- **效果只在两栏 PDF 上有证据**：现状臂的 12 个静默错位全是两栏版式（块是左右栏交替的行）；单栏 PDF、等宽纯文本、网页两臂都是 0，那些组没有改善的证据，只有「没有变差」。**请求形状也变了**（分块并行 → 一次整页），「合并」和「每次请求更短」没有拆开对照。
- **没有独立的真值**：合成页是我造的；真实页面只有行对数和人工抽样；评审模型与被测模型同一家族。合并质量的数字（交付的错合 D 24 / T 51、几乎都是老路自己的；漏合 5–20%，等宽和网页 13–20%）是合成页上的，真实页面上的误合并率没有下限以外的估计（新集 PDF / 纯文本多合的对里抽 120 个、0 个明显错合，95% 单侧上限约 2.5%、双侧 3.0%；网页没有单独抽）。**T 是第二个设计集，H 的 7/8 PDF 与上一步的样本外集相同**（先说几件事第 4 条）：没有一份真正没碰过的样本外页面。
- **相对 HEAD 丢掉的合并（1.7%）**：HEAD 同块相邻的 8,343 个行对里 143 个在最终代码里不再同块，合成页上其中 72 个本来是对的（结论 2）：新判据把前几行并成更高的块以后老路不再认下一行、新判据又不认领它（字母占比低的数字行、像代码的 man 手册行、字号差等）。补回来的办法（让新判据对老路本来会合的行对兜底）会带回老路的错合，没做。
- **含全角字符的英文行不归新判据**：Vision 偶尔把英文页里的 `[13]` 读成全角 `［13］`（54,067 行里 107 行含全角形式字符却没有汉字 / 假名 / 谚文，绝大多数在中文页）；`en-wiki-tokyo` 上段末的 `of 2025.［13］` 因此没有并进它的段落（HEAD 的老路合并过它，现在这一对属于上一条）。
- **PDF 整页更慢**：合并后很多页 ≤ 30 块，由「分块并行」变成一次串行请求，PDF 整页中位耗时 +0.84 秒（35 / 43 页变慢，p90 +1.3 秒）；分块阈值（30）是否该随合并调整，没有评估。
- **残余的错合风险（量到的和推得出的）**：伪代码 / 算法框（真实页面上量到：`t ← 0 (Initialize timestep)` + `while θₜ …`，OCR 把箭头读成字母时更像正文）；`ps` 一类的长行输出被 OCR 拆开时，一行的前半截和下一行的后半截可能被并起来（12 页 2771 行里 4 对，上一行有没合上的括号）；老路自己的错合（标题 + 网址行：上一轮在中文语料上数到 31 个，这次的合成页上 D 24 个、T 51 个）没改判据，但因为「上一块」变了而有进有出（T 上新出现 1 个：`yes` ⏎ `no` 两个表格单元）；字色字号一样的独立行（如一列不带标点、都写满的菜单）几何上和折行一模一样，只靠「下一行小写开头」之类的文字证据分——大写开头又没有断在连接词上的真折行因此不合。两栏页上 Vision 把左右栏读成一整条宽行（`bn-p2`、`roberta-p2`）的情形：合并后这些宽行单独成块、译文只对一半，是 OCR 的老问题，不是这次引入的，但也没解决。
- **漏合**（合成页上 5–20%：两栏 / 单栏论文 5–7%，等宽 13–14%，网页 16–20%；真实页面上数不出）：句末标点收尾的行（有意保守——段落末行恰好写满又以句号收尾，合并会错）；下一行大写或数字开头又没有断在连接词上；居中 / 右对齐的文字；两个以上栏宽的跨栏文字；只有 2–3 个词的窄栏；被 OCR 拆坏的行（Vision 把一行拆成三段、框重叠）；列表项的第二行以后在悬挂缩进超过 3h 时；数学公式夹在句中；RFC 的短句式文字合得少（新集 12 页 428 → 361 块）。
- **评审 A 指出、没有改的**：以圆括号开头的标签行（`(INFO) …`，三行日志 3 块 → 1 块）仍被当作「括号开头」的证据；单元格是 6–14 个词整句的表格会被并起来（`table_cells` 家族错块行数 16 → 30）；合并后的块变大，`CHUNK_MAX` 仍按块数 30 切，一次请求最多 30 块 × 16 行，撞 `max_tokens` 的概率变高（协议会补缺，不是错）；同一视觉行上多于 1000 个碎片时 `fragment_heads` 的链追溯是 O(L³)（现实里不会有，整体 release 下 5000 行约 0.1–0.2 秒）；带重音的拉丁文（法 / 德 / 西班牙文）页不含 CJK、含 ≥ 3 个 ASCII 字母，也走这条判据，没有测过；`ocr-en-readme.png` 夹具里「表格单元格不合」的断言曾对 Vision 读数 ±1 px 的抖动敏感（`Notes` 与 `Name` / `Value` 的 y 只差 1 px，排序一变老路就把 `Notes` 并上 `seconds, per request`；±1 px 抖动时 10.5% 会红），已改成只断言两个单元格不在同一块。
- **合并成段的块只放原来那么多行**（`lines`），也不用右边的空白（`room`）：译文比原文长时更容易被缩小 / 截断（上一条已知，没动）。英文 → 中文时译文一般更短，所以这次主要受益；中文 → 英文的英文段落里夹着的英文才会碰到。
- **没验证**：已安装的 `/Applications/SENSE.app`（没有重装，仍是旧判据）；真实的 `screencapture -i` 拖框；Retina / 多屏；真实模型下的译文长度对覆盖层的影响；云端并行路径的真二进制端到端（上一条已知）。

**回滚**：`git revert` 代码提交（一个）与文档提交（两个），无数据迁移；回滚后英文又只会两两合并，`join_lines` 的连字符接缝回到「`inter- national`」，`merge_lines` 的 NaN 排序崩溃回来。已安装的应用不受影响（没有重装）。

### 修复 · 2026-11-01 — 截屏翻译：整页「译文条数对不上」改成带编号的协议，分块并行，只补缺的

**起因**：上一条（验证 · 2026-10-31 — 截屏翻译提示词）量出：整屏文字做成一个字符串数组、要求等长译回，**条数是应用唯一的对齐校验**——整页（≥41 个文字块）约 4 成请求因「译文条数对不上」整次失败；条数凑对了，整段错位也看不出来；改措辞压不下去（试过的写法有好处也有代价，没采用）。建议换一个能校验对齐的协议。这一步换协议：**先在样本外页面上量各办法，再选一个**（评测在 2026-10-31 夜里跑的，代码、文档和提交在 2026-11-01；两位独立评审之后又补测了一轮，见「评审」）。

**先说三件事（评审之后补的；下面所有数字都按这三点读）**

1. **只有一个 DeepSeek 模型的两批数据，外加一个真正不同的模型。** 评测起初当成两个型号：应用预设的默认型号 `deepseek-chat` 和本机配置的覆盖值 `deepseek-flash`。评审 B 发现两批的原始回复逐字节相同的比例（26–27%），和同一批里换一遍的比例一样；2026-11-01 核实：对 `deepseek-chat` 发请求，响应里的 `model` 是 `deepseek-flash`（`DeepSeek-V4.1-Flash`），`system_fingerprint` 与直接问 `deepseek-flash` 的相同。**所以下面的「chat 批」「flash 批」是同一个模型的两批独立采样（各 4 遍），不是两个型号上的复现。** 之后补测了 `deepseek-v4-pro`（确认集 C，每个输入 3 遍，同样关思考）：它是这批数据里唯一一个不同的模型。
2. **确认集 C 对「`id` 还是 `id2`（要不要第 5 条规则）」这一个取舍不是样本外**：选的时候看了 R2 和 C（见结论 5）。对「带编号 vs 现状」这个主比较它是样本外（方案是在选择集 S 上选的）；真正没碰过的只有备用集 R（10 页 + 30 区域），样本小，对 `id2` 没有检验力。**最终方案在 C 上的 0 是选出来的那一格**：同一批里别的变体（`id+ra`、`id2+ra`、`id@k30c2+ra`）在英文整页上有 1.3–2.6% 的静默错位，别把 0 当成预期值。
3. **「静默错位」没有消失，换了地方**：现状里它零星藏在「成功」的请求里；新方案在网页上没有量到（最终方案 0 / 1,292 个请求），但在 **PDF 硬折行的英文文字**上有——在最终方案出过静默错位的那几个输入上，现状几乎每一遍都明说「条数对不上」，新方案大多数时候译成了、少数时候**译成了，但有几行的译文错位到了邻行，而应用没有说**；其中一个输入（Pro 的 `reg:en-pdf-resnet-p4:col`）现状 3 / 3 遍都译对了、新方案 3 遍里 2 遍错位，是新方案比现状差的反例；**重复 10 遍后反例重现了**：现状 10 / 10 遍都对，新方案 10 遍里 2 遍静默错位（结论 3、表 13）。这不只是数字问题，是这次改动带来的一个质变。

**结论（先说）**

1. **换成带编号的协议。** 每个文字块带一个编号发给模型（`[{"i":0,"t":"原文"}]`），模型照抄编号译回，应用**按编号**对齐。被侧栏 / 分栏拆开的半句话并回邻条，从「条数少了、整次报错」变成「缺一个编号」——看得见、只重发缺的那几条。**缺编号、空译文、同一编号给了两种译文、整段读不出来，一律当成「这块没译成」**：保留原文、用虚线下划线标出、覆盖层写明几块和为什么；绝不按位置猜，也不当成功。**但缺编号并不总是「模型漏了几条」**：在 PDF 硬折行的英文文字上，第一轮缺本块**末尾**一段连续编号，多半说明模型把后面几行的内容往上挪了一行；只补缺的会把缺口补齐，把错位补成一个看起来完整的结果（结论 3）。
2. **样本外页面上按页对照**（确认集 C：新抓的 43 页 + 128 个真拖框区域——129 个里有 1 个只有页码，应用不会为它发请求；最终方案 `id2@k30c2+ra`，即带编号（提示词带第 5 条规则）+ 每块至多 30 条并行 + 两头各带 2 条上下文 + 只补缺的 + 对齐粗检）。整次失败的请求占比（现状 → 最终）：

   | | 同一模型 · chat 批 | 同一模型 · flash 批 | `deepseek-v4-pro` |
   |---|---|---|---|
   | 整页（≥41 块）· 中文页（中→英） | 19.7% → **0.0%** | 17.1% → **0.0%** | 38.6% → **0.0%** |
   | 整页（≥41 块）· 英文页（英→中） | 46.1% → **0.0%** | 47.4% → **0.0%** | 57.9% → **0.0%** |
   | 用户拖的小框 · 中文（中→英） | 6.8% → **0.0%** | 5.6% → **0.0%** | 6.2% → **0.0%** |
   | 用户拖的小框 · 英文（英→中） | 14.0% → **0.0%** | 13.5% → **0.0%** | 16.9% → **0.0%** |

   整次失败降到 0 以后，**部分失败**（有的块没译成、覆盖层明说）在同一模型的两批上也是 0.0%，Pro 上整页是 1.8%（中、英文页各有一页的某一遍）。**按页配对**（每页先对各遍求比例，再在页之间比较；检验用精确的符号翻转检验，差异全部同号时最小的 p 就是 2 / 2^有差异的页数）：
   - 英文整页：−46.1 点 [−67.1, −26.3]（12 / 19 页出过失败、没有一页变差，p < 0.001）/ −47.4 [−68.4, −26.3]（11 页，p = 0.001）/ Pro −56.1 [−75.4, −35.1]（12 页，p < 0.001）。
   - 中文整页：−19.7 [−36.8, −5.3]（只有 5 页出过失败，p = 0.063）/ −17.1 [−34.2, −2.6]（4 页，p = 0.125）/ Pro −36.8 [−57.9, −15.8]（8 页，p = 0.008）。**同一模型上中文页的降幅不显著**：19 页里只有 4–5 页出过问题，页数不够（没有一页变差）。区间「都在 0 的同一侧」在差异全部同号时是必然的，不算额外证据。
   - 区域：同一页上的几个区域不是独立样本，按来源页聚类后看。英文（23 页）：−14.0 [−23.2, −5.8]（p = 0.008）/ −13.5 [−22.7, −5.8]（p = 0.008）/ Pro −16.9 [−25.6, −9.2]（p < 0.001）；中文（20 页）：−6.7 [−12.2, −1.7]（5 页，p = 0.063）/ −5.6 [−11.1, −1.1]（4 页，p = 0.125）/ Pro −6.1 [−13.9, −0.6]（p = 0.125）。
   - **失败集中在哪里**（表 10）：现状下小选区（1–3 行）几乎不出错（网页 0–6%）；失败集中在单栏 / 跨栏的框（网页 6–16%）和英文 PDF（区域 22–72%、整页 75–100%）。所以「小框 6–17%」是几种拖法 + PDF 混在一起的平均，不是每种拖法都这么高；英文**网页**区域单独看，同一模型两批上的降幅按来源页聚类不显著（p = 0.125 / 0.250），Pro 上显著（p = 0.016）。
   - 最后才碰的备用集 R（10 页 + 30 区域，评测里从没用来选过任何东西）方向一致、没有新问题，但样本太小，不能单独当显著性证据（表 3）。
3. **静默错位：没有在网页上量到，但在 PDF 硬折行的英文上有，而且那里现状是明说失败。** 「静默错位」= 条数 / 编号都对、译文却整段对不上原文，且应用没说（评审标出 ≥4 条连续对不上、再经二次确认才算，见「怎么验证的」）。
   - **现状** `pos`：它藏在「成功」的请求里。确认集上，同一模型两批只出现在一页（`en-rfc9110` 第 38–45 块，相邻两两对调；每批 4 遍里 3 遍）：英文整页 3.9%；Pro 上是另一页的一遍（`en-python-json` 第 18–38 块）：英文整页 1.8%；选择集上中文整页 3.1% / 4.7%。
   - **带编号的最终方案**：选择集上 0（除了一个不是最终方案的变体里 1 个小框 0.9%）；确认集的**网页**输入上 0（三批共 1,292 个请求里 0 个；同一机制在网页的长英文段落上出现过一次，Hacker News 评论 `en-hn-item`、`id@k30c2+ra`，不是最终方案）；**PDF 硬折行的英文**输入上有：同一模型两批共 228 个 PDF 请求里 2 个（chat 批 `reg:en-pdf-resnet-p2:col` 的 3 遍里 2 遍，各错位 4 块），Pro 的 105 个 PDF 请求里 7 个（6.7%；`resnet-p1`、`resnet-p1:wide`、`resnet-p4:col`、`resnet-p2:col` 四个输入，每次错位 4–10 块）。逐输入见表 11。**最终方案的 9 起（重跑 10 遍的 13 起也一样）全部出在同一篇论文（ResNet）的三页（`p1`、`p2`、`p4`）上；「Pro 比同一模型高」是 4 个输入对 1 个输入的比较，没做检验——这几个比率只在这一篇论文上量到，别当成一般 PDF 的比率。**
   - **这是质变**：在最终方案出过静默错位的那几个输入上，现状几乎每一遍都是「条数对不上」、明说失败（Pro 的 `resnet-p2:col` 是 2 / 3，`resnet-p4:col` 是 0 / 3，见表 11）；新方案大多数时候译成了（PDF 请求同一模型两批里 226 / 228 个、Pro 里 98 / 105 个没有静默错位），少数时候**译成了，但有几行的译文错位到了邻行，应用不知道**。整体上英文 PDF 输入（6 页 + 18 个区域）× 三批共 72 个组合，现状每一遍都失败的 28 个、从不失败的 32 个、有时失败的 12 个；英文 PDF 区域现状 30–39% 的请求明说失败。下面第 6 条的对齐粗检抓不到这一类。**能不能接受这个交换（现状 PDF 英文区域 30–39% 整次失败（明说）→ 新方案整次失败 0%（Pro 上偶有几块没译出、带提示条），静默错位：确认集的全部 PDF 请求里 chat 批 1.8%、flash 批 0%、Pro 6.7%；专门挑出来重跑的 6 个问题输入上同一模型 3.3%、Pro 18.3%，见下一条），是产品取舍，不是评测能替你定的**；根治办法是在 OCR 合并这一层把英文断行合成整段（不在这一步的范围）。**负责人已接受这个取舍（2026-11-01）**：采用带编号的协议，PDF 硬折行英文上偶发的静默错位按已知限制保留。出处：「项目代码和逻辑审查」会话转述负责人回复了「接受并重装」；本会话里负责人另点了「装到本机」。
   - **把出过静默错位的 6 个 PDF 输入重跑 10 遍**（表 13；评审 B 要求补的。这几个输入是因为出过静默错位才被挑出来重跑的，第一次样本的比率有「回归到均值」的成分，但不是全部）：同一模型（flash 批）60 遍里 2 遍静默错位（3.3%，95% 区间 0.4–11.5%；`resnet-p2:col`），现状 60 / 60 遍明说失败；**Pro 60 遍里 11 遍静默错位（18.3%，95% 区间 9.5–30.4%）**、4 遍明说失败（`resnet-p1` 整页）、45 遍干净，现状 50 / 60 遍明说失败、10 遍干净。Pro 比同一模型高，方向一致：6 个输入里 5 个 Pro 更高、没有更低，按输入的精确符号翻转检验 p = 0.063；按输入聚类的 bootstrap 区间 Pro 18.3%（8.3–28.3%）、同一模型 3.3%（0–10.0%）。（按遍算的 Fisher 精确检验 p = 0.016 没有计入同一输入多遍之间的相关，只作参考。）Pro 的第一次样本（7 / 18）与这一次（11 / 60）的差别不显著（p = 0.11）。**Pro `resnet-p4:col` 的反例重现了**：现状 10 / 10 遍都对，最终方案 10 遍里 2 遍静默错位。X10 里 Pro 的三个 PDF 区域合计 8 / 30 = 27%（区间 12–46%）。所以 **PDF 硬折行的英文上，静默错位的比率因模型而异、差别很大：同一模型在这几个输入上约 3%，Pro 约 18%；换用别的模型时可能更高，没有数据**；这些比率只在一篇论文（ResNet）的几页上量到，不要当成一般 PDF 的比率。（我第一次写这一条时脚本读错了 Pro 的确认文件，得出「Pro 0 / 60、反例没有重现」，是错的；评审 B 第三轮发现，已改正，脚本现在遇到缺文件会直接报错。）
   - **多数静默错位走的是「缺末尾编号 → 只补缺的」这条路**（评审 B 第二、三轮发现）：全部带编号方案、所有集合里，第一轮回复缺了本块**末尾**一段连续编号的块——PDF 上 44 个：7 个最终静默错位、27 个被粗检整块降级、10 个看不出问题（77% 出了问题）；网页上 11 个：没有一个达到「≥4 条连续对不上」，但也不是没事（短的错位，例如 `en-wiki-tokyo:col` 补完后第 5 行画的是第 6 行的译文、第 6 行又译了一遍）。**最终方案里这样的块只出现在 Pro 的 PDF 上**：301 个 PDF 分块里 25 个（确认集 C 里 6 / 171 = 3.5%，专门重跑的 6 个问题输入里 19 / 130 = 14.6%），其中 13 个最终静默错位、1 个降级、11 个看不出问题；同一模型（554 个 PDF 分块）和网页（2,282 个分块）里一个都没有。例子（Pro `reg:en-pdf-resnet-p2:col` 第 1 遍）：第一轮 7 个编号只回了 6 个，第 3–6 行放的是第 4–7 行的译文；补缺时单独、不带上下文地问第 7 行，得到「cut connections 不增加额外参数，也不增加计算」；最终 7 块都算译成、没有提示，第 7 行的意思出现了两遍。**反例（现状对、新方案错，重复 10 遍重现了 2 / 10）**：Pro `reg:en-pdf-resnet-p4:col`，现状每行对每行；最终方案第 4 遍把 11 行压成 8 条（缺末尾 3 个编号），补缺单独问回第 9–11 行，最终第 6、7 行画的是「4. 实验」「4.1. ImageNet分类」，第 8 行画的是第 11 行的内容，第 9–11 行又各译了一遍，没有任何提示。 **（同一天后续：在没碰过的硬折行文本集上，Pro 的 38 个静默错位请求里只有 8 个（21%）的错位块落在缺末尾编号的分块里，默认型号 0 / 7，所以「多数」只在 ResNet 几页上成立；这里的「25 个（13 / 1 / 11）」是宽口径、多数了 1 个末尾是空译文的分块，只数「回复里没有这个编号」是 24 个（13 / 1 / 10）。见「验证 · 2026-11-01 — 截屏翻译：『缺末尾编号就整块重发』的缓解没有采用……」。）**
   - **显而易见的补救——缺末尾编号就按可疑处理（整块重发，再缺就整块降级）——没有采用，也没有评测。** 有利的数据：最终方案的数据里这个信号一次都没出现在网页上（2,282 个分块）和同一模型上（554 个 PDF 分块），只出现在 Pro 的 PDF 上，所以对默认型号和网页的代价看起来是零；更早的变体（`id+ra`，没有第 5 条规则）在网页上也出现过漏最后一个编号的输入（`en-wiki-einstein:wide`、`en-wiki-tokyo:col`），而且「补上最后一个就对了」并不成立（补完后相邻两行的译文串了、有一行译了两遍，只是短于 4 条，不算静默错位）——说明这个信号在网页上也不是无害的。不利 / 未知：那几个网页输入会稳定漏最后一个编号，粗暴降级会让它们整块失败（对最终方案没有数据）；**没有在本地小模型上评测**——它们可能更常漏掉末尾几条（没有数据），降级可能把现在能用的部分失败变成整块失败。**没有采用的原因只有一个：改了以后没有评测。** 该量的是「缺末尾编号 → 带上下文整块重发」（先不降级）的效果，作为后续。**（同一天后续：已经评测了，结果不支持采用，「同一模型一个都没有」已被推翻：H 上默认型号也有 15 个、旧数据里 R2 的 `adam-p1` 也有 6 个；见 「验证 · 2026-11-01 — 截屏翻译：『缺末尾编号就整块重发』的缓解没有采用……」。）**
   - **把「可见失败 + 静默错位」合起来算**：英文整页 50.0% / 51.3% / 59.7%（现状，三批）→ 0.0% / 0.0% / 5.3%（最终）。
   - **二次确认的局限**：评审是同一个模型家族（关思考），二次确认的提示词放宽了「译文的内容主要出自某条原文就算对应那一条」，对半行漂移偏宽松，所以静默错位的数字是**下限**；同一段两次判定可以差 1 条（`en-hn-item` 的一段 5 块，一次 3 条一次 4 条对不上，4 条才算静默错位）。二次确认原先每段只看前 14 条，评审 B 指出后改成整段分窗确认、全部重做了一遍：结果与之前一致，只多出这一段非最终方案的例子。
4. **分块并行让整页更快、尾部更短，代价是 token 翻倍；本地模型会更慢。** 单独、低并发的基准（`deepseek-chat` 批，10 个整页 + 10 个区域，各 3 遍，表 5）：整页（≥41 块）耗时中位数 2.8 秒 → **2.4 秒**（p90 5.7 → 3.6 秒；按页配对的中位差 −0.38 秒，10 页全部更快，p = 0.002），整页一次发的编号协议反而更慢（3.5 秒，+0.66 秒，10 页全部更慢）；小框 1.4 → 1.6 秒（+0.32 秒）。输入 / 输出 token 整页约 2.6 倍 / 2.3 倍，小框约 1.7 倍 / 2.0 倍，每个整页 2.9 个请求。并发评测里（表 1–3）Pro 的整页也是分块更快（4.1 秒对 5.2 秒；英文页 4.2 秒对 6.0 秒），整页一次发的编号协议在 Pro 上慢得多（7.6 / 8.3 秒），英文页还有 8.8% 的请求整次失败——**分块还限制了出事时的波及范围**。**本地模型（不要 Key 的）一块一块发、不并行，没有测过**：按输出 token 估算，整页要多约 2.3 倍的输出，每秒 30 个 token 的本地模型整页（75 块）大约从 18 秒到 40 秒；这是估算，不是实测，还没算输入 2.6 倍带来的预处理时间和每页 2.9 个串行请求各自的开销，可能偏乐观。
5. **选了什么、为什么**（数据在下面「数据」一节）：按位置分块（`pos@k30`）只救回一部分（整页可见失败 23–33%），不如带编号；带编号以后整页一次发还是分块，在同一模型上失败率都是 0，分块更快、波及范围更小（Pro 上整页一次发还有失败），所以分块（每块 30 条，试过 20 / 45：20 条快约 0.2–0.3 秒、请求更多，45 条慢约 0.3–0.5 秒，都不是决定性差别）。块两头各带 2 条上下文（照常带编号发出、译回的不算）在边界处的连贯性上**没有测出差别**（成对评审，表 9）：分块带上下文 vs 不带，净胜率 +3.9% [−10.7, 19.3] / +9.0% [−4.9, 22.9]，都不显著；整页一次发 vs 分块带上下文，点估计两批都偏向整页一次发（−3.3% / −6.9%，区间 [−22.1, 15.7] / [−22.6, 8.3]）——**分块对边界处连贯性的影响没有测出来，也没有排除**；保留上下文是因为代价小（输入多约 7%）、直觉上有益，**不是数据证明的**。失败后只重发缺的编号一次，选择集上第一轮没译成的块（16 / 6.7 万、18 / 6.7 万）重发后全部补上。**提示词多一条「半句话、单个符号也用自己的编号单独译」（`id2`）是看 R2（4 篇新 arXiv 论文的 12 页 + 36 区域）和 C 定的，证据很集中**：没有它，PDF 两栏页上模型会顺着句意把译文重新分配到各个断行上、编号对位置错一格；R2 里 ≤40 块那组 8 页的 12.5% 请求（两批）整块错位、整块重发后仍然错位，最终整块降级成「没译成」——**这 12.5% 全部来自 `en-pdf2-adam-p1` 一页**（两批各 4 遍全部；有了第 5 条规则后 0 遍），那一页的区域 `adam-p1:wide` 加了规则以后仍然 3 遍里 2 遍整块降级。所以第 5 条规则的好处是「在一篇论文的两页上量到」的，别当成普遍结论；它在确认集上对失败率和静默错位没有影响（页级配对差全是 0 或 ±1 页），重发更少（英文整页 chat 批 6.6% → 0.0%、flash 批 5.3% → 1.3%）。
6. **对齐粗检**（应用侧）：编号对得上不等于内容对得上。译文权重 / 原文权重在滑动窗口里与「配邻条」比较，邻位明显更合适、本位又对不上才判可疑 → 这一块的回复整块重发一次，第二次仍可疑，**这一块（至多 30 块）整块降级成「没译成」**（可疑窗口只覆盖错位的开头，评测里见过 15 块的错位只有 5–6 块落在窗口里）。它有三个不覆盖的地方，别高估它：
   - **只抓「整体错一位」这一类**：合成的错位（在没出错的真实回复上改译文，选择集 / 确认集 / R2）检出：整体后移一条 95–99%、连续 6 条错一位 64–76%、相邻对调 3 处 41–46%、局部 3 条轮转 18–26%。真实的 PDF 硬折行漂移（模型顺着句意重新分配）**基本抓不到**：确认集上带编号方案（各变体合计、三批共 3,602 个请求）被二次确认为静默错位、而且显示给了用户的有 20 起，粗检在第一轮只触发了其中 3 起（另有 12 个请求粗检触发后整块降级成了「没译成」，没有显示给用户）。最终方案自己的 9 起（同一模型 2、Pro 7）里，7 起第一轮没有触发；2 起（Pro `resnet-p4:col` 第 2、3 遍）第一轮触发了，整块重发后第二次回复缺了末尾 4 个编号，缺口让粗检没法查，没有再触发，照样显示。`reg:en-pdf-resnet-p2:col` 是一个 7 块的区域，只有 1 个可查的窗口，PDF 每行又差不多长。
   - **≤6 个块的输入一个窗口都没有，不查**（窗口 5 条、两侧还要各有一条邻位；确认集 C 的区域里 41%、选择集 S 的 49% 这么小），7–9 块的也只有 1–3 个窗口。
   - **补缺之后才第一次可疑**的块（一个缺口会让前后 7 个窗口没法查）**直接整块降级、不再整块重发**：补缺那一步已经是第二次请求。评测记录里这条路径出现过 6 次（同一模型：`attn-p3:wide`、`resnet-p2`，R2 的 `adam-p2:wide`；Pro：`resnet-p1` 第 3 遍、`resnet-p2` 第 1、2 遍），都不是最终方案的记录。 **（同一天后续：在没碰过的硬折行文本集 H 上，V0 有 12 个分块走这条路——默认型号 6、Pro 6，占 V0 补缺分块 63 个里的 12 个，见「验证 · 2026-11-01 — 截屏翻译：『缺末尾编号就整块重发』的缓解没有采用……」；这里的「6 次」「都不是最终方案的记录」已过时。）**
   精确度（表 7）：选择集、确认集、R2 上第一轮共 54 个触发，其中 51 个被评审确认是真错位（被核对的至多 14 块里至少 2 块的译文在译别的块），3 个只有 1 块被判不对应（全在 `en-pdf-resnet-p2` 一页）；按「至少 3 块」算是 45 / 54（另外 9 个：6 个是 2 块对不上——`reg:zh-cnblogs:col` 5 个、`page:zh-wiki-main` 1 个；3 个是 1 块——`en-pdf-resnet-p2`，都是边界情形）；**没有一个触发是整段都对得上的误报**。`deepseek-v4-pro` 在 C 上的 13 个触发（7 个输入）全部是至少 3 块对不上。这 54 个触发只来自 15 个不同的输入（带编号的 41 个来自 10 个输入，其中 R2 的 28 个有 20 个是 `adam-p1` 一页及其区域），13 个是现状 `pos` 回复上的（选择集的 8 个里有 7 个），所以用来定阈值的选择集上，带编号回复的触发只有 1 个——**精确度的证据比「54 个」听起来集中得多**。
7. **没做 / 没测**：只测了 DeepSeek 的 `deepseek-flash`（别名 `deepseek-chat`）和 `deepseek-v4-pro`；本机没有 Ollama、没有通义千问和 OpenRouter 的 Key，**本地小模型和其余 provider 没测**，模型不按编号格式回复时整次失败并写明「模型的回复读不出来」，**不会退回按位置对齐**（那正是要去掉的做法）。**真二进制端到端只走了本地模型的串行路径**（`active_provider=ollama`，同一时间只有一个请求）：云端 provider 的「同时至多 4 个」和「有的块请求失败就再问一次」在真二进制上没有跑过（要它得往钥匙串里写一个测试用的 Key，没有做），只有单测；分块并行（`parallel = true`）在 Rust 原生冒烟里用真实 HTTP 跑过 80 个请求，但限流那条路径没有真的碰到过；评测脚本 `run.mjs` 的分块请求是 `Promise.all` 全部并发、不限 4 个，所以超过 120 块（5 块以上）的屏，应用会比评测里测的慢一些。**已装到本机**（2026-11-01，构建自 `9839f34`；核对见「怎么验证的」最后一条与 `MAINTENANCE_RULES.md` §3）。覆盖层的虚线下划线和提示条在 debug 构建的真窗口里看过一次（见「怎么验证的」），已安装的发布版里没有拖框试过。

**怎么验证的**

- **语料（样本外）**：选择集 S = 上一轮的 39 个整页（0 页是 PDF）+ 每页三种拖法各一个的 115 个**真拖框**区域（单栏 / 跨栏 / 小选区：在整页截图上裁出矩形、**重新 OCR、重新分块**——上一轮的「区域」只是阅读顺序里的几条，混进了别栏的内容；其中 1 个只有页码，应用不会为它发请求，实际评测 114 个）；确认集 C = 这次新抓的 43 页——文档站（Kubernetes、React、Docker、Rust std、Python、MDN、VS Code、Next.js、Tailwind、Go、curl、RFC 9110）、百科（en / zh Wikipedia）、**应用界面**（GitHub 仓库页、PyPI、Hugging Face、Hacker News、Gitee、掘金、少数派、博客园）、**编辑器**（GitHub 的代码视图、Monaco）、**PDF**（arXiv 论文 6 页——`attn-p1` 那篇是单栏——加中文书 `progit.zh.pdf` 3 页）——加 129 个真拖框区域（1 个只有页码，实际评测 128 个）；备用集 R = 10 页 + 30 区域（含 `attn-p2`），最后才碰一次；R2 = 4 篇新 arXiv 论文的 12 页 + 36 区域，只用来探索「第 5 条规则」。页面用 WKWebView 渲染（1280×900、1 倍、跟随系统外观，多数是深色）或 `pdftoppm` 转图，再走已安装应用里的终版 `sense-ocr` 和当前仓库的 `merge_lines`（对上一轮的 40 页复现分块，0 处差异）。
- **请求照应用的做法发**：system = 提示词，user = 紧凑 JSON，temperature 0.2、max_tokens 4096、流式、`thinking: disabled`。**同一模型的两批**（请求 `deepseek-chat` 与 `deepseek-flash`，见上）；`deepseek-v4-pro` 只在确认集 C 上跑（页与区域各 3 遍，方案 `pos` / `id2+ra` / `id2@k30c2+ra`）。每个（页 × 方案 × 第几遍）一条记录，**带原始回复**，可离线重放解析、对齐、粗检。选择集 8 个以上方案 × 页 4 遍 / 区域 2 遍，确认集页 4 遍 / 区域 3 遍。
- **每个请求归入四类之一**：整次失败（一块都没译成）/ 部分失败（有的块没译成，覆盖层会明说）/ 静默错位 / 干净；另报有译文的块占比、耗时、粗检触发率。**统计单位是页**：每页先对各遍求比例，再在页之间比较；检验用**精确的符号翻转（置换）检验**（零差丢掉，对 m 个非零差枚举 2^m 种正负号；有结时比 Wilcoxon 的正态近似可靠——评审 B 指出后，文中的 p 都改用它，符号检验和 Wilcoxon 仍列在评测汇总里）、按页聚类 bootstrap 95% 区间；区域另按来源页聚类（同一页上的几个区域不是独立样本）；PDF 和网页分开报；中→英 = 中文页，英→中 = 英文页，分开报。不再把同一页的多遍当独立样本。
- **静默错位怎么量**：评审（`deepseek-chat`，关思考，temperature 0——它就是被测的那个模型）逐条判「这条译文是不是在译这条原文」，标出 ≥4 条连续对不上的段；第一遍有大量对半句话 / 界面残片 / OCR 乱码的误报（译文其实对得上自己的原文，例如 `D 主题` → `D Theme` 被标出来），所以**再做二次确认**：给被标出的段（长段按 14 条一窗逐窗，整段都看到）和前后各 3 条原文，让评审逐条选「这条译文在译哪一条」，选到邻条或都不是才算真错位。评审的阳性对照（把译文整体后移一条、相邻对调 3 处、局部 3 条轮转、连续 6 条错一位，每种 10–17 个）：每种都 100% 至少标出一条，召回 90–100%，精确度 78–100%（逐个对照的平均；按条目合计，局部 3 条轮转 23%、相邻对调 47%）；二次确认对整体后移、连续 6 条错位的阳性对照各 30 个全部确认（30 / 30）。**这套评审是同一个模型家族，二次确认的提示词放宽了半行漂移，所以静默错位的数字是下限**；不经二次确认的「静默错位」数字这里一律不引用。
- **对齐粗检的阈值**取自选择集（窗口 5、本位平均失配 ≥ 0.55、邻位比本位低 ≥ 1.2；长度比用应用里写死的 1.57 / 0.65，评测脚本 `a4.mjs` 探索时按各集的中位数重新校准过，用应用里的值重算合成检出率几乎不变），确认集上固定阈值验证；精确度用上面同一套评审核对（表 7）。
- **Rust 与 JS 参考实现逐轮对拍**：同一批输入（12,022 轮真实回复——选择集、确认集、R2、R、压力集和 Pro 的全部带编号回复——加 18 条手写的边角用例、8,000 条随机变异：截断、删字符、插引号、改编号、重复元素；另有对齐粗检 13,545 组，含合成的整体后移和相邻对调）两边逐轮比较：解析成不成功、每个编号的状态与译文、多余编号数、被丢弃元素数、可疑窗口，**0 处不一致**。对拍抓到过 Rust 解析器里的一个下溢（`closing_quote` 里 `then_some(q - 1)` 立即求值，区域以 `}` 开头时 `0 - 1`；调试版会 panic，发布版悄悄回绕），已修，补了用例。
- **Rust 原生真实模型冒烟**：克隆 crate 里的临时用例走和 `translate_blocks` 同一条 HTTP 路径（`ask_model` → 真实 DeepSeek 的 SSE → `translate_all`，分块并行和再问前的等待都是真的），在老协议下常失败的 9 个样本外页面（29–122 块，共 671 块）上、最终提示词、最终代码：`deepseek-chat` 与 `deepseek-flash` 各 26 个请求、0 次重发、0 块没译成，耗时 1.9–4.7 秒；`deepseek-v4-pro` 28 个请求（2 次重发）、0 块没译成，耗时 4.2–9.1 秒。
- **真二进制端到端**（debug 构建 + 隔离 HOME，`active_provider=ollama` 所以应用不碰钥匙串——**也就是只走了本地模型的串行路径**；`SENSE_DEV_CAPTURE_PNG` 走真 OCR → 合并 → 翻译）：服务端是转给真实 DeepSeek 的本地转发（Key 只在转发进程的环境变量里），或仓库的 `mock-provider.mjs`。核对了应用**真正发出**的请求：system 与金标准文件逐字节一致、temperature 0.2 / max_tokens 4096 / stream、75 个块 → 3 个请求（每块自己 25 条 + 两头各 2 条上下文，编号 0–26 / 23–51 / 48–74）。真实模型（经转发，`deepseek-chat`）：中文页 74 块、英文页 75 块、PDF 页 47 块，全部译成（`blocks=N translated=N error=None notice=None`；请求数 3 / 3 / 2，0 次重发）；假服务丢编号 3、8：4 个请求（1 次重发）、`translated=73`、覆盖层提示「有 2 块没能译出：模型没有给出这几条的译文。那几块仍是原文，用虚线下划线标出。」；没有服务：`translated=0`、`error=连不上模型服务…`（本地模型走串行路径，3 块各问一次；串行路径本来就没有「别的块成功就再问一次」那一步，和以前的失败提示一样）。这一轮在最终代码（含评审之后的改动）上重跑过，结果与第一次一致。
- **覆盖层真窗口**（debug 二进制 + 本仓库前端经 vite dev server 提供，只拍这个进程自己的覆盖层窗口——先按进程号列窗口再 `screencapture -l`；`mock-provider.mjs` 丢掉编号 3、8）：一个 13 块的区域，译成 11 块、没译成的 2 块（「• Connecting to an external system」「• Updating state based on previous state from an Effect」）原文带虚线下划线，底部琥珀色提示条写着「有 2 块没能译出：模型没有给出这几条的译文。那几块仍是原文，用虚线下划线标出。」。**提示条（原有位置：窗口底部、盖在内容上）会压住区域最下面一两块的译文，点击 / Esc 关闭的是整个覆盖层**——这次没动，记入已知限制。中途有一次不带 `-l` 的 `screencapture -x` 拍到了整个桌面（含别的应用）：我看了一眼缩小后的图，发现是与评测无关的别的应用，随即把原图和缩略图都删除了，没有保留、没有入库。
- **变异检验**：评审 A 在克隆里做了 79 个 Rust 变异和 15 个前端 / mock 变异：40 + 14 个被测试杀掉，39 + 1 个存活（约 5 个是等价变异）。我补了测试、改了行为之后在克隆里重跑（91 个，沿用评审 A 的清单并补了对新行为的）：91 个里 89 个被测试杀掉，2 个是等价变异（浮点阈值 `≥` 改成 `>`；窗口循环多出一个必然「窗口不完整」的起点）。第一次重跑时有 6 个存活——其中 2 个是我的解码用例里 `\uXXXX` 转义被写成了字符本身、没有测到手写解码，1 个是粗检的平滑项没有钉住，1 个是「再问之前几块只等一次」没有用例——补了以后都被杀掉。前端 / mock 的 15 个变异里存活的 1 个（只有第 2 块带虚线的用例，「只标固定下标」杀不掉）也补了用例，重跑全部被杀。评审 A 第二轮又自己加了 24 个 Rust 变异（13 个被杀）和 19 个前端 / mock 变异（18 个被杀）：存活的是等待的两处（已补用例）、整块重发带上下文与完整回复不丢最后一个元素（已补用例）、`DROP` 的解析（已抽函数并测）、以及需要 `AppHandle` 的调用处和阈值数值的行为级用例（没做，见已知限制）。
- **本机安装（2026-11-01）**：把 `main` 的 `9839f34`（含代码提交 `89523fd`）装到 `/Applications/SENSE.app`（`./tools/install-app.sh`，`SENSE Dev` 签名）。装之前应用没有在运行；已安装的旧版先备份到 `~/cpcsoft/SENSE-app-backups/SENSE-before-numbered-protocol.app`（与装之前的可执行文件逐字节相同，签名校验通过）。核对是只读的（脚本在会话临时目录，不入库）：构建时 `sense/` 下已跟踪文件无改动；release 包 9.34 MiB，构建加安装共 2 分 45 秒；`codesign --verify --deep --strict` 通过，签名者 `SENSE Dev`。**新代码确实在安装版里**：可执行文件里能找到新协议的字面量——第 5 条规则 1 处、`{"i":编号` 的格式说明 2 处、覆盖层提示「没能译出」1 处、「模型没有给出这几条的译文」1 处，备份的旧版里都是 0；老协议的开头句（`MARKERS.capture`）两边各 1 处，原样保留。包里的 `sense-ocr`（254,464 字节，与旧版同大小、重新编译过）自检通过，对 12 张夹具的输出与旧版逐字段一致（辅助程序没改）。进程存活，无崩溃报告；统一日志启动后 6 分钟内 error 级 38 条（系统组件注册失败这类，与以往几次安装的 38–40 条同量）、fault 级 0 条；主窗口（960×900）存在，核对时不在屏幕上（没有截图）。应用数据目录里 `capture.log`、`settings.json`、`sense.db` 的修改时间没变。**装好后，负责人在安装版里自己拖了 4 次小框**（系统的选框要鼠标事件，后台控制发不了，发布版也关掉了 `SENSE_DEV_CAPTURE_PNG`，所以不是我拖的）。我读了 `~/Library/Application Support/com.sense.app/capture.log`，只看计数：4 行 `translate blocks=…`——只有新协议会写这一行，所以装的确实是新版——分别是 1 / 3 / 1 / 1 块，每次都是 `requests=1 retries=0 failed=0`，全部译成、`error=None`；其中 2 次带原有的「没法确定选区的准确位置」提示（原有行为，与这次改动无关）。当时 `active_provider = deepseek`，走的是云端 provider：钥匙串读取、真实的 DeepSeek 请求、带编号的提示词与解析、覆盖层取到译文，这一整条路在安装版里走通了；截屏快捷键也触发了截屏。**仍没验证**：整页大小的框（一屏 ≥31 个文字块才会分成多个请求，分块并行；4 次都只发了 1 个请求，04:42 之后到 05:14 日志没有新增）；覆盖层上「有 N 块没能译出」的提示条和虚线下划线在安装版里没出现过（要模型漏编号才会出现）；真实限流下的「再问一次」；安装时有没有弹出钥匙串 / 系统提示（我没有看屏幕）。

**数据**

表 1 · 确认集 C，**同一模型的 chat 批**（请求 `deepseek-chat`）。按页口径；耗时是 5–6 路并发评测时测的，只作相对比较（单独的基准见表 5）：

| 分组 | 方案 | 页数 / 请求 | 整次失败 | 部分失败 | 静默错位（确认） | 干净 | 有译文的块 | 耗时中位 / p90（秒，并发 6） |
|---|---|---|---|---|---|---|---|---|
| 整页 ≥41 块 · 中→英 | 现状 pos | 19 / 76 | 19.7% | 0.0% | 0.0% | 80.3% | 80.3% | 2.8 / 4.8 |
| 整页 ≥41 块 · 中→英 | **最终方案** id2@k30c2+ra | 19 / 76 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.3 / 3.6 |
| 整页 ≥41 块 · 中→英 | id2+ra（整页一次发） | 19 / 76 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.7 / 5.5 |
| 整页 ≥41 块 · 英→中 | 现状 pos | 19 / 76 | 46.1% | 0.0% | 3.9% | 50.0% | 53.9% | 3.3 / 5.5 |
| 整页 ≥41 块 · 英→中 | **最终方案** id2@k30c2+ra | 19 / 76 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.2 / 3.2 |
| 整页 ≥41 块 · 英→中 | id2+ra（整页一次发） | 19 / 76 | 2.6% | 0.0% | 0.0% | 97.4% | 97.4% | 4.0 / 6.8 |
| 整页 ≤40 块 | 现状 pos | 5 / 20 | 50.0% | 0.0% | 0.0% | 50.0% | 50.0% | 2.3 / 6.4 |
| 整页 ≤40 块 | **最终方案** id2@k30c2+ra | 5 / 20 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.5 / 4.5 |
| 整页 ≤40 块 | id2+ra（整页一次发） | 5 / 20 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.5 / 6.6 |
| 区域 · 中→英 | 现状 pos | 59 / 177 | 6.8% | 0.0% | 0.0% | 93.2% | 93.2% | 1.0 / 1.6 |
| 区域 · 中→英 | **最终方案** id2@k30c2+ra | 59 / 177 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.2 / 1.8 |
| 区域 · 中→英 | id2+ra（整页一次发） | 59 / 177 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.2 / 1.8 |
| 区域 · 英→中 | 现状 pos | 69 / 207 | 14.0% | 0.0% | 0.0% | 86.0% | 86.0% | 1.0 / 2.0 |
| 区域 · 英→中 | **最终方案** id2@k30c2+ra | 69 / 207 | 0.0% | 0.0% | 1.0% | 99.0% | 100.0% | 1.2 / 2.2 |
| 区域 · 英→中 | id2+ra（整页一次发） | 69 / 207 | 0.0% | 0.0% | 1.0% | 99.0% | 100.0% | 1.2 / 2.3 |

表 2 · 确认集 C，同一模型的 flash 批（请求 `deepseek-flash`）：

| 分组 | 方案 | 页数 / 请求 | 整次失败 | 部分失败 | 静默错位（确认） | 干净 | 有译文的块 | 耗时中位 / p90（秒，并发 6） |
|---|---|---|---|---|---|---|---|---|
| 整页 ≥41 块 · 中→英 | 现状 pos | 19 / 76 | 17.1% | 0.0% | 0.0% | 82.9% | 82.9% | 2.8 / 5.0 |
| 整页 ≥41 块 · 中→英 | **最终方案** id2@k30c2+ra | 19 / 76 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.2 / 3.7 |
| 整页 ≥41 块 · 中→英 | id2+ra（整页一次发） | 19 / 76 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.7 / 5.6 |
| 整页 ≥41 块 · 英→中 | 现状 pos | 19 / 76 | 47.4% | 0.0% | 3.9% | 48.7% | 52.6% | 3.2 / 5.7 |
| 整页 ≥41 块 · 英→中 | **最终方案** id2@k30c2+ra | 19 / 76 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.2 / 3.1 |
| 整页 ≥41 块 · 英→中 | id2+ra（整页一次发） | 19 / 76 | 0.0% | 2.6% | 2.6% | 94.7% | 100.0% | 4.1 / 6.8 |
| 整页 ≤40 块 | 现状 pos | 5 / 20 | 45.0% | 0.0% | 0.0% | 55.0% | 55.0% | 2.3 / 6.5 |
| 整页 ≤40 块 | **最终方案** id2@k30c2+ra | 5 / 20 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.5 / 4.5 |
| 整页 ≤40 块 | id2+ra（整页一次发） | 5 / 20 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.6 / 6.6 |
| 区域 · 中→英 | 现状 pos | 59 / 177 | 5.6% | 0.0% | 0.0% | 94.4% | 94.4% | 1.0 / 1.7 |
| 区域 · 中→英 | **最终方案** id2@k30c2+ra | 59 / 177 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.3 / 1.9 |
| 区域 · 中→英 | id2+ra（整页一次发） | 59 / 177 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.3 / 1.9 |
| 区域 · 英→中 | 现状 pos | 69 / 207 | 13.5% | 0.0% | 0.0% | 86.5% | 86.5% | 1.0 / 2.1 |
| 区域 · 英→中 | **最终方案** id2@k30c2+ra | 69 / 207 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.3 / 2.2 |
| 区域 · 英→中 | id2+ra（整页一次发） | 69 / 207 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.3 / 2.2 |

表 2b · 确认集 C，`deepseek-v4-pro`（每个输入 3 遍，并发 6）：

| 分组 | 方案 | 页数 / 请求 | 整次失败 | 部分失败 | 静默错位（确认） | 干净 | 有译文的块 | 耗时中位 / p90（秒，并发 6） |
|---|---|---|---|---|---|---|---|---|
| 整页 ≥41 块 · 中→英 | 现状 pos | 19 / 57 | 38.6% | 0.0% | 0.0% | 61.4% | 61.4% | 5.2 / 9.4 |
| 整页 ≥41 块 · 中→英 | **最终方案** id2@k30c2+ra | 19 / 57 | 0.0% | 1.8% | 0.0% | 98.2% | 99.4% | 4.1 / 7.4 |
| 整页 ≥41 块 · 中→英 | id2+ra（整页一次发） | 19 / 57 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 7.6 / 10.2 |
| 整页 ≥41 块 · 英→中 | 现状 pos | 19 / 57 | 57.9% | 0.0% | 1.8% | 40.4% | 42.0% | 6.0 / 10.5 |
| 整页 ≥41 块 · 英→中 | **最终方案** id2@k30c2+ra | 19 / 57 | 0.0% | 1.8% | 3.5% | 94.7% | 98.8% | 4.2 / 6.6 |
| 整页 ≥41 块 · 英→中 | id2+ra（整页一次发） | 19 / 57 | 8.8% | 0.0% | 0.0% | 91.2% | 91.2% | 8.3 / 16.2 |
| 整页 ≤40 块 | 现状 pos | 5 / 15 | 40.0% | 0.0% | 0.0% | 60.0% | 60.0% | 4.1 / 12.1 |
| 整页 ≤40 块 | **最终方案** id2@k30c2+ra | 5 / 15 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 4.7 / 8.5 |
| 整页 ≤40 块 | id2+ra（整页一次发） | 5 / 15 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 5.3 / 13.2 |
| 区域 · 中→英 | 现状 pos | 59 / 177 | 6.2% | 0.0% | 0.0% | 93.8% | 93.8% | 1.7 / 2.8 |
| 区域 · 中→英 | **最终方案** id2@k30c2+ra | 59 / 177 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.9 / 3.1 |
| 区域 · 中→英 | id2+ra（整页一次发） | 59 / 177 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.9 / 3.1 |
| 区域 · 英→中 | 现状 pos | 69 / 207 | 16.9% | 0.0% | 0.0% | 83.1% | 83.1% | 1.8 / 3.5 |
| 区域 · 英→中 | **最终方案** id2@k30c2+ra | 69 / 207 | 0.0% | 0.0% | 2.4% | 97.6% | 99.6% | 2.1 / 3.9 |
| 区域 · 英→中 | id2+ra（整页一次发） | 69 / 207 | 0.0% | 0.0% | 1.9% | 98.1% | 99.6% | 2.1 / 4.1 |

表 3 · 备用集 R（最后才碰一次；10 页 + 30 区域，样本小，只看方向）。同一模型 chat 批：

| 分组 | 方案 | 页数 / 请求 | 整次失败 | 部分失败 | 静默错位（确认） | 干净 | 有译文的块 | 耗时中位 / p90（秒，并发 6） |
|---|---|---|---|---|---|---|---|---|
| 整页 ≥41 块 · 中→英 | 现状 pos | 4 / 16 | 6.3% | 0.0% | 0.0% | 93.8% | 93.8% | 3.4 / 4.7 |
| 整页 ≥41 块 · 中→英 | **最终方案** id2@k30c2+ra | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.2 / 2.7 |
| 整页 ≥41 块 · 中→英 | id2+ra（整页一次发） | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 4.4 / 5.4 |
| 整页 ≥41 块 · 英→中 | 现状 pos | 4 / 16 | 50.0% | 0.0% | 0.0% | 50.0% | 50.0% | 2.7 / 3.1 |
| 整页 ≥41 块 · 英→中 | **最终方案** id2@k30c2+ra | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.1 / 2.3 |
| 整页 ≥41 块 · 英→中 | id2+ra（整页一次发） | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.4 / 3.9 |
| 整页 ≤40 块 | 现状 pos | 2 / 8 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.4 / 4.8 |
| 整页 ≤40 块 | **最终方案** id2@k30c2+ra | 2 / 8 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.6 / 4.9 |
| 整页 ≤40 块 | id2+ra（整页一次发） | 2 / 8 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.6 / 4.9 |
| 区域 · 中→英 | 现状 pos | 15 / 45 | 0.0% | 2.2% | 0.0% | 97.8% | 99.7% | 1.0 / 1.7 |
| 区域 · 中→英 | **最终方案** id2@k30c2+ra | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.0 / 1.8 |
| 区域 · 中→英 | id2+ra（整页一次发） | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.0 / 1.9 |
| 区域 · 英→中 | 现状 pos | 15 / 45 | 6.7% | 0.0% | 0.0% | 93.3% | 93.3% | 1.0 / 1.9 |
| 区域 · 英→中 | **最终方案** id2@k30c2+ra | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.2 / 2.2 |
| 区域 · 英→中 | id2+ra（整页一次发） | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.2 / 2.2 |

flash 批：

| 分组 | 方案 | 页数 / 请求 | 整次失败 | 部分失败 | 静默错位（确认） | 干净 | 有译文的块 | 耗时中位 / p90（秒，并发 6） |
|---|---|---|---|---|---|---|---|---|
| 整页 ≥41 块 · 中→英 | 现状 pos | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.2 / 4.7 |
| 整页 ≥41 块 · 中→英 | **最终方案** id2@k30c2+ra | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.1 / 2.9 |
| 整页 ≥41 块 · 中→英 | id2+ra（整页一次发） | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 4.4 / 5.5 |
| 整页 ≥41 块 · 英→中 | 现状 pos | 4 / 16 | 50.0% | 0.0% | 0.0% | 50.0% | 50.0% | 2.7 / 3.1 |
| 整页 ≥41 块 · 英→中 | **最终方案** id2@k30c2+ra | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 2.2 / 2.5 |
| 整页 ≥41 块 · 英→中 | id2+ra（整页一次发） | 4 / 16 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.3 / 3.9 |
| 整页 ≤40 块 | 现状 pos | 2 / 8 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.2 / 4.7 |
| 整页 ≤40 块 | **最终方案** id2@k30c2+ra | 2 / 8 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.6 / 4.9 |
| 整页 ≤40 块 | id2+ra（整页一次发） | 2 / 8 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 3.6 / 4.9 |
| 区域 · 中→英 | 现状 pos | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 0.9 / 1.8 |
| 区域 · 中→英 | **最终方案** id2@k30c2+ra | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.1 / 1.7 |
| 区域 · 中→英 | id2+ra（整页一次发） | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.1 / 1.7 |
| 区域 · 英→中 | 现状 pos | 15 / 45 | 6.7% | 0.0% | 0.0% | 93.3% | 93.3% | 1.0 / 1.8 |
| 区域 · 英→中 | **最终方案** id2@k30c2+ra | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.2 / 2.1 |
| 区域 · 英→中 | id2+ra（整页一次发） | 15 / 45 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% | 1.2 / 2.1 |

表 4 · 选择集 S（用来选方案的 39 页 + 114 个有可译文字的真拖框区域；可见失败 = 整次 + 部分失败；耗时是并发评测里的中位数）。「不重发」的行是第一轮的结果，`+r` 是重发一次缺的，`+ra` 是再加对齐粗检（只跑了整页）。**所有「静默错位」格都量过**——评审 B 指出后补了审计并重做二次确认：之前 `+ra` 与 `k20` / `k45` 那几行没有审计过，那里的 0.0% 是没量的缺省值，补量以后仍是 0.0%。

中文页（中→英），整页 ≥41 块：

| 整页 ≥41 块 · 中→英 | chat 批 可见失败 | chat 批 静默错位 | chat 批 耗时中位（秒） | flash 批 可见失败 | flash 批 静默错位 | flash 批 耗时中位（秒） |
|---|---|---|---|---|---|---|
| pos（现状） | 42.2% | 3.1% | 3.9 | 40.6% | 4.7% | 3.9 |
| pos@k30（分块 + 按位置对齐） | 32.8% | 0.0% | 2.4 | 32.8% | 0.0% | 2.3 |
| id（不重发） | 1.6% | 0.0% | 4.3 | 1.6% | 0.0% | 4.3 |
| id+r（整页一次发，只补缺的） | 0.0% | 0.0% | 4.3 | 0.0% | 0.0% | 4.3 |
| id2+r | 0.0% | 0.0% | 4.3 | 0.0% | 0.0% | 4.4 |
| id@k30+r（分块） | 0.0% | 0.0% | 2.6 | 0.0% | 0.0% | 2.7 |
| id@k30c2+r（分块 + 上下文） | 0.0% | 0.0% | 2.8 | 0.0% | 0.0% | 2.8 |
| id@k30c2+ra（再加对齐粗检） | 0.0% | 0.0% | 3.0 | 0.0% | 0.0% | 3.0 |
| id+ra（整页一次发 + 粗检） | 0.0% | 0.0% | 4.4 | 0.0% | 0.0% | 4.4 |

英文页（英→中），整页 ≥41 块：

| 整页 ≥41 块 · 英→中 | chat 批 可见失败 | chat 批 静默错位 | chat 批 耗时中位（秒） | flash 批 可见失败 | flash 批 静默错位 | flash 批 耗时中位（秒） |
|---|---|---|---|---|---|---|
| pos（现状） | 53.6% | 1.8% | 3.3 | 46.4% | 0.0% | 3.2 |
| pos@k30（分块 + 按位置对齐） | 26.8% | 0.0% | 1.9 | 23.2% | 0.0% | 1.9 |
| id（不重发） | 0.0% | 0.0% | 3.9 | 3.6% | 0.0% | 3.9 |
| id+r（整页一次发，只补缺的） | 0.0% | 0.0% | 3.9 | 0.0% | 0.0% | 3.9 |
| id2+r | 0.0% | 0.0% | 4.0 | 0.0% | 0.0% | 4.0 |
| id@k30+r（分块） | 0.0% | 0.0% | 2.2 | 0.0% | 0.0% | 2.2 |
| id@k30c2+r（分块 + 上下文） | 0.0% | 0.0% | 2.4 | 0.0% | 0.0% | 2.4 |
| id@k30c2+ra（再加对齐粗检） | 0.0% | 0.0% | 2.4 | 0.0% | 0.0% | 2.4 |
| id+ra（整页一次发 + 粗检） | 0.0% | 0.0% | 4.0 | 0.0% | 0.0% | 3.9 |

用户拖的小框，中文（中→英）：

| 区域 · 中→英 | chat 批 可见失败 | chat 批 静默错位 | chat 批 耗时中位（秒） | flash 批 可见失败 | flash 批 静默错位 | flash 批 耗时中位（秒） |
|---|---|---|---|---|---|---|
| pos（现状） | 13.8% | 0.0% | 1.2 | 10.3% | 0.0% | 1.2 |
| id（不重发） | 0.9% | 0.0% | 1.3 | 0.0% | 0.9% | 1.3 |
| id+r（只补缺的） | 0.0% | 0.0% | 1.3 | 0.0% | 0.9% | 1.3 |
| id2+r | 0.0% | 0.0% | 1.4 | 0.0% | 0.0% | 1.4 |
| id@k30c2+r | 0.0% | 0.0% | 1.3 | 0.0% | 0.9% | 1.3 |

用户拖的小框，英文（英→中）：

| 区域 · 英→中 | chat 批 可见失败 | chat 批 静默错位 | chat 批 耗时中位（秒） | flash 批 可见失败 | flash 批 静默错位 | flash 批 耗时中位（秒） |
|---|---|---|---|---|---|---|
| pos（现状） | 2.7% | 0.0% | 1.0 | 1.8% | 0.0% | 1.0 |
| id（不重发） | 0.0% | 0.0% | 1.1 | 0.0% | 0.0% | 1.1 |
| id+r（只补缺的） | 0.0% | 0.0% | 1.1 | 0.0% | 0.0% | 1.1 |
| id2+r | 0.0% | 0.0% | 1.1 | 0.0% | 0.0% | 1.1 |
| id@k30c2+r | 0.0% | 0.0% | 1.1 | 0.0% | 0.0% | 1.1 |

表 5 · 耗时与成本（单独、低并发，`deepseek-chat` 批；10 个整页 ≥41 块 + 10 个区域（单栏 / 跨栏的框，没有 1–3 行的小选区），各 3 遍，方案顺序随机，一次只跑一个任务；「按页配对的中位差」= 每个输入先取 3 遍的中位耗时，再与同一输入的 pos 相减、取 10 个输入的中位，脚本 `latency-paired.mjs`）：

| | 请求数 / 次 | 输入 token / 次 | 输出 token / 次 | 整次耗时 中位 / p90（秒） | 按页配对的中位差（对 pos） |
|---|---|---|---|---|---|
| 整页 · 现状 pos | 1.00 | 697 | 539 | 2.8 / 5.7 | — |
| 整页 · id+ra（整页一次发） | 1.00 | 1220 | 1051 | 3.5 / 6.7 | +0.81 秒（10 个输入 10 个更慢，置换 p = 0.002） |
| 整页 · id2+ra（整页一次发） | 1.00 | 1264 | 1040 | 3.5 / 6.7 | +0.66 秒（10 / 10 更慢，p = 0.002） |
| 整页 · id@k30c2+ra | 2.90 | 1653 | 1289 | 2.5 / 3.3 | −0.36 秒（9 / 10 更快，p = 0.004） |
| 整页 · **id2@k30c2+ra（最终）** | 2.90 | 1781 | 1243 | **2.4 / 3.6** | **−0.38 秒（10 / 10 更快，p = 0.002）** |
| 小框 · 现状 pos | 1.00 | 274 | 134 | 1.4 / 1.6 | — |
| 小框 · id+ra | 1.00 | 417 | 270 | 1.6 / 2.1 | +0.24 秒（8 / 10 更慢，p = 0.012） |
| 小框 · **id2+ra（最终，≤30 块只有一块）** | 1.00 | 461 | 274 | 1.6 / 2.0 | +0.32 秒（9 / 10 更慢，p = 0.004） |

表 6 · `id`（没有第 5 条规则）与 `id2`（最终）：新抓的 12 页 arXiv PDF + 36 个区域（R2，探索用；英→中；数字都是请求占比）。「没译成」和「静默错位」都是**最终呈现给用户的**口径：粗检触发、整块重发后仍可疑的块已经整块降级成「没译成」（所以 `id` 的静默错位是 0，代价是 12.5% 的请求整块没译成）：

| 分组 | 批 | 方案 | 没译成的请求（部分失败 / 整块降级后用户看到的） | 静默错位（确认；降级后） | 粗检第一轮触发 | 有重发的请求 |
|---|---|---|---|---|---|---|
| 整页 ≥41 块（4 页） | chat 批 | id@k30c2+ra → **id2@k30c2+ra** | 6.3% → 0.0%（部分失败） | 0.0% → 0.0% | 12.5% → 0.0% | 12.5% → 6.3% |
| 整页 ≥41 块（4 页） | flash 批 | 同上 | 0.0% → 0.0% | 0.0% → 0.0% | 6.3% → 0.0% | 25.0% → 18.8% |
| 整页 ≤40 块（8 页） | chat 批 | 同上 | 12.5% → 0.0%（部分失败，整块降级） | 0.0% → 0.0% | 12.5% → 3.1% | 12.5% → 3.1% |
| 整页 ≤40 块（8 页） | flash 批 | 同上 | 12.5% → 0.0%（部分失败，整块降级） | 0.0% → 0.0% | 15.6% → 0.0% | 15.6% → 0.0% |
| 区域（36 个） | chat 批 | id+ra → **id2+ra** | 4.6% → 1.9%（整次失败，整块降级） | 0.0% → 0.0% | 4.6% → 1.9% | 6.5% → 1.9% |
| 区域（36 个） | flash 批 | 同上 | 3.7% → 1.9%（整次失败，整块降级） | 0.0% → 0.0% | 4.6% → 2.8% | 4.6% → 2.8% |

（现状 pos 在这批 PDF 页上整次失败 72–100%（整页）、小框约 30%。**≤40 块那一组的 12.5% 全部来自 `en-pdf2-adam-p1` 一页**：没有第 5 条规则时 8 遍里 8 遍的第 17–31 块被二次确认为整段错位、粗检触发、整块重发后仍然错位；有第 5 条规则时 8 遍都没有；但这一页的区域 `adam-p1:wide` 加了规则以后仍有 3 遍里 2 遍整块降级。证据集中在一篇论文上。）

表 7 · 对齐粗检：第一轮回复上被判可疑的请求，用评审核对是不是真错位（给触发的那一段（至多 14 块）和邻近原文，问每条译文在译哪一条原文；按「对不上的块数」分档。「真错位」= 至少 2 块对不上，51 / 54；至少 3 块是 45 / 54）：

| 集 | 触发 | 来自几个输入（带编号 / 现状 pos 的触发数） | 对不上 ≥3 块 | 2 块 | 1 块 | 0 块（整段都对得上的误报） |
|---|---|---|---|---|---|---|
| 选择集 S（定阈值用） | 8 | 5（1 / 7） | 7 | 1（`page:zh-wiki-main`） | 0 | 0 |
| 确认集 C（阈值固定） | 18 | 5（12 / 6） | 10 | 5（`reg:zh-cnblogs:col`） | 3（全在 `en-pdf-resnet-p2` 一页） | 0 |
| R2 | 28 | 5（28 / 0） | 28 | 0 | 0 | 0 |
| 备用集 R | 0 | — | — | — | — | — |
| 合计（同一模型两批） | 54 | 15（41 / 13） | 45 | 6 | 3 | 0 |
| `deepseek-v4-pro`（C，另核对） | 13 | 7（11 / 2） | 13 | 0 | 0 | 0 |

合成的阳性对照（在没出错的真实回复上改译文，选择集 / 确认集 / R2）：整体后移一条检出 99% / 97% / 95%，连续 6 条错一位 76% / 70% / 64%，相邻对调 3 处 46% / 42% / 41%，局部 3 条轮转 26% / 23% / 18%。应用里的单测另用合成数据钉住了方向、上移 / 下移两个方向的检出和常量（评审 A 之后补的）。

表 8 · 解析：带编号的协议下，同一模型 chat 批共 5,549 轮回复（选择集 + 确认集 + R2 + R + 压力集；flash 批 5,550 轮）：严格 JSON 通过 5,522 / 5,524 轮，其余 27 / 26 轮靠逐元素宽松扫描：**21 / 22 轮是编号后面多打了一个引号**（`{"i":18","t":"…"}`，约 0.4%；一旦出现，这一轮后面的元素往往跟着犯同一个错；严格解析整个失败，宽松扫描全部救回——最初那版宽松扫描认不出这种元素头，会让上一条把下一条吞掉、留下带 JSON 碎片的「译文」，是评测里发现、修掉的）、6 / 4 轮有个别元素没有收尾（多数是以 `")` 收尾；这个元素丢掉、按没译成重发补上）；**没有一轮整个读不出来**，两批各 7,203 / 7,204 个请求（含现状的 `pos`）没有一个请求出错、没有被 max_tokens 截断。`deepseek-v4-pro` 的 923 轮里 921 轮严格通过、2 轮走宽松扫描（其中有 1 个元素没收尾），同样没有出错、没有截断。压力集（12 个第一条以 `>` `>>>` `$` 引号反引号开头的小数组 × 8 遍，每批）：现状 `pos` 在 `>>> 1 + 1` 开头的数组上 7 / 8 失败（两批），flash 批上 `> Quoted` 开头的 2 / 8；带编号的方案 0 / 96（每批），全部严格通过——第一条不再是整个数组的第一个字符，上一轮发现的 `"">…` 坏 JSON 在这个协议里不再出现。

表 9 · 分块边界处的连贯性（成对评审：边界两侧各 3 块的原文 + 两份译文随机放 A / B，选更连贯的或「差不多」；35 页，每个比较 194 个边界；净胜率 = 方案 b 胜 − 方案 a 胜，按页平均，区间是按页聚类 bootstrap）：

| 比较（a → b） | chat 批 | flash 批 |
|---|---|---|
| 分块不带上下文 → 分块带 2 条上下文 | +3.9% [−10.7, 19.3]（14 页更好 / 10 页更差 / 11 页持平） | +9.0% [−4.9, 22.9]（15 / 8 / 12） |
| 整页一次发 → 分块带 2 条上下文 | −3.3% [−22.1, 15.7]（12 / 14 / 9） | −6.9% [−22.6, 8.3]（10 / 13 / 12） |

（第二行两批的点估计都偏向「整页一次发」，区间都含 0：分块对边界处连贯性的影响没有测出来，也没有排除。）

表 10 · PDF 与网页分开（确认集 C；现状 `pos` 对最终方案 / 整页一次发，三批；静默错位是二次确认过的）。PDF = `*-pdf-*` 来源（英文 6 页 + 中文书 3 页，及其区域），其余是网页：

同一模型 · chat 批：

| 分组 | 方案 | 页数 / 请求 | 整次失败 | 部分失败 | 静默错位（确认） | 干净 | 有译文的块 |
|---|---|---|---|---|---|---|---|
| 整页 ≥41 块 · 中→英 · PDF | 现状 pos | 3 / 12 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · PDF | **最终方案** id2@k30c2+ra | 3 / 12 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · PDF | id2+ra（整页一次发） | 3 / 12 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · 网页 | 现状 pos | 16 / 64 | 23.4% | 0.0% | 0.0% | 76.6% | 76.6% |
| 整页 ≥41 块 · 中→英 · 网页 | **最终方案** id2@k30c2+ra | 16 / 64 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · 网页 | id2+ra（整页一次发） | 16 / 64 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 英→中 · PDF | 现状 pos | 5 / 20 | 80.0% | 0.0% | 0.0% | 20.0% | 20.0% |
| 整页 ≥41 块 · 英→中 · PDF | **最终方案** id2@k30c2+ra | 5 / 20 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 英→中 · PDF | id2+ra（整页一次发） | 5 / 20 | 10.0% | 0.0% | 0.0% | 90.0% | 90.0% |
| 整页 ≥41 块 · 英→中 · 网页 | 现状 pos | 14 / 56 | 33.9% | 0.0% | 5.4% | 60.7% | 66.1% |
| 整页 ≥41 块 · 英→中 · 网页 | **最终方案** id2@k30c2+ra | 14 / 56 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 英→中 · 网页 | id2+ra（整页一次发） | 14 / 56 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · PDF | 现状 pos | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · PDF | **最终方案** id2@k30c2+ra | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · PDF | id2+ra（整页一次发） | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · 网页 | 现状 pos | 51 / 153 | 7.8% | 0.0% | 0.0% | 92.2% | 92.2% |
| 区域 · 中→英 · 网页 | **最终方案** id2@k30c2+ra | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · 网页 | id2+ra（整页一次发） | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 英→中 · PDF | 现状 pos | 18 / 54 | 29.6% | 0.0% | 0.0% | 70.4% | 70.4% |
| 区域 · 英→中 · PDF | **最终方案** id2@k30c2+ra | 18 / 54 | 0.0% | 0.0% | 3.7% | 96.3% | 100.0% |
| 区域 · 英→中 · PDF | id2+ra（整页一次发） | 18 / 54 | 0.0% | 0.0% | 3.7% | 96.3% | 100.0% |
| 区域 · 英→中 · 网页 | 现状 pos | 51 / 153 | 8.5% | 0.0% | 0.0% | 91.5% | 91.5% |
| 区域 · 英→中 · 网页 | **最终方案** id2@k30c2+ra | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 英→中 · 网页 | id2+ra（整页一次发） | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |

同一模型 · flash 批：

| 分组 | 方案 | 页数 / 请求 | 整次失败 | 部分失败 | 静默错位（确认） | 干净 | 有译文的块 |
|---|---|---|---|---|---|---|---|
| 整页 ≥41 块 · 中→英 · PDF | 现状 pos | 3 / 12 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · PDF | **最终方案** id2@k30c2+ra | 3 / 12 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · PDF | id2+ra（整页一次发） | 3 / 12 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · 网页 | 现状 pos | 16 / 64 | 20.3% | 0.0% | 0.0% | 79.7% | 79.7% |
| 整页 ≥41 块 · 中→英 · 网页 | **最终方案** id2@k30c2+ra | 16 / 64 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · 网页 | id2+ra（整页一次发） | 16 / 64 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 英→中 · PDF | 现状 pos | 5 / 20 | 75.0% | 0.0% | 0.0% | 25.0% | 25.0% |
| 整页 ≥41 块 · 英→中 · PDF | **最终方案** id2@k30c2+ra | 5 / 20 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 英→中 · PDF | id2+ra（整页一次发） | 5 / 20 | 0.0% | 10.0% | 10.0% | 80.0% | 99.9% |
| 整页 ≥41 块 · 英→中 · 网页 | 现状 pos | 14 / 56 | 37.5% | 0.0% | 5.4% | 57.1% | 62.5% |
| 整页 ≥41 块 · 英→中 · 网页 | **最终方案** id2@k30c2+ra | 14 / 56 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 英→中 · 网页 | id2+ra（整页一次发） | 14 / 56 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · PDF | 现状 pos | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · PDF | **最终方案** id2@k30c2+ra | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · PDF | id2+ra（整页一次发） | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · 网页 | 现状 pos | 51 / 153 | 6.5% | 0.0% | 0.0% | 93.5% | 93.5% |
| 区域 · 中→英 · 网页 | **最终方案** id2@k30c2+ra | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · 网页 | id2+ra（整页一次发） | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 英→中 · PDF | 现状 pos | 18 / 54 | 33.3% | 0.0% | 0.0% | 66.7% | 66.7% |
| 区域 · 英→中 · PDF | **最终方案** id2@k30c2+ra | 18 / 54 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 英→中 · PDF | id2+ra（整页一次发） | 18 / 54 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 英→中 · 网页 | 现状 pos | 51 / 153 | 6.5% | 0.0% | 0.0% | 93.5% | 93.5% |
| 区域 · 英→中 · 网页 | **最终方案** id2@k30c2+ra | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 英→中 · 网页 | id2+ra（整页一次发） | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |

`deepseek-v4-pro`：

| 分组 | 方案 | 页数 / 请求 | 整次失败 | 部分失败 | 静默错位（确认） | 干净 | 有译文的块 |
|---|---|---|---|---|---|---|---|
| 整页 ≥41 块 · 中→英 · PDF | 现状 pos | 3 / 9 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · PDF | **最终方案** id2@k30c2+ra | 3 / 9 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · PDF | id2+ra（整页一次发） | 3 / 9 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 中→英 · 网页 | 现状 pos | 16 / 48 | 45.8% | 0.0% | 0.0% | 54.2% | 54.2% |
| 整页 ≥41 块 · 中→英 · 网页 | **最终方案** id2@k30c2+ra | 16 / 48 | 0.0% | 2.1% | 0.0% | 97.9% | 99.3% |
| 整页 ≥41 块 · 中→英 · 网页 | id2+ra（整页一次发） | 16 / 48 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 英→中 · PDF | 现状 pos | 5 / 15 | 100.0% | 0.0% | 0.0% | 0.0% | 0.0% |
| 整页 ≥41 块 · 英→中 · PDF | **最终方案** id2@k30c2+ra | 5 / 15 | 0.0% | 6.7% | 13.3% | 80.0% | 95.6% |
| 整页 ≥41 块 · 英→中 · PDF | id2+ra（整页一次发） | 5 / 15 | 26.7% | 0.0% | 0.0% | 73.3% | 73.3% |
| 整页 ≥41 块 · 英→中 · 网页 | 现状 pos | 14 / 42 | 42.9% | 0.0% | 2.4% | 54.8% | 57.0% |
| 整页 ≥41 块 · 英→中 · 网页 | **最终方案** id2@k30c2+ra | 14 / 42 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 整页 ≥41 块 · 英→中 · 网页 | id2+ra（整页一次发） | 14 / 42 | 2.4% | 0.0% | 0.0% | 97.6% | 97.6% |
| 区域 · 中→英 · PDF | 现状 pos | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · PDF | **最终方案** id2@k30c2+ra | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · PDF | id2+ra（整页一次发） | 8 / 24 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · 网页 | 现状 pos | 51 / 153 | 7.2% | 0.0% | 0.0% | 92.8% | 92.8% |
| 区域 · 中→英 · 网页 | **最终方案** id2@k30c2+ra | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 中→英 · 网页 | id2+ra（整页一次发） | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 英→中 · PDF | 现状 pos | 18 / 54 | 38.9% | 0.0% | 0.0% | 61.1% | 61.1% |
| 区域 · 英→中 · PDF | **最终方案** id2@k30c2+ra | 18 / 54 | 0.0% | 0.0% | 9.3% | 90.7% | 98.7% |
| 区域 · 英→中 · PDF | id2+ra（整页一次发） | 18 / 54 | 0.0% | 0.0% | 7.4% | 92.6% | 98.7% |
| 区域 · 英→中 · 网页 | 现状 pos | 51 / 153 | 9.2% | 0.0% | 0.0% | 90.8% | 90.8% |
| 区域 · 英→中 · 网页 | **最终方案** id2@k30c2+ra | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |
| 区域 · 英→中 · 网页 | id2+ra（整页一次发） | 51 / 153 | 0.0% | 0.0% | 0.0% | 100.0% | 100.0% |

表 11 · 逐输入看静默错位（确认集 C；只列最终方案出现过静默错位的输入。现状 `pos` 在这些输入上几乎每一遍都是明说失败：Pro 的 `resnet-p4:col` 0 / 3、`resnet-p2:col` 2 / 3 除外，前者是现状对、新方案错；这是第一次样本，重复 10 遍的结果见表 13）：

| 输入（C） | 块数 | 批 | 现状 pos：可见失败 / 遍数 | 最终方案：静默错位 / 遍数（错位块数） | 最终方案：可见失败 / 遍数 |
|---|---|---|---|---|---|
| `page:en-pdf-resnet-p1` | 82 | chat | 4 / 4 | 0 / 4 | 0 / 4 |
| `page:en-pdf-resnet-p1` | 82 | flash | 4 / 4 | 0 / 4 | 0 / 4 |
| `page:en-pdf-resnet-p1` | 82 | pro | 3 / 3 | 2 / 3（9、10） | 1 / 3 |
| `reg:en-pdf-resnet-p4:col` | 11 | chat | 3 / 3 | 0 / 3 | 0 / 3 |
| `reg:en-pdf-resnet-p4:col` | 11 | flash | 3 / 3 | 0 / 3 | 0 / 3 |
| `reg:en-pdf-resnet-p4:col` | 11 | pro | 0 / 3 | 2 / 3（6、6） | 2 / 3 |
| `reg:en-pdf-resnet-p1:wide` | 35 | chat | 3 / 3 | 0 / 3 | 0 / 3 |
| `reg:en-pdf-resnet-p1:wide` | 35 | flash | 3 / 3 | 0 / 3 | 0 / 3 |
| `reg:en-pdf-resnet-p1:wide` | 35 | pro | 3 / 3 | 1 / 3（5） | 0 / 3 |
| `reg:en-pdf-resnet-p2:col` | 7 | chat | 3 / 3 | 2 / 3（4、4） | 0 / 3 |
| `reg:en-pdf-resnet-p2:col` | 7 | flash | 3 / 3 | 0 / 3 | 0 / 3 |
| `reg:en-pdf-resnet-p2:col` | 7 | pro | 2 / 3 | 2 / 3（4、4） | 0 / 3 |

汇总（请求数，不是按页平均；最终方案 `id2@k30c2+ra`，≤30 块的区域等同 `id2+ra`）：网页 chat 批 0 / 442、flash 批 0 / 442、Pro 0 / 408；PDF chat 批 2 / 114、flash 批 0 / 114、Pro 7 / 105。现状 `pos` 的可见失败（有任何一块没译成）：网页 65 / 442、59 / 442、69 / 408；PDF 36 / 114、37 / 114、39 / 105。

表 12 · 现状 `pos` 在确认集 C 区域上的失败率，按拖法 × 语言 × PDF / 网页拆开（请求数 = 区域数 × 3 遍；三批）。失败集中在单栏 / 跨栏的框和英文 PDF，1–3 行的小选区几乎不出错——所以「小框 6–17%」是几种拖法加 PDF 混在一起的平均（脚本 `rtype-stats.mjs`）：

| 区域类型 | chat 批 | flash 批 | Pro |
|---|---|---|---|
| 英文 · 网页 · 单栏 | 7 / 51（13.7%） | 4 / 51（7.8%） | 6 / 51（11.8%） |
| 英文 · 网页 · 跨栏 | 6 / 51（11.8%） | 6 / 51（11.8%） | 8 / 51（15.7%） |
| 英文 · 网页 · 小选区 | 0 / 51 | 0 / 51 | 0 / 51 |
| 英文 · PDF · 单栏 | 8 / 18（44.4%） | 11 / 18（61.1%） | 8 / 18（44.4%） |
| 英文 · PDF · 跨栏 | 5 / 18（27.8%） | 4 / 18（22.2%） | 13 / 18（72.2%） |
| 英文 · PDF · 小选区 | 3 / 18（16.7%） | 3 / 18（16.7%） | 0 / 18 |
| 中文 · 网页 · 单栏 | 7 / 51（13.7%） | 6 / 51（11.8%） | 3 / 51（5.9%） |
| 中文 · 网页 · 跨栏 | 3 / 51（5.9%） | 3 / 51（5.9%） | 5 / 51（9.8%） |
| 中文 · 网页 · 小选区 | 2 / 51（3.9%） | 1 / 51（2.0%） | 3 / 51（5.9%） |
| 中文 · PDF（单栏 / 跨栏 / 小选区） | 0 / 24 | 0 / 24 | 0 / 24 |

表 13 · 最终方案出过静默错位的几个 PDF 输入，现状 vs 最终各重跑 10 遍（评审 B 要求补的；flash 批与 Pro，2026-11-01 补跑；这几个输入是因为出过静默错位才被挑出来重跑的；每遍分三类：可见失败 / 静默错位（二次确认过）/ 干净。最终方案 = `id2@k30c2+ra`，≤30 块的区域等同 `id2+ra`）：

| 输入（C） | 块数 | 模型 | 现状 pos：可见失败 / 静默错位 / 干净（10 遍） | 最终方案：可见失败 / 静默错位 / 干净（10 遍） |
|---|---|---|---|---|
| `page:en-pdf-resnet-p1` | 82 | flash 批 | 10 / 0 / 0 | 0 / 0 / 10 |
| `reg:en-pdf-resnet-p1:wide` | 35 | flash 批 | 10 / 0 / 0 | 0 / 0 / 10 |
| `page:en-pdf-resnet-p2` | 103 | flash 批 | 10 / 0 / 0 | 0 / 0 / 10 |
| `reg:en-pdf-resnet-p2:col` | 7 | flash 批 | 10 / 0 / 0 | 0 / 2 / 8 |
| `reg:en-pdf-resnet-p4:col` | 11 | flash 批 | 10 / 0 / 0 | 0 / 0 / 10 |
| `page:en-pdf-attn-p1` | 47 | flash 批 | 10 / 0 / 0 | 0 / 0 / 10 |
| `page:en-pdf-resnet-p1` | 82 | Pro | 10 / 0 / 0 | 4 / 2 / 4 |
| `reg:en-pdf-resnet-p1:wide` | 35 | Pro | 10 / 0 / 0 | 0 / 2 / 8 |
| `page:en-pdf-resnet-p2` | 103 | Pro | 10 / 0 / 0 | 0 / 1 / 9 |
| `reg:en-pdf-resnet-p2:col` | 7 | Pro | 10 / 0 / 0 | 0 / 4 / 6 |
| `reg:en-pdf-resnet-p4:col` | 11 | Pro | 0 / 0 / 10 | 0 / 2 / 8 |
| `page:en-pdf-attn-p1` | 47 | Pro | 10 / 0 / 0 | 0 / 0 / 10 |

合计：flash 批 现状 60 / 60 遍可见失败；最终 0 遍可见失败、**2 遍静默错位**（3.3%，95% 区间 0.4–11.5%）、58 遍干净。**Pro** 现状 50 / 60 遍可见失败、0 遍静默错位、10 遍干净（全是 `resnet-p4:col`）；最终 4 遍可见失败（全是 `resnet-p1` 整页）、**11 遍静默错位**（18.3%，95% 区间 9.5–30.4%）、45 遍干净。Pro 与同一模型的差别：Fisher 精确检验 p = 0.016。Pro 第一次样本（7 / 18）与这一次（11 / 60）：p = 0.11。


**改了什么**

- `sense/src-tauri/src/capture/protocol.rs`（新）：协议的纯函数——分块（均分，每块至多 30 条、两头各带 2 条上下文）、带编号的消息、严格解析加逐元素宽松扫描（认得编号后多打的引号，认不出的元素头被吞进上一条时按没译成处理；回复被截断时最后一个元素当没译成）、按编号对齐（缺失 / 空 / 内容不同的重复 / 多余编号；两次都是空仍是「空」）、对齐粗检、把「问模型」当参数传进来的 `translate_all`：分块并行至多 4 个（`buffer_unordered`，前面一块慢不占后面的名额）、只补缺的、请求失败不重发；**第一次请求本身就失败的块**在别的块成功时等 1.5 秒（`RETRY_PAUSE`）再整块问一次（第一次成功、补缺那步才失败的块不再整块问：一块最多 3 次请求）、粗检可疑整块重发、二次仍可疑整块降级。64 个单测，覆盖失败 / 重发 / 降级 / 并发上限 / 各种坏回复，量出来的常量（分块大小、并发、上下文、粗检的长度比 / 窗口 / 阈值 / 平滑、再问前的等待）逐个钉住。
- `sense/src-tauri/src/capture.rs`：提示词提成 `capture_system_prompt`（带编号的格式 + 第 5 条）；`ask_model` 是向模型问一次的唯一入口；`translate_blocks` 走 `protocol::translate_all`，返回全部译成 / 一部分没译成（带一句话）/ 一块都没译成（错误）；把「截断」「问模型的方式（并行与否、译成哪种语言）」「翻译结果落到覆盖层的失败 / 提示两个槽」「整次失败」这几处接线抽成纯函数（`reply_from`、`delivery`、`settle`、`all_failed`）并单测；`apply_translations` 只套回译成的块；`capture.log` 里多一行 `translate blocks=… requests=… retries=… failed=…`；删掉 `parse_translation_array`。
- `sense/src-tauri/tests/fixtures/capture-prompt.to-{en,zh}.txt`（新）：评测用的提示词原文，金标准——单测逐字节核对，改措辞会红；禁用词表还拦「恰好 / 不要删减 / 译全 / 共 / N 条 / 删减 / 省略 / 概括」。
- `sense/src/features/capture/TranslateOverlay.tsx`：一部分译成、一部分没译成时，没译成的块（画的是原文）加虚线下划线（`data-untranslated`）；全都没译成时不加（失败提示已经说明）。
- `sense/tools/mock-provider.mjs`（及 `.d.mts`）认带编号的协议，新增 `DROP=3,8`（回复里漏编号，重发也漏，用来看降级；解析抽成 `parseDrop` 并有用例）；`mockProvider.test.ts` 跟着改。`MARKERS.capture`（提示词开头那句）原样保留，新单测从 `mock-provider.mjs` 里读它，不再把同一句字面量写一遍。
- 测试：Rust 176 → 248 个，前端 325 → 332 个，`npm run typecheck`、`cargo build` 无警告。
- **没动**：合并判据（`capture/zh_wrap.rs`）、OCR、`openai_compat`、查词与长文链路、窗口与设置、Key 的存放、spec。

**评审**

两位独立对抗评审：**A**（代码、测试、提示词、前端）和 **B**（评测方法、数字重算、文档口径）。两位都在 APFS 克隆里做变异 / 用自己的脚本从原始回复重算，没有碰工作区，也没有调模型、读钥匙串。

**第一轮**：P0 无。
- **评审 A：P1 2 条**——① 「相对块首 vs 整屏」的下标基准没有任何测试守着：补缺写回的位置、粗检取哪一块的原文、第一次粗检的起点，三处改错测试照样全绿，其中一处会把重发得到的译文静默写到别的块上；② 粗检的方向（译成中文 / 英文的长度比）没有测试：方向一反，真实回复里约 6–13% 的块会被误判可疑，测试全绿。**P2 6 条**：补缺之后才第一次可疑的块直接整块降级，而文档说「整块重发一次」；一块最多会发到 4 次请求（第一次读不出来 → 补缺被限流 → 别的块成功 → 整块再问又补缺），文档说没有第三次；再问之前不等（评测脚本对 429 退避，应用不退）；依赖 `AppHandle` 的接线没有单测；README 把整块降级写成「那几块」；一批名不副实的测试。P3 7 条。79 个 Rust 变异里 40 个被杀、39 个存活（约 5 个等价）。
- **评审 B：P1 6 条**——① 「静默错位没有增加，现状反而更多」写过头，而且盖住了 PDF 硬折行文字上「明说失败 → 静默错位」的质变；② `deepseek-chat` 和 `deepseek-flash` 数据上分不出来、很可能是同一个模型（我核实成立）；③ 「确认集没用来选过任何东西」不成立（`id` / `id2` 的取舍看了 C）；④ 表 4 里两行的静默错位 0.0% 从没量过（对应的方案没审计）；⑤ README 对粗检的承诺写过头、「近 3400」找不到出处；⑥ 几处数字与原始数据对不上（压力集 192 / 96、129 / 128 个区域、arXiv 7 页 / 6 页、表 5 的中位差没有脚本、0.7% / 0.4%）。**P2 9 条**：中文页「边缘显著」用的是正态近似、精确 p 是 0.0625 / 0.125；同一页的区域被当成独立样本；PDF 占比左右英文区域的结论；最终方案缺 C 里最大的 7 个区域；`id2` 的证据几乎全来自一篇论文；粗检精确度的口径；漂移的范围写窄了；端到端只走了本地模型的串行路径；表 9 第 2 行偏向整页一次发。P3 7 条。

**怎么修的**：
- A 的 P1：补了多块屏、非首块丢编号 / 错位的用例（长短不交替的伪随机数据）、方向与上移 / 下移的检出用例、把量出来的常量逐个钉住（分块大小、并发、上下文、长度比、窗口、阈值、平滑、再问前的等待），把 `capture.rs` 里依赖 `AppHandle` 的几处接线抽成纯函数（`reply_from`、`delivery`、`settle`、`all_failed`）并单测，补了一批名不副实的测试（手写解码的转义与代理对、元素碎片的两个分支、编号带小数 / 负数、括号顺序反了不 panic、两次空译文、同类原因的并列取舍、`strip_fence`）。在克隆里重跑变异：91 个里 89 个被杀，2 个等价（见「怎么验证的」）。
- A 的 P2：补缺之后才可疑的块直接降级——**保留这个行为**（多一次整块重发就是第三次请求，评测记录里只出现过 3 次且都不是最终方案），把注释、README、本条目的说法改准并用单测钉住；一块最多的请求数——只对**第一次请求本身就失败**的块再整块问（最多 3 次请求，文档与注释写明）；再问前等 1.5 秒（几块共用一次等待，只在并行路径）；README 改成整块降级。前端「标到前一块」那条恒真的断言换成逐元素断言，并补了「标在哪个下标都对」的用例。
- A 的 P3：回复被截断时最后一个元素当没译成；`buffered` 的队头阻塞改成 `buffer_unordered`（有测试）；`MAX_PARALLEL` 用字面量钉住；禁用词表加了「删减 / 省略 / 概括」；注释里的百分比改成 0.4%、删掉没有出处的「近 2000」。
- B 的 P1：① 重写结论 3、加了逐输入表（表 11）与 PDF / 网页分开的表（表 10），并**补测了 `deepseek-v4-pro`**——它在 PDF 英文上的静默错位比同一模型高（9.3% 的区域请求），这是这一轮最重要的新发现；二次确认改成整段分窗、全部重做（结果没有变化）；② 全文改成「同一模型的两批 + 一个真正不同的模型」；③ 如实写明 C 对 `id` / `id2` 不是样本外，以及最终方案 0 是选出来的那一格；④ 给 S 上没审计过的 4 个方案补了审计（1,080 条）并重做二次确认，0.0% 仍是 0.0%，现在是量出来的；⑤ 重写 README 与结论 6 对粗检的说法（只抓整体错一位、≤6 块不查、精确度证据集中、真错位口径），删掉「近 3400」；⑥ 数字逐个改正，表 5 的配对中位差用脚本重算（`latency-paired.mjs`）。
- B 的 P2：所有 p 值改用精确的符号翻转检验（中文页不显著，写明）；区域按来源页聚类；PDF 与网页分开报；给 C 里最大的 7 个区域补跑了最终方案（所以区域的页数 / 请求数现在对得上）；`id2` 的证据集中在一篇论文，写明；粗检精确度改按「对不上的块数」分档并写明触发的来源；漂移范围改成「按行硬折的英文段落」；端到端只走串行路径和本地模型的代价写进已知限制；表 9 第 2 行补了一句。

**第二轮**（第一轮的修复之后重新克隆）：
- **评审 A：P0 0 / P1 0。** 第一轮的两条 P1 清零，P2 全部处理，P3 里宽松解析的两种极端情形没修、写进了已知限制。**新 P2 2 条**（都是测试缺口，代码是对的）：「不该等的时候不等」没有断言（把等待挪到再问循环之前、变成每个多块的整页都多等 1.5 秒，测试全绿）；生产入口 `translate_all` 传的是不是 `RETRY_PAUSE` 没有测试（改成 0 也全绿）。P3 6 条：调用处（需要 `AppHandle`）没有测试、阈值只在字面上钉住、整块重发带不带上下文和「没截断的回复不丢最后一个元素」没人守、几处注释没跟上「同一模型两批」、`DROP` 的解析没有测试、一处端到端措辞。他另加的 24 个 Rust 变异（13 个被杀）和 19 个前端 / mock 变异（18 个被杀）里，存活的就是上面这些。
- **评审 B：P0 0 / P1 3**（第一轮的 6 条 P1 清零）。新 P1 都是文档：① 「缺编号补上就好」写得太宽——在 PDF 上第一轮缺**末尾**一段连续编号，多半是模型把内容往上挪了一行，补缺把错位补成完整结果；最终方案 9 起静默错位里 5 起走这条路，还有一个新方案比现状差的反例；② 「这类输入里现状每一遍都明说失败」把挑出来的几个输入说成了一整类；③ 几处新写的数字对不上（「9 起一起都没触发」「46 / 54」「Pro 的网页静默错位在 `en-rfc9110`」「这条路径出现过 3 次」「47–122 块」）。P2 4 条：PDF 上的证据集中在一篇论文；漂移在网页长英文段落上也出现过一次；Pro 的 PDF 区域并不是「0% 明说失败」；没做的几件事够不够。P3 7 条。

**怎么修的（第二轮）**：
- A 的 P2 / P3：补了 4 个 Rust 用例（不该等的时候不等、生产入口真等 1.5 秒、整块重发是同一条消息且带上下文、完整的宽松扫描回复不丢最后一个元素）和 1 个前端 / mock 用例（`parseDrop`）；评审 A 在克隆里复核：对应的变异都被杀掉。改了过期的注释与夹具 README，改准了端到端那句措辞。**没做**：调用处（需要 `AppHandle`，评审 A 也认为是预期中的残留）、阈值的行为级用例（现在靠合成数据 + MDN 真实片段守方向和检出、靠常量钉住守数值），都写进了已知限制。
- B 的三条 P1：逐条改文档（先说三件事、结论 1、结论 3、结论 6、已知限制、README），写明缺末尾编号的机制和数字、反例，以及没有采用「缺末尾编号就按可疑处理」的原因；数字按原始数据逐个改正。按评审 B 的要求补跑了**实验 4**——最终方案出过静默错位的 6 个 PDF 输入，现状 vs 最终各 10 遍（flash 批与 Pro，表 13）。**我第一次汇总这批数据时脚本读错了 Pro 的确认文件，得出「Pro 0 / 60、反例没有重现」，写进了文档；评审 B 第三轮发现了，改正后是：flash 批 2 / 60（3.3%）、Pro 11 / 60（18.3%）静默错位，反例重现（2 / 10）。**脚本现在遇到缺文件会直接报错，表 13 已放进本条。P2：写明证据集中在一篇论文、`en-hn-item` 的例子、Pro 的 PDF 区域提示条；新增 Pro 的粗检精确度（13 / 13）、表 5 的置换 p、表 12（现状失败率按拖法拆开）、表 13。**没做**：实验 2（一个没碰过的硬折行文本集：≥3 篇别的论文 + 单栏 PDF + RFC 纯文本 + 网页长评论串）——所以 PDF 的比率只在 ResNet 三页和 R2 的 4 篇论文上量到，文档里写明。

**第三轮**（只核对）：
- **评审 B：P0 0 / P1 3。** 第二轮的 3 条 P1：③（数字）清零，①（缺末尾编号的机制）机制本身清零，②（把挑出来的输入说成一整类）没改完。新的 3 条 P1：
  - **表 13 的 Pro 结论是我的脚本读错文件得出的**：`per-input10.mjs` 给 Pro 读 `audit/X10-pro.confirm2.jsonl`，而文件叫 `X10-v4-pro.confirm2.jsonl`，缺文件被当成空，Pro 的静默错位全算成 0。改对之后 Pro 是 11 / 60 遍静默错位，`resnet-p4:col` 的反例重现。他还给出了区间和检验，我重算了一遍，一致。
  - 第二轮的 P1-2 没改完：已知限制、表 11 表头、README 里还有「每一遍都明说」「大多数遍明说（30–39%）」的自相矛盾说法，还在引用与「不要引用任何一个数字」矛盾的 0–3.7% / 9.3%。
  - 「不采用缺末尾编号补救」的理由与数据不符：那几个网页例子都是没有第 5 条规则的 `id+ra`、不是最终方案；最终方案的网页数据里这个信号一次都没出现（2,282 个分块）；「补上最后一个就对了」不成立（补完后相邻两行串了、有一行译了两遍，只是不到 4 条）；「84%」算不出来（44 个里 34 个是 77%）。
  - 他的判断：不改代码可以接受，前提是文档把 Pro 的真实代价写清楚。P2：实验 2 对默认模型够了、对 Pro 不够，README 应明说「换用别的模型时 PDF 上的静默错位可能明显更高」。
- **怎么修的**：脚本改对（并让缺文件直接报错）后重算表 13，放进本条，所有受影响的句子（先说三件事 3、结论 3 的几条、已知限制、表 11 表头、README）按新数字重写；缺末尾编号那一条重写成「数据对它有利也有不利，没采用只因为没评测（尤其没在本地小模型上评测）」，并补上最终方案里的真实计数（只出现在 Pro 的 PDF 上：301 个分块里 25 个，13 个静默错位）；84% 改 77%；README 加了换模型的警告。**没有改代码**。
- **第四轮**（只核对）：评审 B：**P0 0 / P1 0**。第三轮的 3 条 P1 清零。新 P2 3 条：表 13 的 Fisher 检验没按输入聚类（改成「6 个输入里 5 个 Pro 更高、没有更低，按输入的精确检验 p = 0.063」，Fisher 只作参考）；已知限制里把两种口径的比率并成了一个范围（统一成请求口径，并把「普通样本」和「专门挑出来重跑」分开写）；「本地小模型常常漏掉末尾几条」没有数据（改成假设）。P3 3 条：两处把两种样本合成一个范围、一条论据放错了段、「缺文件报错」只改了一个脚本（其余脚本与 `report.mjs` 也改成缺文件直接报错，`R-chat` 没有需要二次确认的段，补了一个空的确认文件把「没有段」写明）——都改了。评审 A 在第二轮之后代码没有再动，P0 / P1 为 0。**两位评审：P0 / P1 均已清零。**

**已知限制**

- **只在 DeepSeek 的两个模型上验证，样本里一个模型占大头**：`deepseek-flash`（应用预设里的 `deepseek-chat` 是它的别名，评测里当成同一个模型的两批）和 `deepseek-v4-pro`（只测了确认集）。本机没有 Ollama、没有通义千问和 OpenRouter 的 Key，所以**本地小模型和其余 provider 没测**：模型不按编号格式回复时整次失败并写明「模型的回复读不出来」，不会退回按位置对齐；本地模型（不要 Key 的）一块一块发、不并行，也**没有测过它的速度**——按输出 token 估算整页要慢约 2 倍（每秒 30 个 token 的本地模型，75 块的整页从约 18 秒到约 40 秒），这是估算。
- **PDF 硬折行的英文文字里，译文可能错位到邻行而没有任何提示，而且比率因模型而异、差别很大**（结论 3、表 11、表 13）：模型会顺着句意把译文重新分配到各个断行上；现状下这类输入几乎每一遍都明说失败（英文 PDF 输入 × 三批共 72 个组合里，28 个每遍都失败、12 个有时失败、32 个从不失败），新方案大多数时候译成了、少数时候静默错位：确认集的全部 PDF 请求里 chat 批 1.8%（2 / 114）、flash 批 0%（0 / 114）、Pro 6.7%（7 / 105）；把出过问题的 6 个输入重跑 10 遍，同一模型 3.3%（区间 0.4–11.5%）、**Pro 18.3%（区间 9.5–30.4%；6 个输入里 5 个 Pro 更高、没有更低，按输入的精确检验 p = 0.063）**；换用别的模型时可能更高，没有数据。对齐粗检几乎抓不到这一类（只检出 20 起里的 3 起）。第 5 条规则把它压低了（表 6），没有根除；**根治要在 OCR 合并这一层让英文断行合成整段（合并判据不在这一步的范围）**。漂移不止出在 PDF 两栏：`en-pdf-attn-p1` 的摘要是单栏的，同样被确认错位；网页里侧栏或信息框与正文穿插的地方也可能有半行级的漂移（二次确认的提示词对这种情形偏宽松，所以数字是下限）。
- **PDF 上的证据集中在很少几篇论文**：确认集里英文 PDF 是 6 页（ResNet 3 页、Attention 3 页，`attn` 是单栏），最终方案的静默错位（第一次样本 9 起、重跑 10 遍的 13 起）全部出在 ResNet 的三页上；R2 是另外 4 篇论文（只用来探索第 5 条规则）。**没有做一个没碰过的硬折行文本集**（≥3 篇别的论文、单栏 PDF、RFC 纯文本、网页长评论串），所以 PDF 的静默错位比率不能当成一般比率引用。**（同一天后续：已经做了，见 「验证 · 2026-11-01 — 截屏翻译：『缺末尾编号就整块重发』的缓解没有采用……」；那里量到的比率与这里「只在 ResNet 几页上量到」的不同，以那里为准。）**
- **缺末尾编号这个信号没有利用**：它在 PDF 上很强（所有带编号方案里，第一轮缺末尾一段连续编号的 44 个 PDF 块有 34 个、77% 最终静默错位或被降级；最终方案里只出现在 Pro 的 PDF 上，25 个里 13 个静默错位），在网页上的更早变体里也出现过；怎么用它（带上下文整块重发？降级？）没有评测，没有在本地小模型上评测，是后续。**（同一天后续：整块重发 / 降级已在样本外的硬折行文本集上评测，没有采用，见 「验证 · 2026-11-01 — 截屏翻译：『缺末尾编号就整块重发』的缓解没有采用……」；本地小模型仍然没测。）**
- **选择集里一个 PDF 页都没有**：选方案、选分块、定粗检阈值时都没有 PDF 的数据；PDF 的数据来自 R2 和 C（探索 + 确认），而 R2 和 C 又用来选了第 5 条规则。
- **耗时**：小框多约 0.3 秒（1.4 → 1.6 秒；这 10 个区域是单栏 / 跨栏的框，没有 1–3 行的小选区），token 约 1.7–2.6 倍；整页更快（2.8 → 2.4 秒，p90 5.7 → 3.6 秒）。并发上限 4 个请求；评测脚本的分块请求不限并发，超过 120 块（5 块以上）的屏应用会比评测里慢一些。耗时是 `deepseek-chat` 一个模型、10 页 + 10 区域上测的。**没有在真实限流下测过「有的块被限流、别的成功时再问一次」的路径**（评测里一次都没走到，只有单测）；本地模型的串行路径没有这一步，冷启动超时的那一块不会补救。
- **端到端覆盖**：真二进制只走了本地模型的串行路径；云端 provider 的并行路径在真二进制上没有跑过（要跑得往钥匙串里写测试 Key，没有做；评审 A 建议的做法是给 debug 构建加开发开关让本地预设也走并行、给 mock 加一个回 429 的选项，也没有做），只有单测，以及 Rust 原生冒烟里用真实 HTTP 跑的 80 个并行请求（没有碰到限流）。`run_with_image` 里 `settle(...)`、`translate_blocks` 里 `delivery(...)` 的**调用处**需要 `AppHandle`，没有单测，只有真二进制端到端当间接证据；粗检的阈值数值靠常量钉住，行为级只守方向和检出。覆盖层的虚线下划线和提示条在 debug 构建的真窗口里看过一次，已安装的发布版（已装到本机）里没有拖框看过；**提示条压在选区底部，会盖住最下面一两块的译文**（原有位置，没动；点击 / Esc 关闭整个覆盖层）。
- **评审（审计、二次确认、边界连贯性）是同一个模型家族**（关思考），判定有噪声，第一遍审计的误报很多，所以只引用二次确认过的数字；二次确认对合成错位全部确认，对真实的「顺着句意」漂移的敏感度没有独立的真值可对（表 7 的精确度也是用这套评审核对的，且它的「真错位」只要求被核对的至多 14 块里至少 2 块不对应，比「静默错位」的 ≥4 连续宽松）。
- **样本小**：备用集 R 只有 10 页 + 30 区域，只能说方向一致；同一模型上中文页的降幅按页检验不显著；分块边界处带上下文的好处没有测出来（保留是因为代价小，不是数据证明的），分块对连贯性的影响没有测出来也没有排除；第 5 条规则的证据集中在 R2 的一篇论文（Adam）的两页上。
- **宽松解析的极端情形**：严格 JSON 失败时的逐元素扫描，在极端情形下可能把没译成的当成功（元素带多余字段又在别处坏了、译文里有没转义的 `{"i":N,"t":"` 而 N 恰好缺）；7 千多轮真实回复里没有见过，回复被截断时最后一个元素已经一律当没译成。
- 提示词的第 5 条出现在 `id2` 里，与老协议下试过的「必须恰好 N 条」「不要删减信息」是两回事（它说每个编号各译各的，不是凑条数）——但任何再往提示词里加完整性措辞的改动都要重新量一遍。

**回滚**：`git revert` 代码提交（一个）和文档提交（两个），无数据迁移；覆盖层和翻译都回到整屏一个字符串数组的老做法。**已经装到本机的应用不会跟着 `git revert` 回滚**：要退回旧协议，退出 SENSE 后 `rm -rf /Applications/SENSE.app && cp -R ~/cpcsoft/SENSE-app-backups/SENSE-before-numbered-protocol.app /Applications/SENSE.app && open /Applications/SENSE.app`（那份备份就是装之前的旧版，签名校验通过）。
### 新增 · 2026-10-31 — 自动更新（GitHub Release；Apple 芯片与 Intel 各一个包）

**起因**：负责人要求「软件在 GitHub 上有更新时，其他电脑上已安装的 SENSE 自动检索并自动升级到最新版本」。在这之前没有任何对外分发的形态（`MAINTENANCE_RULES §2`：对外分发不存在，D14 才做 DMG + 公证）。

**口径（负责人 2026-10-31 逐条确认，不是我猜的）**

| 问题 | 选定 |
|---|---|
| 新版本怎么发布 | 在维护者本机一条命令构建（`tools/release.sh`），沿用 `SENSE Dev` 自签名身份：升级前后签名身份不变，屏幕录制授权和钥匙串「始终允许」才不会在每次更新后掉光。**不用 GitHub Actions**——云端没有这个身份，要么把私钥导出来放进 Secrets，要么每次更新后授权都重置 |
| 其他电脑的芯片 | **有 Intel Mac**：两种芯片各出一个包，清单里 `darwin-aarch64`、`darwin-x86_64` 两项 |
| 下载好之后怎么生效 | 提示一键重启：后台下载并验签，窗口顶部出现「立即重启」，点了才替换并重启 |
| 更新签名密钥 | 原定负责人在终端面板里自己生成、自己设密码（私钥与密码不经过 AI）。**2026-11-01 改了**：终端面板没弹出来，负责人说「太麻烦了，不用密钥吧」。签名本身去不掉（见下面「2026-11-01 补充」），所以改由 AI 在本机免交互生成，**没设密码**；私钥内容仍不进聊天、日志和仓库。「无密码」是 AI 替他选的；**负责人随后（2026-11-01）明确回复「接受无密码」**：第一个 Release 发出去之前仍可以换成带密码的 |

**做了什么**

- **`src-tauri/src/updater.rs`（新增）**：官方 `tauri-plugin-updater` 2.14.1 的 Rust 侧封装。启动 30 秒后检查，之后每 6 小时一次（失败 30 分钟后重试；按挂钟时间算，合盖睡一夜醒来会立刻补查）→ 发现新版本就在后台下载并验签 → 安装包（已验签）留在内存里 → 用户点「立即重启」才替换 `.app`：插件解到同一个磁盘上的临时目录后用 `renamex_np(RENAME_SWAP)` 原子交换，中途失败会还原，没有写权限才弹管理员授权；之后等旧进程退出，再用系统的 `open -n` 拉起新的，并确认新进程真的起来了、没起来最多重试 3 次（不用 `AppHandle::restart`：它先拉起子进程再退出，新进程注册全局快捷键时旧的还占着，会注册失败；一定要 `-n`：旧进程刚退出时 LaunchServices 往往还当它在运行，普通 `open` 会去「激活已有实例」而不是启动新的——装在 `/Applications` 里实测撞上过，见下面「验证」）。
  - 四个命令 `update_status` / `update_check_now` / `update_restart` / `set_auto_update`，都只认主窗口；**WebView 没有任何 `updater:*` 权限**（capabilities 一行没改），检查、下载、验签、替换全在 Rust 里——和「前端不碰网络、不握签名材料」同一条线，CSP 也不用动。
  - 状态用「忙碌项 + 已就绪版本」推导：已下载好的版本在后台复查时横幅不会闪掉；已下载、但清单里已经没有了（发布者撤回）的版本会被丢掉，不会装一个被撤回的版本。
  - 开发版、不是从 `.app` 里跑的、从下载目录或磁盘映像里直接打开的（App Translocation）一律拒绝更新并在设置页写明原因：插件会把「可执行文件所在的整个目录」换掉，开发目录会被毁；新电脑上第一次从下载目录直接打开是最常见的踩法。
  - 设置文件多两个字段：`auto_update`（开关，缺省开）和 `last_update`（最近一次更新的 `{from, to, at}`，装好、重启前写下，设置页据此显示「最近一次更新」）。
- **安全**：minisign 签名，公钥写在 `tauri.conf.json` 的 `plugins.updater.pubkey`；开 `requireSignedVersion`，**版本号绑进签名**——被篡改的清单没法把「新版本号」配上一个旧安装包（回滚攻击）；只升不降；端点只接受 HTTPS；校验不过一律丢弃，错误文案都写明「没有装任何东西」。
- **前端**：窗口顶部的更新横幅，**画什么完全由 Rust 发来的状态决定**（`bannerModel`，不依赖命令的返回值：事件和命令返回谁先到没有保证）——「新版本 vX 已下载好。点「立即重启」完成更新（约 2 秒，会中断正在进行的翻译）；自己退出再打开不会更新」（更新包只在内存里，自己退出再打开只会重新下载）/ 「正在安装 vX…」（留着、按钮置灰：弹管理员授权的那几秒窗口里不能什么提示都没有）/ 「更新需要你处理」（安装或重启没成、而且包已经不能再试：旧版本没放回原位、或新版本装好了却没能自己重新打开；原因直接摆在主界面，只有「知道了」）。这一档是**锁存**的：从「正在安装」直接落到这种失败的那一刻记下来，之后后台检查把状态里的错误清掉或覆盖都不影响它，点「知道了」或开始下一次安装才放掉——否则窗口在弹管理员授权时失焦被藏起来，用户回来时这句要紧的话可能已经被下一次检查顺手抹掉了。「稍后」收起的是「这一版 + 当时的错误」：窗口再被呼出（拿到焦点）时再出现，出了更新的版本、出了新的错误也会再出现，带着错误时同样收得起来。设置页「更新」卡片：当前版本、状态、检查更新、立即重启并更新、自动检查开关（名字固定，状态用 `aria-checked`，旁边的「开 / 关」小药丸给眼睛看）、最近一次更新（只在它确实是当前这一版时显示）、更新说明（纯文本，Rust 侧截到 600 字符）；状态一直取不到（多半是前后端版本对不上）时写明「没能读到更新状态：…」，而不是整块消失。`lib/updateStatus.ts` 是状态的 zod 契约，与 Rust 共用 `updateStatus.fixture.json`，`ipcUpdate.test.ts` 再对拍 Rust 源码里的命令名、参数名、事件名、`UpdateStatus` / `LastUpdate` 字段、`Phase` / `ErrorKind` 变体——哪边改了哪边的测试红。
- **发布工具**：`tools/release.sh`——开头就核对：版本号在 `tauri.conf.json` / `Cargo.toml` / `Cargo.lock` / `package.json` 四处一致、更新相关的安全开关没被关（`requireSignedVersion`、不开明文 http、端点指向本仓库）、更新私钥权限是 600 且和配置里的公钥一致、`SENSE Dev` 证书的 SHA-1 指纹对得上（同名的另一张证书不算）；`--publish` 的前提（`origin` 就是本仓库、`gh` 已登录、HEAD 已在 `origin/main`、这个版本没发过、更新说明文件在）**在构建之前**查，不等构建了十分钟才发现。然后跑测试（`--locked`）→ 两种芯片各构建一次（`--locked`；核对芯片、OCR 辅助程序最低系统版本、**主程序里确实带着配置里的更新公钥**）→ 用钉住的指纹签名（与 `install-app.sh` 同一种签法，签完核对指定要求里的证书指纹）→ 打 `.app.tar.gz`，用 python `tarfile` 审一遍原始成员（没有 `._` 附属文件、没有路径穿越、顶层是 `SENSE.app`、该有的文件都在）并解包回来再验一次签名 → 用更新私钥签名并绑定版本号 → 生成 `latest.json` 并核对 → **用应用里写死的公钥给两个包真的验一次签**；**默认不上传任何东西**，`--publish` 还要输入 `yes`（确认之后再核对一次工作区，Release 的标签钉在构建时的那个提交，不是「此刻的 HEAD」）；发布后把线上的 `latest.json` 和它指向的两个安装包下载回来，再用同一把公钥验一遍。`tools/update-manifest.mjs`（`build` / `check` / `verify`）：清单核对比应用的解析更严（地址必须**恰好**是这个版本的 Release 里这一种芯片的 `SENSE_<版本>_<aarch64|x64>.app.tar.gz`；签名里被签名覆盖的 `file:` 和 `version:` 都要对上；`pub_date` 必须是 RFC 3339），验签用 `node:crypto` 实现 minisign 的两步校验（文件签名 + 对注释的全局签名），有单测，样本是 `tauri signer sign` 用一次性测试密钥真签出来的、带着被签的字节。
- **OCR 辅助程序的最低系统版本 26 → 13（支持 Intel 时顺带发现的问题）**：`build.rs` 以前不给 `swiftc` 写 `-target`，编出来的下限是**本机**的 macOS 26——装进别的电脑，系统比 26 旧就跑不起来，也编不出 Intel 的版本。现在按 cargo 的目标芯片、macOS 13（Vision 的中文识别从 13 起才有）下限编译，配方记在产物旁边隐藏的 `.sense-ocr-<target>.recipe` 里，旧产物（下限 26）会被重编。`capture.rs` 在开发目录里挑辅助程序时，先认和当前进程同芯片的那份（`pick_dev_sidecar`，有测试）：两种芯片的产物会同时留在 `binaries/` 里，以前按 `read_dir` 的顺序挑，在 Apple 芯片上可能挑到 Intel 那份。
- 体积：`SENSE.app` 9.31 MiB → 10.09 MiB（+0.78 MiB）；更新包 `.app.tar.gz` 5.2 MB（Apple 芯片）/ 5.8 MB（Intel）。
- 依赖与配置：`Cargo.toml` 加 `tauri-plugin-updater`（以及只给测试用的 `base64`、`minisign-verify`，都已在更新插件的依赖树里）；`tauri.conf.json` 加 `plugins.updater`。开发开关 `SENSE_DEV_UPDATE=1` / `SENSE_DEV_UPDATE_RESTART=1`，只在 debug 构建里生效，用来无人值守地验证整条链（见 `sense/README.md`）。

**2026-11-01 补充（负责人看完上一版汇报后的三条意见：「密钥太麻烦，不用密钥吧」「为什么要走系统代理？我填的是 DeepSeek 的 Key，不需要走代理」「测试好了提交 PR 即可」）**

- **签名密钥：去不掉，但不用你动手了。** Tauri 的更新器对每个包强制验签，没有签名，谁拿到 GitHub 账号（或劫持下载）就能给所有装了的电脑推一个假更新，这一道不能拿掉。麻烦的只是「在终端面板里输密码」那一步（面板没弹出来，你也没法输），所以改成我在本机免交互生成：`tauri signer generate --ci -p ""`——**没设密码**，私钥写在 `~/.tauri/sense-updater.key`（权限 600，目录 700），内容没有出现在聊天、日志和仓库里（命令输出只摘了路径行）。生成之前先关掉了那个停在 `Password:` 的终端标签，免得它事后把新密钥覆盖掉。
  - **「无密码」是我对「太麻烦了，不用密钥吧」的解读，没有等你回复就做了；你随后明确回复「接受无密码」，这一条已定。** 公钥要随第一个 Release 发出去才算定下来，在那之前仍可以换成带密码的（重新生成、把新公钥填进 `tauri.conf.json`、重跑测试，几分钟的事）。
  - 防误提交：`sense/.gitignore` 加了 `*.key`、`sense-updater*`；`release.sh` 拒绝放在仓库目录里的私钥路径，`--publish` 必须在交互式终端里运行；`AGENTS.md` 加了一条：AI 代理不得读取、打印、复制私钥，签名只经 `tools/release.sh`。
  - 公钥（`.pub` 的内容，密钥 ID `3A956737A622F6D6`）已原样写进 `tauri.conf.json`，与 `.pub` 文件逐字节一致；`cargo test` 里「公钥必须是真的 minisign 公钥」那条由红转绿。
  - 配对检验：用新私钥给一个探针文件签名（`--app-version 0.1.0`），再用 `update-manifest.mjs` 的 `verifyMinisign` 对着 `tauri.conf.json` 里的公钥验——通过，且被签名覆盖的版本号是 0.1.0；改一个字节就验不过。`release.sh` 开头还会再比对一次公钥，并给每个包真的验一次签。
  - **你要做的一件事：备份 `~/.tauri/sense-updater.key` 和 `sense-updater.key.pub` 两个文件**（密码管理器 / 加密备份盘，别进仓库、别贴进聊天；`.pub` 丢了可以把 `tauri.conf.json` 里的 pubkey 原样写成它，`release.sh` 没有它会直接失败）。没有密码，谁读到这个文件谁就能签；他还得能控制更新端点（GitHub 上的 Release 或下载链路），才能给所有装机推更新。丢了，已装的机器再也收不到更新，只能手动重装。
- **更新器不再读 macOS 系统代理（模型请求的代理行为恢复成加更新器之前的样子）。** 这不是有意的设计：`tauri-plugin-updater` 的默认特性是 `rustls-tls` + `system-proxy` + `zip`，其中 `system-proxy` 打开 `reqwest` 的系统代理支持；Cargo 会把同一个 crate 的特性合并，而应用里所有 HTTP 请求（包括查词、截屏翻译）共用这一份 `reqwest`，所以模型请求也会改读「系统设置 → 网络 → 代理」。应用自己的 `reqwest` 依赖原本没开它，模型请求一直只认环境变量里的代理（从访达打开的应用没有，等于直连）。上一版我把这一条标成「等负责人决定」，没有替你选；你说直连 DeepSeek 不需要代理，就直接关掉了：`default-features = false, features = ["rustls-tls", "zip"]`。
  - 证据：`cargo tree -e features -i reqwest` 改前显示 `system-proxy` 只由 `tauri-plugin-updater feature "system-proxy"` 打开，改后没有任何一项；`Cargo.lock` 里的 `system-configuration` / `system-configuration-sys` 随之消失（相对基点，锁文件只多出更新插件自己的那批包：`filetime`、`minisign-verify`、`nix`、`objc2-osa-kit`、`osakit`、`tar`、`tauri-plugin-updater`、`typed-path`、`xattr`、`zip`）。
  - 二进制层的证据：`otool -L` 看，改前的两个 release 构建（aarch64、x86_64）和 debug 构建都链接 `SystemConfiguration.framework`，现在这次 release 构建不链接，与别的会话刚装在 `/Applications` 里的、没有更新器的版本一致；与它相比只多了一个 `OSAKit.framework`（更新插件弹管理员授权用）。
  - 守卫：Rust 用例 `updater_plugin_does_not_turn_on_the_system_proxy`——更新插件那一行必须 `default-features = false` 且不含 `system-proxy`（单行写法；去掉行尾注释、不在乎空格，认不出来就报错，`the_updater_dependency_check_reads_the_line_the_way_cargo_does` 喂了 7 种写法），并且 `Cargo.lock` 里不能出现 `system-configuration`（含 `-sys`；别的依赖把它重新打开，上一条查不出来）。**变异检验**各注入一次：把更新插件写回默认特性、更新插件那行不动而改在应用自己的 `reqwest` 上打开 `system-proxy`（两条断言各变红）；判断函数里去掉注释剥离、去掉 `system-proxy` 的检查（各让一种写法变红）。还原后与改前逐字节一致，用例转绿。
  - 与加更新器之前**不完全相同**的一点（评审员指出）：插件在第一次检查时，如果进程里还没有默认的 TLS 加密后端，会把 `ring` 装成默认，而 `reqwest` 建客户端时优先用进程默认的。模型客户端通常在启动预热时（`lib.rs` 的 `setup`，早于启动 30 秒后的第一次检查）就建好了，用的仍是 aws-lc-rs；预热没跑成（还没配 provider）时它建得更晚，会用 ring。两者功能等价，只是加密库不同，没有 panic 风险（依赖 rustls 的只有 `reqwest` 和插件，都显式传 provider）。
  - 报错措辞跟着改：「连不上 GitHub（网络不通；注意：更新检查不读系统代理）」，不再让从访达打开、没有环境变量的用户去「配代理」；`lib.rs` 里两处旧注释（「绕开系统代理」「远端才走系统代理」，指的其实是环境变量里的代理）同步改写。
  - 代价：更新器也不读系统代理了，见下面「已知限制」。
- **PR**：经负责人单次授权推送分支并开 PR；**没有创建 Release**（`release.sh --publish` 另需授权）。

**为什么这样取舍**

- **两个包，不做 universal**：每台电脑只下 5–6 MB（国内直连 GitHub 本来就慢）；OCR 辅助程序按目标芯片编译，universal 还得额外 `lipo` 并改 sidecar 的命名。代价是第一次安装要选对芯片的包（选错了：Intel 机器打不开 Apple 芯片的包，系统有明确提示；Apple 芯片机器能靠 Rosetta 跑 Intel 的包，但之后一直走 `darwin-x86_64`，慢一点）。
- **点一下才重启，不在后台自己重启**：窗口启动即显示（`visible: true`），后台重启会把新窗口弹到你正在打字的地方、抢走焦点；失焦会隐藏窗口，而长文翻译在窗口藏着时还在跑，重启就丢了。要做成「空闲时自动重启」还得有一个「有没有事情在跑」的全局登记（现在没有，各命令只有各自的请求编号），不在这次范围。
- **没做「退出时自动安装」**（Sparkle 式）：负责人选的是横幅；它是一个独立的、可以以后加的功能。
- **`SENSE Dev` 签名在打包之前**：包里的 `.app` 就是最终签好名的那份，更新装上去后签名身份不变；用 Tauri 自带的 `createUpdaterArtifacts` 的话，tarball 是在我们重签之前打的，装上去就成了 ad-hoc，每次更新都会掉授权。

**怎么验证的**

- **单测**：前端 499 个（原 325）、Rust 214 个（原 176；其中 1 个是「`tauri.conf.json` 里的公钥必须是合法的 minisign 公钥」——占位值提交就会变红，填上真公钥后转绿；2 个是「更新插件不打开系统代理」的守卫：判断函数的 7 种写法、依赖图）；`npm run typecheck`、`npm run build` 通过。**变异检验**：前端 43 个（hooks 状态逻辑与 effect 依赖、文案、横幅取舍与锁存、接线、契约）、清单 / 验签工具 21 个、发布脚本的静态把关 15 个、Rust 新增的纯函数 7 个，把修法改回去、对应的测试都变红；重启脚本里「路径走环境变量而不是 `awk -v`」也单独做过。新增的守卫：脚本里 `$变量` 后面不能直接跟中文（bash 3.2 在没设语言环境时会当成变量名的一部分，`set -u` 下报 unbound variable，这个仓库已经踩过两次，这次在 `release.sh` 里又出现了 12 处，其中不少藏在「只有失败时才执行」的报错字符串里；已全改成 `${VAR}` 并加了测试）。
- **构建与打包**（`release.sh` 的演练模式：一次性测试密钥 + 测试标识 `com.sense.e2etest`，v0.1.0 / v0.1.1 × 两种芯片共 4 个包）：脚本自带的检查全过——芯片对（arm64 / x86_64）、OCR 辅助程序最低 macOS 13.0、解包回来 `codesign --verify --deep --strict` 通过、清单核对通过（两种芯片都在、地址指向这个版本的 Release、签名绑的版本号与清单一致）；tar 里 0 个 `._` 文件；包 5.2 MB（arm64）/ 5.8 MB（x64）；签名身份 `SENSE Dev`，指定要求是 `identifier … and certificate leaf = H"9f6c3a9c…"`（证书哈希，跨版本稳定）。**评审加固之后在最终代码上又完整跑了两遍**（v0.1.0 / v0.1.1 × 两种芯片 4 个包）：新增的检查都过——主程序里带着配置里的更新公钥（只查公钥：x86_64 的编译器会把几十字节内的字符串字面量拆成立即数写进代码，更新地址搜不到整串，所以地址检查去掉了）、按指纹签名并核对指定要求、python 审包内原始成员、`verify` 用应用里的公钥给两个包验签；`--locked` 经 `npm run tauri build -- … -- --locked` 确实传到了 cargo（故意让 `Cargo.lock` 与 `Cargo.toml` 不同步，cargo 报「cannot update the lock file … because --locked was passed」）。7 种快速失败路径各自给出预期报错（演练开关与 `--publish` 互斥、说明文件不存在、私钥权限 644、证书指纹对不上、公钥对不上、非演练模式脏工作区、非演练模式缺私钥）。**发布段**（`gh release create` 及之后，没法真跑）用假 `gh` / `curl` 演练了 6 种：正常（回读清单、把两个包下载回来验签通过）、确认答 no、标准输入被关掉（都不上传）、这个版本已发布过（拒绝）、`gh release create` 中途失败（提示去看草稿并给出撤回命令）、线上的包被改动（重试 5 次后报错并给出 `gh release delete` 撤回命令）；真的 `gh release create` 与 CDN 重定向下载仍没验过。
- **反例**（release 版 v0.1.0，对着本机假发布源，每项重新启动一次、等第一次后台检查；每一项的日志和假服务器收到的请求都留了）：

  | 场景 | 结果 |
  |---|---|
  | 正常（v0.1.1，两种芯片的包都在） | 只下本机芯片那一个（5.2 MB），验过签，停在「已下载并验过签，等用户重启」 |
  | 安装包被改了一个字节（签名还是原来的） | 拒收：「更新包的签名校验没通过，已丢弃，没有装任何东西」 |
  | 清单把版本号写成 0.1.2，包和签名是 0.1.1 的（回滚 / 篡改清单） | 拒收：「更新包签名的版本（0.1.1）和清单写的版本（0.1.2）对不上…」 |
  | 包是真的，签名是另一把密钥签的 | 拒收（签名校验没通过） |
  | 签名里没绑版本号（签的时候漏了 `--app-version`） | 拒收：「更新包的签名没有绑定版本号…」 |
  | 清单里没有本机芯片的包 | 「最新发布里没有适配这台电脑的安装包（darwin-aarch64-app、darwin-aarch64）」 |
  | 清单版本 = 当前版本 / 比当前还低（0.0.9） | 「已是最新」，不降级 |
  | 拿到的是错误页（不是 JSON） | 旧构建说成「网络出错」，不准确，已改成「更新清单的内容不对（不是合法的 JSON，可能拿到了一个错误页）」，新构建复测通过 |
  | 清单有了、包没传上去（404） | 「下载失败：Download request failed with status: 404 Not Found」 |
  | 没有任何发布（清单 404） | 「取不到更新清单（GitHub 上还没有发布版本，或者网络不通）」，后台检查不弹任何提示 |

- **整条链**（debug 版打成 `.app`，带 `SENSE_DEV_UPDATE` + `SENSE_DEV_UPDATE_RESTART`，对着本机假发布源，v0.1.0 → v0.1.1）：**arm64 与 x86_64（本机 Rosetta）各一次，都通**——旧进程自己发现、下载（只请求了 `latest.json` 和本机芯片的那一个包）、验签、安装、重启；旧进程退出、新进程起来；磁盘上的二进制与新包里的**逐字节一致**（sha256 对得上）；Info.plist 版本 0.1.1；`codesign --verify --deep --strict` 通过且指定要求（证书哈希）不变；`Applications` 里没有留下 `SENSE (previous version).app`；系统临时目录里没有遗留的 `tauri_*`；设置里写入了 `last_update = {from: 0.1.0, to: 0.1.1}`。x86_64 的那次取的是清单里 `darwin-x86_64` 的那一项（`…_x64.app.tar.gz`），没有误下 Apple 芯片的包。**评审修完之后在最终代码上复验**：`/Applications` 里连跑 3 次 **3 / 3**（新进程 pid 55186 / 56910 / 58606）、x86_64（Rosetta）1 次（新进程 pid 60915）、临时目录 arm64 1 次（新进程 pid 63031），每次都是替换成功（磁盘上的二进制与新包逐字节一致）、`codesign --verify --deep --strict` 通过、`last_update` 写入。（这是修下面那个问题之前、用普通 `open` 重启的结果：）新进程的窗口一开始是隐藏的（脚本启动的应用不在前台，应用既有的「失焦隐藏」），对它再 `open` 一次（等价点 Dock 图标，走 `Reopen`）之后主窗口 960×900 上屏，截图里界面完整、快捷键提示读到的是同一份配置。
- **装在 `/Applications` 里时跑出一个真问题（临时目录里碰不到）**：整条链在临时目录里跑通之后，我把 debug 版 v0.1.0 放进 `/Applications/SENSE-E2E-Test.app`（独一无二的名字和标识，不碰真的 SENSE）再跑一次：替换本身成功（二进制逐字节一致、验签通过、无遗留），但**新进程没有起来**。系统日志里，`open` 打出 `LAUNCH: Asking CSUI to launch 0 items`（要启动的东西是 0 个），同一毫秒 LaunchServices 还在为**已经退出的旧进程**解析进程句柄——它当时还当 SENSE 在运行，普通 `open` 去「激活已有实例」而不是启动新的。这是概率性竞态：临时目录里 2 次碰巧没撞上，`/Applications` 里 1 次撞上，手动 kill 旧进程的模拟 6 次都没复现。**修法**：`open -n`（无论如何启动新实例）+ 确认新进程真的起来了，没起来最多重试 3 次；判断用 `ps` 里命令行**以该 `.app/Contents/MacOS/` 开头**的进程（`ps | grep` 会匹配到自己，只有真正的应用进程是以路径开头的），检测片段单独验过：带空格和括号的路径、不自匹配、别的路径与路径前缀不误报、进程结束后不误报。修后在 `/Applications` 里连跑 3 次 **3 / 3** 通（新进程 pid 5952 / 8449 / 10149，替换成功、验签通过、`/Applications` 里无遗留），临时目录里的 arm64、Intel(Rosetta) 各复跑一次也都通；这一次新进程的主窗口直接 `onscreen=true`（`-n` 把新应用正确激活了，用户点「立即重启」后会看到更新后的窗口自己出现）。同时确认了：macOS 的「App 管理」保护没有拦截一个自签名应用替换自己在 `/Applications` 里的 `.app`（没有弹窗卡住）。
- **前端界面**（内置浏览器里跑真实构建出来的前端，Rust 一侧由 IPC 垫片按命令语义模拟）：设置页卡片的各个状态（已是最新、检查中、下载中 20% · 1.0 MB / 5.0 MB、已就绪、检查失败、不能更新）；横幅出现、「稍后」收起、窗口再次拿到焦点时再出现；装失败（模拟取消管理员授权）时原因摆在横幅里、两个按钮恢复可点；放大到 160%、窗口最窄 760 时横幅折成两行、没有横向溢出。**这一轮看出 4 个真问题，已修**：①点了「立即重启」后横幅整个消失（`showBanner` 只认「已就绪」，「安装中」不画，我设计的「正在安装…」按钮永远显示不出来；弹管理员授权的那几秒窗口里什么提示都没有）；②命令返回的错误和 Rust 写进状态的 `last_error` 是同一句，卡片里显示两遍；③失败原因一直挂着，直到下次点按钮；④「不能更新」时还显示「下载好后等你点立即重启」那段固定说明。**评审后重写前端，又按状态逐个过了一遍**（同样是内置浏览器 + 垫片）：检查中 / 下载中（40% · 2.0 MB / 5.0 MB）/ 已就绪；「稍后」收起、失焦不回来、重新拿到焦点才回来；点「立即重启」后横幅留着、只剩一个置灰的「正在安装…」，设置页的「检查更新」仍写「检查更新」、旧错误不挂着；可重试的失败（取消授权）横幅带回原因，带着错误也能「稍后」；不可重试的失败（**第二轮评审后改成锁存**）横幅「更新需要你处理 / 知道了」，后台检查成功（状态里的错误清了）或失败（被检查类错误覆盖）横幅都还在，点「知道了」才放掉，再呼出窗口也不回来；检查失败（「之后会自动重试」）、自动检查关着（「自动检查已关闭，需要时再点「检查更新」」）、开关写失败（红字只在设置页）、状态取不到（「没能读到更新状态」）、坏事件载荷（`console.error` 一行，重新取一次，卡片不消失），都符合预期；真实的 WKWebView 窗口里只截图看过横幅（见下一条）。
- **正式模式演练（真私钥 + 真公钥，2026-11-01，最终代码 `58128d2`）**：`TAURI_SIGNING_PRIVATE_KEY_PASSWORD= ./tools/release.sh`（不加 `--publish`，只构建、不上传）一次跑通，exit 0：typecheck、前端 499、`cargo test --locked` 214 通过；aarch64、x86_64 各构建一次（`--locked`）；`SENSE Dev` 按指纹签名；用更新私钥签名并绑定版本 0.1.0；`latest.json` 核对通过（两种芯片、地址与文件名对得上、签名绑的版本对得上）；**用应用里写死的真公钥给两个包验签通过**（文件内容、版本号、文件名都被确认）；包 5.2 MB（Apple 芯片）/ 5.8 MB（Intel）。产物已移出仓库，没有上传任何东西。`release.sh` 守卫的 4 项演练：管道喂 `yes` 去 `--publish` → 「必须在交互式终端里运行」；pty 里跑 `--publish` → 越过这关，停在「HEAD 还不在 origin/main」，不构建、不发布；私钥路径在仓库目录里 → 拒绝，`.gitignore` 兜住两个假文件、工作区保持干净；真私钥、不给密码变量、标准输入关掉 → 通过公钥一致 / 权限 600 / 不在仓库里等全部私钥检查，停在「不是交互终端：请用环境变量…」。
- **真窗口（WKWebView）里的横幅**：debug 版 v0.1.0（`SENSE_DEV_UPDATE=1`，不带自动重启）对着本机假发布源，30 秒后自己发现 v0.1.1、下载、验签，停在「已下载好」；对它再 `open` 一次让主窗口上屏（960×900），用 `screencapture -l` 截这个窗口：查词页顶部出现横幅「新版本 v0.1.1 已下载好。点「立即重启」完成更新（约 2 秒，会中断正在进行的翻译）；自己退出再打开不会更新」，下面是「立即重启」（橙色）和「稍后」两个按钮，占两行、没有溢出，不挤查词输入框。状态是 Rust 真实发来的事件，不是垫片。**没有点任何东西**（桌面控制被拒绝），所以真窗口里的「稍后」、焦点事件、点「立即重启」之后的横幅仍只在浏览器 + 垫片里和 debug 版开关里验过。
- **真实端点**：用保留正式 https 端点（只换测试公钥和测试标识）的 release 版直接连真实的 `github.com`：HTTPS（rustls + ring）、DNS 都通，拿到 404，译成「取不到更新清单（GitHub 上还没有发布版本…）」，措辞与「连不上 / 超时」不同；`curl` 对同一个地址的结果一致（HTTP 404）。
- **OCR 辅助程序下限降到 13 没改变识别结果**：12 张夹具上，arm64 的新产物（下限 13）与已安装版本里的旧产物（下限 26）逐字段完全一致；`--selftest` 通过；仓库里 8 个要用真 Vision 的 Rust 用例都过。x86_64 在 Rosetta 下：12 张里 8 张一致或只差 ≤0.5px，4 张（图标 / emoji / 星级这类装饰字形）读法不同、框最多差 2px——这是 Vision 在 Rosetta 下走另一条计算路径，不是编译参数引起的，普通文字行完全一致。

**对抗评审（两位独立评审员，各在隔离副本里复现；P0 / P1 清零后才提交）**

A 评 Rust 状态机、构建与发布工具链，B 评前端、前后端契约与测试质量，互相看不到对方的结论。第一轮：A 的 P0 / P1 = 0，P2 10 条、P3 十余条；B 的 P0 = 0、P1 2 条、P2 6 条、P3 14 条。逐条处理（改完后我对着每个修法做过变异检验：把修法改回去，对应的测试必须红）：

| 评审 | 问题 | 处理 |
|---|---|---|
| B P1-1 | 装 / 重启失败而且包不能再试（旧版本没放回原位、新版本装好了却没拉起来）时，状态回到空闲，顶部横幅整块消失，错误只留在设置页，还挂在「检查更新没成功」下面 | 状态里加 `error_kind`（`check` / `install`，只加字段不改名）；横幅改成完全由状态决定，新增「失败」一档，原因直接摆在主界面。夹具 `failed_install` / `ready_install_failed`，Rust 与前端共用 |
| B P1-2、P2-3 | 「之后会自动重试」无条件显示——自动检查关着、或者安装类失败，都不会重试；标题「检查更新没成功」被用在下载 / 安装 / 重启的所有失败上 | 标题改成中性的「更新没成功」；重试的话只在真会重试时才说（检查类失败 + 自动检查开着），其余如实说「自动检查已关闭，需要时再点「检查更新」」或什么都不许诺 |
| B P2-1 | 「稍后」遇到错误是死按钮；命令失败的原因不分来源，开关写设置失败也会冒到「新版本已下载好」横幅下面 | 收起记「这一版 + 当时的错误」，带着错误也收得起来，出了新的错误会再出现；命令失败的原因带来源（检查 / 重启 / 开关），横幅只认重启，「稍后」顺手撤掉它 |
| B P2-2 | 按钮「正在安装…」对任何命令在途都成立（已就绪时点一下「检查更新」，顶部写着「已下载好」，按钮却写「正在安装…」） | 只有真的在安装才这么写，其余命令在途写「请稍候…」；设置页「检查中…」同理，只在真的在检查时才说 |
| B P2-4 | 取状态失败、事件载荷坏了（比如以后 Rust 加了前端不认识的阶段）被静默吞掉，整块更新界面消失，没有日志 | 坏载荷打 `console.error` 并重新取一次；取不到就在设置页写明「没能读到更新状态：…」 |
| B P2-5、P2-6 | hook 胶水、IPC 接线、App / 设置页挂载没有测试；Rust 新增阶段变体，两边测试都不红 | 手写一个最小 hooks 运行时（项目是 node 环境、没有 DOM），跑真实的 `useUpdate` / `UpdateBanner`；`ipcUpdate.test.ts` 对拍 Rust 源码；见「怎么验证的」 |
| B P3（14 条） | 「先订阅再取」只是发起顺序；忙的时候仍挂着上次的红字；`formatBytes(1048575)` 显示「1024 KB」；最近一次更新与当前版本对不上也照显（手动降级后会写「→ 0.1.0」而当前是 0.0.9）；开关的无障碍名字随状态变；横幅整块条件渲染（读屏不播报）；时区、文案里的数字与 Rust 常量没有联动；`shellScripts` 的脚本清单是手写的 | 全改：订阅生效之后才取状态；忙的阶段不显示旧错误；先四舍五入再换档；`last_update.to` 等于当前版本才显示；开关名字固定；横幅外层的 `role="status"` 一直在；用 `vi.stubEnv("TZ")` 在三个时区断言；「半分钟 / 6 小时」直接从 Rust 源码里读常量对拍；脚本清单用 glob |
| A P2-1 | 脚本宣称的「和私钥配对」其实没做（只比了 `.pub` 的文本），发布后只回读 `latest.json`，不下载安装包 | `update-manifest.mjs verify`：用应用里写死的公钥给每个包真的验一次签，并核对被签名覆盖的版本号和文件名；构建后检查主程序里带着这把公钥（更新地址查不了：x86_64 的编译器会把几十字节内的字符串字面量拆成立即数写进代码，搜不到整串；地址靠发布前核对配置文件里的端点来守）；发布后把线上的两个包下载回来再验。`tauri.conf.json` 里的 `requireSignedVersion` / `dangerousInsecureTransportProtocol` / 端点也在发布前核对 |
| A P2-2 | `._` 检查在 macOS 上永远不会触发（bsdtar 的 `tar -t` 会把 AppleDouble 条目合并掉） | 改用 python `tarfile` 看原始成员名；顺带查路径穿越、链接指到包外、顶层不是 `SENSE.app`、缺主程序 / OCR 辅助程序 / `Info.plist` |
| A P2-3 | 清单核对比应用宽松：两个平台的地址互换、`pub_date` 写成「2026-11-01」、地址里带 `../..` 都能通过（后两者会让所有客户端的检查失败或指到别的仓库） | 严格版本，见「发布工具」。**顺带发现**：旧的测试样本里有一条「真签名」其实被我抄漏了一个字符，宽松的解析认得、严格的认不得——全部换成重新签出来的真向量 |
| A P2-4 | 加更新插件悄悄改变了模型请求的代理行为 | **已改（2026-11-01）**：第一版没改、如实写明并等负责人决定；负责人问「为什么要走系统代理」、说直连 DeepSeek 不需要代理，于是更新插件改成 `default-features = false`，不再打开 `system-proxy`，加了守卫用例并做了变异检验；见上面「2026-11-01 补充」 |
| A P2-5 | 永久性失败（签名对不上、公钥错）每 30 分钟整包重下一次，一天 48 次 ≈ 250 MB | 验签失败这类「发布出了问题」的失败退避到下一个 6 小时；网络类失败仍是 30 分钟。残留：最坏每天 4 次 × 5–6 MB |
| A P2-6 | 版本号同步漏了 `Cargo.lock`、构建没用 `--locked`；工作区干净只在开头查一次，发布前提在构建之后才查 | 四处版本一致才放行；`cargo test --locked`、`tauri build -- --locked`；每个包构建后、发布前各再查一次工作区和 HEAD；发布前提挪到构建之前；`--notes-file` 的相对路径按用户当前目录算（以前相对 `sense/`，到构建完才读） |
| A P2-7 | 已就绪版本的更新说明会被「下载失败的更高版本」的说明顶掉（0.1.1 的「立即重启」配着 0.1.2 的说明） | 说明跟着阶段走（`download_notes` / `ready_notes`），失败不覆盖，有测试 |
| A P2-8 | 安装失败的几条文案对不上插件的真实行为：macOS 上插件把取消授权、脚本失败、真没权限都报成同一个 `PermissionDenied`；重复点按钮时回话说错了原因 | 文案如实说「可能是你取消了管理员授权，也可能是当前账户没有权限」；重复点时分清「正在下载」「正在安装」「正在检查」 |
| A P2-10 | 重启脚本：路径里带 `\` 时 `awk -v` 会解释转义、检测永远匹配不上，开 3 个实例；旧进程卡住时可能两个实例并存；`sense-ocr` 子进程被当成应用起来了；三次都没起来时静默退出 | 路径走环境变量；旧进程没退出就不开新的；`sense-ocr` 不算；三次都没起来写一行到 `~/Library/Logs/SENSE-update.log`；6 个用假 `open` 的测试，其中改回 `awk -v` 会红（变异检验） |
| A P3 | 下载地址不校验；`MINOS` 为空时放行（fail-open），且只比主版本；`TAURI_CONFIG` 等环境变量会混进正式构建；临时目录泄漏；不核对 `origin`；不查私钥权限；`SENSE Dev` 证书没钉死；「只访问 github.com」不准；`/Volumes/` 的提示语对不上；`settings.json` 读不出来时开关显示为开 | 下载地址必须与清单端点同源；读不出就失败，按主.次版本比；清掉会改变构建的环境变量；统一清理临时目录；核对 `origin`；私钥权限必须是 600；证书按 SHA-1 指纹钉住；README 如实写（下载会重定向到 `*.githubusercontent.com`）；提示语改成「下载目录、磁盘映像或外置磁盘」；读不出设置时打日志 |

评审员也核对了我的假设并给出了反面证据：签名与版本绑定、权限收口（WebView 没有 `updater:*` 权限、四个命令只认主窗口）、锁、重启脚本注入（含空格 / 引号 / `$` / 反引号 / `$(...)` / 换行 / 分号 / 前导 `-` 的路径，都是单个参数）这几个面，两位都没能攻破。

**第二轮复核（修完之后，同两位评审员续跑，只看改动）**：A、B 都是 P0 / P1 无；各有 3–4 条 P2，处理如下。

- **A · 两套验签有行为差异**（评审员拿 27 个自造向量，把 Node 里的 `verifyMinisign` 对着 Rust 的 `minisign-verify` 0.3.0 跑差分）：Node 这边比应用宽松 3 处——清单里的 `signature` 首尾多一个空白、内层行带空格、base64 末尾补位比特不为零（非规范写法），应用都会拒，Node 却放行；另外可信注释里有两个同名字段时，应用取第一个、Node 取最后一个。后果是手改过线上 `latest.json` 的话，`check` / `verify` 会说「通过」而装机的电脑其实会拒。已改：解码和 Rust 的 base64 一样严格（不去空白；解码之后重新编码必须逐字等于原串）、同名字段取第一个；对应的测试用真向量改写，并各做了变异检验。
- **A · 发布段**：确认之后没有再核对工作区，`gh release create` 又用「此刻的 HEAD」当标签目标——在 `输入 yes` 的提示符前停几分钟、期间提交了新东西，标签就会指向一个没构建、没验签的提交。已改：标签钉在构建时的提交（`START_HEAD`），确认之后再核对一次；`gh release create` 失败时提示「先去看有没有留下草稿或半个 Release」并给出撤回命令；`RUSTFLAGS` 等也加进清掉的环境变量；`vtool | awk`、`sed | head` 这类会提前退出的管道改成先存变量。
- **A · 新增的 Rust 代码有 3 个变异测试抓不住**（`is_rejection` 少了最典型的 `Minisign`、下载地址同源校验的判断、「正在安装，不用重复点」的回话）：已把回话（`busy_reply`）、同源校验（`check_download_origin`）抽成纯函数补了测试，`is_rejection` 补上 `Minisign`。
- **A · M15（下载之后没把包存下来，整个功能废掉而 200 多个测试全绿）**，评审员给了三个办法，我做了第二个：新增 `reconcile`——检查说「已下载好」、内存里却没有包，就立刻当成检查失败并说成「内部错误」，而不是等用户点「立即重启」才报「没有已经下载好的更新」（让人以为是自己没点对）。它拦不住这个 bug 本身，但让它在下载完的那一刻就大声出现，不再藏到点按钮才暴露。第一个办法（端到端演练设为发布前必过）本来就是现在的做法（README「本机验证用环境变量」）；第三个（给 `Package` / `UpdateState` 加泛型以便测试）改动大，没做。
- **B · 需要人处理的安装失败只活到下一次检查完成**（轮询每 60 秒一拍，下一次检查最迟 6 小时、最快 1 分钟之后：成功会把 `last_error` 清掉、失败会用检查类错误覆盖它，横幅随之无声消失；而窗口在弹管理员授权时会失焦被藏起来，用户回来时那句要紧的话可能已经没了）：已改成**锁存**——从「正在安装」直接落到「失败、而且没有包可重试」的那一刻记下来，之后的检查不影响它，「知道了」才放掉。只看「安装 → 失败」这一个转换，所以下载别的版本时残留的错误、重新取到的初始状态都不会误锁；回到「已就绪」的失败（取消了授权，包还在）也不锁。**同时**：正在下载别的版本时，状态里残留的安装类错误不再画成「需要你处理」（那多半是可重试的失败又赶上复查发现了更新的版本）；横幅标题从「更新没有完成」改成「更新需要你处理」（有时新版本其实已经装好了，只是没能自己重新打开）。
- **B · 手写 hooks 运行时对 effect 的依赖是盲的**：评审员把 `accept` 的依赖改成 `[status]`、把 `useUpdate` 或横幅的 effect 依赖里加上 `status`（每个状态事件都会取消订阅、重新订阅、再取一次状态，前者在真 React 里还会形成循环），项目自带的 474 个测试全放过。已改：运行时像 React 一样比较依赖、变了才先清理再重跑；加了两条「5 个状态事件之后，订阅和焦点监听都只登记一次」，对这三个变异都会变红。评审员为此在副本里装了 jsdom、用真 React 跑了 25 个用例和 58 个变异，这些用例没有放进项目（不引入 jsdom），差异补在手写运行时里。
- **B · 界面接线测试是子串匹配**：`{false && <UpdateBanner … />}`、注释掉的都能过。已改成整行锚定的正则，并带一条检测本身的自检用例；`loadError` 加了 seq 保护（取状态的请求失败回来时，要是已经采纳了更新的状态，这次失败是过去的事，不再挂红字）。
- 评审员给的其余 P3 里**没处理**的：点过「稍后」之后从设置页再装、又以同一句话失败，横幅因为 key 相同仍然收着（失败只在设置页卡片里）；过期的重启命令错误在窗口隐藏 / 呼出之后还在（要等下一个更新的状态才撤）；坏事件的重取没有合并（连发 50 个坏事件就是 50 次本地 IPC，实际受 Rust 300 毫秒进度节流限制在每秒约 3 次）；`role="status"` 隐含整条重念（「立即重启」↔「请稍候…」切换时会把整条横幅再念一遍）；键盘激活「稍后」之后焦点掉到 body；开关里「开 / 关」小药丸的对比度 6.1–6.3:1（AA 过，没到 7:1）；「立即重启」在横幅和设置页各有一个（设计冗余）；`READY_TEXT` 偏长（放大到 160% 时带错误的横幅占掉约 45% 的可用高度）。发布脚本里还有这些没动：私钥所在目录的权限、特殊文件类型的审包、`gh` 中途失败留下草稿时重跑 `--publish` 的行为（只能靠上面那条提示）、重启脚本在快速用户切换下可能把另一个用户的同路径进程当成「新进程起来了」、旧进程等 30 秒仍不退时脚本只写日志、界面没有提示。

**增量评审（2026-11-01，一位独立评审员只看密钥与系统代理这批改动；P0 0 / P1 0 / P2 2 / P3 9）**：它在自己的目录和工作区的 COW 克隆里做实验，没有碰工作区，也没有打开私钥（只 `stat` 过）。逐条处理，改完同样对每个守卫做了变异检验：

- **P2-1 文档里写了「经负责人同意」，会话里找不到这个同意**：负责人只说了「太麻烦了，不用密钥吧」，「无密码」是我替他选的。**这条评审员是对的**，已改成事实（见上面「2026-11-01 补充」、`MAINTENANCE_RULES.md` §2 与 §3），并在 PR 里列为待负责人拍板的一项；负责人随后（2026-11-01）明确回复「接受无密码」。
- **P2-2 没有任何 `.gitignore` 规则覆盖私钥文件**（仓库是公开的，一次 `git add -A` 就是不可撤销的泄露；`release.sh` 也不拒绝放在仓库里的私钥路径）：`sense/.gitignore` 加了 `*.key`、`sense-updater*`；`release.sh` 拒绝放在仓库目录里的私钥路径。两处都有静态测试，变异检验各变红一次。
- **P3 · 守卫用例的提示指向不对、匹配方式脆**：改成可测试的纯函数（去掉行尾注释、不在乎空格、认不出多行表格式就报错），喂 7 种写法；`Cargo.lock` 的检查改成前缀匹配（`-sys` 也算），提示改成「`cargo tree -i system-configuration` 看是谁拉进来的」。**没做**评审员建议的另外两条：只查 `hyper-util` 条目（现在的宽检查更不容易被将来换实现绕过，误报时提示里写了怎么改）；在 `release.sh` 里加 `otool -L` 的二进制检查（`release.sh` 开头本来就跑 `cargo test --locked`，里面有这条守卫；二进制链接核对这次手工做了一次）。
- **P3 · 「或者需要代理」成了死路**：更新器不读系统代理，从访达打开的应用也没有环境变量，用户没有地方「配代理」。报错改成「…（网络不通；注意：更新检查不读系统代理）」，同步夹具与测试；`lib.rs` 里两处旧注释改写。
- **P3 · 备份说明漏了 `.pub`**，而 `release.sh` 没有 `.pub` 直接失败：文档与报错提示都补上（`.pub` 丢了可以把配置里的 pubkey 原样写成它）。
- **P3 · 「公钥发出去就改不了」说过头了**：已装机器用的是自己配置里的公钥，所以旧私钥还在时可以发一个过渡版本（旧钥签名、配置里写新公钥）；`release.sh` 现在会拒绝这种组合（要求配置公钥 = `.pub`，并用它验每个包），要手工做，**没有演练过**；私钥丢了才是只能手动重装。`sense/README.md` 新增「更换更新密钥、私钥丢了或泄露了」，`release.sh` 开头指向它的那句原来悬空。
- **P3 · 「`cargo test` 与 `release.sh` 都核对配对」不准**：`cargo test` 只核对结构（合法的 minisign 公钥、不是占位），配对由 `release.sh`（`.pub` 比对 + 给每个包真的验签）承担。已拆开写。
- **P3 · `--publish` 的确认可以被管道喂进去**（`echo yes | ./tools/release.sh --publish` 在 `gh` 已登录、HEAD 已推送时能无人值守发布；私钥没密码之后更要紧）：`[ -t 0 ]` 检查加在发布前提和第一次构建之前；README 写明这个 `yes` 不是安全边界，真正的控制是「Release 每次需要当次授权」。`AGENTS.md` 加了一条：AI 代理不得读取、打印、复制私钥。没动的：无密码的私钥在每次发布时仍会弹一次「回车」的提示（直接回车，或 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD= ./tools/release.sh`）。
- **P3 · 「恢复成加更新器之前的行为」只对代理成立**：标题已限定在代理；多出来的一点（`ring`）写在上面。**P3 · 默认特性以后新增的不会自动带上**：`Cargo.toml` 的注释写明升级插件时对照它的 `[features]` 重新核对。**P3 · 证据早于特性变更**：见下面「已知限制」。

**没处理的评审建议**

- **A P2-9（异步胶水层几乎没有自动化测试）只补了一部分**：状态机、退避、说明归属、序号、配置守卫、契约夹具、重启脚本现在都有测试（Rust 的更新相关测试 30 个）；但 `check_and_download` / `install_and_relaunch` 本身要真的 Tauri 运行时和更新插件，没有自动化测试，靠整条链的端到端演练验证。评审员的变异 M15（下载后不存安装包，整个功能废掉）单测抓不到，只有演练抓得到。这是已知缺口。
- **`build.rs` 没有测试**（A P2-9 的另一半）：`swift_target`、配方戳「要不要重编」的判定写在构建脚本里，`cargo test` 碰不到。兜底在 `release.sh`：每个包构建出来后读 `sense-ocr` 的最低系统版本，高于 13.0（或读不出）就拒绝发布——`-target` 一旦没生效，发布前就会被拦下。
- **`bundle.macOS.minimumSystemVersion`**（A P3）：主程序的最低系统版本是 11（Tauri 默认），OCR 辅助程序是 13。macOS 11 / 12 上应用能打开、查词可用，截屏翻译会报晦涩的 dyld 错误。没设成 13，因为那样 11 / 12 上连查词都用不了；README 写了需要 13。
- **`settings::update` 没有互斥、临时文件名固定**（A P3）：既有写法，现在多了 `set_auto_update` 和 `record_last_update` 两个写者。同时写的概率极小（要在点开关的同一毫秒里装好重启），没动共用代码。

**已知限制 / 没验证的**

- **哪些验证是在哪版代码上做的**：发布演练（两种芯片 × 两个版本）、整条更新链（debug 版 + 开发开关）、10 个反例、真窗口横幅，是在「关掉更新插件的系统代理特性、换成真公钥、改报错措辞、加 `release.sh` 的守卫」**之前**的代码上跑的。这批改动之后重跑的是：单测（前端 499、Rust 214）、变异检验、真实端点的启动检查（release 版连真实 GitHub 拿到 404）、二进制链接核对、用真私钥签探针并验签、`release.sh` 守卫的 4 项演练、`release.sh` 正式模式演练（真私钥 + 真公钥，最终代码，两种芯片，见下面「怎么验证的」）；整条更新链、反例没有重跑——这台 Mac 没有系统代理，改动也没碰下载 / 验签 / 替换 / 重启的代码，预期没有差别，但**没有实测**。
- **没有真实发布过**：GitHub 上还没有任何 Release。没验证的有：从 CDN 重定向下载安装包（上面只验了清单的 404 与 HTTPS）、`release.sh --publish` 的上传与发布后回读、`releases/latest` 指向最新非预发布版本的行为。需要负责人授权发布第一个版本之后才能验；README 里写了顺序。
- **没在真窗口里点过按钮**：桌面控制被拒绝，「点立即重启」这一下用 debug 构建 + 开发开关代替（同一个函数，触发方式不同）；界面用内置浏览器 + IPC 垫片看过。「稍后」之后窗口再次被呼出时横幅重新出现，用的是 Tauri 原生的 `onFocusChanged`（与 LookupView 呼出后聚焦输入框是同一个、已经验证过的机制；一开始写的是 DOM 的 `focus` 事件，它在 WKWebView 里被 Rust 的 `hide()` / `show()` 触不触发没验证过，所以换了）——逻辑在浏览器里用垫片发 `tauri://focus` 验过，真窗口里 hide / show 之后的触发没有单独验。
- **没有 Intel 实机，也没试过 macOS 13–15**：只在本机（Apple 芯片、macOS 26.6）和 Rosetta 上验。OCR 的置信度档位与分词数据此前也只在 macOS 26.6 上量过，旧系统上截屏翻译的识别效果没验证。
- **没验的路径**：没有写权限时的管理员授权弹窗（需要图形界面操作）；磁盘写满；下载一半断开之后的重试；睡眠唤醒后的补查；同一个密钥在另一台电脑上签出来的 TCC 指定要求是否稳定（理论上只取决于证书哈希）。
- 更新包整包读进内存再验签，没有大小上限；GitHub 之外（被劫持的清单）能做的只是让它下一个很大的文件，装不上去——已知，不处理。
- 第一次安装仍要手动去隔离属性（自签名、未公证）；正式的开发者 ID 签名与公证留给 D14。
- **更新器不读 macOS 系统代理**（为了不动模型请求，见上面「2026-11-01 补充」）：只靠系统代理才能打开 `github.com` 的电脑，检查更新会失败（设置页会写「连不上 GitHub（网络不通，或者需要代理）」），要手动下载新版本；有这样的电脑再加一个只给更新器用的代理设置。从终端启动、带着 `HTTPS_PROXY` 环境变量时，更新器和模型请求一样会走它。关掉系统代理特性之后的行为只验了依赖图和锁文件，没有在开着系统代理的机器上跑过。
- **没有服务端状态，防不住冻结和重放**：能控制清单页、但没有签名私钥的人，仍可以一直给出一份旧的、真签过名的清单（让机器停在某个版本），或重放一个版本号比当前高的、真签过名的旧包；做不到的是降级、安装没签名的东西。已知，不处理。
- 与别的会话的合并：同基点还有一个并行的 worktree（多语言翻译支持），合并时 `CHANGELOG.md`、`MAINTENANCE_RULES.md`、`sense/README.md` 大概率要处理冲突。

**回滚**：`git revert` 本次各提交；应用侧的更新插件随之消失，已装机器停在当时的版本。设置文件里多出来的 `auto_update` / `last_update` 字段无害（未知字段会被保留）。OCR 辅助程序回到不写 `-target`（下限是编译机的系统版本）。已经发布出去的 Release 不会因 revert 消失：见 `sense/README.md`「撤回一个有问题的版本」。

### 验证 · 2026-10-31 — 截屏翻译提示词：对着真实模型核对整段输入，措辞没改

> **2026-11-01 更正**：这一节里的「两个型号」（`deepseek-chat` 与 `deepseek-flash`）其实是**同一个模型**——对 `deepseek-chat` 发请求，响应里的 `model` 是 `deepseek-flash`、`system_fingerprint` 相同（见「修复 · 2026-11-01 — 截屏翻译：整页『译文条数对不上』改成带编号的协议」开头）。下面凡是「两个型号」「两个型号合计」，都应读作「同一个模型的两批独立采样」，它们不是两个型号上的复现，也不能算两次独立证据。

**起因**：下面那一条（折成多行的中文段落合成一块再翻译）之后，发给模型的每一条可能是 2–10 行的整段，而截屏翻译的提示词还是按「一行一条」写的。两位评审员两轮都指出：「每条尽量简短」可能让模型删信息，而不只是压缩措辞。当时没有真实模型，没动，记在下一条的「没动的评审建议」里。这次接上真实模型核对；约束是**只改提示词的措辞**，不动合并判据（`capture/zh_wrap.rs`）、解析与失败提示，保住 `tools/mock-provider.mjs` 里 `MARKERS.capture` 依赖的开头那句，英文页不能变差。

**结论（先说）**

1. **提示词没有让模型删整段的正文，措辞原样保留（验证过、没改）。** 用 DeepSeek `deepseek-flash`（本机配的）译了 47 个多行整段（20 个中文页里的 15 页，按页 + 文字计，不同文本 46 种、其中 1 段是英文的广告横幅；每段多遍，共 517 个译文样本），评审员逐分句核对：被标出的「遗漏」几乎都落在**段首**——这个块从半句话开头，前半句在别的块里，模型把它挪到邻条或略过（92 / 517）；落在**段中**的只有 13 次，全是同一个分句里的 OCR 噪声字「乙」。在应用预设的默认型号 `deepseek-chat` 上重复（178 个样本）：段中 4 次，同一个字。英→中同样评过：`flash` 上 41 个英文整段、494 个样本，段中只被标 1 次（`if anything` 的语气），`chat` 上 183 个样本 0 次。**没有一处正文被删**（只评了条数对上的请求；P0 次次失败的整页，如 `zh-wiki-china`（`flash` 上 0 / 13），没有覆盖到；英文整段大多只有 1–2 个分句，「段中分句」的覆盖也很少）。把第 4 条「每条尽量简短」去掉再跑（P3），整段译文只长 2.6%（95% 区间 [0.9, 4.2]，60 段配对，按格 bootstrap，整页和区域里同一段重复计入）：它对整段几乎不起作用，不是「删信息」的来源，也没有必要改。注意：开头那句「相邻两条通常属于同一段内容」是否助长「并回邻条」**没有单独测过**（P4 保留了它，P5 / P6 把它和第 5 条一起改了），所以「措辞没问题」只限于「没有让模型删正文」。
2. **改成「完整优先」的写法没有收益**（P1 完整优先、P2 最小改动：段中漏句 0 → 0），整页的条数对不上反而更多：P2 在 30 页里 0 页更好、11 页更差（按页符号检验 p = 0.001；它同时改了别的措辞，因素混在一起），P1、P3 方向相同但不显著（表 1）。
3. **对照中发现一个与整段合并无关、一直存在的问题：整页（≥41 条）截屏约 4 成请求返回的条数与输入不等**，应用整次报「译文条数对不上」（覆盖层写明原因，看得见）。`deepseek-flash` 上 100 / 240 = 41.7%，`deepseek-chat` 上 51 / 120 = 42.5%——**这不是每次随机丢一次的概率，而是看版面**：30 个 ≥41 条的整页里，`flash` 上 12 页从不失败、7 页次次失败（8 / 8），`chat` 上 11 页次次失败（4 / 4）；失败集中在侧栏 / 目录与正文穿插的版面；≤40 条的整页 0 / 36，小区域（≤7 条，是阅读顺序里的几条，不是真拖框）约 7%。同一个输入失败之后再发一次，`flash` 上约 20% 成功、`chat` 上约 8%（成对估计）：**同一个框再试往往还是失败**。原因：OCR 常把一句话拆在不相邻的块里（侧栏 / 分栏穿插），模型好心把半句并回邻条，条数一少就整次失败。
4. **试了一组「条数对齐」的写法（下称 P6），没采用。** P6 = 提示词里写明「共 N 条」「必须恰好 N 条」，加第 5 条「一条原文对应一条译文，不合并、不拆分、不跳过。有的条目只是被折行或分栏拆开的半句话，或者只是一个符号、一个词：照样各占一条、各译各的，哪怕读起来不通顺，也不要把它并进相邻的条目。」和一行小例子；第 4 条原样。它有好处也有代价（表 3、表 4），净效果不能下「更好」的结论：
   - 好处：整页 ≥41 条在 `deepseek-flash` 上平均降幅 12.9 点（按页聚类 95% 区间约 [2, 25]）；默认型号 `deepseek-chat` 上 6.7 点（[−6.7, 20.0]，没有证明）。
   - 代价：逐页有赢有输，个别页从大多能成变成次次失败；把一部分「看得见的失败」换成**静默错位**（英文页上出现整段错位 56 条）；个别限定语 / 地名被系统性压缩（两个型号都复现）；真实语料里只在新规则的写法下会触发第一条写成 `"">…` 的坏 JSON；小例子刚好 3 条，n=3 时模型照抄例子也能通过条数校验（1–4 条的小框和小模型都没测）。
   - 按方向拆开看，也没有哪个方向在两个型号上都站得住（按页，降幅 = P0 失败率 − P6 失败率）：中→英 flash +12.5 点 [−5.5, +31.2]、chat +14.1 点 [−7.8, +34.4]（区间都含 0）；英→中 flash +13.4 点 [+1.8, +25.0]、chat −1.8 点 [−16.1, +10.7]。压缩、`zh-mdn-js` 退步、坏 JSON 又都集中在中→英，静默错位的增加集中在英→中。
   - 另有一层原则上的顾虑：**条数是应用唯一的对齐校验**，「必须恰好 N 条」会诱导模型凑条数（上面的静默错位就是靠多插一条、再并掉一条凑出来的），等于削弱这道校验，有违红线「不许假装成功」的精神。要说清楚：现状 P0 同样会把条数对上的错位当成功渲染（≥41 条的中文整页 7 段共 44 条），所以这不是 P6 独有的问题，而是不该再往「让模型去满足条数」这个方向加码。
5. **后续建议（没做，要动解析与降级，不在这一步的范围；已在下一步做了——见上面「修复 · 2026-11-01 — 截屏翻译：整页「译文条数对不上」改成带编号的协议」，结论与这里的猜测不尽相同：分块并行的失败率没有变差、更快）**：换一个能校验对齐的协议。**带 id 的输出**（`[{"i":0,"t":"…"}]`）最有希望——但 id 缺失、为空、重复时必须按可见的部分失败处理，不能当成功；**重试一次**只能救回少数（见上：`flash` 约两成、默认的 `chat` 不到一成；截屏本来就用 0.2 的温度，没有降温度的余地）；**分块请求**（每次 ≤30 条）目前没有证据——≤7 条的合成区域也有约 7% 失败，失败主要来自侧栏穿插而不是条数多，分块还会丢掉跨块的上下文、增加延迟。另外：解析侧容错 `"">…` 这种坏 JSON；应用侧加对齐的粗检。评测脚本、语料与原始结果都在共享笔记目录，可直接复用（见「怎么验证的」）。

**怎么验证的**

- **请求照应用的做法发**：system = 提示词，user = 条目文字的紧凑 JSON 数组，temperature 0.2、max_tokens 4096、流式、`thinking: disabled`；解析照 `parse_translation_array`（取首 `[` 到末 `]`、必须字符串数组）加条数必须相等。P0 的提示词取自改动前代码的导出（逐字节相同），候选写法是另写的文本；评审员核对过请求体、解析、目标语言判定与应用一致。**最终代码（只多了注释）也用真二进制核对过**：debug 构建 + 隔离 HOME + 录音假服务，OCR → 合并 → 翻译整条链路，3 张图（折行段落夹具 5 条、侧栏夹具 19 条、英文页 39 条；中→英 2 张、英→中 1 张），发给模型的 system 与 P0 提示词逐字节相同、user 数组的条数等于识别出的块数、temperature 0.2 / max_tokens 4096 / stream 与改动前一致（model 是假服务用的 Ollama 预设），覆盖层 `blocks=N translated=N error=None`。
- **语料**：中文 20 页（18 个真实网页：维基百科、MDN、Python 文档、新华 / 人民 / 中国政府网；2 张仓库夹具）、英文 19 个真实网页（en.wikipedia、MDN、Rust Book、Paul Graham、HN、BBC……）。真 WebKit 渲染 → 终版 `sense-ocr` → 当前仓库的 `merge_lines`（在克隆的 crate 里加临时导出用例，没碰仓库）。每页做成「整页」（5–96 条）和「以多行段落为中心的区域」（前后各 3 条，≤7 条）两种 payload，共 91 个；语料里的多行整段中文 51 条（不同文本 48 种）、英文 41 条。**区域是阅读顺序里的前后几条，不是真的拖框**（评审员 B 统计：52 个里 45 个混进了别栏的条目）；语料里没有应用界面、PDF、编辑器这类常见截屏对象。
- **指标**：①条数对不上 / 解析失败（应用会整次报错，用户看得见）；②**对齐审计**：条数对上的结果里，译文是不是在译对应的那条原文（看不见的错位；阳性对照——译文整体后移一条——27 / 30 被抓到，其余 3 个连续 3 条；对 1–3 条的局部错位灵敏度没测）；③漏信息：多行整段按分句编号，让模型逐分句判 ok / partial / missing（不告诉它是哪套提示词；阳性对照——译文砍掉后 35%——80 / 80 被标出；早期一版有 bug 的 60 条对照没砍到东西，作废没算），只把「段中分句」当作正文漏句，逐条人工看过；④覆盖层放不放得下：用仓库的 `planOverlay` 仿真（字宽取 AppKit 的系统字体宽度表，不是真 canvas）；⑤数字 / 拉丁词保留、长度、断句、译文原样。
- **统计口径**：同一个 payload 的多遍高度相关（评审员 B 算得遍间相关系数约 0.6，240 个请求的有效样本只有约 40–46 个），按请求算 Fisher / Wilson 等于把样本放大了约 5 倍；**下面以按页的口径为准**（符号检验、Wilcoxon、按页聚类 bootstrap；Wilcoxon 的 p 值是正态近似，评审员 B 的精确检验在括号里），按请求的数字只作参考，并注明。第二轮选写法用的是第一轮出过条数错的 32 个 payload，确认轮 D、D2 用的是同一批页面（≥41 条的 30 页里，失败全部来自其中 22 页，另外 8 页两种写法都是 0），所以它们是「同一批页、全新采样」，不是样本外的验证。
- **Key**：经项目负责人同意，从 Keychain（应用存的那把）读进评测进程的环境变量；没有打印、没有落盘，不在任何结果文件、提交、文档里（提交前后都用 `sk-` 模式扫过仓库与结果；两位评审员又各扫了一遍）。脚本、语料与原始结果在共享笔记目录，**不入库**。

**数据**

表 1 · 第一轮，措辞对照（P0 现状 / P1 完整优先 / P2 最小改动 / P3 去掉第 4 条；整页各 2 遍）。整页 ≥41 条，条数对不上（按请求；括号里是按页对 P0 的比较，30 页）：

| | P0 | P1 | P2 | P3 |
|---|---|---|---|---|
| 中→英 | 13 / 32 = 40.6% | 17 / 32 = 53.1% | 20 / 32 = 62.5% | 15 / 32 = 46.9% |
| 英→中 | 13 / 28 = 46.4% | 14 / 28 = 50.0% | 21 / 28 = 75.0% | 16 / 28 = 57.1% |
| 合计 | 26 / 60 = 43.3% | 31 / 60 = 51.7%（3 页更好、9 页更差，符号检验 p = 0.15） | 41 / 60 = 68.3%（0 更好、11 更差，p = 0.001） | 31 / 60 = 51.7%（2 更好、6 更差，p = 0.29） |

段中漏句：P0 / P1 / P2 / P3 = 0 / 0 / 0 / 0（P3 另在英→中有 1 段漏了两个整句）。整段译文长度（对 P0 配对）：P1 +0.9%、P2 −0.3%、P3 +2.6%；被覆盖层截断的中→英整段 P0 约 30%（各写法的差异在噪声内）。

表 2 · 第二轮，条数对齐的写法（只在第一轮出过条数错的 32 个 payload 上，每个 3 遍 = 96 个请求；**这一轮是在同一批数据上选写法，带赢家诅咒，数字偏乐观**）：

| P0 | P4 只加条数 | P5 规则 + 例子 | **P6 条数 + 规则 + 例子** | P7 | P8 | P9 | P10 = P6 去掉例子 | P11 = P6 的规则缩成一句 |
|---|---|---|---|---|---|---|---|---|
| 52.1% | 52.1% | 45.8% | 31.2% | 39.6% | 31.2% | 37.5% | 45.8% | 49.0% |

在选写法的这一轮里，只有三样齐全的 P6 / P8 降到 31% 左右；P7–P9 是在 P6 上再加「每元素单独一行」「更强的『宁可不通顺』」，没有更好。另试过 P12 = P6 + 第 4 条改成「……；只压缩措辞，不要删减原文的信息」：整页 ≥41 条 92 / 240 = 38.3%，好处不明显（对 P0 按页 p = 0.59、对 P6 p = 0.13，两边都分不开）；「完整性措辞会和对齐冲突」是一个观察到、没有证实的猜测（P1 对 P0 并不显著）。

表 3 · P0 vs P6，全新采样（D：全部 91 个 payload，整页 4 遍、区域 3 遍；D2：≥41 条整页再来 4 遍，同一批页；D3：区域 6 遍）。失败 = 条数对不上或解析失败：

| | P0 | P6 | 备注 |
|---|---|---|---|
| 整页 ≥41 条，`deepseek-flash`，按页（30 页，D ∪ D2，每页 8 遍） | 平均失败率 41.7% | 28.8% | 13 页更好、5 页更差、12 页持平；符号检验 p = 0.096，Wilcoxon p = 0.037（精确 0.032）；平均降幅 12.9 点，聚类 bootstrap 95% 约 [2, 25]。D 单看 Wilcoxon p = 0.050（精确 0.046），D2 单看 0.093（0.088） |
| 同上，按请求（仅供参考，**把遍当成了独立样本**） | 100 / 240 | 69 / 240 | Fisher p = 0.004（被夸大） |
| 整页 ≥41 条，`deepseek-chat`，按页（30 页，每页 4 遍） | 42.5%（51 / 120） | 35.8%（43 / 120） | 10 页更好、5 页更差、15 页持平；Wilcoxon p = 0.38（精确 0.371）；降幅 6.7 点 [−6.7, 20.0]；英→中（整页 + 区域，各 128 次）17.2% → 17.2%，只看整页 ≥41 条 21 / 56 → 22 / 56 |
| 整页 ≤40 条 | 0 / 36 | 0 / 36 | |
| 区域（≤7 条，`deepseek-flash`，D ∪ D3） | 32 / 468 = 6.8% | 28 / 468 = 6.0% | 其中 P6 有 6 次解析失败（见表 4） |

表 4 · P6 的代价（`deepseek-flash` 与 `deepseek-chat`，括号里写明哪个口径）：

- **逐页有赢有输**（成功次数，两个型号合计、每页 12 遍）：赢——`zh-wiki-china` 0 → 12、`zh-pydoc-tut` 3 → 12、`zh-wiki-ml` 0 → 6、`zh-wiki-hanzi` 1 → 6、`zh-wiki-python` 7 → 12；输——`zh-mdn-js` 8 → 0（12 遍里 11 遍少一条、1 遍少两条）、`en-mdn-js` 12 → 8、`en-tauri-start` 11 → 7、`zh-wiki-ai` 12 → 10。
- **静默错位**（条数对上、内容错位；整页 ≥41 条，`deepseek-flash`，D ∪ D2，连续 ≥4 条对不上算一段）：中→英 P0 7 段共 44 条 → P6 2 段共 14 条（被审计标出的条目 5.4% → 2.9%）；**英→中 P0 1 段共 8 条 → P6 4 段共 91 条**（3.3% → 5.1%；按页聚类后不显著，只能说没有定论、点估计变差）。例如 P6 的 `en-wiki-moon`（D 轮第 4 遍，共 74 条）审计标出第 19–74 条（1 起算）连续 56 条错位——逐条看，是模型在第 20 条前后多插了一条、又在第 72 条前后并掉一条，中间整段错一位，条数正好对上；`en-mdn-css`（D2 轮第 1 遍，共 65 条）第 35–55 条错位。这两页 P0 都是看得见的失败。
- **被侧栏标签隔开的段落**（`reg:zh-wiki-beijing:37`，一段话的前两行被「交通」标签隔开，后面 4 行的那一块后面紧跟「教育」「人口」「宗教」三个标签；两个型号合计 15 遍）：P0 14 次报条数错、1 次成功；**P6 6 次报错、9 次成功，9 次成功里原来那个 4 行段落的位置都只剩 `Education`，整段的译文 8 次被塞进了「教育」那个小框、1 次塞进了「人口」**。
- **个别限定语 / 地名被压缩**：OCR 错字的地名「汾清平原」（`reg:zh-wiki-china:33`）P0 9 / 9 次保留成 `Fenqing Plain`，P6 7 / 9 次省掉；「唐代也被視為中國歷來詩歌發展最盛的黃金時期」（`page:zh-wiki-tang` 里的那一段）P0 从不丢，P6 压成 `golden age of Chinese poetry`、丢了「历来……最盛」；「引咎請辭」（`reg:zh-wiki-main:25` 的末分句）P0 12 / 12 次保留 `taking responsibility`，P6 丢了 10 / 12（flash 7 / 9、chat 3 / 3），只剩 `resigned`。评审员 B 按段落配对复核（D + D3 判过的 39 段）：P6 在「首分句以外被标」上 7 段更差、1 段更好、31 段持平（Wilcoxon p = 0.039；只算段中分句是 6 / 0 / 33，p = 0.031）；`chat` 上评审员对中→英整段标出段中分句 P0 4 次（1 种）、P6 22 次（10 种）。
- **坏 JSON `"">…`**：第一条以 `>` 开头时模型偶发把第一个元素写成 `"">Classes"`（整次翻译报「译文解析失败」）。真实语料里它**只在新规则的提示词下出现**：`reg:zh-mdn-js:52`（MDN 中文侧栏 `>类`）P0 0 / 17、P6 8 / 15；区域合计 `deepseek-flash` 上 P0 0 / 468、P6 6 / 468。我另造了 12 个第一条以符号开头的小 payload（压力集，P0 9 / 96、P6 7 / 96）：触发输入随写法变化——P0 在 `>>> 1 + 1` 开头的数组上 8 / 8 失败、P6 在 `>类` 开头的数组上 6 / 8 失败；这个集合是事后构造的，不是出现频率的估计。
- **小例子刚好 3 条**：评测里最小的 payload 是 5 条，没有 1–4 条的小框；n=3 时模型照抄例子也能通过条数校验（没有测过，风险主要在本地小模型）。例子文字没有泄漏进译文：带例子的写法共 2244 个结果（含压力集），0 次。
- **其余没有变差**（P6 对 P0，配对，D）：中→英整段译文长度 −0.8%（[−2.1, +0.5]，58 段）、被覆盖层截断 −0.4 点、显示比例 +0.7 点；数字保留基本相同（D 轮 29 段含数字，两边都成功、能比较的 24 段，只有 1 段不同：P6 少一个）；英→中的整段中文译文覆盖层都放得下。注意这些只用了 D 轮；加上 D3 的区域后整段长度是 −7.9%（被 `Education` 那一段拉偏，中位数 −0.2%）。

**改了什么**

- 只在 `sense/src-tauri/src/capture.rs` 的提示词旁加了一段注释，写明核对结论、试过没采用的写法和去哪里看数据；**没有行为变化**，提示词、解析、失败提示、合并判据、`tools/mock-provider.mjs`、前端、spec、测试都没动。
- 评测脚本、语料、原始结果、评审报告在共享笔记目录（不入库）；试过的 P6 实现存为补丁 `p6-capture-rs.patch`（对本步之前的 HEAD 提交 `845655c`；现在 `capture.rs` 多了那段注释，补丁要手工合并）。**要采用它，先得有不依赖条数的对齐校验**（带 id 的协议，或应用侧的对齐粗检）——不采用的理由除了上面实测的代价，还有一层原则上的顾虑：「条数是唯一的对齐校验、『必须恰好 N 条』会诱导模型凑它」；补单测、补评测解决不了这一层。再补：把评测用的原文钉成金标准文件的单测（上一轮评审员对 P6 的单测另做了 25 个变异，24 个存活）、从 `mock-provider.mjs` 读标记（否则 `mockProvider.test.ts` 的防漂移检查会被新单测自己满足）、`capture_messages` 改成返回带字段名的结构体（防 system / user 写反）并测 1 条和 130 条、1–4 条的小框与小模型的评测、样本外页面。

**评审**（两位独立对抗评审：A 代码、提示词文本与测试，B 评测方法与结论；各自在 APFS 克隆里工作，没动工作区、没读 Keychain、没调模型；摘要在共享笔记目录 `review-summary.md`）

- **第一轮**（针对「采用 P6」的版本，即 `p6-capture-rs.patch`）
  - 评审员 B：P0 无；**P1 五条**——①伪重复：同一页的多遍被当成独立样本，p 值被夸大，「确认」用的是选写法的同一批页面；②生存偏差：只比「成功请求里的错位比例」，掩盖了 P6 新增的成功里有英文页的长段静默错位；③中→英整段上有系统性压缩，两个型号都复现；④几张页从大多能成变成次次失败；⑤坏 JSON `"">…` 被定性为「DeepSeek 的行为，与写法无关」，与数据冲突。
  - 评审员 A：P0 无；**P1 两条**——①新加的单测没把评测用的那份提示词钉死（另做的 25 个变异里 24 个存活，「15 个变异全被击杀」给人的印象比实际强）；②文档对默认型号 `deepseek-chat` 上的结果没有交代。P2：被侧栏隔开的段落上 P6 稳定产出「条数对、位置错」；`mockProvider.test.ts` 的防漂移检查被新单测自己满足；例子刚好 3 条的风险；README「区域基本不会」超出数据。
  - **怎么处理**：每一条我都用自己的脚本重算过（按页检验、逐页表、英文长段错位、`beijing:37`、压缩例子、坏 JSON 归因），结论与评审员一致；据此**不采用 P6**，代码回到 HEAD 只留注释，文档里的数字改成按页的口径、措辞收窄。
- **第二轮**（最终状态：提示词不动 + 注释 + 文档）：评审员 A：P0 无；P1 两条——README「再框一次通常能过」与数据相反；§3 里一句没有证据的真二进制核对（当时只做过 P6 版本的）。评审员 B：P0 无；P1 两条——同一句 README；「措辞没问题」超出测过的范围（「相邻两条通常属于同一段内容」从没单独测过）；P2：红线论证对现状同样成立、后续建议的证据强弱、README 的小区域数来自合成窗口；P3 若干口径与下标（Wilcoxon 的方法、聚类区间、「段中」标签、带例子的结果总数、作废的 60 条对照、审计下标差一位……）。**全部已改**，真二进制核对也按最终代码重做了一遍。
- **第三轮**（只确认上面的 P1 已关闭、没引入新问题）：评审员 A、B 都确认 **P0 / P1 清零**；各剩几条 P2 / P3 的措辞与口径（README 的重试成功率要分型号写、补丁对应的提交号、「改措辞压不下去」的说法过头、29 段含数字里能比较的只有 24 段、录音要拷进笔记目录并改名……），**已改**。

**已知限制**

- **整页 ≥41 条约 4 成请求会因「译文条数对不上」整次失败**（当时的现状，没有修；**已修**，见上面「修复 · 2026-11-01 — 截屏翻译：整页「译文条数对不上」改成带编号的协议」）。同一个框再试往往还是失败（同一输入失败后再发一次，flash 约 20% 成功、chat 约 8%）；把框收到正文那一栏、避开侧栏更可能成功，但**没有专门测过**（同一屏把框抖动后重新 OCR 再跑，是该补的实验）。≤40 条的整页 0 / 36，合成的小区域约 7%（阅读顺序里的几条，不是真拖框；多出在段落被侧栏标签隔开的版面；这组数也不随条数单调）。根治见上面的后续建议。
- 即使条数对上，也有条目对不上原文：整页约 4%、小区域约 9%（审计口径，含 OCR 碎片和乱码被模型按自己的理解译了），其中还有整段错位（≥41 条的整页：中文 7 段共 44 条、英文 1 段共 8 条）。这是现状就有的，**现状同样会把这类错位当成功渲染**，条数校验看不出来。
- `page:zh-mdn-html` 这页上 P0 有 7 / 8 遍把 44–46 条中文原样回吐（条数对得上，被算作成功），P6 只有 1 / 8：条数对不上之外，「成功」里也有没翻的（这是 P6 的好处，评审员 B 发现的）。
- 只在 DeepSeek 两个型号上验证；通义千问、OpenRouter、本地 Ollama 的小模型没验证。应用预设的默认型号是 `deepseek-chat`，`deepseek-flash` 只是本机 `settings.json` 里的覆盖值。
- 评审员（漏信息、对齐）是同一个模型（关思考），判定有噪声；段首 / 段尾的半截句子是 OCR 把一句话拆在两个块里造成的，不是提示词能管的。覆盖层放不放得下是仿真，各写法之间的比较可靠，绝对数字（整段约 30% 被截断）只作参考。
- **未验证**：已安装的发布版里用真实 Key 的整条链路（需要钥匙串授权和 `⌃⌥⌘X` 拖框）；已安装的应用本来就是旧提示词（也是现在的提示词），不需要重装。

**回滚**：`git revert` 本次两个提交（一个只有注释，一个只有文档），无数据迁移。

### 新增 · 2026-10-31 — 截屏翻译：折成多行的中文段落合成一块再翻译

**现象**：截一段中文正文，一句话被折成两行（软换行）时，会分成两条、各送去翻译一遍——例如 `……可以翻译` / `你在屏幕上选中的任何内容。`——译文不通顺。
以 `，` 结尾的两行合并时，汉字之间还会塞进一个半角空格。上一条（「中文截图读得出来了」）把它列为已知限制，并说明要先定合并的判据。

**根因**：`merge_lines` 只合并「明显被折断的一句话」：上一行以逗号、连字符结尾，或下一行以小写字母开头。汉字没有大小写，行尾也不一定有标点，中文的软换行基本合不起来
（在 378 页真 Vision 语料上，658 个真折行的相邻行对里它只合并了 20 个，3%）。

**口径**（项目负责人 2026-10-31 先看提案、再确认「按提案实现」；评审之后又两次收紧了证据，见下面「评审」）：**宁可漏合、不可错合**——每行各译一遍只是译文可能不通顺，把菜单、侧栏、表格、标题合成一块则是翻错加排错。
以下全部满足才合并，只对「中文为主」的行生效；A = 上一行，B = 下一行，h = 两行里较大的行高（Vision 的框高，1 倍图 / 2 倍图通用）：

| # | 条件 | 数值 |
|---|---|---|
| 1 | 中文为主 | A、B 都：汉字 ×2 ≥ 拉丁字母，且至少 1 个汉字（与翻译方向 `translate_target` 同一个口径） |
| 2 | A 没说完 | A 不以 `.!?。！？:：;；$>\|/\）)】]」』` 结尾，也不是「句末标点 + 收尾引号 / 括号」（`……。”`），也不是被截断的一行（以 `…` `⋯` `‥` 结尾，CSS 的 `text-overflow`，Vision 常把省略号读成 `⋯`）；B 不以项目符号、序号、时间戳开头（`•` `-` `1.` `（1）` `①` `一、` `[10:`；`6.1%` 这种小数不算序号） |
| 3 | 同列、紧挨着 | B 的「同列上一行」＝ B 上方、水平对齐的最近一行（不是排序里的上一行：侧栏的行夹在正文两行之间时，正文仍连得起来）。竖直间隙 −0.25h ~ 0.55h；行高差 ≤ 30%；左缘差 ≤ 0.6h（一列的第一行可以比下一行靠右 ≤ 3h：首行缩进两字） |
| 4 | A 写满一行 | 连起来的一串行叫一列，R ＝ 这一列里最右的右缘（「同列里最宽的那一行」）。A 的右缘 ≥ R − 0.5h（已经成段之后放宽到 0.75h，容得下禁则让一行少一个字），且 A 宽 ≥ 7h（约 9 个字） |
| 5 | 这一对像正文 | A 或 B 里至少有一个 `，。；！？`（及半角 `, ; ! ?`；数字之间的逗号 `1,299` 不算；**顿号 `、` 不算**——目录项、成语、并列短语里到处是）；或者 A 已经是并进来的 |
| 6 | 下一行有凭据 | B 以句号 / 问号 / 叹号 / 省略号收尾（可后跟收尾引号 / 括号），或 B 也写满（同 4 的容差），或 A 已经是并进来的 |
| 7 | 再多几道关 | ①**字色一样**，**每一对都查**（成段之后也查）：两行都采到了字色，任何一个通道差 ≤ 24；标题 + 灰色摘要、正文 + 灰色的来源标签不连，缺字色算没差别。代价：整行是链接色的行（维基百科）会把一段切开，切开的各段要各自重新过起手一对的几道关，链接密集的段落合并率约减半。下面两条只对起手一对（A 自己还不是并进来的那一对）：②只靠「B 也写满」成立时，**不是对仗**：两行一样长 ± 1 字，第一个句内标点（`，` `；` `。` `！` `？`，半角的 `,` `;` 也算）落在同一个字位——两个都是逗号时差 1 字也算，其它标点要完全相同；诗句、对联、成语对、等宽的标语 / 问答 / 分号列表（第一个标点落在同一个字位时）不连；③只靠「B 也写满」成立、并且这两行里**没有句号 / 问号 / 叹号**时，**后面的行也要连得上**：第三行以句号（或省略号）收尾，或者第三行写满、第四行也写满 / 以句号收尾——宽度碰巧一样的独立行是巧合，连着四行都一样才不是 |

文字拼接：两侧边界字符都是汉字 / 全角标点就紧挨着，否则（拉丁词之间、汉字与拉丁字母之间）隔一个空格；英文那条老路也走同一个函数，边界上有拉丁字符时与以前一样，只有汉字之间不再塞半角空格。

**第 5 条是整套规则的保证**：菜单、侧栏、标签页、按钮、标题、文件名、键值对里没有逗号句号，这几类行**新判据一对也合不了**——单测里钉着「宽度完全一样、紧挨着、左对齐、都不以句号结尾，只差一个逗号句号」的反例。
（英文那条老路另当别论、一个字没动：下一行以小写字母开头的行它照样会合并，例如 `最近使用的项目` + `iCloud 云盘`——这是以前就有的。）
比提案文字多走的几步：「说完了」除了现有那套收尾字符，还认「句末标点 + 收尾引号 / 括号」和省略号（一列带引号的名言，每条以 `。”` 结尾，不会被当成没说完；被 CSS 截断的行后面没有下文）；列表符号里小数不算序号；顿号不算正文标点；字色每一对都查、对仗认全部句内标点、起手一对只靠写满时后面的行也要连得上（这几处都是评审里找到的真页面错合催出来的）。

**不变的**：英文那条老路（只和上一块比，先于中文判据）一个字没动，包括它「合并后用整块的高度比下一行的行高，所以英文多行段落只会两两合并」的现状（四行 → 两块）——对不含汉字的输入严格逐字节相同（最终代码上：评审员 B 的 30 万个纯英文随机场景、评审员 A 的 6 万个随机几何场景，新旧 `merge_lines` 的每个字段完全相同，0 差异；含汉字但不是中文为主的 2.7 万个场景里，分块结构 0 差异，333 例只是汉字接缝上少一个空格——汉字之间不再塞半角空格；另有 30 万个中文 / 混排随机场景（含 `NaN`、零宽、负高、损坏的字色）不 panic、行数守恒）；`words / ink / cover / room / bg / fg / line_h / lines` 的合并语义不动；以 `，` 结尾的中文短行（诗句、歌词）仍由英文那条老路合并（以前就有的，只是汉字之间不再塞半角空格）。
范围说明：「中文行并进更早的一块」会改变那一块的框，下一行再用英文老判据去比「最后一块」时，结果可能与以前不同——不含汉字的输入碰不到；汉字占多的页面上，819 页（合成、真实网页、对抗页）里老判据的 141 对合并丢了 1 对（维基文库《红楼梦》一页：`……世态，` + `之。诗曰：`；评审员 A 随机构造的 4 万页汉字占多的混排页里有 49 页丢了一对），所以「英文一个字不动」只对不含汉字、或没有中文行的输入严格成立。

**怎么改**（`sense/src-tauri/src/`）

- 新增 `capture/zh_wrap.rs`：纯函数，不碰 OCR / 窗口。`wrap_links` 先给每一行找「同列里紧挨在上面的那一行」、算出每一列的最右右缘，再逐对判定；`join_lines` 接两行文字；`script_counts` 数汉字与字母。
- `capture.rs`：`merge_lines` 先算每一行「应当并进哪一行」，再决定落进哪一块——英文老判据原样搬进 `joins_last`（只和最后一块比），否则看中文折行并进「同列上一行」所在的块（不一定是最后一块）；合并字段的取舍（沿用第一行的底色与字色、笔画框与遮盖范围取并集、缺一行就整块不给、空白取最窄、逐词框接上）一个字没动；`SENTENCE_END` 提成常量（内容与原来的内联字符串逐字相同）；`translate_target` 与新模块共用 `script_counts`，「中文为主」与翻译方向是同一个口径；新增 `rgb_triple` 把辅助程序已有的 `fg` 交给判据。
- 没有前端改动，没有 spec 字段改动，没有数据迁移，没有改翻译提示词。

**测试**

- Rust 121 → 176 个：`zh_wrap` 39 个（各判据的边界与阈值内侧——刚好落在阈值上的也钉住、每个收尾字符与引号逐个钉死、列表符号表、逗号与数字、CJK 范围的边、每条判据单独破坏时不连、菜单永远不连、对仗与等宽的标语 / 问答 / 分号列表、字色护栏（容差边界、一档灰、每一对都查、链接色把段落切开、灰色的摘要与来源标签不被带进来）、第三行 / 第四行印证、省略号、侧栏夹在中间不断段、2 倍图判决一致、行高取较大者（间隙、写满、首行缩进上限）、非有限数 / 零宽 / 零高……）；`merge_lines` 14 个（真 Vision 量到的一页文章、真 Vision 量到的侧栏 + 设置页 + 功能列表、等宽菜单、侧栏并排、各字段并集与字色取舍、`，` 结尾老路不再塞空格、英文逐字不变并把老判据的每个子条件钉住、2 倍图、输入顺序无关、翻译方向数全部块、辅助程序量到的字色三个通道一路交到判据）；真 Vision 2 个（新夹具 `ocr-zh-paragraph.png`、`ocr-zh-sidebar.png`，来源 HTML 在 `tests/fixtures/src/`，README 已补；断言只认 4–6 个字的短锚点与块的结构，并断言夹具的前提——等宽菜单确实是几行独立的 OCR 行、右缘差不到半个行高；两张图英文优先分别只读出 1 行 / 0 行，全靠中文优先那一遍）。前端 325 个、`tsc --noEmit` 不变。
- **变异检验**：对最终规则的 `zh_wrap.rs` 与 `merge_lines` 接线做了 178 个变异（每个常量上下偏移、每个比较的 `>` / `>=` / 取反、每个条件去掉或改成别的、`h` 取哪一行、整列最右缘取最大还是取最后一行、字色 / 对仗 / 第三、第四行印证各自拿掉、对仗的标点集合里少一个、收尾字符与列表符号表里少一个、合并字段的取舍……）。首轮击杀 173、存活 5、无效 0。存活的 3 个是测试缺口（半角分号、半角逗号的字位余量、「写满」刚好落在容差线上），补了用例后重跑全部击杀；剩下 2 个是等价变异——「几何不除以缩放倍数」（全部阈值都以行高为单位，除不除结果都一样）和「位置容差写成 `< window + 1`」（整数上与 `<= window` 相同）。第一轮评审后的规则上做过 159 个变异（击杀 149、存活 9 全是测试缺口，补测后全部击杀）、更早一版规则上做过 89 个，都已被这一轮取代。
- **与原型对拍**：Python 原型与最终代码的 Rust `merge_lines` 在 819 页上对拍：818 页逐页完全一致（块文本、行数都一样），剩下 1 页（维基百科首页）块的集合完全相同、只是两个 y 坐标只差 1e-7 的块先后顺序不同（两边解析浮点数后排序的先后不一样，不影响分块）。819 页是：378 页合成语料、73 张真实网页（我渲染的 19 张加评审员 A 的 54 张；其中 1 张没有识别出文字）、三批评审员造的对抗页（A 的 176 页，B 的 72 页和 120 页）；原型是评估收紧办法的工具，选定的组合移植到 Rust 之后，最终代码上又重跑了一遍。

**验证**（证据在本机，命令与产物见 `MAINTENANCE_RULES.md` §3 对应行；数字都是最终规则下重算的）

- **语料**（真 Vision，378 页：折行段落、文章、首行缩进文档、聊天、FAQ、通知卡、搜索结果、侧栏 + 正文并排、折行标题、居中文案；以及反例——菜单、侧栏、长标签紧凑菜单、设置页、表格、文件列表、新闻标题、无标记功能列表、键值对、日志、待办、歌词、诗、邮件列表、表单；苹方 / 宋体 / 黑体 / 冬青黑体，浅 / 深 / 暖色，1 倍与 2 倍图；每页自带真值，共 658 个真折行的相邻行对、1913 个相邻但独立的行对——相邻指按纵坐标排序，两行都有标注、不是同一组）：
  - 真折行对合并：**现有判据 20 / 658（3%）→ 本次 410 / 658（62%）**（提案原版 439）；1 倍图 366 / 588（62%）、2 倍图 44 / 70（63%）。分类看（真折行对：现有判据 → 本次）：整段正文类（文章、段落、首行缩进文档、FAQ，共 96 页）278 / 348（80%）；侧栏 + 正文并排的 12 页 47 / 53（89%，不跨栏找上一行、只和排序里的上一行比时只有 15 / 53）；搜索结果 40 / 60、通知卡 14 / 20、折行标题 16 / 32、表单 7 / 7、居中文案 7 / 26、聊天 1 / 38；**新闻标题 0 / 24、日志 0 / 25、表格 0 / 17、设置页 0 / 8——这几类一对也不合**（要么没有句末标点，要么每行写不满）。所以 62% 主要来自整段正文，别当成所有折行都能合。
  - **新增误合并 1 / 1913**（日志页里一对：`警告：……翻译请求可能会超时重试` + `正在检查依赖项...`，下一行以 `...` 收尾）；菜单、侧栏、长标签菜单、文件列表、设置页、表格、邮件列表、表单、待办、键值对、歌词、诗、无标记功能列表上新增误合并 **0**。现有判据自己的误合并 42 个（31 个是「标题 + 小写开头的网址行」，英文那条老路，没动；11 个是以 `，` 结尾的诗句）。
- **评审员造的对抗页**（专门造「几何上像折行、又带逗号 / 顿号 / 句末标点」的独立行，真 WebKit + 真 Vision）——提案原版 → 第一轮评审后 → 本次：
  - 评审员 A 的第一批 176 页（22 类：目录、对联 / 五七言诗、成语、名言、引用块、标题 + 摘要、新闻截断、聊天、日程、步骤、脚注、代码注释……）：独立行被错合 **72 → 3 → 1** 对（剩 1 对新闻截断：下一行以 `…` 收尾）；同一批页面里真折行合并 16 → 10（共 153 对）。
  - 评审员 A 的第二批 70 页（7 类，第二轮评审时新造：标题 + 同色 / 近色摘要、等宽标语 / 问答、分号列表、两条标题 + 一条短行……）：错合 **70 → 58 → 25**。剩下 25 对分布：同色的标题 + 摘要 13、两条等宽标题 + 一条以句号 / 省略号收尾的短行 10、分号列表 2；近色（差一档灰）的标题 + 摘要 23 → 0，等宽标语 / 问答 10 → 0。
  - 评审员 B 的 120 页（每页 4–8 行互相独立、带逗号的短句，行距 1.3–2.0，没有故意凑等宽）：错合 **19 → 4** 对，占 614 个相邻对的 0.65%（提案原版是 3.1%，9 页里有错合；现在 1 页：同一页上连着五条字数几乎一样、各带一个逗号的独立句）。
  - 评审员 B 的第一批 72 页（12 类各 6 页：聊天、键值对、日志、歌词、通知、设置、建议、表格、待办、折行段落、参考文献、新闻标题）：聊天、键值对、日志、歌词、通知、设置、建议、表格、待办上 **0 对错合**；折行段落 28 对、参考文献条目 8 对合并的都是真折行；**新闻标题 5 → 0 对错合**（连着三条宽度几乎一样、各带一个逗号、没有句末标点的独立标题——第四行印证挡住了）。
  - 评审员 B 的新闻卡片 60 页（209 张卡，标题折 1–3 行、摘要 1–2 行，字号 16–20）：标题与灰色摘要并进同一块 **2 → 0** 张。
- **真实网页**（真 WebKit 渲染 73 张，72 张识别出了文字：维基百科、MDN、Python 文档、中国政府网 / 新华网 / 人民网、36 氪、虎嗅、纽约时报中文网、界面、腾讯、豆瓣、少数派、V2EX、开源中国、BBC、VOA 等；我渲染的 19 张加评审员 A 渲染的 54 张）：合并的相邻行对 **提案原版 282 → 本次 238**（改动前的老判据只合并 30 对）；与提案原版相比少了 45 对、多了 1 对。少掉的 45 对里，7 对本来就是错合（36 氪的「标题 + 灰色摘要」两处、纽约时报中文网的两条独立标题、新华网的广告 + 页脚三处、虎嗅的截断标题 + 红色来源标签），38 对是真折行（没有句号的标题 / 摘要折行；整行是链接色的行把维基百科、MDN 的段落切开）——**为避免错合，真折行的合并少了约 13%（275 → 238 对）**。
- **真应用**（debug 构建 + `SENSE_DEV_CAPTURE_PNG` + 隔离 `HOME` + 本地假服务把发给模型的 `in` 数组记下来，截覆盖层窗口本身再与原图合成；对照是改动前的 debug 二进制）：
  - 折行段落夹具：OCR 10 行，改动前发给模型 10 条（句子在「可以翻译 / 你在屏幕上……」中间被切开），**现在 5 条**：标题、三个完整段落（汉字之间没有空格）、脚注。
  - 侧栏 / 设置页 / 功能列表夹具：OCR 19 行 → 19 条，顺序不变；**覆盖层窗口改动前后逐像素相同**。
  - 段落页的覆盖层：译文盖在原段落的位置、按原来的行距折行；字号按原文反推（放得下就是原文的字号，译文很长时缩小）；底色取自原图（覆盖层里最多的不透明颜色就是原图底色）。每段只有一个字号，不再是每行一个。首行缩进的段落，译文不再保留缩进（左对齐到块的左缘）。**译文很长时**（实测：三行中文的第二段，译成 172 个英文字符时放得下，译成 225 个字符的忠实译文就被截断）缩到 0.75 倍仍放不下，会截断并加省略号——这是合并成段的块只放原来那么多行、也不用右边的空白（`room`）带来的，见「已知限制」。评审员 B 在真 WebKit 里用真 `planBlock` 比了 49 个真实合并的多行块（终版规则；译文宽度取汉字宽度的 1.0–2.0 倍）：合并后被截断的比例**不比改动前每行各译各的更高**——选区右边只留 20px 时 1.4 倍的截断比例是 41% 对 90%，整页选区（用真实的右边空白）是 43% 对 57%：整段可以把末行的空位让给前面的行。
- **已安装的版本**（构建自 `7ed96bc`，含代码提交 `fb5b50d`；旧版备份在 `~/cpcsoft/SENSE-app-backups/SENSE-before-zh-merge.app`）：release 构建 58 秒、`codesign --verify --deep --strict` 通过；包里的辅助程序与仓库产物对 12 张夹具逐字段一致；新判据的字面量在安装版的可执行文件里能找到、上一版的备份里没有；进程存活、无崩溃报告、0 条 fault。**未验证**：已安装的发布版里真实的 `screencapture -i` 拖框与覆盖层（后台控制发不了系统选框的鼠标事件，发布版也关掉了 `SENSE_DEV_CAPTURE_PNG`），以及真实模型的翻译——需要你按 `⌃⌥⌘X` 拖一个折成多行的中文段落试一次。

**评审**（两位独立对抗评审，每位三轮；P0 / P1 清零后才进入下一步）

- **第一轮**
  - 评审员 A（判据算法与接线）：P0 无；**P1 三条，都是真页面上的错合**——①标题 + 灰色的一句话摘要被并成一块（B 末尾那一个「。」同时满足「像正文」和「有凭据」，36 氪两处；评审员造的设置页「标题 + 摘要」8 / 8 页错合）；②等宽的一列带逗号 / 顿号的行（诗、对联、四字格、名言、目录、同类标题：七言诗 7 / 8 页、目录 6 / 8 页，纽约时报中文网两条独立标题），起手一对成立后整列被拖进去；③省略号只认 `…`，Vision 把截断读成 `⋯`，截断的标题被当成没说完（虎嗅：标题 + 红色来源标签）。另：P2 测试和文档口径偏乐观、14 个变异存活；P3 `join_lines` 接缝只影响汉字之间的空格、英文老路在汉字占多的混排页上可能丢合并（已写进「不变的」）、`taken` 在第 1 步就标记（只会漏合，不会错合）。
  - 评审员 B（测试、夹具、覆盖层）：P0 无；**P1 一条**——「逐行独立、带逗号、排得紧」的列表，类内误合并率 3.1%（120 页里 9 页有错合），比第一版文档里「1 / 1938」的口径大一个量级；P2：我自己想的 191 个变异里 78 个存活（73 个是缺口：每个收尾字符与引号、2 倍图下的对齐、`h` 取哪一个、老英文路的子条件……）、两个真 Vision 用例比 README 说的脆（断言绑着 14–22 个字的整段文字，换一个字 46% 会变红，而且前提——等宽菜单确实读成几行——没被断言）、提示词里「每条尽量简短」与现在的整段输入不太匹配。两个「等价变异」他都核对成立；英文行为 30 万个随机场景 0 差异；覆盖层不比改动前更容易截断；夹具与 `src/*.html` 重新渲染逐字节相同。
  - **怎么修**（四条 P1 一起收，在我的评估框架上把两位评审员的数据、我的 378 页和 72 张真实网页放在一起量过每种办法）：加字色护栏（起手一对）、省略号补 `⋯` `‥`、顿号不算正文标点、对仗检查（逗号）、「只靠写满成立时第三行也要连得上」；补齐测试缺口（每个收尾字符、边界值、2 倍图、行高取较大者、相对整列最右缘、英文老路每个子条件）；两个真 Vision 用例改成短锚点 + 前提断言。代价：合成语料的真折行合并 439 → 417（67% → 63%）。
- **第二轮**（在第一轮的修法上复核；两位评审员的数字都与我的复算对上）
  - 评审员 A：P0 无；三条旧 P1——省略号**已收**、等宽带逗号 / 顿号的列**已收**、标题 + 灰色摘要**部分收**（灰色摘要收了，字色相同或相近的「标题 + 一句话摘要」仍会合并）；**新 P1 一条**：对仗检查只认逗号，等宽、用 `！。？；` 分隔的独立行（标语、问答、分号列表）两行就合——行里的句末标点还把「第三行印证」免了（他的新对抗页里标语 / 问答 5 / 10 页错合 10 对，分号列表 2 对）。P2：第三行印证放得太松（任何以句号 / 省略号收尾的短行都算，`查看全部。` `更多内容…` 把两条等宽标题带进来）；成段之后不再比字色（灰色的来源标签会被带进来）；字色护栏对整行链接色的行太钝；文档里几处口径。
  - 评审员 B：P0 无；第一轮的 P1（独立、带逗号、排得紧的列表）**部分收**（剩 `adv-news` 5 对与 `list-062` 4 对，都是连续等宽、各带逗号的残余）；第一轮的 P2 **已收**（变异 191 → 233 个，存活 78 → 21，21 个里没有守不住文档声称的东西；两个真 Vision 用例的前提都被断言了）；**新 P1 一条**：标题折成两行（第二行恰好写满）、后面跟灰色摘要时，字色护栏只查起手一对，「第三行印证」把摘要的第一行当凭据，成段之后不再比字色，摘要被并进标题那一块（他的新闻卡片页里 209 张卡有 2 张）。`adv-news` 的 5 对他定为 P2（写明的残余风险可以接受，但建议再挡一道）。P2 / P3：英文老路仍会把 `最近使用的项目` + `iCloud 云盘` 合成一块，README 里「永远不会合并」要带上限定；截断比例的条件要写上；夹具 README 里的间隙数字不准；12 个非等价变异存活（中文数字、退化的框、半角标点、`rgb_triple`）。
  - **怎么修**：字色容差 48 → 24（标题和摘要常常只差一档灰）并且**每一对都查**；对仗认全部句内标点——两个都是逗号时差 1 字还算，别的标点要完全相同（直接都放宽到 ±1 会让真实夹具里的一段真折行也被判成对仗，试过了）；起手一对只靠写满成立时，第三行只是写满、没有句号的话第四行也要连得上；补齐测试缺口（半角句末标点不算、中文数字序号、退化的框、字色三个通道、首行缩进上限按较高的行）；文档的口径和数字全部重算改正。**代价**：合成语料的真折行合并 417 → 410（63% → 62%）；真实网页 250 → 238（少的 12 对全是真折行：整行链接色的行把维基百科、MDN 的段落切开 8 对，字色容差 2 对，第四行印证 2 对）。
  - **量过、没采纳的建议**：①字色护栏只在两行都近乎无彩色（最大通道减最小通道 ≤ 24）时才否决——真实网页多合 8 对真折行（都是维基 / MDN），36 氪的两对仍被挡；没采纳是因为「蓝色链接标题 + 灰色摘要」（搜索结果）在这条规则下不再被字色挡住，我们没有这类数据可以量；②第三行印证不认省略号——只少 1 对错合，没有采纳；③只有 `。` 才免掉第三行印证（`！` `？` 不免）——真实网页少 2 对、对抗页没有变化，没有采纳；④第三行印证要求与前面各行同色——真实网页少 3 对、对抗页没有变化，没有采纳；⑤去掉「这两行里有 `。！？` 就免掉后面的行印证」，一律要后面的行印证——评审员 B 造的「每行是『短句。另一半』、行末没有标点」的 120 页对抗页错合从 9 页降到 1 页，但合成语料的真折行合并 410 → 380（少 30 对：段尾被截断、没有句号的摘要和片段）、真实网页 238 → 232（少 6 对），没有采纳——这是取舍，负责人可以改主意。
- **第三轮**（最后一轮，只复核第二轮的修法有没有收住、有没有新的 P0 / P1）
  - 评审员 A：**P0 / P1 无**。P1-a（对仗只认逗号）**已收**（标语 / 问答 10 → 0，分号列表 4 → 2，剩的 2 对是第一个分号位置差一个字）；P1-1 残余（近色标题 + 摘要）**已收**（近色 23 → 0；同色的 13 对没有挡住，按他第二轮的建议写成残余风险，他接受为 P2，92 张真实网页里一条都没撞上）。他复算的所有数字与我的一致；新造的 128 页对抗页（带字色变化的真折行段落等）和 18 张新渲染的真实网页上终版没有错合。P2：对仗只认「第一个标点落在同一个字位」，字数完全一样、逗号对句号差 1 位的独立行还会合（已写进残余风险，并记下试过「所有标点都放宽到差 1 位」会把夹具里一段真折行判成对仗，所以没放）；第三行印证仍然太松（已记）；字色每一对都查之后链接密集的段落合并率约减半（已把文档里「切开的各段仍各自合并」改成实际情况）。P3：高度比的数字过时、占位符、`first_mark` 把千分位逗号也算进去（都已处理或写进已知限制）。
  - 评审员 B：**P0 / P1 无**。第二轮的新 P1（标题折成两行 + 灰色摘要）**已收**：真 Vision 新闻卡片 60 页（209 张）标题与摘要并块 2 → 0，标题自己折行的多行块仍是 11 张；`adv-news` 5 → 0；变异 250 个（233 个里 19 个因规则重写锚点失效，换成 36 个针对新规则的），击杀 240、存活 10，**10 个都是等价或无害**，第二轮的 12 个非等价缺口全部击杀；他另把第二轮的规则抄进副本逐行比较：终版比第二轮只多出 3 个连接（都是真折行），少了 11788 个，没有引入新的错合路径；用 Rust 最终代码导出的连接对独立复算文档里的数字，全部对上。P2：这两行里有 `。！？` 时免掉后面的行印证，所以每行是「短句。另一半」、行末没有标点的独立行宽度碰巧一样就会合（他的 120 页里 9 页有错合）——不是必改，取舍见上面「量过、没采纳的建议」⑤；同色的标题 / 独立句 + 一句以句号收尾的话的发生率（他造的最坏版面：收尾行同色 33 / 120 页，同色新闻卡片 21 / 215 张，灰色的 0）——已写进残余风险。P3：规则表第 7 条②要提半角标点、覆盖层截断比例要换终版数字、夹具 README 补一句（都已改）。
  - 两位的结论：P0 / P1 清零，P2 / P3 照实写进「已知限制」，这一步结束。
- 没动的评审建议：提示词里「每条尽量简短，以适配原来的版面宽度」「相邻两条通常属于同一段内容」的措辞——条目现在是 2–10 行的整段，「尽量简短」可能让模型删信息而不只是压缩措辞；但提示词一改会影响所有截屏翻译，没有真实模型无法验证，所以留给下一步（改的时候要保住 `tools/mock-provider.mjs` 依赖的那句开头）。**（已处理：2026-10-31 用真实模型核对过，见上面的「验证 · 2026-10-31 — 截屏翻译提示词」——整套提示词没有让模型删正文，措辞没改（「相邻两条……」是否助长并回邻条没有单独测）；顺带发现整页条数对不上的老问题，试过的对齐写法没采用，建议另行处理。）**要放松判据：去掉 `wrap_links` 第 2 步最后那段（对仗检查 + 后面的行印证）即可，实测：合成语料的真折行合并 410 → 439 / 658、真实网页合并的行对 238 → 258；代价是评审员 A 的第一批对抗页错合 1 → 34 对、第二批 25 → 47 对、评审员 B 的 120 页 4 → 19 对、第一批 72 页的错合 0 → 24 对（表格、日志、键值对、建议、新闻标题也开始被合）。

**已知限制**

- **两行的段落，第二行很短又没有句末标点**（界面描述、聊天消息、折行的标题）：仍各译各的。放宽的方案（「孤立的两行 + 上一行 ≥ 10h 宽 + 有逗号句号」；在提案原版的规则上量的）在语料上多合对 41、多合错 2，风险是「标题 + 副标题」偶尔被合，没有开。
- **没有句号的整段**（两行都写满、两行里一个句末标点也没有，后面的行也没有印证）：新闻标题 / 摘要折行、聊天消息、界面描述——不合。真实网页上少合的真折行里约一半就是这一类，另一半是整行链接色的行把段落切开。
- 绕着图片 / 信息框排的窄段落：同列里别处有更宽的行时，窄的那些行不算「写满一行」（按口径里「同列里最宽的一行」比），不合。**备选方案（没做）**：最右右缘不按整列取、改按「句子段」取（一列里每遇到一个说完了的行就换一段）——378 页语料上结果完全不变，18 张真实网页多合对 8 对、没有错合；它改的是「同列里最宽的一行」的量法，属于口径，留给下一步由负责人定。
- 引用上标（维基百科正文）把一行的框撑高 30% 以上，行高差超过容差，段落被切成几截（每截仍合并）；整行是链接色的行因为字色护栏（每一对都查）也会把段落切开：切开的各段要各自重新过起手一对的几道关，所以链接密集的段落合并率约减半（评审员 A 造的 74 段密集链接的合成段落，第一轮评审后的规则合并 61 段，现在 30 段；整行链接色的维基 / MDN / Python 文档页是代价最集中的地方），1–2 行的短段不一定合得起来。把行高容差放宽到 40% 在真实网页上多合对 4 对，同时多合错 1 对（页脚里不同元素的小字；在第一轮评审后的规则上量的），所以没放宽。
- 相邻两行右缘差一个字（约 0.7 个行高）的起手一对不合：真实正文里这很常见，但「宽度只差一个字、各带一个逗号」的独立短句列表也是这个样子，口径选了不错合。
- 段尾带引用标记（`（4）`、`［4］`）的末行没有「句号收尾」的凭据。
- 对仗检查里的「第一个标点」把数字千分位的逗号（`1,299`）也算进去（正文标点的判定不算）：只影响含这类数字的行，没有构造出受影响的真实例子。选择题选项的字母序号（`A.` `B、`）算不算列表符号没有试。
- 窄栏（上一行不到 7 个行高宽，约 9 个字）、居中的文字、悬挂缩进的列表、日志里折行的尾巴、上一行恰好以句号收尾（各译各的，句子是完整的）：不合。
- **残余的错合风险**（都量过，都写进了「验证」的数字里；几何、标点上和两行段落一模一样，只有字色、字号、粗细、语义能分，而 Vision 的框高抖动太大——已合并的 691 对里有 193 对高度比 < 0.9——字号 / 粗细分不开）：
  - **字色、字号都一样的「标题 + 一句话摘要」**，以及字色一样的「几条独立的带逗号的句子 + 一句以句号收尾的话」：字色护栏只拦得住颜色不同的，摘要是灰色就挡得住。评审员 A 的第二批对抗页里同色的 13 对；评审员 B 造的最坏版面里，收尾行同色的 33 / 120 页、同色的新闻卡片（标题和摘要字色相同，字号字重不同）21 / 215 张，灰色的 0；真实网页里没有撞上（这些站的摘要都是灰色）。
  - **两条等宽、各带逗号的标题 + 一条以句号 / 省略号收尾的短行**（`查看全部。` `更多内容…` `没有更多了。`）：第三行以句号收尾就算印证，短行和一句话的最后一行分不开；评审员 A 的第二批对抗页里 10 对。
  - 连着四行（及以上）宽度完全一样、标点位置各不相同、行末都没有标点的独立行；分号列表里第一个分号的位置差一个字的（2 对）；以省略号收尾的截断行被当成段落的末行（评审员 A 的第一批里剩 1 对）。
  - **每行句中有句号、行末没有标点的独立行**（「短句。另一半」）：这两行里有 `。！？` 就免掉后面的行印证，只剩「宽度碰巧一样」一次巧合；对仗只拦得住句内标点位置相同的。评审员 B 造的 120 页里 9 页有错合（一块 2–5 行）。
  - **字数完全一样、句内标点位置不同的独立行**：对仗只认「第一个标点落在同一个字位」（逗号对逗号差 1 字也算，别的标点要完全相同），所以字数相同、逗号对句号差 1 位这类独立行还是会合（评审员 A 人为凑成等字数的列表里很多；自然内容里等字数的体裁——诗、对联、成语对、标语——标点位置通常完全相同，已挡住）。我试过把所有标点都放宽到差 1 位：合成语料少 5 对真折行，真实网页没变，但真实夹具里一段真折行（逗号第 8 位、句号第 9 位）会被判成对仗，所以没放。
  - 成段之后的行只比字色与几何、不再要求标点：字色相同的页脚小字、来源标签会被带进来。
  - 英文那条老路没动：下一行以小写字母开头的独立短行（`最近使用的项目` + `iCloud 云盘`）它照样合并——以前就有的。
- 合并成段的块只放原来那么多行（`lines`）、也不用右边的空白（`room`），译文比原文长很多时更容易被截断；改进方向是按块高多放几行、或用上 `room`，没做（不动覆盖层）。
- 以 `，` 结尾的中文短行（诗句、歌词）仍由英文那条老路合并，不看宽度；英文多行段落只会两两合并——都是以前就有的，没动。
- 判据的阈值取自 Vision 的框高与框宽（±2px 的抖动），夹具图依赖本机 Vision；换了系统版本后 `ocr-zh-paragraph.png` / `ocr-zh-sidebar.png` 的两个测试变红，先看 `sense-ocr` 输出的各行 x / y / w / h，再对照 `zh_wrap.rs` 开头的常量（见 `tests/fixtures/README.md`）。

**回滚**：`git revert` 本次代码提交，无数据迁移；回滚后折行的中文段落又各译一遍，以 `，` 结尾的两行汉字之间又有半角空格。已安装的版本见 `MAINTENANCE_RULES.md` §3 本次的部署行。

### 修复 · 2026-10-31 — 截屏翻译：中文截图读得出来了（OCR 语言顺序）

**现象**：框选中文界面（用户那张 WorkBuddy 侧栏截图），中文整行读不出来：`新建任务` 读成 `+ ST22193`、`助手` 读成 `B#`，要么干脆丢掉——**中文→英文的截屏翻译基本不可用**（英文→中文不受影响）。

**根因**：辅助程序给 Vision 的 `recognitionLanguages` 是 `["en-US","zh-Hans"]`。Vision 以第一个语言为主，等于拿拉丁文识别器去读汉字。

**为什么不能直接把顺序倒过来**（真 Vision 实测；两位评审员各自用上千张图独立复现过）

- 倒过来之后中文读得出来，但**英文截图会变差**：英文页面上的字符错误率 0.80% → 1.36%（12 张字体语料，6114 个字符），等宽 / 衬线体更明显；`API`→`APl`、`(BETA)`→`（BETA）`。
- 更要紧的是**图标、星级会被读成汉字**：菜单图标→`三`、复选框→`口`、日历图标→`曲`、★★★★★→`大實女實`。评审员 C 的英文类语料里，无条件倒序会让 14.5% 的图（1297 张里 188 张）冒出汉字，5.1% 的**翻译方向被判反**——Rust 的 `translate_target` 靠汉字数判断方向（汉字 ×2 ≥ 拉丁字母就译成英文），选区只有一行「★★★★★ Not bad」时，5 个汉字压过 6 个字母。
- 只数「连续的汉字」也不行：图标多半读成孤零零一个汉字，但星级、成排的图标会读成连着的好几个。
- 只看置信度也不行：档位（0.3 / 0.5 / 1.0）跟 Vision 的模型版本有关，换个系统版本就可能变（评审员用旧模型实测过，同样的杂音是 1.0）。
- 所以不能无条件倒过来：不含中文的图，输出必须和改动前一样。

**怎么改**（`tools/ocr.swift`，Swift；`capture.rs`）

- **两遍识别，挑一遍**：同一次 `perform` 里放两个请求（中文优先、英文优先），再挑。中文优先那一遍里，一行要有连续两个以上汉字、**并且英文优先那一遍解释不了**，才算「有真中文」的证据；有证据，整张图用中文优先那一遍，否则用英文优先那一遍——不含中文的图，输出与改动前完全一致（逐字段比，含逐词框）。
  - 「解释得了」：英文优先在同一位置（框重叠过半）读出的拉丁内容，和这一行去掉汉字之后的拉丁内容一样（编辑距离不超过 20%；`l`/`1`→`i`、`0`→`o`、`5`→`s` 这类常读混的字符先并成一类）。图标、星级在英文优先那遍里读成 `*****`，旁边的英文两遍一样——解释得了；真中文在英文优先那遍里读成乱码、被丢掉，或者在汉字的位置多出乱码字母——解释不了。两边都没有字母（英文优先把那里读成符号）时，置信度拉满（≥ 0.99）的纯汉字行仍算真中文——英文优先有时把整行中文读成符号或西里尔字母（`ВАЛА`）。
  - 整行都由方框、横竖线一类的字（`口回囗囚㗊凹凸三二一十丨`）组成的行是图标，不是文字，在所有证据档里都不算数。
  - 证据分三档：**强**——有一行置信度 ≥ 0.5，一行就够；**弱**——行行都只有 0.3（图标读歪的汉字几乎都是这档；每行都夹着表情符号的中文菜单也是），要 ≥ 6 行并且 ≥ 20 个汉字；**很短的选区**（识别出的行数 ≤ 10）——量凑不够，选一两行带图标的菜单项（`B 首页`，Vision 给 0.3）是最常见的用法，改看有没有「真词」：系统的中文分词（`NLTokenizer`，简体中文）在那串汉字里切出了由 ≥ 2 个不同的字组成的词、词盖住了那串汉字的一半以上（星级读成的 `众众公众` 里碰巧有个 `公众`，只盖住一半，不算），词里没有主要由方框字组成，并且这一行英文优先解释不了、或者置信度 ≥ 0.5（`Search 搜索`：英文优先把汉字丢了，剩下的 `Search` 两遍一样，靠 0.5 + 真词认出）。分词器第一次用才创建，英文图碰不到。
- **一遍失败不拖垮另一遍**：`perform` 里一个请求失败时会抛出，但另一个请求的结果已经有了；原来一抛就 `exit(3)`。现在用 `results == nil`（没跑出来）和空数组（跑完了、图里没字）区分，能用哪遍就用哪遍，两遍都没有才算失败。
- **OCR 超时 30 秒 → 60 秒**（`capture.rs`）：每张图做两遍，中文的大图更慢（5120×2880 的密集中文页在 M4 上要 10–12 秒），慢两倍多的机器就逼近 30 秒了。这个上限防的是卡死，不是慢。
- **测试**
  - `--selftest` 新增约 120 条字符串用例：连续汉字、两遍的挑选 59 种情形（真中文、星级、成排图标、评分条、框重叠边界、编辑距离容差、置信度例外、强 / 弱 / 短选区各档的边界、整行方框字、一个请求失败）、拉丁内容的键与编辑距离、真词判据。
  - `capture.rs` 新增 5 个用真 Vision 识别 `tests/fixtures/` 里 10 张截图的测试：中文页读得出来且方向判成「英文」、逐词框的宽度对得上；夹表情符号的中文菜单（每行都只有 0.3）读得出来；一行带图标的菜单项、一行中英混排读得出来；英文图标页 / 数量步进器 / 纯方框图标页不冒汉字；英文星级页（含只有一行星级的短选区、SVG 描边星）不冒汉字且方向仍是「中文」。夹具的来源与重做办法见 `tests/fixtures/README.md`。

**验证**（证据在本机，命令与产物见 `MAINTENANCE_RULES.md` §3 对应行）

- **识别**（真 Vision，渲染出的夹具逐行对真值，字符错误率）：中文页 1 倍图 67.7%（31 行里 13 行读不出）→ **2.9%**（全部读出），2 倍图 66.9% → 2.3%。繁体中文整页也读得出来；日文假名、韩文不识别（和以前一样）。
- **不退步**（两位评审员的语料 + 我自己的夹具，共 4031 张图：英文类 2600 张——英文页、图标界面、短选区、终端符号、星级评价、SF Symbols、条形码、符号页、降质的英文页……；中文类 1431 张——整页、菜单、带图标 / 表情的短选区、中英混排的单行……）：
  - 英文类误触发 7 张（0.27%），都是整页塞满方框图标 / 符号页（骰子、麻将、棋子、带圈数字）或一行 `Save As… ⇧⌘S`；其余输出与旧程序逐项一致。同一份语料上，无条件倒序是 188 张不同 / 66 张被带反，只做「解释得了」检查是 65 张不同。
  - 中文类读出中文 1249 张（87.3%）。分模式：中文菜单 181/192（94%）；带图标的 2–4 字标签单行 65/80；中文夹英文的单行 20/20；带词典词的菜单项加图标 83%、不带图标 100%、表情加词 90%、中英混排 88%（加图标 75%）；单个汉字 0%。
  - Swift 二进制与评估脚本的判定在这 4031 张上逐张一致（4031 张里 0 处不一致、0 次运行错误）。
- **真应用**（debug 构建 + `SENSE_DEV_CAPTURE_PNG` + 隔离 HOME + 本地 mock 翻译，截覆盖层窗口）：中文页 31 行 OCR → 30 块 → 翻译方向「英文」→ 译文原位替换，位置、字号、底色与原文一致；英文图标页、星级评价页方向仍是「中文」，没有汉字混进请求；一行 `B 首页` 走完整条管线。
- **已安装的版本**（release 包，`SENSE Dev` 签名）：包里的辅助程序自检通过，10 张夹具的输出与仓库产物逐字段一致；真屏幕上（原生渲染的窗口、WindowServer 合成的截图，1 倍屏）的中文页字符错误率 68.6% → 2.9%，英文页与旧版逐字段一致。拖框与覆盖层这条链路在已安装版本里没有实操（发布版关了 `SENSE_DEV_CAPTURE_PNG`），见 `MAINTENANCE_RULES.md` §3。
- **耗时**（Apple M4，评审员实测）：典型的 360×190 到 1100×780 的图 0.35–0.8 秒 → 0.5–1.8 秒（约 1.3–2.3 倍）；CPU 时间英文页约 2 倍、中文大图 3–4 倍；英文 2560×1440 的密集页 1.56 → 3.63 秒；中文 5120×2880 的密集页 2.6–3.0 → 10–12 秒（旧程序根本读不出那些字）。峰值内存 +10–25%，没有异常。
- **自动化**：Rust 121 个（原 116）、前端 325 个、辅助程序自检；对新逻辑做了 59 个变异（总是英文优先 / 总是中文优先 / 去掉「解释得了」/ 容差改 0、10%、50% / 重叠门槛 / 不并易混字符 / 不按位置排序 / 强弱证据与短选区各档的门槛、`&&`→`||` / 调用处丢掉置信度或把框传成 `.zero` / 真词判据与覆盖率 / 整行方框字的排除 / 置信度例外 / 一个请求失败的处理 / 两遍语言顺序互换……），59 个里 55 个被自检或 Rust 测试报出来；活下来的 4 个：置信度 0.3 的下限（本次没动的老逻辑，没有测试）、`perform` 抛错之后的取舍（要往 Vision 里注入故障才测得了；评审员用无效的 `revision` 手工注入过：中文优先失败时用英文优先、反过来也行、两遍都失败退出码 3）、分词器的语言（不钉：系统升级后分词数据可能变）、一个等价变异（`Set(token).count >= 2` 已经蕴含 `token.count >= 2`）。

**评审**（两位独立对抗评审，各四轮；P0 / P1 清零后才进入下一步）

- 第一轮：P0 无。**P1**——星级和成排图标会让英文页被判成「有中文」，整页改用中文优先那遍（乱码汉字进覆盖层、短选区方向翻反），两位评审员用不同的语料各自复现——已改成「解释不了」的判据。P2：全角标点切词（我加的，评审员的大样本显示收益为零还引入尾部误差）——撤掉；一个请求失败就丢掉另一遍——已修；测试里 `API Key` 贴着 I/l 读错的悬崖、词框完全没人测、方向没人测、30 秒超时在中文大图上余量不够、注释里「更快」的说法不成立、文档会过时——已修或写进已知限制。
- 第二轮：**P1**（评审员 C）——带图标的短中文选区（每行置信度只有 0.3）大半读不出来——加了「很短的选区」一档。P2：置信度 1.0 的纯汉字行被「两边都没有字母」抹掉、词框宽度断言贴着边、「解释得了」那层没有真 OCR 测试守着（补了 SVG 星夹具）、拿掉了一半的变异存活——已修。
- 第三轮：P0 / P1 无。P2：星级读成的汉字碰巧含词（`公众`）又被短选区一档采信——真词要盖住一半以上；整行方框字（`▢▢▢ Slots` 读成 `口口口`）算了强证据、方向被带反——整行方框字不算证据；`返回` 里的「回」被当成方框字——词里不算「回」；分词器每次都创建——改成第一次用才创建；若干变异存活（置信度例外、只看第一个词……）——补了自检。
- 第四轮：P0 / P1 无，两位评审员逐条复核了上面的修改，没有新的 P2。

**已知限制**

- **每次截屏的识别时间约翻倍**（见上面的耗时）。两个请求分成两次 `perform` 并不更快。
- **仍会误判（英文图被当成中文）**：整页塞满方框图标或符号（骰子、麻将、棋子、带圈数字）、`⇧⌘S` 被读成词 `公出` 这类，整张图改用中文优先那遍（英文单词多几处读错、半角括号变全角），图标位置多出几个汉字；选区只有这么几行时翻译方向还可能被带反。两位评审员的英文类语料里只碰到 0.27%；只有星级（或成排图标）的行、英文优先又把它整个丢了、中文优先还读出一行置信度 ≥ 0.5 的汉字，同样会被当成中文。
- **仍会漏判（中文读不出来，退回老办法，英文页保持原样）**：单个汉字的按钮 / 标签页（`译`、`首`）；系统词典里没有的两字词（`更多`、`我的`、`已选`、`星标`、`点赞`）加图标、又没有置信度 ≥ 0.5 的行；词里带「口、一、十、三」这类方框字的两字词（`窗口`、`入口`、`一起`、`十分`）在置信度只有 0.3 时；整行只有数字汉字（`三十`、`二十一`）；置信度只有 0.3 又被英文优先「解释」掉的中英混排行（`Mac 设置`）和图标加汉字行（约 7%）；汉字被读歪成词典里切不出词的串；繁体字的词（简体分词器认不出，整页的繁体仍读得出来）；日文假名、韩文、竖排文字；11 像素的浅色小字（两遍都读不出）；英文页上的「English | 中文」语言切换。
- 图里有中文时，整张图用「中文优先」那一遍：图标仍可能被读成汉字或符号带进译文（和英文图里被读成 `©` `•` 是同一类，没处理），英文单词的识别也略差一点。
- **中文软换行的段落不会合并**：`merge_lines` 只合并「明显被折断的一句话」（上一行以逗号、连字符结尾，或下一行以小写字母开头），汉字没有大小写，行尾也不一定有标点，所以一句话被折成两行时会分成两条各译一遍，译文可能不通顺；以 `，` 结尾的两行合并时中间会插一个空格。**本条当时没改，已在同日的「截屏翻译：折成多行的中文段落合成一块再翻译」一条里处理**（见上面），那一条里有合并的判据、现状与新的限制；汉字之间不再塞空格。
- 中文行的字号估计：夹具上平均误差 0.5px；评审员的 541 行语料平均约 8%，带全角括号（Vision 把半角 `(0)` 读成全角 `（0）`，按全角量会偏小约 13%）、数字加单位的行可能差 10–30%。
- 译文（英文）比中文长很多时的缩小 / 截断，沿用上一条里的行为。
- 夹具图依赖本机 Vision（识别模型随系统版本更新）和 macOS 自带的中文分词数据，所以真 Vision 的测试断言放得很宽；`ocr-en-icons-boxed.png` 还依赖置信度的档位（见 `tests/fixtures/README.md`）。没有 swiftc（`build.rs` 放了占位脚本）时那 6 个用到辅助程序的测试会直接跳过，`cargo test` 里仍显示 ok。置信度的档位和分词数据只在 macOS 26.6 上量过；辅助程序目前的最低系统版本跟着构建机走（26.0），发布前还要处理。

**回滚**：`git revert` 本次代码提交，无数据迁移；回滚后中文截图又读不出来。已安装的版本见 `MAINTENANCE_RULES.md` §3 本次的部署行。

### 新增 · 2026-10-30 — 中文输入先译成英文，再解析那个英文词

**需求**：「目前输入中文词汇是解析中文词汇的含义与用法，请改为输入中文翻译成英文，并解析该英文的含义与用法。」

**之前 → 现在**：输入「充电」，以前卡片是中文词「充电」本身的解析（拼音、英文释义）；现在卡片是译出来的英文词 recharge 的义项表
（IPA、按常用度排序的义项、每个义项的英文例句与中文译文），标题上方多一行「充电 → 英文」。英文输入不受影响。

**做法**

- 提示词：英文输入仍用原提示词（`system-word.txt`，一个字节没动）；中文输入在它后面追加 `system-word-zh.txt` 一节——先选译词
  （取中文词最常用的意思；选的英文词自己最靠前的义项应当就是用户要的意思，如「充电」选 recharge 而不是主义项是「收费」的 charge；
  其它常见译法写进 notes「也可译 xxx」；成语取英文里相当的说法；专名取通行写法），再按原规则解析。
  语种要求写成「哪些字段只写英文」的负面清单（word、gloss_en、collocations、synonyms、例句的 text / target_span、易混词的 word），
  并明说 scene / domains 仍是中文——评审指出白名单写法漏了它们，模型照字面会写成英文，而 zod 会把非法 scene 悄悄改成「日常」。
  按 `spec/prompts` 的工程备注「示例只留一个」，没有往提示词里加完整示例（没有基准分数据支持加）。
- 缓存：key 里的提示词指纹按输入语言取（`commands/lookup.rs` 的 `lookup_key`，写缓存与标过期共用一处）。**英文 key 与改动前逐字节相同**：
  英文提示词指纹 `c29d39c6…3922d8` 改动前后一致（评审员在 `git archive HEAD` 副本里独立复算，并用 Python 再算了一遍），
  已缓存的英文词条继续有效；中文词条的旧缓存因指纹变化自然失效（每个中文词多问一次）。
- 契约：字段名没动、没加字段。**但 `word` / `lang` 在中文输入时的含义有意偏离 spec 的字段说明**（spec 写 `word` = 原词、`lang` = 查询语言）：
  现在 `word` 是译出来的英文词、`lang` 是 en（词条本身的语言），用户输入的中文由前端的 `query` 带着。这是需求本身的必然结果（卡片就是英文词条），
  已写入 `MAINTENANCE_RULES.md` §3，**请负责人确认**。连带影响：payload 不再记录用户输入；缓存表 `entries` 的 `word` / `lang` 列存的是输入
  （目前只有写入、没有读取）；`SENSE-v1.0/spec/benchmark-50.csv` 里 zh2en 那 25 行的金标是「一词多译」，新行为一次只给一个译词，旧金标不能再当验收口径。
- 校验（硬约束 5）：中文输入拿回的词条**只看词本身**——词里还有汉字（`充电`、`WeChat (微信)`）算「没译成」，按校验失败处理：先 `invalidate_lookup`，
  再以温度 0.2、跳过缓存重试一次；重试仍没译成就**降级**：照样展示拿到的词条，卡片上方用琥珀色横幅写明
  「没能把「充电」译成英文：模型给的词条里仍是中文词，下面按原样展示」，且这张降级卡不留在缓存里（不许假装成功）。
  词是英文、`lang` 却照抄成 zh（spec 里 `lang` 的字面含义本来就是查询语言）：词是对的，不重试，`lang` 归一成 en。
- 界面：卡片标题上方的「充电 → 英文」行（读屏读成「充电 译成 英文」）；输入框占位符「查一个词（中文会先译成英文）」与空状态文案说明这一点；
  标题带完整的词作 `title`（4 个单词的译词在窄窗口 + 大字号下会被截断）。流式预览：中文输入时，词还没流出来（或模型给的就是中文词）就不画中文卡，
  显示骨架屏，不再「先画一张中文卡、重试时再整张换掉」；同时修掉原有的小毛病——流式阶段没有可画的预览时不再闪一下首页。

**影响面**：`prompts.rs`、`commands/lookup.rs`、`store.ts`、`SenseCard.tsx`、`LookupView.tsx`；新增 `translated.ts`、`system-word-zh.txt`、
测试用的 `lib/testing.ts`；`tools/mock-provider.mjs` 认得中文输入（只有 system 里带「# 中文输入」一节才回英文词条，否则回中文词条——
Rust 一侧要是忘了发这一节，无 Key 的端到端会变红），并新增 `UNTRANSLATED=1` 模式模拟不听话的模型。

**验证**

- 前后端单测：中译英判定、lang 归一、预览是否该画、store 的各条路径（一次成功 / 缓存命中 / 缓存里留着中文词条 / 重试成功 / 重试降级 / 重试请求失败 /
  降级路径里用户改查别的词 / untranslated 不残留）、两份提示词互不连累、英文提示词原样、缓存 key 随语言而变、`lookup` 发给模型的消息按语言取提示词、
  `invalidate_lookup` 与写缓存命中同一行、TS 与 Rust 的汉字范围对拍、结果卡渲染（横幅 / 「充电 → 英文」行 / 骨架屏 / 预览 → 最终结果的树形一致）。
- 变异测试（在隔离副本里改代码看测试红不红）：TS 55 个、Rust 16 个变异，评审员另做 29 个；发现的存活变异（接线、key 一致性、降级路径的竞态检查、
  横幅与「不许假装成功」的可见部分）都已补测试杀掉，剩下的只有等价变异。
- 真 WebKit（Swift WKWebView 小程序加载同一个页面，模型由 mock 提供）：输入「充电」→ 骨架屏 → 英文预览（带「充电 → 英文」与「还在加载」）→ 最终卡片 recharge，
  notes「也可译 charge」；预览阶段点开第 1 个义项，流式结束后仍是展开的；第二次命中缓存（本地缓存 · 0 ms）；`UNTRANSLATED=1` 下重试一次后降级，
  横幅在卡片上方，再查同一个词仍重新请求（降级卡没进缓存），英文输入不受影响。
- 真机（装到 `/Applications` 后，真实模型 deepseek-flash，用 computer-use 在真实窗口里输入）：「充电」→ recharge（3 个义项，易混 charge / refill，备注「也可译 charge（口语）、top up（充值场景）」，scene 是中文）；
  「落实」→ implement；「画蛇添足」→ overdo；「交代」→ explain；卡片标题上方都有「→ 英文」；流式阶段先骨架屏、再出英文预览，没有闪过中文卡；第二次查「充电」命中缓存（本地缓存 · 0 ms / 0 请求）。
  Keychain 授权弹窗由负责人亲手点了「始终允许」。
- **仍没系统验证**：译词质量的统计（重试率、降级率、scene / lang 的遵从率）需要更多样本；本机验证只试了 4 个词。观察：成语「画蛇添足」模型取了单词 overdo，而不是英文里相当的固定说法 gild the lily
  （提示词写了「成语、俗语优先取固定说法」；按 `spec/prompts` 的「加示例前先看基准分」，没有基准分数据就不擅自加示例，要不要收紧看你的偏好）。

**已知局限**（评审提出，未在本次处理）：不听话的模型每次中文查询固定 2 次请求、降级卡不缓存；降级后没有「重试」按钮（再按一次 Enter 即可）；
备选译法只写在卡片底部的 notes 里，不能点；`route.ts` 的汉字范围（含扩展 A 区）与 `detectLang` / Rust 的 `detect_lang` 不一致（只含扩展 A 区汉字的输入极罕见）。

**回滚**：`git revert` 本次提交；中文词条缓存因指纹变化而重建，不需要手动清库。

### 新增 · 2026-10-30 — 窗口左上角红黄绿三颗灯，四边四角可拖拽缩放

**需求**：「给这个软件左上角添加关闭、隐藏、缩放的按钮，并在软件的四周边框添加可拉伸的功能。」

**三颗灯**（标题栏最左，`features/window/WindowControls.tsx`；悬停显示符号与说明）

| 灯 | 作用 | 实现 |
|---|---|---|
| 红 | 退出应用（等同 ⌘Q） | Rust `quit_app` → `app.exit(0)` |
| 黄 | 隐藏窗口（同 Esc；快捷键仍可再呼出） | 已有的 `hide_window` |
| 绿 | 放大到屏幕可用区域（不含菜单栏与 Dock），再点还原 | Rust `toggle_zoom` → tao 的 maximize / unmaximize |

红 = 退出、黄 = 隐藏是**负责人 2026-10-30 明确选定**的（原话里「关闭」「隐藏」是两个词，需要两者不同）。评审曾建议把红灯改成隐藏：误点红灯会退出，
丢掉只存在内存里的东西（正在翻译的长文、输入框里的字），快捷键也不再响应、要手动重开；13px 的红点离黄点只隔 8px，容易误点。负责人看过这些理由后仍选了「红 = 退出」。
想改，改 `WindowControls.tsx` 与 `quit_app` 一处即可。

**四边四角缩放**：旧版其实能缩放——系统对无边框窗口自带缩放，但那个缩放区只是窗口最外缘约 3px 的一圈
（2026-10-30 在已安装的旧版上实测：从外缘内 3px 处向内拖，上下左右四条边都能缩；内 4px 起就不行了），而可见的面板比窗口缩进 12px（外层透明边距），
用户去抓看得见的边框什么也不会发生，只有右下角那个小标记好找。另外 tao 0.37 的 `drag_resize_window` 在 macOS 上直接返回
NotSupported（静默无效），没法从前端发起系统缩放。所以 8 个把手（上下左右 + 四角）覆盖从窗口外缘到面板内 4px 的 16px 宽带，
前端跟踪指针、算出新外框（`lib/windowFrame.ts`：`resizeFrame` 拖左 / 上边时对面那条边不动、缩到最小尺寸 760×720 就停；
`createDragSession` 管一次拖拽的时序），经「只留最新」的发送器（`createFrameSender`）交给 Rust 的 `set_window_frame` 一次设好位置和大小。
右下角保留原来的可见小标记。把手最外 3px 与系统缩放区重叠：评审抓 AppKit 的调用栈确认，落在那 3px 里的按下由 AppKit 先处理
（迟滞判断后进入系统缩放），网页收不到 pointerdown，两套机制不会同时触发，往里的部分归把手。

**权限**：前端不再直接改窗口——删掉了 `core:window:allow-set-size`；改大小 / 位置、放大还原、退出都走 `window.rs` 里的命令，
命令只对主窗口生效（截屏译文窗口调用会被拒），传入的数先校验：有限数、宽高夹进 [760×720, 8192]、**坐标夹进 ±100000**
（评审在真实 AppKit 上复现：|坐标| 逼近 2^31 时 AppKit 抛未捕获异常，整个进程退出）。

**实测发现并处理的坑**（真实 Tauri 调试构建，1920×1080，菜单栏 30px）

- 往上拖顶边拖进菜单栏：请求 y=10，系统把窗口按回 y=30，高度却照给的，底边被顶着往下跑 20px。→ `keep_below_menu_bar`：顶边到可用区域顶就停，底边不动。
- 放大后外框恰为可用区域 (0, 30, 1920×960)，再点还原与放大前逐像素一致；缩到比最小尺寸还小会被夹到 760×720。
- 拖拽时松手可能丢（窗口被快捷键 / Esc 隐藏、右键菜单打断）：评审指出旧写法会留下监听器，窗口再出现后没按着键移动鼠标也会缩放（旧的右下角把手同样有）。
  → 移动事件里主键已松开、窗口失焦、指针捕获丢失都会收尾。
- **装到本机后用真实输入实测发现的 bug（已修，`8519f7c`）**：上面「主键已松开就收尾」的判断让合成鼠标事件下的拖拽起不来——WebKit 的 `PointerEvent.buttons`
  取自系统当前的按键状态，辅助功能 / 远程控制 / 自动化工具发来的合成事件，按下和拖动期间都是 0（我在 WKWebView 里用合成 NSEvent 复现并确认），第一个移动事件就被当成已松手。
  真实鼠标的 `buttons` 为 1，不受影响，但不该靠这个假设：现在只有按下那一刻就带着主键值才信后面的 `buttons`，合成事件环境靠失焦 / 指针捕获丢失 / pointerup 收尾。有回归测试。

**已知边界**（评审提出，都是 P3 或没条件验证）

- 标题栏双击是 Tauri 内置的，已放大时能还原，但未放大时放不大（无边框窗口的 `is_maximizable` 恒为 false），放大请点绿灯。
- tao 判断「已放大」只比较大小：手动把窗口拖到恰好等于可用区域大小再点绿灯，它当作已放大，还原到自己的默认位置（50,50）800×600；
  放大后可用区域变了（Dock 自动隐藏、换分辨率）再点绿灯，会把过期的放大外框当成「标准外框」，回不到原来的小窗——和系统自带的 zoom 是同一种语义。
- 放大带动画，主线程被占住约 0.35 秒。
- 系统缩放区（最外 3px）有 ⌥ 对称缩放、⇧ 等比、双击边缘贴屏幕边，把手没有；系统那一圈是单次原子设置，把手是 IPC 往返、先设大小再设位置，跟手略有延迟。
- 没验证：真实鼠标悬停时 3px 圈里的光标（系统的还是页面 CSS 的，方向一致、最多是样式差异）、角区实际多大、窗口拖到屏幕外是否继续收到移动事件、多屏 / Retina / 菜单栏自动隐藏、
  `set_size` 再 `set_position` 的中间帧是否撕裂（没有逐帧观察）。

**验证**

- 旧版实测（已安装的 SENSE.app，后台鼠标拖拽）：从外缘内 2px 处拖，右边 960→902 宽、下边 900→852 高、左边 x 480→529、上边 y 60→99；右边按距外缘 3px 能缩（853→847）、4px / 5px / 8px 都不动——系统缩放区存在，但只有最外缘约 3px。
- 真实 Tauri 调试构建里的一次性自检（已删除，不入库）：放大 / 还原 / 右下角 / 左上角 / 缩到最小 / 回原位，每步读回外框，数值见上。
- 真机（装到 `/Applications` 后，用 computer-use 的后台点击 / 拖拽）：绿灯放大到 (0,30) 1920×960、再点还原到 (480,60) 960×900，与放大前一致；黄灯隐藏（进程仍在），`open -a SENSE` 能再呼出且保持大小位置；
  红灯退出（进程退出、无崩溃报告、统一日志无 error / fault），重新打开正常；系统缩放区（距外缘 2px）右边 960→920；把手区（距外缘 10px）：右 960→920、左 x 480→520 且宽 920→880（右边界不动）、
  上 y 60→98 且高 900→862（下边界不动）、下 862→822、右下角 880×822→840×782、左上角到 (560,138) 800×742（对角点不动）；往里拖过最小宽度被夹在 760。
- 真 WebKit（合成 PointerEvent + IPC 垫片）：8 个把手位置与鼠标指针形状；8 个方向的外框计算；缩到最小后对面边不动；右键不触发；
  量外框期间松手不留监听器；IPC 很慢时 60 次移动只发 18 次、最后一次到位；松手丢了 / 窗口失焦后不再改窗口；三颗灯各自触发对应命令，header 仍是拖动区、灯不是。
- 单测：`windowFrame.test.ts`（含「最小尺寸三处对得上」：tauri.conf.json / window.rs / windowFrame.ts；`createDragSession` 的时序）、
  `WindowControls.test.tsx`（三颗灯各接各的命令、失败不抛、八个把手与指针形状）、`window.rs` 里的外框校验与菜单栏夹紧。

**回滚**：`git revert` 本次提交（会同时恢复旧的右下角把手与 `allow-set-size`）。

### 新增 · 2026-10-30 — ⌘+ / ⌘- / ⌘0 缩放界面字号

**需求**：「给这个软件里呈现的文字添加可使用键盘上的快捷键（command++、command+-、command+0)缩放字体的功能。」

**做法**：给面板内容套一层 CSS `zoom`（App 里的字号全是 px 写死的，改根字号不起作用），所以缩放的是整张面板里的内容——文字连同它的间距，
和浏览器的 ⌘+ / ⌘- 一样；窗口外圈的透明边距、缩放把手、右下角提示条不跟着缩放。

- 档位 70%–160%，每按一次 10 个百分点；⌘= 与 ⌘⇧=（美式键盘上的 +）都算放大，小键盘的 + - 0 也行；⌘0 还原到 100%。
- 按 `event.key`（打出来的字符）认键，不按物理位置；要按住 ⌘ 且不带 ⌃ / ⌥；输入法组字中不拦。没按 ⌘ 时打 + - 0 不受影响；
  设置页里录制新快捷键时，录制器在捕获阶段先吞掉按键，字号不会跟着变。
- 到头了会在窗口底部短暂提示「字号 160%（已是最大）」，不然按了没反应像坏了。标题栏右侧的提示加了「⌘± 字号」。
- 记住上次的字号（`localStorage` 的 `sense.ui-scale`，只存一个倍数；API Key 等机密仍然不进前端存储），重启后恢复。存储不可用时这一轮照样能用。
- 标题栏同时调整：「查词 / 设置」不换行、右侧提示放不下时截断（放大到 160% 时原来会被挤成竖排）。
- **评审 P1 已修**：zoom 子树里 `position: fixed` 的东西，写进去的 left / top / width 会被再乘一遍倍数，而坐标来自视口——长文阅读视图的划词浮层在字号 ≠ 100% 时
  错位、被窗口裁掉（130% 时右缘到 1040 > 960，160% 时靠右选词整个落到窗口外，70% 时跑到选词的左上方）。现在倍数经 `UiScaleContext` 交给 `LongTextView`，
  `glossPosition` 在设备坐标里夹紧（浮层自己的宽高随 zoom 放大，也算进去），最后除以倍数；倍数为 1 时与原来的算法一致。

**验证**（真 WebKit：用合成的 NSEvent 按键送进 WKWebView，不是 JS 派发的假事件）

- ⌘= → 110%，⌘⇧= → 120%，⌘- 回 110% / 100% / 90%，⌘0 → 100%；WebKit 给出的 `key` / `code` 分别是 `=`/Equal、`+`/Equal、`-`/Minus、`0`/Digit0；小键盘 `+`/NumpadAdd 等也认。
- 没按 ⌘ 时在输入框里打 `0+-=`，文字原样进去、字号不变；录制快捷键期间按 ⌘= / ⌘- 字号不变。
- 放大到 160% 与缩小到 70%：标题栏高度 118 / 52（理论 117 / 51），面板外框尺寸不变，无横向溢出；窗口缩到最小 760×720 时 100% 与 160% 的标题栏都不重叠、不换行（160% 时右侧提示被截断成省略号）。
- 新进程重新加载：偏好读回 1.3 并应用。
- 130% 下长文左右栏同步滚动仍正常：停手后 0 个事件，两栏比例一致（0.12 / 0.12）。
- 真实的长文阅读视图里，100% / 130% / 160% / 70% 四档、三个点击位置（含靠右、靠下）：划词浮层的 left / top / 宽都与预期一致（宽 = 300 × 倍数），始终在窗口内。
- 单测 `uiScale.test.ts`：档位、到头、浮点误差、按键判断（含非美式布局、组字、带 ⌃ / ⌥、小键盘 key 取不到时靠 code 兜底）、提示文案、偏好读写（存储会抛 / 越界 / 损坏）；
  `reading.test.ts` 里 `glossPosition`（不缩放时与原算法逐点一致、各档位浮层整个留在窗口内、窗口比浮层窄时夹到 0）。

**没验证**：⌘+ / ⌘- / ⌘0 在装好的真实应用里的按键（后台控制发不了这类按键；申请全屏控制没得到回应——需要你自己按一下确认；全局快捷键 ⌃⌥⌘Space 同理）；真实输入法在 zoom≠1 时的候选框定位；Retina 屏（本机 DPR=1）；非美式键盘布局（评审推断：AZERTY 上数字键要按 ⇧，`event.key` 是「à」而不是「0」，⌘0 可能不触发，未实测）。

**回滚**：`git revert` 本次提交；已保存的字号偏好留在 `localStorage` 里无害（旧版本不读它）。

### 修复 · 2026-10-30 — 截屏翻译：译文的位置、字号、背景色与原文一致

**现象**（用户反馈，附截图）：截屏翻译出来的字号忽大忽小——同一屏里字号相同的几行，译文有的巨大、有的很小；覆盖块是写死的近黑色（`rgba(14,14,18,.96)`），压在 `#1f1f1f` 的深灰侧栏上成了一块块黑斑；个别块的右边还露着原文的残影。要求：译文与原文**位置一致、大小一致、背景色与原文背景色一致**。

用真应用（debug 构建 + `SENSE_DEV_CAPTURE_PNG` + 隔离 HOME + 本地 mock 翻译）喂一张同款深色侧栏，原样复现了这些现象；下面的原因是量出来的，不是猜的。

**原因**

1. 字号来自 Vision 的**框高**，而框高很不稳：同样是 13px，只有小写字母的 `more` 框高 10，带 g / y 的 `gypsy jugs` 19，被图标撑开的 `80 More` 也是 19；再钳在 12–26px、溢出时逐级缩小——于是忽大忽小。同一批 76 个块上，旧算法的字号平均误差 1.84px、最大 12px，只有 59% 在 1px 以内。
2. 底色、字色是写死的，和原图无关。
3. 覆盖块只有 Vision 的框那么大；Vision 偶尔漏掉字尾（`(BETA` 少了右括号），原文就露出来。

**怎么改**

- **辅助程序（`tools/ocr.swift`，Swift）读像素**
  - 整张图先转进 sRGB：截图带的是显示器的色彩空间（新 Mac 多半是 Display P3），当 sRGB 用饱和色会发灰。
  - 对每个 Vision 行框算出：底色（窗口里出现最多的颜色，纯色底取精确值——白底是 255 不是 254）、文字色（反差最大的 20% 笔画像素的均值）、笔画紧包围盒、笔画右边的空白宽度、**允许遮盖的范围**（笔画外扩，每一侧只扩到下一个非底色像素为止——遮盖块不会盖到隔壁的色块和分隔线上）；并输出逐词框（`words`），译文字号靠它反推。
  - 线条不是笔画：把 Vision 框的每一列（或每一行）都占满、并且在框外继续延伸的——表格线、分隔线、色块的边——不算；竖笔和下划线最多越出框一点点，照常算笔画。
  - 渐变底：留白带的颜色平滑地变了一大截时，底色取两端的平均；渐变陡到远端会被当成笔画时保守处理（整个框外扩着盖，不给笔画框和字色）。出现最多的颜色占窗口一半以上的是「平色 + 软边（圆角、阴影）」，不当渐变。
  - 所有新字段都可缺省；对非有限数（会让 `JSONSerialization` 抛 `NSException`、整个进程崩掉）和超大图（> 4000 万像素）有守卫；带 `--selftest`（合成图自检，不碰 Vision），`cargo test` 会运行它，并核对产物不比源码旧。
- **Rust（`capture.rs`）**：解析新字段（旧版辅助程序的输出照样能用）并换算成逻辑像素；合并多行时，笔画框和遮盖范围取并集（任一行缺就整块不给）、右边的空白取最窄的（`0` 是「量到了」，和「没量到」区分）、底色字色首行缺失用后行回填；译文与原文只差空白的块标 `unchanged`；译文全部原样保留时，把覆盖层窗口放大到能放下一条说明（300×84）。
- **前端（新增 `overlayLayout.ts`，纯函数排版；`TranslateOverlay.tsx` 改为按排版结果渲染）**
  - **原文字号**：对每个词，用 canvas 找一个字号，让它在该字号下的宽度恰好等于「逐词框宽扣掉边距」（框宽 ≈ 真实宽度 × 1.024 + 2.5px，是用真 Vision 在 213 个词上回归出来的），按词长加权取中位数；行首被读成单个字符的图标自己成一个词、不参与；最后把相差 10% 以内的吸附成一档（0.5px）。译文用同样的字号。估不出来的块（整行只有单个字符）靠拢最近的已吸附字号，再不行才退回按框高估。
  - **位置**：译文从原文笔画的左边起笔，竖直方向对齐笔画中心；单行译文比原文长时，先往右边的空白里延伸，不够再缩小（最多缩到原字号的 0.75 倍），仍放不下就截断、加省略号并标出来；多行段落按原行距折行（遵守标点禁则）。
  - **底色、字色**：取自原图；字色和底色的对比度不到 3:1（采样落在淡边上）、或没采到时，在米白和近黑里挑对比度高的。
  - **原样保留的不动**：译文和原文一样的块（命令、版本号、专有名词）不盖不画，原像素原样保留——粗体标题不会被换成常规字重；全部都一样时覆盖层给一条说明，别让人以为没反应。
  - **健壮性**：后端的数据不可全信。IPC 边界上先清洗（非数组是格式错误，不再当成「没识别到文字」）；排版逐块 try/catch，出错退回最简排版；画的部分包在错误边界里，出错最多退成一条带着译文的提示，Esc / 点击 / 失焦关闭的处理器住在外层、一定还在——否则渲染一崩，屏幕上会留下一个关不掉、看不见的透明置顶窗。
  - 后端是旧版（没有任何新字段）时，退回固定深色底、按框高估字号、能折行。

**验证**（证据都在本机，命令与产物见 `MAINTENANCE_RULES.md` §3 对应行）

- **真应用对比**（debug 构建 + `SENSE_DEV_CAPTURE_PNG` + 隔离 HOME + 本地 mock 翻译，截覆盖层窗口本身再与原图合成）：深色侧栏、浅色文章页、三种底色 × 11–32px 的大夹具、渐变按钮 / 卡片、表格。改动前同一条链路（旧二进制 + HEAD 前端）复现了用户截图里的现象；改动后黑块消失、各行字号与原文一致，粗体标题、版本号、三个灰点是原像素。
- **字号**（真 WebKit，真 canvas 量字，和夹具真值逐块比）：76 块（4 张图，含 2 倍图按 Rust 的换算规则离线验证）平均误差 **0.54px**、最大 2px、93% 在 1px 内、71% 在 0.5px 内；深色侧栏 8 块平均 0.13px；中文行 8 行平均 0.7px。同一批块上旧算法 1.84px / 12px / 59%。
- **底色**：与真值 0 处不符（深灰 / 白 / 蓝三种底）。**位置**：左边界偏差 ≤1px，竖直中心偏差平均约 0.5px（最大 2.6px）。
- **遮盖**：表格 32 格无一格的笔画框超出 Vision 框 3px、表格线完好；被蓝色面板截断的那一行，面板里被改动的像素 152 → 0；侧栏、文章页里没被盖住的原文笔画（Vision 框内）0 个（大夹具里数出的 204 个，是被蓝色面板截断那一行的框里的面板像素，本来就不该盖）。
- **自动化**：前端 325 个（原 234）、Rust 116 个（原 102）、辅助程序自检；对新逻辑做了变异检验（Swift 约 40 个、Rust 8 个、前端约 60 个），逐个看自检 / 单测能不能报出来，最终全部击杀（等价变异除外）。过程中发现并补上了不少「用例本身没咬合」的地方（例如抗锯齿时字色不能被淡边拉淡、紧贴左边的色块、字色统计要排除贯穿框高的竖线、标定常量要用字面量钉住），评审员另外报告的 19 个前端存活变异也都补了用例。
- **评审员的压测**（独立复现）：`analyzeLine` 约 400 万次随机输入 0 崩溃、0 条不变量违例；平色 1500 例、渐变 1142 例与评审员验证过的修法逐例一致；5120×2880 / 169 行耗时 1.5s（原 1.6–1.8s）。

**评审**（两位独立对抗评审，各两轮；P0 / P1 清零后才进入下一步）

- 辅助程序 + Rust：P0 无。**P1**：渐变底（笔画包围盒被渐变误判成「色块」截断，译文旁露出原文尾巴，比改动前还差）——已修。P2：线条判据被表格线压进框、合并语义（`room` 的 0 被吞、首行没框时错位）、逐词框缺 `isFinite`、辅助程序自检会被旧产物蒙混、自检的变异存活——已修或补用例。**第二轮**指出我第一轮修复引入的 2 个回归：平色 + 软边被误判成渐变（蓝色按钮颜色整个反过来）、大图上高竖笔 / 下划线被当成线条——已按评审员验证过的思路修复，并补了专门的用例。
- 前端：P0 无。**P1**：中灰底上白字只有 2.4:1（固定亮度阈值 0.4 偏高）、缺 `lines` 时多行块被压成一行、数据缺字段时渲染崩溃会留下关不掉的透明窗、全部原样保留的提示条在小选区被裁——已修。P2：无 canvas 时静默不折行、标点禁则、估不出字号的块、`fitText` 在 `1e300` 上死循环等——已修。**第二轮**：`blocks` 里混进 `null` 仍会整树崩溃（改为错误边界 + IPC 边界清洗，并在评审员的真 WebKit 场景里确认 Esc / 点击仍能关闭）、我加的「标点悬挂」没有上限（目录点线会变成一整行溢出、被窗口静默裁掉）——已修。

**已知限制**

- **图标被 Vision 读成 `©` `•` `@` 之类的字符**：这个现象本次没处理——译文里会带着这个符号、原来的图标被盖成一个字符（用户截图里的 `@ 已计划`、`Φ 库` 同源）。需要识别「行首图标」并保留原像素，是另一件事。
- 粗体 / 半粗体：字号估大约 4–7%（≤1px），译文画成常规字重。
- 等宽字体（终端、代码）：字号估大约 20%（框宽模型是按比例字体标定的）；非系统字体：Arial 约 −3%、Verdana 约 +7%、衬线体约 −11%。
- 渐变底：用一块平色填充，渐变上能看到一块浅浅的「补丁」；陡的渐变不给字色，按底色明暗选黑 / 白字。
- 照片 / 噪点底上的带阴影文字：底色与字色可能颠倒（众数落在字上）。
- 居中 / 右对齐的原文，译文一律从笔画左边起笔。
- 2 倍屏上 Vision 逐词框的边距比 1 倍屏略大，字号平均偏小约 0.4px。本机是 1 倍屏，2 倍屏按 Rust 的换算规则离线验证，没有 Retina 真机实测。
- 译文比原文长得多、右边又没有空白时（中译英最明显）会缩小（最多 0.75 倍）或截断并标出。
- **OCR 语言顺序（中文截图读不出来）**：本条当时没改，已在 2026-10-31 的「截屏翻译：中文截图读得出来了」一条里修复（见上面），那一条里有现状与新的限制。
- 已安装版本里没有实操 `screencapture -i` 的系统拖框（后台控制发不了系统选框的鼠标事件）。验证走的是 debug 构建 + `SENSE_DEV_CAPTURE_PNG`：真窗口、真 OCR、真翻译请求路径，仅选区交互除外。

**回滚**：`git revert` 本次三个提交（辅助程序 + Rust、前端、文档），无数据迁移；回滚后覆盖层回到固定深色底、按框高估字号。已安装的版本见 `MAINTENANCE_RULES.md` §3 本次的部署行。

### 修复 · 2026-10-27 — 长文对照：停手后两栏还在互相推着滚

**现象**：翻译长文章后滚动、停手，左边原文和右边译文还会一起继续滚，停不下来。

**根因**：两栏按比例同步滚动，一栏滚了就写另一栏的 `scrollTop`。写完之后，另一栏会触发一个自己的 scroll 事件，
这个「回响」在下一帧才到；旧代码只用 `requestAnimationFrame` 解除同一帧内的互斥，回响到的时候互斥早已解除，
另一栏就把它当成用户在滚，又按比例写回来。WebKit 写 `scrollTop` 会取整，每个来回丢约 1px，两栏轮流推着往顶部漂。
副作用：用户自己的滚动也被回响往回拽，同一个手势滚出的距离只有应有的一半。

**修法**（`src/features/lookup/scrollSync.ts`，`LongTextView.tsx` 改用它）：记下每次写进对方的位置（以写完读回的实际值为准）；
对方的下一个 scroll 事件如果还停在这个位置（容差 1px），就是我们自己的回响，直接忽略、不再写回；位置对不上，说明用户又动了它，照常同步。
回响不会引出新的写入，循环从结构上就不存在，判定靠位置而不是帧时序。回响 1 秒内没等到就不再认，只是兜底，代价至多一次 1px 的毛刺。
流式翻译时右栏自动跟到底、带动左栏的原有行为不变。

**验证**（在真 WebKit 里：Swift 写的 WKWebView 小程序加载同一个页面，译文由 mock 提供）

| 场景 | 旧代码 | 修复后 |
|---|---|---|
| 用户在左栏滚动、停手，再观察 4 秒 | 234 个事件，位置从 602 一路漂到 421，未停 | 0 个事件，位置不动；同一手势滚满 1211（旧代码只到 602） |
| 流式翻译写完后观察 4 秒 | 完成后又有 204 个事件，4.9 秒仍在动 | 完成后 0 个事件 |
| 引擎驱动的平滑滚动：左到 3000 / 右到 2000 / 到底 / 回顶 / 右栏到底 | — | 5 个场景都精确到位，另一栏落在期望比例，之后 2.5 秒 0 个事件 |

另有 11 个单测（假滚动容器照 WebKit 的取整、夹边界、事件下一帧派发建模）：停手后不再互相推（原文长 / 译文长两个方向）、
一帧卡 250ms 也停得住、按比例跟随与到底回顶、反方向、回响前用户又滚了几十 px 不被吞、差 1px 仍认得回响、
橡皮筋拖过边界时认读回值、没写动不登记回响、回响过期、对方没有滚动范围。7 种变异（去掉回响判定、保质期回到 200ms、命中后删条目、
记算出值而非读回值、没动也登记、容差 0、容差 1000px）各自都会让至少一条用例变红。

**Review**：独立对抗 review 一轮 + 复核一轮：P0 0 / P1 0 / P2 2 / P3 2，全部修复。
P2-1 回响保质期 200ms 太短（帧间隔 ≥250ms 时循环复发，实测）→ 改 1000ms 并补用例；
P2-2 测试时钟恒为 0、读回值与「没动不登记」两处没有用例钉住 → 补三条用例；
P3：缓存改惰性 `useState`、「命中后刻意不删条目」补注释。

**未覆盖**：真机触控板惯性与橡皮筋、Retina（本机 DPR 为 1）、Tauri 原生窗口里的实际手感（只验证了同一 WebKit 引擎里的页面）。
持续每帧卡 ≥1 秒时（页面已近乎冻结）循环仍可能复发，属保质期兜底的已知边界。

**回滚**：`git revert` 本次修复提交即可，无数据迁移。

### 修复 · 2026-10-27 — 评审 P2 / P3 全部处理（13 + 12 项）

来源：同一次全量代码评审。P1 六项见下一条；这一条把 13 个 P2 和 12 个 P3 一并处理完。
评审编号对应评审报告里的 P2-1…P2-13、P3-1…P3-12。

**P2**

| 编号 | 改了什么 |
|---|---|
| P2-1 | 查词重试后仍不合格时，也把这条缓存标过期（原来只有重试前标一次，Rust 又把重试的坏数据写回库，以后每查一次都是「命中坏缓存 + 必然失败的请求」） |
| P2-2 | 词性、语域标签补全（interj / aux / det / art / part / abbr；vulgar / colloquial / idiom / literary）；粗俗义项用醒目徽标；名单外的词性、语域**原样显示**，不再把未知词性改成「n.」、把未知语域吞成 neutral；大小写、尾点、全称写法归一（`N` / `Adj.` / `noun` → `n.` / `adj.` / `n.`）；模型把「粗俗」写成 offensive / taboo / rude / obscene / derogatory / profane / pejorative 时归到 vulgar（提示词的语域名单里没有 vulgar，不归一的话骂人的词不会带任何提醒）；非字符串才记成「其他」/ neutral |
| P2-3 | 语法标注只标整词、每条问题只标第一处（原来一条 `go` 会把 good / ago / going 都画上），多段之间共用「已标过」记录 |
| P2-4 | 「关思考」字段的 400 兜底下沉到 `stream_chat_adaptive`，查词 / 长文 / 语法 / 划词 / 截屏五条链路共用；重发成功才记住「这家网关不认」，之后直接不带，不再每次多吃一个 400 |
| P2-5 | 配置的查词键注册失败、回退到默认键成功时，回退键也记进 `HotkeyState`（原来不记，之后改键注销不到它，两个组合同时能呼出窗口） |
| P2-6 | 设置页以**注册状态**为准（`hotkey_list` 不再读配置文件）：没注册上的键标「未生效」；改查词键后发事件，标题栏键帽立刻更新 |
| P2-7 | 截屏选区：尺寸取自截出来的 PNG，位置以松手点为锚、用「按下点 + 拖动方向 + 尺寸」核对；对不上（按了空格 / ⇧ / ⌥、窗口模式、没有真的拖动）就把覆盖层放在鼠标附近并写明「不一定对准原文」。窗口模式单击不再被当成「取消」。鼠标轨迹抽成 `DragTracker`（可脱离屏幕单测）；光标坐标按**主屏**缩放换回逻辑点（tao 的 `cursor_position()` 是「逻辑点 × 主屏缩放」，原来拿它去 `monitor_from_point` 会在 Retina 屏上找不到屏幕、缩放退回 1.0）；选区所在屏幕的缩放与范围在选完框那一刻取好、随选区带着走，不受之后鼠标挪到别的屏影响 |
| P2-8 | 截屏并发：选框开着时再按快捷键直接忽略（只挡选框这一段，选完之后的识别 / 翻译不挡）；新的一次开始后，还在识别 / 翻译的旧一次做完就作废——不弹窗、不写状态、连错误也不再往外报（否则热键处理会把主窗口弹到最前压住新一次）；新一次开始前先收掉并等上一个译文窗口消失；OCR 子进程 30 秒超时（杀掉并如实报错）；临时文件名加递增序号 |
| P2-9 | 剩下的缺口：点「停止」后立刻标「不完整」，不再对被放弃的译文发语法检查（其余几项 P1 轮已修） |
| P2-10 | 划词释义：请求序号防乱序、同词同上下文走缓存、上下文改为选中词前后各 200 字（原来取段落开头 400 字，选中词在后半段时上下文里根本没有它） |
| P2-11 | 查词 / 长文分流改用 `src/lib/route.ts`：一句话以上就走长文，64 的硬线按码点算，与 Rust 一致（规则见 sense/README 与下面的取舍） |
| P2-12 | 文档与代码对齐：删掉从未实现的「主窗口右上角截屏翻译」入口说法；启动默认可见；400 兜底说法改为五条链路都成立；测试数；lib.rs 两处过期注释 |
| P2-13 | MAINTENANCE_RULES §3 补记 f116b42 之后缺的 6 组变更，回填 6 行「本次」的提交号 |

**P3**

| 编号 | 改了什么 |
|---|---|
| P3-1 | 流式生成时最后一块没写完，先按正文显示，不再先判成小标题、写完又变回正文 |
| P3-2 | 场景与领域同名时只显示一个（「法律 · 法律」→「法律」） |
| P3-3 | 缩放把手：监听器在量窗口尺寸之前就挂上，快速点按后松手不再让窗口一直跟着鼠标走 |
| P3-4 | 输入框 Enter 同时判断 `keyCode === 229`（WebKit 输入法组字结束那一下） |
| P3-5 | `SENSE_DEV_SELECT` 改为只在 debug 构建生效；生产 CSP 去掉 `ws://localhost:1420`，只留在 `devCsp` |
| P3-6 | 校验重试换新的 requestId，第一轮迟到的增量混不进第二轮预览 |
| P3-7 | `tools/mock-provider.mjs` 重写为按提示词标记认请求（查词 / 截屏 / 长文 / 语法 / 划词）；新增用例拿 Rust 源码对拍标记，提示词一改就变红 |
| P3-8 | 死代码清掉：`CaptureOverlay.tsx`、`finishCapture` / `cancelCapture`、`cancel_capture`、capabilities 里的 capture 窗口、`last_rect`（唯一的编译警告）、`PROMPT_VERSION`、`hotkeyLabel`、`ChatError::retryable`、`build.rs` 里恒为 true 的 `newer_than_script`；capture.rs 顶部注释改成现状 |
| P3-9 | OCR sidecar 二进制不再入库（`.gitignore`），`build.rs` 现编；没有 swiftc 时放占位脚本，截屏翻译如实报「OCR 组件没有编译成功」；`SENSE_SKIP_OCR=1` 可主动跳过 |
| P3-10 | 「测试连接」测表单里当前的值（地址 / 模型 / 刚填的 Key，都不落盘）；和已保存的不一样时注明；顺带改用 `client_for`，本地模型也绕开系统代理，和真正查词同一条路。保存与测试共用 `validate_endpoint`，「是不是本机」交给 reqwest 的 URL 解析器判断（原来自己按 `:` 切主机名，`http://localhost:80@evil.example`、`http://evil.example?@localhost` 都会被当成本地放行，Key 会明文发出去） |
| P3-11 | 缓存上限 5000 条，超出先淘汰已过期、命中最少、最旧的；查过的词不再打到发布版的终端，`lookup.log` 在发布版不再写词和输出结尾。`clicks` 表按「只加不删」的约定保留（没有读写，留作义项点击统计） |
| P3-12 | 缓存命中的页脚写「本地缓存 · 0 ms」，不再显示「首义项 — · 总计 —」 |

**几处取舍（请知悉）**

- P2-11 的分流规则是新定的（细则与边界在 `route.ts` 和 `route.test.ts`）：多行、含日文假名 / 韩文、超过 64 个码点，或英文（中英混排时数英文那部分）超过 8 个词 / 3 个词以上带句末标点 / 多句；中文超过 12 个字，或 9 个字以上带逗号顿号分号句号，或 8 个字以上以句末标点收尾。缩写点（Dr. / Sen. / Inc. / etc. / U.S. / Ph.D.）只对句号生效且不算句末，问号感叹号后面一定是句子边界；成语、短语、8 个字以内的谚语（`take it for granted`、`说曹操曹操到`、`画蛇添足。`、`塞翁失马，焉知非福`）仍走词典。已知取舍：8 个字以内的完整中文短句（`我不知道。`）会进词典；英文短语后面加了句号（`take it for granted.`）会被当成句子；`the U.S. Please come` 这类缩写后紧跟大写词的句子会被当成词。没有「强制查词」的开关。
- P2-12 的「截屏按钮」选择了**删说法**而不是补按钮：补一个按钮是新功能，且会改变截屏时主窗口的收起顺序，没法在没有桌面控制授权的环境里验证。
- P2-7 的落点推算在 Rust 单测里覆盖了各拖动方向、过冲、空格移动、窗口模式、缺采样；**真实的 `screencapture -i` 交互没有实操**（桌面控制授权被拒），需要人工拖几次框确认。

**Review（自查 + 两位独立对抗 review：Rust 侧、前端侧；各复核一轮）**

- 第一轮：P0 0 / P1 0 / P2 8 / P3 约 20。全部处理，其中值得一提的：
  - 缓存淘汰按「命中最少」排，刚写入的新词命中数是 0，缓存满了之后新词会被立刻删掉（自查先发现，评审确认）——淘汰时排除刚写入的那条；
  - 点「停止」到后端返回之间有一段空档，语法检查会对被放弃的译文白发一次请求（浏览器实测抓到）——停止时立刻标「不完整」；
  - 设置页改键失败、旧键装不回去时，行上不标「未生效」；原文换了之后上一篇的语法标记还留着；
  - 模型把「粗俗」写成 offensive / taboo 等时没有徽标（提示词的语域名单里没有 vulgar）——别名归一，整词匹配；
  - 分流规则对中英混排、缩写、多行、日文的误判；`mock-provider` 经符号链接启动时静默不监听；
  - 多个测试断言放在 mock 回调里被 catch 吞掉（其中一条在去掉修复后仍是绿的）——改到回调外，并补了去掉修复就变红的验证。
- 第二轮（复核增量）：P0 0 / P1 0 / P2 6：
  - 过期的一次会把最新一次的译文窗口关掉——先检查、再关窗、再检查；
  - `is_loopback` 仍可被 `?` `#` `\` 绕过——交给 URL 解析器；
  - 被取代的一次仍会往外报错并弹出主窗口——吞掉；
  - 多屏时选区所在屏被「光标现在在哪」覆盖——随选区带着走；
  - A → B（没写完）→ A 之后 A 的语法检查被跳过——原文换了就清「已查过」；
  - 语域归一把 none / standard 之类吞成了显示文字，`very rude` 等没有徽标；
  - 另有分流规则的缩写、中文谚语边界若干，均已按上面的取舍处理。
- 已知、未处理（P3）：缓存淘汰是没有衰减的 LFU，旧条目命中多了之后新词只能轻易挤掉上一个新词；`stream_chat_adaptive` 对回 422 或在 200 的流里报「不认字段」的网关不兜底，与思考字段无关的 400 也会白重发一次；发布版里没有 swiftc 时会把占位脚本打进 .app（只有 cargo 警告）；组件接线（`Prose` 的「已标过」、`glossSeq` 等）没有 DOM 测试，靠浏览器实测。

**验证**

- 自动化：前端 `npm test` 107 个、`npm run typecheck`、`npm run build`；Rust `cargo test` 90 个、`cargo build` 无警告（原来唯一的 `last_rect` 警告随死代码清掉）。新增的关键用例都做过「去掉修复就变红」的反向验证（关思考兜底与记住、落点推算各方向 / 过冲 / 空格移动 / 窗口模式、取代机制、OCR 超时、端点校验、缓存淘汰、整词标注、上下文、停止后不发语法检查、重试换 requestId 等）。
- 真实二进制（debug 构建，隔离的 HOME，不碰你的配置、缓存和钥匙串；假网关对带 `reasoning_effort` 的请求回 400，其余转给 mock）：查词先吃一次 400、去掉字段重发成功；随后截屏翻译（另一个调用方）**直接不带字段，只发了 1 个请求**；`SENSE_DEV_CAPTURE_PNG` 走 OCR（5 行）→ 3 块全部翻译、覆盖层拿到 `error=None`；两个快捷键走新的注册路径，日志 `hotkey registered` / `capture hotkey registered`。
- 界面（内置浏览器里跑真实前端，Rust 侧由 IPC 垫片按命令语义模拟，后端是仓库里的 `mock-provider`）：词性 / 语域标签（interj、modal 原样、粗俗徽标、「法律 · 法律」去重）、缓存命中页脚「本地缓存 · 0 ms」、一句话自动进长文翻译且只标 1 处语法错（`good` / `ago` / `going` 不标）、单行短原文的标题里也能标、划词上下文在 772 字段落的后半部仍含选中词（261 字）、同词同上下文再选 0 次请求、Esc 只关浮层、停止后 0 次语法检查（修复前是 1 次）、换原文立刻清掉旧标记、A → B（停止）→ A 重新检查、缩放把手快速点按后移动鼠标 0 次 `set_size`（真实拖动 1 次）、设置页「未生效」与「测试连接」带表单值、覆盖层位置提示条。
- OCR 构建三条路径：`SENSE_SKIP_OCR=1` 得到占位脚本（运行即报「OCR 组件没有编译成功」）；去掉变量后发现是占位、自动重编成真产物；产物已是真的就不重编。
- **没有覆盖到**：原生窗口的真实操作（桌面控制授权被拒）、真实的 `screencapture -i` 交互（拖框 / 空格 / 窗口模式）、Retina 与多屏的坐标换算（本机是 1x 单屏；换算按 tao 源码核对并有纯函数单测，没有硬件实测）、真实 provider。

**影响面**：前端展示与状态机、Rust 的网络公共层 / 快捷键 / 截屏 / 设置命令 / 缓存、构建脚本、CSP 配置。没有改 `SENSE-v1.0/spec/`，没有新增服务端；词性在前端 zod 镜像里放宽成「任意短字符串」（spec 本身没动）。

**回滚**：`git revert` 本次各提交；无数据迁移。回滚 P3-9 后需要重新提交一份 OCR 二进制（或让 `build.rs` 现编）；SQLite 缓存结构没变。

### 修复 · 2026-10-27 — 评审 P1 六项：失败不再伪装成功

来源：2026-10-27 全量代码评审（P0 0 / P1 6 / P2 13 / P3 12）。本条只修 6 个 P1，P2、P3 未动（**之后已在上一条处理**）。

**不许假装成功（红线 4）**

- **P1-1 长文没写完却像全文**：原来右栏只要已经有字就不显示错误，半篇译文看起来就是全文。现在两类情况都会在译文末尾写明「译文不完整：原因」并给「重新翻译」，标题栏标「不完整」并滚到提示处：
  - 报错中断（断网、服务端掐断、超时），断流前还在合流缓冲里的最后一段也会上屏；
  - 没报错但没正常写完：服务端以 content_filter 等原因提前收工、没收到结束标记就关了连接、或者你点了「停止」
- **P1-6 截屏翻译失败**：原来失败只写 stderr，覆盖层把识别出的原文原样画回去。现在覆盖层顶部写明「翻译失败：原因」，下面是识别出的原文；没填 Key 时直接说「还没填 API Key」，不再发出请求、拿到 401 后显示误导人的「Key 无效」
- **P1-4 校验失败文案**：重试后仍不合格、且模型正常结束（finish_reason=stop）时，原来写「流被提前中断了（不是格式问题）」，与事实相反。现在写「模型输出不符合词典格式（字段：原因）」，原因由 zod 的第一条问题翻成中文（如 `pos：超过 4 项`）；只有拿不到结束原因时才说「可能在中途被截断」

**其余三项**

- **P1-3 展示字段超限不再作废整张卡**：新增 `src/lib/normalize.ts`，校验前按 spec 的 maxItems / maxLength 截断（数组留前 N 项，文字截断并以「…」结尾），截掉了什么汇总成一条黄色提示；band、zipf 越界当未知。zod 镜像与 spec 字段名一律不变，结构性问题（缺字段、类型不对、lang 不是 en/zh）仍判失败。round（5 个词性）现在直接出卡，并提示「词性 5→4」
- **P1-2 长文不再被 180 秒掐断**：reqwest 的 `ClientBuilder::timeout` 管到响应体读完。流式请求改为单独设时限：max_tokens ≤ 4096（查词、截屏、语法、划词）仍是 180 秒，与以前一致；长文（8192）放宽到 `max_tokens / 10 + 60` 秒，约 14.6 分钟。等响应头另限 180 秒，卡住的流仍由首字节 8 秒、分片空闲 90 秒兜底；非流式请求（/models 等）不变。超时文案写明是哪一段超时；流开始后断开报「传输中途断开」，查词卡片标题是「传输中断」，不再说「连不上」
- **P1-5 划词浮层里的 Esc**：浮层开着时 Esc 只关浮层（捕获阶段拦截），不再连带退出阅读视图、丢掉整篇译文

**修复（review 后）**

独立对抗 review：P0 0 条、P1 1 条、P2 8 条，全部修复，P0/P1 清零。

- **P1**：服务端以 content_filter 等原因提前收工、或没收到结束标记就断开时，长文仍按「完整」展示。现在 `stream_chat` 记录是否收到 `[DONE]`，长文返回 `incomplete` 原因，界面同样标「不完整」；用户点「停止」也会标出来，停在第一个字之前不再报「模型返回了空内容」
- **P2**：查词、截屏的整条时限曾被放宽到 469 秒，现已改回 180 秒（只放宽长文），等响应头另限 180 秒
- **P2**：校验失败文案改为显式判断 `stop`；其它结束原因说「模型服务以「x」结束了输出」，不归为格式问题
- **P2**：「传输中途断开」单独一个错误码与标题，英文底层原因只进日志
- **P2**：截屏选区只有一行字时，覆盖层太矮会截掉失败提示，现在出错时覆盖层至少 300×84；选区里只有中英以外的文字时也写明「目前只支持中英互译」，不再把原文当译文
- **P2**：长文合流定时器补上序号守卫，新请求开始后不会混进上一篇的片段
- **P2**：义项先逐条救援、再截到 6 条，前面一条坏义项不再连累后面合法的；词频写成别的类型也当未知
- **P2**：长文取消改为按请求编号：离开阅读视图、开始新查询都会停掉还在生成的长文，新请求不会把上一条的「停止」复位
- **P2**：补测试：store 流程（断流上屏、不完整透传、离开即停止、查词失败文案的接线）、LIMITS 与 spec 对拍、先救再截；`retryable()` 去掉中途断开

复核（同一位 reviewer）：7 条已修、2 条部分修复，未引入新的 P0/P1。部分修复的两条：一是 Esc、覆盖层提示、长文提示这几处界面逻辑，node 环境的单测覆盖不到，改用界面实测；二是 notes、confusables 的类型错误仍判失败，属于结构问题，保持不变。复核另提的 3 条遗留 P2 一并修掉：

- 内容策略拦截且一个字都没输出时，写明结束原因，不再只说「空内容」
- 放大后的覆盖层伸出屏幕右下边时挪回屏幕内，识别块同步补偿，仍对准原文
- 长文在等钥匙串时就领编号，这时点「停止」也会生效

**新增（仅 debug 构建）**

- `SENSE_DEV_CAPTURE_PNG=<png 路径>`：跳过屏幕录制权限与拖框，拿现成图片走 OCR → 翻译 → 覆盖层，供自动化验证截屏链路

**测试**：前端 32 → 57、Rust 49 → 57。本地 HTTP 流测试：客户端总时限 400ms、整条流约 900ms，必须收完；流中途断开必须报 Interrupted，且已收到的增量照常推出。三条关键测试做过反向验证：临时去掉对应修复后测试失败，恢复后通过。

**影响面**：查词、长文、语法、划词、截屏五条链路的超时时限与报错文案；模型多给内容时查词卡片会多一条黄色提示。缓存不受影响：缓存存的是模型原文，读出时重新整形。

**回滚**：`git revert` 本次的各个提交即可；没有数据迁移。

### 修复 · 2026-10-23 — interj 之外的词性导致整卡作废

**现象**：查 `shit` 时卡片先出来，3–4 秒后变成 INVALID_JSON「流被提前中断」。

**根因**：不是模型中断，也不是内容策略——是 `posSchema` 的枚举里没有 `interj`（感叹词）。
模型返回 `"pos":["n","v","interj"]`，zod 判非法 → 前端触发一次重试 → 重试结果同样非法 →
卡片被错误态替换。缓存里其实躺着一条 2038 字符的**完整合法**条目，只是校验过不去。

**修法**

- `pos` 增加 `interj / aux / det / art / part / abbr`，并对未知值 `catch("n")` 兜底
- `scene` 增加 `口语 / 网络 / 娱乐 / 商业`，并对未知值兜底成「日常」
- `register` 增加 `vulgar / colloquial / idiom / literary`，兜底成 `neutral`
- 原则：**展示类标签永远不该让一张卡作废**，只有结构性字段（senses/examples 缺失）才失败

**测试**：原用例「枚举值非法时两边都拒绝」改为「zod 兜底、spec 仍拒绝」，并新增
`interj` 不再作废的用例。32 passed。

### 改版 · 2026-10-23 — 选区改用系统原生截图

**为什么换**：自绘的透明全屏 WebView 在 macOS 上不可靠——第一次点击被激活流程吃掉、
拖动时不重绘（松手才出现框）、窗口白屏显示 Reload。修了两轮仍有问题。

**新做法**

- 调 `screencapture -i` 让系统画选框（⇧⌘4 那套，拖动永远可靠）
- 同时用 `CGEventSourceButtonState` 检测左键是否按下，**只在按住期间**以 12ms 采样光标，
  取包围盒作为选区矩形——避开“拖动前光标停在哪”被算进去
- 系统选区产出的 PNG 直接用于 OCR，不再二次截图
- 自绘遮罩窗口、`finish_capture` 命令一并删除

**验证**

合成鼠标拖拽 (400,400)→(900,700)：
`native select: min=(400,400) max=(900,700)` → `capture rect=400,400,500,300`，与拖动完全一致。

### 修复 · 2026-10-23 — 选区窗口「拖不动」（第一次点击被系统吃掉）

**排查**：拖拽代码本身没问题——用合成 HID 鼠标事件（`CGEventPost`）走完整条链路，
日志拿到 `capture rect=400,400,500,300`、`ocr lines=12`，说明按下、移动、抬起都到了。

**真正原因**：触发截屏时 SENSE 通常不是前台应用。macOS 会把「激活应用」的那一次
`mousedown` 自己消费掉，不转给 webview——用户看到遮罩，第一拖却没反应；Esc 也收不到
（窗口不是 key）。

**修法**：选区窗口 `build()` 之后显式 `window.set_focus()`（译文窗口同样），
让应用和窗口在创建瞬间就到最前，用户的第一次按下直接落到页面上。

**验证**：把 Finder 激活到前台，再让选区窗口弹出，然后用合成鼠标拖框——
`capture rect=400,400,500,300`、`ocr lines=12`，链路完整。

### 修复 · 2026-10-23 — 截屏选区窗口白屏 / 打不开

**现象**：点「截屏翻译」或按 ⌃⌥⌘X，选区窗口不出或白屏（WebView 显示 Reload）。

**两个独立原因**

1. **白屏**：选区/译文窗口用 `WebviewUrl::App("/?view=capture")` 加载，生产环境里
   这个 query 路由解析不到页面，WebView 落到错误页（就是那个 Reload 提示）。
   改为两个副窗口都加载 `index.html`，**用窗口 label 判断渲染哪个组件**，
   不再依赖 URL。
2. **窗口根本没出来**：`monitor_from_point(cursor)` 返回 None（刚启动/鼠标在边缘时会出现），
   直接报「找不到鼠标所在的屏幕」。改为拿不到就退回 `primary_monitor()`，
   并把 cursor 与屏幕尺寸写进 capture.log。

**顺带**

- 选区提示条从 `bottom-6` 抬到 `bottom-[120px]`：原来被 Dock 挡住
- 新增 `SENSE_DEV_SELECT=1` 环境变量，直接拉起选区窗口，便于自动化验证

**验证**：dev 钩子拉起后截图，全屏压暗 + 「拖动选择区域 · Esc 取消」可见；
`capture.log` 记录 `select monitor: cursor=(12, 17) size=1920x1080`。

### 优化 · 2026-10-23 — 阅读视图收尾

- **截断提示**：流里读 `finish_reason`，撞到 `max_tokens` 时右栏底部出现黄色提示，
  不再静默给半截译文
- **键盘可达**：选中词后按 `⌘⇧D` 也能查词，鼠标不是唯一入口；浮层里写明快捷键
- **双栏同步滚动**：按比例联动，长文对照不用手动追
- **失败可重试**：译文为空且报错时，右栏显示原因 + 「重试」按钮（不必重新粘贴）
- **返回出口**：左栏加「← 返回查词」；`Esc` 也改为先退出阅读视图，不再直接收起窗口
- 清掉 `capture.rs` 的 doc-comment 警告

**刻意没做：术语一致性检查**

需要把原文和译文再送一次模型做对照，一次多花 2–4 秒和一份 token，而输出噪音很大
（同义替换会被误判成不一致）。等有真实长文样本再决定要不要做。

### 新增 · 2026-10-23 — 语法标注与划词解析（阅读视图）

- **语法波浪线**：译文完成后异步调用 `check_grammar`，返回命中的原文片段
  （用字符串匹配而不是字符偏移，模型给的偏移经常错位）
  - 只检查英文原文；中文跳过
  - 虚线下划线 + 颜色**双编码**，色弱也能看出来；悬停显示解释与改法
  - 提示词明确排除代码、命令、URL、邮箱、版本号、专有名词
- **划词解析**：在任一栏选中词/词组（≤60 字符），浮层显示**这个语境下**的意思、
  词性与一句话讲解；上下文取选中处所在段落前 400 字
- 未命中时静默失败，不打断阅读

**已知限制**

- 语法结果靠片段匹配定位，若模型改写片段（多空格/换行）会匹配不到，该条自动丢弃
- 划词每次都会发一次模型请求，选中过长的文本会被忽略
- 中文原文不做语法标注（没有明确定义）

### 优化 · 2026-10-23 — 长文：停止、合流、版式还原

- **停止按钮**：流式生成中可中断；`stream_chat` 增加取消位，已收到的内容保留
- **增量合流**：右栏按 60ms 合并刷新，8192 token 的长文不再逐片重排
- **输入框换成自增高 textarea**：粘贴长文自动长到最多 200px，Enter 翻译、Shift+Enter 换行
- **版式还原**：空行 → 段落间隔；短行无句末标点 → 小标题（19px 衬线加粗）；`- `/`• ` → 列表
  - 剪贴板只提供纯文本，字号本身拿不回来，这里按结构线索还原层级
  - 原文与译文共用同一套渲染规则，两侧段落一一对应

### 优化 · 2026-10-23 — 长文改为整篇流式 + 左右对照

- **不再切块**：整篇一次送，术语/指代/语气靠全文上下文，`max_tokens` 提到 8192
- **右栏边出边显示**：`sense://longtext-delta` 逐片推给前端，带光标动画并自动滚到底
- **左右对照**：原文 / 译文双栏，各自显示字符数
- **复制按钮**：复制原文、复制译文（Clipboard API，失败回退 execCommand）
- 提交后清空输入框，避免长文一直躺在单行输入里

下一步（未做）：语法错误波浪线（两次调用，先译文后检查）、划词释义与解析。

### 新增 · 2026-10-23 — 长文翻译（粘贴整篇文章）

- 输入超过 64 字自动切到**长文模式**，不再报 `TOO_LONG`
- 按段落切成 ≤1500 字的块，逐块翻译，界面显示「正在翻译第 n / N 段」
- 保留原文分段与换行；代码、命令、数字原样保留
- 源文以中文为主则译成英文，否则译成中文
- 不设字数上限（受模型上下文限制，单次实际可用约数万字）

**说明**：查词走 WordEntry 的 JSON 契约，长文走独立的纯文本提示词，
两条链路互不影响。

### 优化 · 2026-10-23 — 截屏翻译压到 2 秒内

- 截屏链路**关掉思维链**：上下文已由「整屏一次送 + 先通读再翻」的提示词保证，
  开思考只多等 2–5 秒，翻译质量几乎无差别
- 保留：整屏上下文、代码/命令原样保留、字号按单行高度自适应
- 预期：截图 0.2s + OCR 0.4s + 翻译 1.0–1.3s ≈ **1.6–1.9s**

### 修复 · 2026-10-23 — 截屏译文字号跳变、遮罩层关不掉

**现象**：同一张截图里，第一段是巨字、第二段变小；译文层永远浮在最前，点到别的软件也不消失，Esc 也无效。

**原因**

1. 字号按**块高**算。一行是一块时没问题；把两行合并成一段后，块高变成两倍，
   字号也跟着翻倍。
2. 译文窗口是 `always_on_top`，且只在自己有焦点时收 Esc。点走焦点后，
   按键发给了别的 App，窗口却还钉在最上层。

**修法**

- `Block` 增加 `line_h`（单行高度），合并时取各行的最大值；字号按 `line_h × 0.95`
  起步，再按实测溢出逐级缩
- 译文窗口**失去焦点自动关闭**（挂载后 200ms 内的失焦忽略，避免刚建窗就自己关掉）；
  Esc 与点击关闭保留

### 优化 · 2026-10-23 — 截屏翻译的版面与上下文

**问题**

- 字号按「块高 × 0.62」估算，普遍比原文小一档
- 每段单独翻译，指代和术语前后不搭
- 行合并太激进：终端输出、日志里相邻两行本来是两句独立的话，被合成一段后翻错

**改法**

- 字号改为 **块高 × 0.95 起步 + 实测溢出逐级缩小**（`useLayoutEffect` 里量
  `scrollWidth/scrollHeight`），中文比英文短，多数情况下不再缩
- 翻译改成**整屏当一篇文档**：按阅读顺序把全部条目给模型，要求「先通读理解，
  再逐条翻译，指代/术语/语气保持一致」
- 明确要求「命令行、代码、变量名、路径、URL、版本号、错误码、日志级别原样保留」
- 行合并加条件：只有「上一行没有句末标点 且 下一行以小写开头或上一行以逗号结尾」
  才合并；间距阈值 0.9 → 0.55
- 截屏这条链路**打开模型思考**（`reasoning_effort: low`）：先理解再翻，
  比查词慢一点，但准确度优先。查词仍然关掉思考

### 修复 · 2026-10-23 — 截屏「授权了还是不行」

**根因**

SENSE 是 **ad-hoc 签名**（`Signature=adhoc`，`codesign -dv` 可查），没有开发者证书，
而且 Info.plist 没绑进签名，codesign 用二进制哈希当 identifier
（`Identifier=sense-80fcd402f0848225`）。结果是：**每次重新构建，macOS 眼里都是另一个应用**，
而 TCC 的屏幕录制授权绑的正是那一次的二进制。系统设置里的开关仍然是开的，
但申请权限的是新二进制，对不上——所以既不生效，也不再弹窗。

**修复**

- 截屏前先调 `CGPreflightScreenCaptureAccess()` 判断权限，没权限就
  `CGRequestScreenCaptureAccess()` 弹系统授权框，并把「授权后必须重启应用」写进提示
- 失败不再只写终端：主窗口顶部会出现红色提示条（热键触发时也会把窗口拉出来）
- 新增 `~/Library/Application Support/com.sense.app/capture.log`：
  权限状态、截图返回码与 stderr、OCR 行数、翻译块数
- 新增 `tools/grant-screen-recording.sh`：清掉旧的 TCC 记录并重启，
  下次截屏会为**当前构建**重新弹窗

**说明**

这是 ad-hoc 签名的固有问题，不是应用逻辑的 bug。根治要一张代码签名证书
（Apple 开发者证书，或自签一张「代码签名」证书），之后授权记录才会跨构建保留。

### M2 起步 · 2026-10-23 — 截屏翻译 + 自定义快捷键

**新增 · 截屏翻译（⌃⌥⌘X，或点主窗口右上角「截屏翻译」）**（**更正 2026-10-27**：「点主窗口右上角」这个入口从未实现，入口只有快捷键；见「评审 P2 / P3」条目）

- 拖一个框 → 截图 → 离线 OCR → 翻译 → **在原位置盖住原文**
- OCR 用 macOS 自带的 Vision（`tools/ocr.swift`，构建时由 `build.rs` 用 swiftc 编成
  sidecar）：**图片不出本机、不花钱、不需要模型**
- 识别到的行按「行高接近 + 竖直相邻 + 水平重叠」合并成段，再整批翻译，
  译文仍画回各自的位置
- 译文窗口和选区严格重合（全局逻辑坐标），点一下或 Esc 关闭
- 第一次使用需要在「系统设置 → 隐私与安全性 → 屏幕录制」里勾选 SENSE

**新增 · 自定义快捷键**

- 设置页新增「快捷键」：查词 / 截屏翻译各一行，点「修改」按新组合即刻生效
- 规则：至少含 ⌃ 或 ⌘；主键支持字母/数字/空格；与另一个功能重复会被拒
- 注册失败（被别的 App 占了）会自动把旧键装回去，并说明原因
- 写回 `settings.json` 的 `hotkey` / `capture_hotkey`，重启后仍生效

**已知限制**

- OCR 只覆盖鼠标所在的那块屏幕（多屏要先把鼠标挪过去）
- 译文按块高估算字号，长句可能被截断两行（会加省略）
- 截图翻译不走流式：要先拿到完整译文才能排版
- Vision 对小于 ~11px 的界面小字识别率一般

### M1 补丁 4 · 2026-10-23 — 关掉思考，查词提速

**根因**

DeepSeek V4 系列的思考模式**默认开启、effort 默认 high**（官方文档）。我们之前只发了
`model / temperature / stream / messages`，所以每次查词模型都先吐几千 token 的思维链，
`content` 迟迟不来——卡片自然慢，`ttft` 也被这段思维链撑大。

**变更**

- 按 provider 注入「关思考」字段（认 id，不认模型名）：
  | provider | 字段 |
  |---|---|
  | DeepSeek | `{"thinking":{"type":"disabled"}}` |
  | 通义千问 | `{"enable_thinking":false}` |
  | OpenRouter | `{"reasoning":{"enabled":false}}` |
  | Ollama | `{"reasoning_effort":"none"}` |
- 网关不认这些字段时（HTTP 400）去掉后**自动重试一次**；前提是还没有往前端吐过任何增量，
  否则会把内容叠两遍
- `max_tokens: 4096`：与 `deepseek-chat` 默认持平，防跑飞但不截断（截断会触发整条重试，更慢）
- 启动时预热到 provider 的连接（`GET /models`，不带 Key、不花 token，响应体读空以便回池）
- 连接池：`pool_idle_timeout 60s`、`tcp_keepalive 60s`、`connect_timeout 5s`
- **本地模型绕开系统代理**：reqwest 默认读 `HTTP_PROXY`，而 `NO_PROXY` 通常不含 `127.0.0.1`，
  一旦设了全局代理，发给 Ollama / LM Studio 的请求会被转给代理，本地模型直接不可用
- 前端增量按 66ms 合流：原来**每来一个 token** 都把整包 JSON 重新补全解析一次再重渲染，
  长输出时主线程被拖住，观感比实际更慢
- 页脚的「首义项」改成真实的首个完整义项耗时（原来显示的是首字节），新增 `firstSenseMs`

**修复（review 后）**

- **P1** 合流定时器没有 epoch 守卫：上一轮查询的 66ms 定时器会在新查询开始后把旧 partial 写回去，
  状态卡在「查询中」
- **P1** 400 兜底用字符串 `contains("HTTP 400")` 判断，而流里的 `{"error":...}` 事件也会走
  `ChatError::Server`——那种情况内容可能已经推给前端，重试会叠两遍。改为独立的
  `ChatError::BadRequest`，并且只在「一个字节都没吐过」时才兜底
- 预热不 drain 响应体：HTTP/1.1 下连接不会回池，等于只预热了 DNS
- 预热前先确认 settings 可读：配置坏了不要朝默认 provider 发一次用户没配过的请求
- `firstSenseMs` 用 `null` 表示「没测到」，不再拿首字节冒充
- 终态清掉 `buffer` / `partial`，重试前先停掉合流定时器

**实测**

| 场景 | 首字节 | 首义项 | 全卡 |
|---|---|---|---|
| 本地 mock（2000 字符真实 SSE） | 45ms | **192ms** | 561ms |
| `api.deepseek.com` 网络往返（未鉴权 `/models`） | — | — | TLS 37ms / TTFB 332ms |
| 缓存命中 | — | — | ~0ms（0 请求） |

第一行是**我们这条管线的开销**：从请求发出到第一个义项可渲染，只有约 150ms 是本地成本
（解析 + 渲染），其余全是模型生成时间。

**关于「500ms」**

- 缓存命中：已经是 0 请求，远低于 500ms
- 新词：500ms 出**完整卡片**做不到。光到 DeepSeek 的网络往返实测就 332ms，
  再加 5 个义项约 1200–1800 token 的生成时间，物理上做不到
- 现在能做到的是「首字节 ≈ 网络 RTT + prefill」「首个义项边到边渲染」，
  实测数字会显示在卡片页脚，方便你自己核对

### M1 补丁 3 · 2026-10-23 — 大窗口、可缩放、字号再上一档

**变更**

- 窗口 `720×660` → `960×900`（最小 `760×720`），并改为**可缩放**：
  - 右下角自绘缩放把手（pointer 事件 + `setSize`，逐帧合并到 rAF）
  - header 变成拖动区（`data-tauri-drag-region="deep"`），无边框窗口终于能挪了
  - `maximizable: false`：双击 header 不会把窗口铺满，避免破坏置顶小窗的定位
- 字号整体再上一档（上一轮之后仍然偏小，因为窗口同时变大了）：
  | | 上一版 | 现在 |
  |---|---|---|
  | 词头 | 34px | **46px** |
  | 义项 | 16.5px | **21px** |
  | 例句 | 14px | **17px** |
  | 译文 | 13px | **16px** |
  | 正文/标签 | 11.5–12.5px | **13.5–14px** |
  | 输入框 | 15.5px | **18px** |
- 灰色再提亮：`muted` `#b3aea6 → #cfcac2`（11.5:1）、`subtle` `#928d86 → #b0aaa1`（8.1:1）、正文 `#f6f3ed → #f8f6f1`（17.3:1）
- 英文例句改用 Helvetica Neue 真斜体：原来 PingFang 没有斜体字面，回退到 Times 斜体，1x 屏上又细又虚；中文例句不套斜体
- 输入行 / 字段边框 `border-line-strong` 0.30 → 0.36（约 2:1），disabled 态 `opacity-40 → 60`

**修复（review 后）**

- **P0**：`startResizeDragging` 在 macOS 上是**静默 no-op**——tao 0.37 把它实现成直接返回 `NotSupported`，而 Tauri 把这个错误 `let _ =` 掉，前端 Promise 还会 resolve。照原方案上线，用户拖手柄会毫无反应且无任何日志。改为自实现 pointer 拖拽 + `setSize`
- **P1**：`.ex-en` 会把中文例句也套上拉丁斜体（PingFang 无斜体字面 → 合成倾斜，正是要消灭的"发虚"）。改为按 `entry.lang` 只对英文例句生效
- 权限随之调整：去掉 macOS 上无效的 `allow-start-resize-dragging`，加 `allow-set-size`
- 自绘占位符补 `aria-hidden`；空 Key 保存时给出「Key 不能为空」而不是静默
- **P0（安装链路）**：`tools/install-app.sh` 用 `pkill -x SENSE` 杀旧进程，但可执行文件实际叫 `sense`（Tauri 用 Cargo 包名，不是 productName）。结果旧实例一直活着占着快捷键，`open` 只是把旧窗口提到前面——**装上去的其实还是上一版**。改为 `osascript ... application id com.sense.app` + 按可执行文件路径 `pkill -f`
  - 这个 bug 之前一直存在：上一轮「装成 App」之所以看起来生效，是因为当时旧进程恰好已经退出

**验证**

- 窗口实测 `960×900`（CGWindowList），最小尺寸 `760×720` 截图布局无溢出、内容区可滚动
- `setSize` 链路实测：临时在启动时调用 `setSize(820, 760)`，窗口 bounds 变为 `820×760`，证明权限与调用都成立（验证后已删除该临时代码）
- `npm test` 31 passed、`cargo test` 39 passed、`typecheck` / `build` 通过
- 对比度为脚本实算：正文 17.3:1、次级 11.5:1、注释 8.1:1、强调 7.4:1

**已知限制**

- 物理拖拽手势无法自动模拟（无辅助功能权限），需要人工拖一次确认手感
- 1x 显示器没有 HiDPI，只能靠字号/字重/对比度补偿，无法做到 Retina 那种锐利
- 窗口尺寸不持久化：重启回到默认 960×900

### M1 补丁 2 · 2026-10-23 — 可读性重做（UI/VI）

**变更**

- 字号整体上调：词头 28→34px、义项 13.5→16.5px、例句 11.5→14px、译文 11→13px；
  全应用最小字号从 9.5px 提到 11px（原来大量 9.5–10px 的标签在 Retina 上糊成一片）
- 字重加粗：词头与义项用 600，按钮 semibold；**去掉 `-webkit-font-smoothing: antialiased`**——
  它在深色底上会把笔画再削细一档，正是「字太细」的直接原因
- 对比度按 WCAG 重算：正文 16.9:1、次级 8.5:1、注释 5.7:1、强调 6.6:1，全部 ≥AA，多数 ≥AAA
- 面板底色 `#0F0F12 → #121217`，正文 `#F2EFE9 → #F6F3ED`，强调色提亮到 `#FF6B4A`（小字也看得清）
- 窗口 680×520 → 720×660：三个义项 + 折叠入口 + 状态栏不用滚动就能看全
- 间距放大：卡片内边距、行距、分区间隔同步调整

**修复**

- WKWebView 里 `<input placeholder>` 渲染不出中文（同样内容换成 ASCII 就能显示），
  改为自绘占位符浮层，并保留 `aria-label`

**验证**

- 主界面与设置页均截图确认；`npm test` 31 passed、`npm run typecheck`、`npm run build` 通过
- 对比度为脚本实算，不是目测

### M1 补丁 · 2026-10-23 — 装成 App 并修掉「双击没反应」

**变更**

- 窗口改为启动即显示（原来 `visible: false`）：双击图标却什么都不发生，会被当成应用坏了。全局快捷键只在应用运行时有效，这一点必须让用户看得见
- 新增 `tools/install-app.sh`：构建 → 拷进 `/Applications` → 关旧进程 → 启动
- 实测：安装后的 `/Applications/SENSE.app` 启动日志为 `hotkey registered: ⌃⌥⌘Space`，窗口获得焦点

### M1 · 2026-10-23 — 查词闭环（D2–D5）

**新增**

- Keychain 读写（service `com.sense.app`，account `provider:<id>`）；设置页只读回掩码 `sk-****abcd`
- 四个 provider 预设（DeepSeek / 通义千问 / OpenRouter / Ollama）+ 自定义 `base_url`；远端强制 https，明文 http 只允许回环地址
- Rust 侧 SSE 客户端：自写增量解码器，支持多行 data、CRLF、注释、`[DONE]`、UTF-8 跨分片
- `lookup` 命令：流式转发增量（`sense://delta`），完成后落库
- spec 两份 JSON Schema 与 prompt 落入 `src-tauri/resources/`；prompt 用 `include_str!` 内联，并有测试保证变量行被替换、示例段不丢
- zod 契约镜像：整包校验失败时逐义项救援，一个都不合法才算失败
- 义项卡 UI：音标、词频、占比条、场景标签、逐条折叠、骨架屏、错误态
- 增量 JSON 修复：栈式括号闭合（修掉了方案 §8.3 示例里「先补 ] 再补 }」的非法顺序）
- SQLite 缓存（`entries` / `clicks`，表结构照 §7.1）；命中直接返回，0 网络请求
- 校验失败自动重试一次（温度 0.2）并**跳过缓存**；失败结果标记 `stale`，不会被二次读到
- `tools/mock-provider.mjs`：本地 OpenAI 兼容假服务，用于无 Key 的端到端验证

**修复（review 后）**

- P0：缓存把失败结果写死，导致「重试」永远命中同一份坏数据。改为只缓存结构完整的输出 + 重试时 bypass + 失败即标记过期
- P1：并发查询时旧结果覆盖新结果（序号守卫写在 set 之后，等于没写）
- P1：被截断的 JSON 被 `parseFinal` 静默修复，卡片会把残缺结果当成功。现在带 `repaired` 标记并明确告知
- P1：prompt 改动不会让缓存失效。缓存 key 改为 prompt 内容哈希
- P1：明文 Key 进过 React state。改为非受控输入 + ref，只经 DOM
- P1：呼出后输入框没有焦点（D1 的回归）

**已知限制**

- 真实模型未验证：需要用户在设置页填自己的 Key（不经过对话、不落盘）
- Keychain 在未签名 dev build 上可能反复弹授权，未人工确认
- 查询中切换词不会终止上一条请求，只是前端丢弃其增量
- 截图 / 划词 / 校对（D6–D10）未开始
- DMG 打包未完成：本机 `bundle_dmg.sh` 的 grep 正则会挂（`bad regex '/dev/disk4s'`），已把 `bundle.targets` 暂设为 `["app"]`，产物 `SENSE.app` 8.86 MiB 可启动；DMG 与签名公证一并放到 D14

### D1 补丁 · 2026-10-22 — 快捷键避让 Gemini

**变更**

- 全局快捷键由 `⌥Space` 改为 `⌥⌘Space`。原因：Gemini 桌面端也用 `⌥Space`，两边会同时弹窗，且焦点被 Gemini 的输入框抢走——实测复现。
- 这是对方案 §2.5（`⌥Space`）的一次**有意偏离**，以本条为准。方案里 §1.1 第 7 条、§2.5、D1 与 D6 验收仍写 `⌥Space`（交接包只读，不改原文），照 spec 验收时以本条目为准。
- 自定义快捷键按方案排在 **D13**（快捷键面板），不是 D2；在 D13 之前默认值固定为 `⌥⌘Space`。
- 按键、日志文案与界面键帽收敛到 `window.rs` 的 `hotkey()` / `HOTKEY_LABEL` / `HOTKEY_DISPLAY`，前端通过 `hotkey_hint` 命令取值，界面不再硬编码。
- 已知待验证：`⌥⌘Space` 在 **Finder 前台**是系统「搜索」快捷键（Option-Command-空格），可能与本应用同时响应。需在 Finder 里实测一次；若撞车，改用 `⇧⌥Space`。

### D1 补丁 2 · 2026-10-23 — 快捷键改为 ⌃⌥⌘Space 并支持配置

**变更**

- 全局快捷键由 `⌥⌘Space` 改为 `⌃⌥⌘Space`。实测撞击：`⌥⌘Space` 既是 macOS 系统符号快捷键（Finder 搜索窗会一起弹出），又被 Claude 桌面端占用（会弹出 Claude 对话窗）。
- 规律：`⌥Space`（Gemini / ChatGPT）、`⌥⌘Space`（Claude / Finder）都落在 Space 上，AI 客户端默认挤在这一个键。改用带 `⌃` 的三修饰键组合，不在系统符号快捷键表内。
- 快捷键改为**配置文件驱动**：`~/Library/Application Support/com.sense.app/settings.json` 的 `hotkey` 字段，改完重启生效，无需重编译。首启会自动生成该文件。
- 解析失败（缺修饰键、多主键、不支持的主键）会打印原因并回退到默认值，不会静默失败。
- 新增 3 个单测：默认值必须是 ⌃⌥⌘Space、字母键可解析、非法输入必须报错（Rust 单测共 7 个）。

**修复（review 后）**

- 配置文件读失败（JSON 坏了、字段缺失、类型不对、无权限）原来会被静默吞掉并谎报来源为「内置默认值」，现在每种失败都带原因、带文件路径打进日志
- 键帽改为**注册成功之后**才发布：原来注册失败时界面仍显示配置的键，等于告诉用户按一个不存在的快捷键。注册失败会先自动回退到默认键，再失败才隐藏键帽并亮出窗口
- 配置写入改为「临时文件 + rename」，避免并发读到空文件
- 解析器拒绝只有 `shift`/`alt` 的组合（会抢走全局输入），补充了大小写、空格、重排和 10 组非法输入的测试
