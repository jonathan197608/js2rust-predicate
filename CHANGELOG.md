# Changelog

格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循语义化版本。

## [Unreleased]

暂无。

## [0.1.25] - 2026-12-31

> 修 0.1.24 引入的兼容性回归：`cargo-xcheck` 0.1.22 / 0.1.23 在不带 `--locked` 的默认安装路径上
> 会解析到 0.1.24 的 core 而编译失败。行为、清单格式、谓词求值一律未变。

### Fixed（0.1.24 的兼容性回归）

- **`manifest_body` 收回私有，毁了 0.1.x 的兼容承诺**：`cargo-xcheck` 0.1.22 与 0.1.23 的
  `lib.rs` 都 `pub use xcheck_core::manifest_body`，而它们对 `xcheck-core` 的依赖写的是
  `"0.1"`。0.1.24 把它改成私有之后，**不带 `--locked` 的默认安装路径**直接解析到 0.1.24 的
  core 并 `E0603` 失败：

  ```text
  error[E0603]: function `manifest_body` is private
    --> cargo-xcheck-0.1.23/src/lib.rs:7:30
  ```

  `--locked`（或包内 `Cargo.lock`）把 core 锁在 0.1.23 才躲过，所以发布时的安装验证没能
  发现。现已把 `manifest_body` 恢复为 `pub`（`#[doc(hidden)]`，不进 rustdoc），并新增
  `xcheck-core/tests/api_compat.rs`：从**外部**逐一引用 0.1.22/0.1.23 re-export 的九个符号
  （`SEP`/`PARSER`/`scan` 模块/`Scan`/`Site`/`manifest_body`/`manifest_text`/`report`/
  `report_excluding`/`version`），任何一项收回私有或改签名都会变成编译错误。

- **锁步依赖收紧为精确版本**：`xcheck-core → js2rust-predicate`、`cargo-xcheck → xcheck-core`
  从 `"0.1"` 改成 `=0.1.25`。这才是漂移的根因——旧写法允许旧 CLI 配上任意新的 0.1.x core。
  已发布的 0.1.22 / 0.1.23 改不了，它们的兼容性只能靠「core 不收回已导出的符号」来守
  （就是上面那条测试）；0.1.25 之后，同族三包只能成组解析，core 内部再怎么演进都不会波及
  旧 CLI。

## [0.1.24] - 2026-12-30

> 十四轮审阅收敛后的定版。总口径：**门禁从「能放行就放行」收紧到「不确定即报错」，跨平台清单字节一致**。
> 运行时求值不变——同一棵语料下 96 条谓词表达式与位置逐条相同，可变的是片段指纹（行尾归一）
> 与清单字节；`audit/` 成员仍不进 CI（缺 `patch`，`--exclude audit`）。

### Changed（crates.io 展示层全英文）

- **三个 README 全部改为英文**：`README.md` 删掉后半段中文正文（英文段与
  `English | 中文` 跳转一并去掉，`docs/zh-CN/` 的指向改成「仓库内文档、不进发布包」）；
  `xcheck-core/README.md`、`xcheck/README.md` 由中文整篇重写为英文。crate 的
  `description` 本来就是英文，未动。
- **源码里的中文注释按原样保留**：`src/*.rs`（根包）的 doc 注释仍是 0.1.21 起的英文版，
  `xcheck-core/`、`xcheck/` 的源码注释与 `docs/zh-CN/` 中文原文不动；crates.io 页面与
  发布包不再出现中文正文。
- **README 里两处被前几轮改动写旧的说明（第十二轮审阅）**：`xcheck-core/README.md` 的
  Determinism 段还写着「同一棵树在三台机器上必须同字节」（第九轮之前对 CRLF 检出不成立），
  现改成「片段指纹先归一行尾再算」；同文件末尾的 CLI 用法行漏了 `--exclude`，`manifest`
  与 `report` 两行补齐，与实际白名单一致。

### Added（第六轮审阅：`PARSER` 与锁文件对齐）

- **`PARSER` 是手写常量，加一条读锁文件的断言**：清单头行的 `parser=async-graphql-parser-7.2.1`
  和 `version()` 的输出都取自这个常量；依赖升到 7.2.2 而常量没跟，头行就开始撒谎，跨版本
  清单的字节也对不上，而此前没有任何测试会红。现在 `parser_constant_matches_lockfile` 从
  工作区 `Cargo.lock` 的 `[[package]]` 块取出真实版本再比对，发布包里没有锁文件时跳过；
  `locked_version_reads_package_blocks` 单测覆盖同前缀包（`-derive`）、CRLF 与查不到三种情形。
- 不做（维护者 2026-12-30 决定）：**不校验谓词引用的 `item.<字段>` 是否在同一条 query 的
  选择集里**。语料里既有嵌套选择集、也有 `@to_flat` 扁平投影，谓词表达式本身足够简单，
  不为此引入投影机制。

### Fixed（xcheck 门禁与扫描）

- **`build::Options` 侧也判根目录（第十一轮审阅）**：第七轮只把「根目录不可用」堵在 CLI 上，
  库侧 `build::Options::run` 没堵——`o.root("src/gql")` 写成不存在的目录时，扫描出 0 站点、
  三门全绿、照常把 140 字节空清单写进 `OUT_DIR` 并返回 `Ok`，build script 只打一条
  `cargo:warning`，构建成功而消费方所有谓词变「未登记」。现在 `run()` 开头先
  `root_problem(&self.root)`，不可用即 `Err("扫描根目录不可用：…")`，build script 直接 panic，
  与 CLI 的 `sites`/`manifest` 口径一致。注意「目录可用但没有站点」仍是 warning + 空清单
  （消费方本来就可能一条谓词都没有），不是错误。
- **`--exclude` 归一化尾分隔符与绝对路径（第十一轮审阅）**：排除项此前按字面比对，
  `--exclude corpus/`（带尾分隔符）与 `--exclude D:\repo\corpus`（绝对路径）都不命中，
  静默放过——排除写错等于没排除。现在先去掉尾部的 `/`、`\`，绝对路径再 `strip_prefix(root)`
  转成 `/` 分隔的仓库相对路径，然后与目录名/相对路径比对。
- **片段指纹与行尾解绑（第九轮审阅）**：`Site::sha` 取的是源码片段（`@filter(` 到配对的
  `)`）的 sha256，片段里带换行，于是同一份内容在 CRLF 与 LF 两种检出下算出不同值——
  清单正文与首行 `sha256=` 跟着不同，`report --manifest` 在跨平台检出的树上假红，
  消费方拿 `FILTER_MANIFEST_SHA256` 当缓存键也会跨平台失效。`js` 文本本来就被解析器按
  行尾归一（`cargo xcheck` 与运行期同一个 `async-graphql-parser`），指纹没理由不归一：
  现在先 `\r\n` / `\r` → `\n` 再算。**可见变化**：真实语料 96 条唯一文本里 38 条
  （源文件为 CRLF 的那些）随之换了 sha 值，`js` 与 `location` 一条未动、条目数不变，
  清单仍是 24 943 字节。
- **选项按子命令收，不再「一套参数全子命令通用」（第八轮审阅）**：`sites --out x` 此前静默
  丢掉（不写文件、退出码 0），`report --out x` 则被当成「基线清单路径」——名字写着 out、
  行为是 in，打错的人看不出问题；`version --root .` 也照收。现在每个子命令只认文档里写的
  那几个选项，多余的退出码 2 并打印用法；`--root <dir>` 与 `--root=<dir>` 两种写法都收
  （后者此前报「缺少取值」，把「写法不支持」说成「你没给值」）。`--help` / `-h` 退出码 0。
- **根目录打错时门禁静默全绿（第六轮审阅）**：`--root` 指错（打错一个字母、变量为空、
  指到一个文件）时扫出 0 个站点，三道门依次「解析 OK / 动态文本 OK / 编译 OK」、退出码 0；
  `manifest` 更会照常写出一份 0 三元组的清单，消费方 inlined 后所有谓词变成「未登记」。
  现在 `root_problem` 先判根目录（不存在 / 不是目录 / 不可访问），`report` 打
  `[FAIL] 根目录` 返回 false，CLI 的 `sites` / `manifest` 同样先判、退出码 1 且不落盘；
  目录存在但扫到 0 站点时补一行 `[WARN]`（不判失败——仓库可以真的还没有谓词）。

- **目录联接/软链自环只走一次（第三轮审阅）**：目录遍历此前既没有「已访问」概念，也不管
  软链，`mklink /J a a\self` 这类自环会把同一个文件扫出几十上百条（Windows 撞 `MAX_PATH`
  约 64 层、Linux 撞 4096 层才停）：站点计数虚增、清单里出现一串越来越深的同源路径；
  指向父目录或盘根的联接甚至会扫到仓库外。现在每个目录先 `canonicalize` 记入已访问集合，
  同一物理目录只遍历一次；同一目录的多个别名（`sub` 与 `link -> sub`）顺带也被去重。
  为了保证「先访问哪个别名」不随 `read_dir` 的 OS 顺序漂移，目录内条目按「软链在后、
  其余按名字」排序后再遍历，清单里的路径因此是真实目录、且可复现。
  实测同一自环探针：修复前 64 站点 / 1 唯一文本，修复后 1 站点；语料仓 133 站点 / 96
  唯一文本与清单 24 874 字节 SHA-256 均不变（`0884025d…b8d6`）。代价是每个目录一次
  `canonicalize`：3 621 个目录约 +35 ms（同一棵树 405 ms → 440 ms）。

- **门禁不再只拦 `Unsupported`**：`report` 的「编译」项与 `build.rs` 的 `compile_check`
  此前只在 `err.kind() == Unsupported` 时失败，`Syntax`/`Limit` 被静默放过——
  `@filter(js: "item.a ===")` 这类源码写错的站点会带着「门禁通过」进清单，运行期恒编不过，
  影子列永远是「不可用」。现在**任何编译错误都失败**，文案按类别分开：`Unsupported`
  → 契约外语法（改写谓词，或等上游扩容后升级版本）；`Syntax`/`Limit`/`Type` → 改
  `@filter` 里的 js。
- **契约外语法的 `kind` 归位（第二轮审阅）**：位运算 `&`/`|`、幂运算 `**`、展开/剩余
  `...`、一元 `+`、`.some(x => …)` 之外的箭头函数、逗号运算符，此前都落成 `Syntax`——
  门禁据此打印「源码写错」，把用户引去改一条本来就改不好的 js。现在一律 `Unsupported`，
  提示「契约外语法」，并点名是哪一种写法。
- **`build.rs` 生成清单前先拦动态文本**：`build::Options::run` 此前只做编译校验，
  与 `report` 的「动态文本」项不对齐，本地 `cargo build` 会把运行期拼出来的文本静默写进
  `OUT_DIR`。现在与 `report` 同一条判断，命中即 `Err` 且不落盘。
- **裸 `$` 只在字符串字面量之外判动态**：`Site::dynamic()` 原来把任意 `$` 当占位，
  `item.code === '$100'`、`item.s.includes('$')` 这类静态谓词会被误判成动态、
  让 CI 变红。现在 `${` 与 `%s` 仍不分内外（`'${code}'`、`'%s'` 就是典型宿主拼串形态），
  裸 `$` 只认字面量之外且后接标识符首字符的 `$name`（`$jsFilter`）。
- **注释按区间精确跳过**：原来只看「该行到 `@filter` 之前的文本是否以 `//`、`*`、`/*`、`#`
  开头」，行尾注释（`x := 1 // 旧写法 @filter(js: …)`）与块注释里不带 `*` 的正文都会被当成
  真站点——一条文档注释就能把构建打红。现在先扫描出 `//`→行尾、`/*`→`*/`、行首 `#`→行尾
  的注释区间（认引号，字符串里的 `//` 不算注释），命中区间内的 `@filter` 直接跳过。
- **非 UTF-8 源文件记为失败**：原来 `read_to_string` 失败直接 `return`，等于漏扫——清单少
  一条、门禁照常 OK。现在记一条 `Failure`（原因含「先转码或加入 --exclude」），让漏扫可见。
- **`unique()` 代表站点整条替换**：同 js 文本命中更小路径时原来只改 `path`/`line`，
  `sha` 仍是旧站点的片段哈希，位置与指纹不同源。现在整条 `Site` 替换。
- **`unique()` 去重从 `O(n²)` 改哈希索引（第三轮）**：原来每来一个站点都对结果集
  线性扫一遍找同文本，站点数上万就明显拖慢扫描与 `build.rs`。现在用 `HashMap<&str, usize>`
  把文本映射到槽位，`O(1)` 命中，输出仍只由 `sort_by(js)` 决定——代表站点规则
  （同文本取字典序最小 `(path,line)`、整条替换、按 `js` 升序）与清单字节都不变。
  实测 3000 站点 35 ms → 6.4 ms、20000 站点 1.50 s → 18 ms。
- **js 文本含记录分隔符 `U+001E` 直接判死（第四轮审阅）**：清单正文是
  `<js>\x1e<path:line>\x1e<sha>\x1e` 的三元组流，消费方按 `\x1e` 切段。GraphQL 的
  `\u001E` 转义（Go 宿主串里的同名转义同理）能把裸分隔符写进 js，于是**一条**这样的谓词
  就会把清单切开：其后的三元组整体错位，运行期查表全线落空、影子门禁整批静默失效。
  现在扫描期即记 `Failure`（带 `文件:行` 与「改用其它字符」提示），`sites`、`report`、
  `build.rs` 三条路径同时红，坏清单不会落进 `OUT_DIR`。
- **产物缺失时 `build.rs` 自愈（第四轮审阅）**：`OUT_DIR` 里的清单被外部清掉（磁盘清理、
  缓存恢复、只删 `out` 目录）时，cargo 的脚本指纹仍然「新鲜」，不会重跑脚本，于是
  `include_str!` 每轮都报「系统找不到指定的文件」，只能 `cargo clean` 才恢复。现在
  `build::Options::run` 额外把清单自身声明为 `rerun-if-changed`：产物缺失即重跑脚本、
  当场补写。写入发生在本次运行的指纹快照之前、内容不变不落盘，因此不自激——连续 8 次
  无改动构建脚本不再重跑；代价是每次源码变更会多跑一轮脚本（语料仓约 0.44 s）。
- **`cargo xcheck manifest` 补齐门禁（第五轮审阅）**：这条路径此前只查「解析失败」，于是
  会照常把一条动态文本（`js: "item.code === '${code}'"`）写进清单并 exit 0——同一条谓词
  `report` 判红、`build.rs` 拒写。运行期拼出来的文本永远进不了清单，写进去只是留一条恒
  「不可用」的死条目。现在三条路径共用 `xcheck_core::gate`：解析失败 / 动态文本 /
  编译不通过，任一命中即 `Err` 且**不落盘**。
- **`manifest_body` 收回私有**：单写正文出去就是个坏清单——消费方先 `split_once('\n')`
  扔掉首行、再按三元组切，缺首行的文件会被当成「正文为空」，所有谓词一起静默消失。
  对外只给 `manifest_text`（首行 + 正文 + 正文指纹）。
- **三处重复判断合并**：`report`、`build::Options::run`、`cargo xcheck manifest` 各写过一遍
  「动态文本 + 编译不通过」的判断，正是它们分叉出了上面那个缺口。现在统一为
  `dynamic_sites` / `compile_refusals` / `gate` 三个公共入口，`report` 只负责分项打印。

### 验证

- 内网语料仓（`znpt_graphql`，`--exclude corpus`）：修复前后**站点 133 / 唯一文本 96
  完全一致**，解析、动态文本、编译三项门禁全绿——收紧都是「该拦的才拦」，没有改变既有
  消费方的清单文本（头行 `crate=` 随版本号换代属预期）。
- 新增单测：注释区间（行尾/块注释/行首 `#`/字符串内 `//`）、`$` 字面量、`unique()` 同源、
  非 UTF-8 失败、`build::run` 的动态文本与 `Syntax` 两条失败路径、契约外语法的 `kind`
  （`tests/error_kinds.rs`）、`sha256` 补齐进位边界。
- **`sha256` 补齐边界对拍**：55/56/57/63/64/65/119–121/127–129/1000 共 15 个长度与
  Python `hashlib` 逐条一致——`rest.len() + 9 > 64` 这条进位分支此前只有标准向量覆盖，
  而标准向量恰好绕开它。
- **600 条随机谓词与 node 逐条比布尔**：真实差异 0；仅 2 条「数组/对象参与 `==`、
  关系比较、数组方法身份比较」按契约在**求值期**报 `Unsupported`（红得可见，不会静默出错）。
  语法支持面同时被摸清：`Math` 只有 `floor`，`String()`/`Number()`/`Boolean()`/`parseFloat`、
  `trim`/`slice`/`split`/`replace`/大小写/`charAt`/`lastIndexOf` 等都在契约外。
- **深度限制实测**：31 层通过、32 层 `Limit`；`(` 嵌套 100 万层也在解析期被截断，不存在
  爆栈路径。
- `cargo fmt --all -- --check`、`cargo clippy --workspace --exclude audit -D warnings`、
  `cargo test --workspace --exclude audit`（264 个测试）全绿。
- **第四轮 build.rs 集成矩阵（12 个场景，真消费方 crate + `include_str!`）**：干净首建、
  无改动 ×2（脚本不再重跑）、改已有文件、新增文件、删除文件、含 `U+001E` 的谓词、改回正常、
  删 `OUT_DIR` 清单、删后再建、新增顶层目录——除「新增顶层目录」属已知盲区外，全部按预期
  更新或按预期失败。`U+001E` 用例 exit=101 且不落盘，同一用例修复前会写出 8 段（3 组错位）
  的坏清单；删清单用例修复前连续两次构建都失败（`couldn't read … filter_manifest.txt`），
  只能 `cargo clean -p pg` 恢复，修复后一次构建自愈。
- **已知盲区实测（按维护者决定不修，只量化）**：稳定态下新增一个**顶层**目录（内含真站点）
  不会触发重跑，清单保持旧值，直到某个已监视目录里再出现改动——这是 `watch_paths` 只盯
  「扫描到文件的顶层目录」的取舍成本。
- **第五轮对照证据**：在**同一棵**语料树上分别跑改动前（`ab3890f` 的 worktree 二进制）与
  改动后的二进制，`sites`、`manifest`、`report` 三种输出**逐字节一致**（差异行 0），
  说明合并没有改变任何对外行为。`cargo xcheck manifest` 对动态文本探针：修复前 exit=0 且
  写出 331 字节清单，修复后 exit=1、清单不落盘。
- 新增单测：`gate_refuses_dynamic_text`、`gate_refuses_source_errors_but_keeps_reasons_apart`
  （`源码写错` 与 `契约外语法` 分别归类）、`gate_passes_clean_schema_and_dedupes`。
- 语料仓基线随语料前进：`matrixhub.go` 等多处 `@filter` 行号 +1（维护者提交
  `d745f701c`），当前 `manifest` 24 943 字节 / `dcd9a6b0…3670`；与第三、四轮的
  24 874 字节 / `0884025d…b8d6` 的差异**来自语料改动，不是代码**。
- **`unique()` 改造的等价性证据**：新增单测把 3000 站点（250 种文本、路径与行号交错重复）
  的哈希去重结果与改造前的 `O(n²)` 参考实现逐字段比对；语料仓 `sites` 输出与上一轮基线
  逐行一致（133 站点 / 96 唯一文本），`manifest` 输出 24874 字节 SHA-256 与改造前
  **完全相同**（`0884025d…b8d6`）。
- **第三轮 Unicode/数值语义对拍（685 条，与 node v22.23.2 逐条比布尔）**：70 个对抗性
  字符串（空串/空白/`\u00a0`/`\u3000`/`\ufeff`/`+12`/`0x10`/`0b11`/`0o17`/`1_0`/`1e3`/
  `5.`/`Infinity`/`NaN`/`12px`/`1,000`/`1e999`/`9007199254740993`/全角数字/`−1` 等）×
  `==`/`>=`/`<` 与 `parseInt` 的两参基数，外加星面字符（`😀`、`𝄞`）的 `.length`、
  `indexOf` 码元下标与 `😀 < \uff5e` 这类 UTF-16 序比较：**零差异、零契约外**。
- **第三轮变异模糊（3000 条）**：对语料 96 条唯一谓词 + 语法面探针做删字符/插字符/插片段/
  换位/截断/复制随机变异，另加随机字符汤：**零 panic**、`rust 接受但 node 语法或求值报错`
  **零条**（1911 条契约外 `Unsupported`、719 条 `Syntax`、94 条求值期 `Runtime`、3 条求值期
  `Unsupported` 都是预期红）。
- **发布面复核**：三个 crate 的 `license`/`description`/`repository`/`rust-version` 齐备且
  版本一致（`0.1.23`，`Cargo.lock` 同步）；根包 `include` 只含 `src`/`tests`/`examples`/
  `README.md`/`CHANGELOG.md`/`LICENSE`，`docs/zh-CN/` 与语料不进包；三包
  `cargo publish --dry-run` 通过，`cargo doc --no-deps` 无告警。

## [0.1.23] - 2026-12-21

### Fixed

- **刷新 `Cargo.lock` 中的 serde 到 1.0.230**：1.0.229 已被 crates.io yank，
  内网镜像 `cargo install --locked` 会刷三条 yanked 告警；升级后锁定版本可用，安装输出干净。
- **明确 Windows 映射盘 `warn: could not canonicalize path` 的来源**：该告警由 rustup 1.29.0
  代理查找目录 toolchain override 时逐级 canonicalize 当前目录及父目录产生
  （`src/settings.rs::path_to_key` → `src/utils/mod.rs::canonicalize_path`），
  不是 `cargo-xcheck` 输出；xcheck 不调用 `canonicalize`，`version` 不访问文件系统。
  README 与 `xcheck/README.md` 补充了绕过方式（`cargo +stable xcheck ...` /
  `RUSTUP_TOOLCHAIN`、直接调用 `cargo-xcheck`、或升级 rustup）。

## [0.1.22] - 2026-12-21

### Changed（xcheck 工具链发布到 crates.io）

- **`xcheck-core` 与 `cargo-xcheck` 去掉 `publish = false`**：两个包与根包 0.1.22 同步发布，
  消费方不再需要 subtree/path 依赖；`xcheck-core` 作为 `build.rs` 的
  `[build-dependencies]` 按版本引用，`cargo-xcheck` 用
  `cargo install cargo-xcheck --version 0.1 --locked` 安装。
- `cargo-xcheck` 补充 `repository` / `readme` 字段，消除 `cargo package` 的元数据告警。
- `publish.yml` 改为一次 tag 发布三个包，顺序固定：`js2rust-predicate` → `xcheck-core` →
  `cargo-xcheck`，带索引传播重试；tag 校验改为三个包版本一致；门禁改跑
  `--workspace --exclude audit`（此前只覆盖默认成员根包）。

### Changed（文档去消费方化）

- `xcheck-core/README.md` 与 `src/build.rs` 的示例把消费方名字 `pgorm` 换成通用写法；
  安装与依赖示例从 `--path` / 相对路径更新为 crates.io 版本。

## [0.1.21] - 2026-12-14

### Changed（文档面向 docs.rs 英文化）

- **源码文档注释全部改为英文**：`src/*.rs` 里的 `//!` / `///` 共 594 行中文注释逐条翻译
  （chain 173、compile 64、eval 48、value 39、ast 39、semantics 37、parser 37、nulls 36、
  date 36、lexer 28、set 27、lib 16、error 14）。docs.rs 渲染的就是这些注释，改完
  文档站不再中英混排。术语、错误码、代码示例保持原样，只翻译说明文字。
- **中文原文转为项目文档**：新增 `docs/zh-CN/`，每个 `src/*.rs` 一页，按源码顺序收录
  翻译前的全部中文 doc 注释（模块说明 + 逐条符号说明）；`docs/zh-CN/README.md` 为索引。
  该目录**不进发布包**（`Cargo.toml` 的 `include` 白名单不含 `docs/`），只在仓库里供
  中文阅读与检索。
- `README.md` 英文段与中文段各加一句指引：docs.rs 为英文，中文原文见 `docs/zh-CN/`。

## [0.1.20] - 2026-12-14

### Changed（文档双语，面向 crates.io 与 GitHub）

- **`README.md` 改为中英双语**：英文在前（crates.io 的 crate 页面直接渲染 README，
  此前整页中文），中文原样保留在后，顶部加 `English | 中文` 跳转。内容未增删，
  只做翻译与分段；`README.md` 仍在 `include` 列表里，发布包同步生效。
- `xcheck-core` 的 `description` 改为英文（`publish = false`，不影响 crates.io，
  只为仓库内一致）。

### Fixed（审计误报）

- **`audit compare` 复用宽容日期软计数**：quickjs 接受、本 crate 契约外取 `NaN`
  的 legacy 日期串（`2024-02-30`、`2024/01/01`、`1`、`Jan 1 2024` 等）此前只有
  `dates` 子命令软计数，`compare` 把它们当成硬差异报出来，掩盖真正的偏差。
  清单抽到 `audit/src/lenient.rs`，两套对拍共用一份；判定只针对标量字符串，
  对象/数组最多递归一层，避免无关字段碰巧同值造成漏报。

### Removed

- `.idea/` 移出版本控制并加入 `.gitignore`（IDE 配置不再随仓库分发）。

## [0.1.19] - 2026-12-10

### Added（清单生成下沉到库，`build.rs` 一句话）

- **新成员 `xcheck-core`**（lib `xcheck_core`，`publish = false`）：把扫描、去重、
  清单渲染、门禁报告从 `cargo-xcheck` 抽成库，CLI 与消费方 `build.rs` 共用同一份
  实现，仓库里不再有第二份扫描代码。
- **`xcheck_core::build::emit()`**：消费方 `build.rs` 一句话把清单生成到
  `$OUT_DIR/filter_manifest.txt`，并注入 `FILTER_MANIFEST_SHA256` 供二进制自证。
  `emit_with(|o| …)` 可改根目录 / 输出路径 / 排除目录 / 是否试编译；`Options::at`
  供测试与自定义入口直接给定路径。
  - 根目录从 `CARGO_MANIFEST_DIR` 向上找最近的 `[workspace]`，不硬编码 `..`；
  - 按源码文件所在的顶层目录声明 `rerun-if-changed`（目录递归，新增文件也能
    捕获；根下散文件只盯文件本身，否则 `target/` 会被算进监视范围）；
  - 写前比对，内容不变不落盘；成功不打日志（build script 的 stdout 会被 cargo
    缓存重放，每次构建都喊「已更新」只会误导），只有零站点才 `cargo:warning`；
  - 解析失败、仍有 `${`/`%s`/`$` 插值、编译器不支持，一律 `panic` 并带 `path:line`；
  - 生成端排序按字节、路径统一 `/`、行尾 LF，同树跨平台字节一致。

### Changed

- `cargo xcheck report` 的 `--manifest` 变为**可选**：不给就跳过「清单」项
  （清单改由 `build.rs` 生成），解析 / 动态文本 / 编译三项照旧。
- `cargo xcheck manifest` 的默认输出从 `<root>/filter-manifest.txt` 改为
  `<root>/target/filter_manifest.txt`：清单是生成物，不再往源码树里写。
- 新增 `--exclude <dir>`（可重复）：`sites` / `manifest` / `report` 都能排除
  vendored 工具目录等，与内置 `SKIP_DIRS` 叠加。
- **工具侧纳入 CI**：`ci.yml` 的 clippy / test / doc 改用
  `--workspace --exclude audit`。此前只覆盖根包，`xcheck` 的测试其实一直没被跑到；
  `audit` 仍排除——它拉 `rquickjs`，只为人工审计，不进构建与发布链路。
- `default-members` 保持 `["."]`：`cargo publish` 在 workspace 根按默认成员选包，
  把 `publish = false` 的成员放进去会直接报 `cannot be published`。

### Removed

- `xcheck/` 里重复的 `scan.rs` / `sha256.rs`（已迁入 `xcheck-core`）；
  `cargo-xcheck` 不再直接依赖 `async-graphql-parser` / `async-graphql-value`。


## [0.1.18] - 2026-12-04

### Changed（工具链对齐）

- **MSRV 1.85 → 1.96**，与 `js2rust-translate`（`js2rust` / `js2rust-jsrt` /
  `js2rust-bridge` / `js2rust-bridge-macro`）统一。1.96 是翻译器解析器依赖
  `oxc 0.149` 声明的下限，因此也是两边能取的唯一「统一值」（1.89 无法解析
  oxc）。edition 两仓库均为 2024。
- CI 的 `msrv` job 跟随到 1.96；`xcheck` 同步。
- MSRV 抬高后 clippy 重新允许 let 链，顺带收敛 5 处风格点：`chain.rs` /
  `compile.rs` 三处嵌套 `if` 折叠为 let 链（含 0.1.17 为兼容 1.85 拆开的
  `reject_date_identity`，现恢复 let 链）；`set.rs` 的 `chunks_exact` 换成
  `as_chunks::<8>()`。行为不变（231 项测试原样通过）。

## [0.1.17] - 2026-12-04

### Changed（Date 解析收敛到 js2rust-jsrt）

- **`src/date.rs` 的字符串解析算法迁出，统一依赖
  [`js2rust-jsrt`](https://crates.io/crates/js2rust-jsrt) 0.1 的
  `date::parse_strict`**（此前为两份独立实现，旧 date.rs 头注「回灌时应向本
  实现对齐」的两处差异即此事）：
  - 语法、日历校验、时区后缀、`24:00` 滚动全部单一实现；本 crate 只保留部署
    策略（`TZ_OFFSET_SEC = +08:00` 常量、`now_ms` 真实时钟、`f64` `TimeClip`）
    与 `Val` 桥接（`None → NaN`）；
  - 依赖取 `default-features = false`，只收 `date` 模块：纯整数运算，
    **无传递依赖**，依赖树仍是空的；
  - 行为零变化：既有断言（`src/date.rs` 测试、`tests/date_contract.rs` 与
    历轮审计回归）原样通过。

### Fixed

- **MSRV 1.85 修复**：`src/compile.rs` 的 `reject_date_identity` 用了
  let 链（`if let … && …`，1.88 才稳定），msrv job 在 1.85 上编译失败
  （0.1.14 起引入）。改为嵌套 `if`，行为不变。

## [0.1.16] - 2026-12-03

### Docs（第十七轮复查 · 首个零行为缺陷轮）

历轮从未深审的三块面（`chain`/`nulls` 编译期检查 API、错误 offset、零散语义收尾）
9 批探针、40+ 项对照，**零行为缺陷**。亮点：`chain` API 全套（`OptField` 分派、
`Index` 恒 Option、`jsdoc_map` 七形态）与 `nulls` 对 if/赋值新语法的容忍度首次
审计通过；可选链穿透、模板 `\$`/`\${` 转义、数字词法边界、`.some` truthy 布尔化、
`startsWith`/`endsWith` 隐式 ToString 均与 JS 一致。

唯一发现为文档缺口（不修行为）：根部自比较 `item === item`（对象行）在 JS 为
`true`（静态可判定），crate 按引用比较拒绝面统一拒绝；行数据为 `null` 时走原始值
路径返回 `true`（正确）。README 语义表补注与 Date 同变量自比较同列。

## [0.1.15] - 2026-12-03

### Docs（第十六轮审计 · 契约明确化，纯文档）

并行会话的 `if` 语句（0.1.11）与 Date 引用比较修复（0.1.12/0.1.14）经独立语义
审计复核：`if` 真值判定全集、`else if` 链、嵌套、短路穿条件、Date 经 `&&`/`||`/`??`/
`.some` 的拦截均一致；四处与 JS 的偏差**按设计保留不修**，改为文档写明：

- **Date 同变量/别名 `===`（JS 为 `true`）一并拒绝**：`a === a`、`const b = a;
  b === a` 在 JS 是同一引用恒真，但编译期无法廉价证明两个槽位指向同一对象；按
  fail-closed 原则与其它 Date/Date `===` 一起拒绝，恒真场景请直接写 `true`
  （README「Date 是对象」清单已注明）。
- **数组字面量不能作 `if` 条件**：`if ([])` 在 JS 恒真，但数组字面量整体只允许作
  `.includes` 接收者（既有契约面），行数据数组条件正常（语义表新增 `if` 行）。
- **`if` 分支内声明拒绝**与**语句级赋值**的支持面此前已写入（0.1.12 Docs），
  本轮核对无冲突；本条目一并记录审计结论。

## [0.1.14] - 2026-12-03

### Fixed（审计 · Date 经逻辑运算逃逸）

- `&&`/`||`/`??` 在 JS 里返回**操作数本身**，所以 `var a = 1 && new Date(0)` 的 `a`
  就是 Date。上一轮的槽位标记只认 `new Date(…)`、括号与别名，看不到这条路径，
  `a === b`（b 也是 Date）仍能编译通过，到求值期才报 `Unsupported`——又是
  「启动期通过、逐行失败」。现在标记会穿过 `&&`（只看右值）、`||`/`??`（两侧都看），
  这类比较在编译期拒绝；槽位里是原始值时不受影响。

### Changed

- `===`/`!==` 的 Date 判定原先在 `build` 与编译前扫描各有一份，字面路径与槽位路径
  正是这样漂移出两次缺陷；删掉 `build` 里的重复判定，统一由 `compile_ast` 的整棵树
  扫描负责，规则只剩一处。

## [0.1.13] - 2026-12-03

### Added

- `cargo xcheck version`（等价 `--version` / `-V`）打印 `cargo-xcheck` 自身版本、
  链接的 `js2rust-predicate` 版本与解析器版本；`report` 开头也会打一行，避免拿旧
  二进制去判新源码却看不出来。

## [0.1.12] - 2026-12-03

### Fixed（审计 · Date 经局部变量逃逸）

- `var a = new Date(x); a === b` 原先能通过编译，直到某一行求值才报 `Unsupported`。
  原因是 `===`/`!==` 的拒绝规则只认字面 `new Date(…)`，槽位里存的 Date 在 AST 上看不见，
  与「启动期拒绝」的既有契约不一致，线上表现为编译通过、逐行失败。现在编译前做一次
  保守的槽位 Date 标记（含别名链与分支内赋值），在编译期拒绝；`==` 走 ToPrimitive
  语义，不在这次收紧范围内。

### Changed（审计 · Date 严格比较的拒绝面收窄）

- 原来的字面判定是「任一侧是 Date 就拒」，把 `new Date(0) === 0`、`new Date() === null`
  这类恒 `false` 的合法写法也拒了，与 README 的「Date 与原始值类型必不同，恒 false」
  以及回归测试 `const d = new Date(0); d === 0` 自相矛盾。现在只拒**两侧都是 Date**
  的 `===`/`!==`（引用身份无法表达）；Date 与原始值放行并按 `false` 求值，Date 与字符串
  的 `==` 仍在求值期 fail-closed。

### Changed（清理具体项目的痕迹）

- CHANGELOG 历史条目里的样本规模、对拍组数与具体仓库位置改为定性描述；`src/**` 注释里
  具体样本计数改为对写法的定性说明。
- `audit` 工具去掉具体项目路径与项目名，`--repo` 缺省改为当前目录。

### Docs

- README 与 `src/lib.rs` 的「不做赋值」与已支持的语句级赋值互相矛盾，改为
  「不做赋值表达式；语句级赋值只写已声明的局部变量，改不了 `item`/`params`」。
- README 补齐：`if` 嵌套计入深度预算、语句与条件计入节点预算；Date 的 `===` 拒绝
  注明「经局部变量传递的同样拦」，`==` 的拒绝发生在求值期。

## [0.1.11] - 2026-12-03

### Added（if 语句）

- **`if` 语句**：`if (cond) { … } else { … }` 与语句级赋值（`var f = false; if (…) { f = … }`）。
  `else if` 链、单语句分支的花括号可省略；条件按 JS ToBoolean 判定（`0`/`NaN`/`''`/
  `null`/`undefined` 为假，数组/对象含空数组为真，`Date` 恒真），并且**只执行命中的
  分支**——未命中分支里会报错的求值不会发生。分支内不支持声明（槽位编译期一次性分配，
  扁平模型无法等义表达 `var` 提升与块级遮蔽），赋值只能打已声明的 `var`/`let`，
  对 `const` 赋值在解析期拒绝。
- `pub const VERSION`：crate 版本号，供清单头与下游日志引用。
- `xcheck/` 成员（包名 `cargo-xcheck`，不发布）：`cargo xcheck sites|manifest|report`，
  扫描 GraphQL 源码里的 `@filter(js: …)` 内嵌谓词、用与运行期同版本的
  `async-graphql-parser` 解码、生成 `\u{1e}` 分隔的清单并做编译与漂移门禁。
  详见 `xcheck/README.md`。

## [0.1.10] - 2026-12-03

### Fixed（第十五轮审计 · parseInt 进位制参数）

- **`parseInt(str, radix)` 二参形态被整体拒绝**（级别 3）：JS 合法且真实代码高频
  （`parseInt(x, 10)` 防误解析是常见防御写法），radix 有真实语义——此前与
  `Math.floor` 一样走单参 `global_args` 直接报 Unsupported。现按 ES2020 §18.2.5
  实现：radix 经数值域 ToPrimitive 取整（`'16'`/`['16']` → 16），2–36 有效
  （16 允许剥离 `0x`/`0X` 前缀，符号先于前缀处理），0/缺省/NaN/±Inf 走自动模式，
  越界（1、负、37+）恒 NaN；`parseInt(255, 16)` = 597（数字先字符串化再按进制）。
- **`Array.isArray()` 零参报 Syntax**：JS 是合法调用（对 undefined 判 false）；
  现与 parseInt 一致走通用参数表。
- **调用参数表通用化**：新增 `global_call_args`（零参、逗号分隔、尾逗号
  `f(1,)`），`Math.floor` 的专用表收敛为薄封装；第三参起与 JS 一致忽略。

### Added（审计补强）

- 回归测试 2 组（`tests/audit_regressions.rs` 共 24 组，18 条 radix 断言经
  Node 与 quickjs 双引擎对拍）；`audit fuzz` 原子池补 `parseInt(item.s, 16)`
  等进位制形态。本轮核实为一致 20+ 项：链式比较左结合（`3 > 2 > 1` = false）、
  Date 别名链与关系比较、闭包捕获外层 const/params、回调内访问行数据链、
  数组 `indexOf` 严格等不转类型、数字模板化规则全集（<1e21 固定记法）、
  nullish 链、`?.` 边界。

## [0.1.9] - 2026-12-02

### Fixed（第十四轮审计 · 数值域 ToPrimitive 与一元负号）

- **算术与 `Math.floor` 拒绝数组/对象参数**（级别 2）：JS 里 `[1] - 0` = 1、
  `[] - 1` = -1、`Math.floor([3.7])` = 3、`Math.floor({})` = NaN（ToPrimitive）；
  此前一律运行期 `Type`。新增 `to_primitive_number`：数组复用 `array_to_js_string`
  join（与 `parseInt`/`new Date` 同一路径，引用元素仍 `Unsupported`），对象恒 NaN
  （`"[object Object]"` 非数字）；`-`/`*`/`/` 双侧与 `Math.floor` 参数统一接入。
- **一元负号仅支持数字字面量**（级别 3）：`-'5'`、`-null`、`-true`、`-[1]`、
  `-new Date(0)` 此前编译期拒绝。现在 `-x` ≡ `0 - x`（求值期 ToNumber 取负，
  与 JS ToNumeric 一致）；`--x` 是递减（需要赋值目标），保持明确拒绝。
- **`Math.floor` 参数表过严**（级别 3）：JS 里 `Math.floor()` = NaN（零参）、
  `Math.floor(3.7, 99)` = 3（忽略多余参数）；此前零参与多参均编译期拒绝。
  与 `parseInt(str, radix)` 不同——那里第二参有真实语义，仍单参白名单。

### Added（审计补强）

- 新增 3 组回归测试（`tests/audit_regressions.rs`，共 22 组）；
  `audit fuzz` 原子池补 `Math.floor(item.a)`/`-item.s`/`item.a - item.n` 等
  ToPrimitive 形态。本轮同时核实为一致 25+ 项：ToNumber/parseInt 的行终止符
  trim（`is_js_space` 实含 `\n\r` U+2028/2029）、NaN 集合 SameValueZero 命中、
  ±0 互通、indexOf 参数 ToString、`??`/`||` 与比较的优先级、`?.` 只保护紧贴
  基座（后续段对 null 抛错）、UTF-16 码元序、Date 关系比较 number hint、
  模板 `undefined`/`null`/`true` 常量插值、`1e999` = Infinity。

## [0.1.8] - 2026-12-02

### Fixed（第十三轮审计 · 文档一致性专项，纯文档修订）

- **审计章数字过期**：README 里写死的样本条数与对拍组数会随上游演进失真，重抽
  时混入陈旧文件还会让计数虚高。改为注明以 `compare` 重跑为准，并提示重抽前清空
  gitignored 的 corpus 目录。
- **`typeof` 双角色加注**：不支持清单注明「仅限谓词求值」——`nulls` 编译期检查
  API 需要识别 `typeof x === "undefined"` 写法，原文两处并列易误读为矛盾。
- **`["length"]` 限定补全**：语义表注明「行数据中的字符串与数组」支持，
  数组字面量仍只能作 `.includes` 接收者（`[1,2]["length"]` 不可编译）。
- **换行规则澄清**：引号字符串拒绝原始换行；模板字面量相反，支持原始换行
  （CRLF/CR 归一化为 LF，0.1.6 起）。修正审计初稿对此的误判（探针用例把
  引号字符串当成了模板）。

本轮同时核实为一致的声明 20+ 项（语法契约、关键语义表、Date 契约、`nulls`
五种扫描形态、上限错误类别、CHANGELOG 历史条目），无代码改动。

## [0.1.7] - 2026-12-02

### Fixed（第十二轮审计 · legacy 日期解析与常量缺口）

- **非零填充 date-only 日期静默误判**（P1 方案 A 对齐）：`2024-1-01`/`2024-01-1`/
  `2024-1-1` 走 quickjs/V8 的 legacy 路径（有效时刻），此前按 NaN 处理导致谓词静默
  翻转。现在接受 1–2 位月/日，并按 legacy 语义以**部署时区 +08:00** 解释（非零填充
  不适用 ECMAScript 的 date-only UTC 规则；quickjs 实测 `2024-1-01` =
  1704038400000 = 零填充值 − 8h）。带 ISO 时间时日期部分仍必须零填充
  （`2024-1-1T00:00:00` 双引擎一致拒绝）。
- **`24:00:00` 被拒**：ISO 允许 exact-midnight 滚动次日（`24:00:00`/`24:00:00.000`
  Node 与 quickjs 实测均接受）。现在同样滚动；`24:01`、`25:00` 等仍拒绝。
- **`new Date(数组/对象)` 无条件 `Unsupported`**：数组参数现在走 ToPrimitive（与
  `parseInt` 同一 join 路径）：`new Date(["2024-01-01"])` 正常解析、`new Date([])`
  → NaN、引用元素数组 → `Unsupported`；对象 → NaN（quickjs 实测 `new Date({})`）。
- **`NaN`/`Infinity`/`-Infinity` 标识符被拒**：JS 全局只读数值常量，现在可作普通值
  （`item.x !== NaN`、`1/0 === Infinity`、`-Infinity` 走一元负号 + 常量）；声明遮蔽
  （`const NaN = 1`）编译期拒绝。
- **`\v` 转义缺失**：`'a\vb'`（U+000B）此前编译期 `Unsupported`，现在支持。

### Changed（契约明确化）

- 斜杠日期（`2024/01/01`、`01/02/2024`）、单值年份（`"1"`、`"2001"`）、自然语言
  （`Jan 1 2024`）明确为契约外取 `NaN`（实现相关 legacy 解析，语义不稳定），
  计入 audit 差分软计数清单并在 README 列明。

### Added（审计补强）

- `audit dates` 扩到 33 条表达式 × 39 行 × 2 组 params = 2574 组（非零填充、T24、
  legacy 清单、NaN/Infinity、数组 ToPrimitive），`TZ=Asia/Shanghai` 下硬差异 0；
  LENIENT 软计数清单从 2 项扩到 7 项。
- `audit fuzz` 原子池补 `NaN`/`Infinity`/`-Infinity` 与常量比较形态；
  多种子 4000×8 静默差异 0。
- 新增 6 组回归测试（`tests/audit_regressions.rs`）、3 组 date 单测。

## [0.1.6] - 2026-12-02

### Fixed（第十一轮审计 · Date 对象模型与值模型降维泄漏）

- **Date 被降维成 `f64`，对象语义全面丢失**：`new Date(0) == 0` 在 JS 为 false、
  `!new Date(0)` 为 false、`[1].includes(new Date(1))` 为 false、`parseInt(new Date(0))`
  为 NaN，而 crate 之前把它们当毫秒数字静默判真/判等。新增 `Val::Date`：真值恒真，
  `==` 与数字/布尔/null/undefined 恒 false，其余 `==` 与 Date/Date `===` fail-closed；
  字符串方法参数、模板插值遇到 Date 一律 `Type`（默认 ToString 是本地化时间串）。
- **修正 0.1.5 的错误结论**：0.1.5 CHANGELOG 称「`==` 在 JS 走 ToPrimitive，恰好等价于
  数值比较」——不对。Date 的默认 hint 是 string，`new Date(0) == 0` 为 false；
  0.1.6 按对象语义处理。
- **可选链短路仍求值参数/键**：`item.a?.includes(item.b.c)`、`item.a?.[item.b.c]`
  在 `a` 为 null 时 JS 直接短路，crate 之前仍求值参数并抛 `Runtime`。现在
  `Node::Index`/`Node::Call` 在求值 index/参数**之前**判定 nullish 短路。
- **`.getTime()` 基座校验方向反**：之前 `Date.now().getTime()` 被放行、`(new Date(0)).getTime()`
  被拒。现在参数形态编译期校验、基座类型求值期校验：只接受真正的 Date 值，
  数字/字符串/缺失基座抛 `Type`（对齐 TypeError），`Group` 与局部变量别名可用，支持 `?.`。
- **TimeClip 缺失**：`Date.now()` 之前返回小数毫秒；`new Date(1.5)` 未取整、`-0` 未归一、
  超长小数秒被误拒。现在 `now_ms` 取整数毫秒，`clip` 先向零取整、归一并校验
  ±8.64e15，小数秒任意位数只取前 3 位。
- **字符串 `["length"]` 缺失**：`"abc"["length"]` 之前返回 undefined，现在与数组一致。
- **ToPropertyKey 不完整**：对象下标 `true`/`null`/`undefined` 之前取不到对应字符串键；
  数组/字符串上的布尔等原始键现在按规范返回 undefined，引用键显式 `Unsupported`。
- **`parseInt(数组)` 静默 NaN**：现在按 `Array#toString`（原始元素逗号 join）转换；
  含引用元素的数组需要完整 ToString → `Unsupported`，不静默退回 NaN。
- **裸原型方法名静默 undefined**：`"abc".includes`、`new Date(0).getTime` 在 JS 是函数，
  现在对原型成员（Object/Array/String/Number/Boolean/Date）统一 fail-closed。
- **`var` 提升与重复声明**：`var a = a` 之前报未初始化，现在按提升得 undefined；
  重复 `var` 合法，`var` 覆盖 `const`/`let` 报 `Syntax`。
- **词法边界**：`\0` 后跟八进制位（`'\01'`）显式 `Unsupported`（`\08`/`\09` 仍是 NUL+数字）；
  模板原始 CRLF/CR 归一化为 LF；空白按 JS 定义识别 NBSP/BOM/Unicode 空格，
  U+2028/U+2029 按行终止符处理（也能终止 `//` 注释）。
- **保留字表双向不准**：`undefined` 不是保留字，现在可作形参名；`do` 等完整 JS 保留字
  不再被接受。
- **`nulls::scan` 与除法契约冲突且误报**：不再遇 `/` 整体拒绝；`typeof` 前向扫描补上
  关系/算术运算符边界，`typeof a < b === 'undefined'`、`typeof a === 'undefined' + x`
  不再误报。

### Added（审计补强）

- 新增 `tests/audit_regressions.rs`（13 组、覆盖上述每条偏离）。
- `audit dates` 扩到 27 条表达式 × 26 行 × 2 组 params = 1404 组，新增 Date 真值/`==`/
  局部别名/TimeClip/小数秒等；`TZ=Asia/Shanghai` 下硬差异 0。
- `audit fuzz` 原子池补 Date、字符串 `["length"]`、布尔/空值键、`parseInt(数组)`、
  可选链短路形参；多种子 4000 条 × 8 行均静默差异 0。

## [0.1.5] - 2026-12-01

### Added（Date 内建对象与算术）

- **`Date`**：`new Date()`（当前时刻）、`new Date(str)`、`new Date(num)`、
  `new Date(null)`（=0）、`new Date(bool)`、`Date.now()`、`.getTime()`。日期在
  `Program` 内部按毫秒数数值建模，无分配。`.getTime()` 只允许作用于
  `new Date(...)`/`Date.now()`，其它基座编译期 `Unsupported`（否则 `item.a.getTime()`
  在 JS 抛 TypeError、这里会静默恒等，属 fail-open）。
- **ISO 解析**：`YYYY-MM-DD[ T]HH:MM[:SS[.mmm]][Z|±HH:MM]`。纯日期按 UTC 零点
  （ECMAScript date-only 规则），带时间且无时区后缀按 `+08:00`（部署时区固定），
  `Z`/`±HH:MM` 生效，秒以下截断到毫秒。空串/非 ISO 形态/非法日历日 → `NaN`，
  之后与任何值比较恒 `false`。
- **算术**：`-`、`*`、`/`，双侧 `ToNumber` 后按 f64 计算；`x/0` → `±Inf`、
  `0/0` → `NaN`，与 JS 一致。`+`、`%` 仍契约外。
- **`Math.floor`**：线性/相对窗口计算需要，只开放这一个方法。
- **审计**：新增 `audit dates`（一组日期形态 × 行 × params 的组合矩阵）与
  rquickjs 0.6.2 逐行对拍：硬差异 0；另单列一组「已知宽容差异」——quickjs 对
  非法日历日做溢出滚动（`2024-02-30` → 3/1），本 crate 按规范取 `NaN`（fail-closed）。

### Changed

- Date 之间 `===`/`!==` 编译期拒绝：JS 里 Date 是对象，`d1 === d2` 恒 false，
  而数值建模会变成比时刻，属静默换语义；请改用 `.getTime()` 或 `>=`/`<`。
  （原文称「`==` 在 JS 走 ToPrimitive，恰好等价于数值比较，不拦」；0.1.6 已修正：
  Date 的默认 hint 是 string，`new Date(0) == 0` 为 false。）

## [0.1.4] - 2026-12-01

### Fixed（第九轮审计 · 语义差分 fuzz）

- **非 BMP 起始码元被当成完整字符**：`utf16_char_at` 先判 `pos == idx` 再判代理对，
  导致 `"a😀b"[1]` 返回完整 emoji。JS 按 UTF-16 码元取下标，此处应是孤立高代理
  `\ud83d`（不等于 `'😀'`）；rquickjs 实测 `false`、crate 返回 `true`，属静默差异。
  现在非 BMP 字符的起始与中间码元统一走 `Unsupported`（Rust str 表达不了孤立代理）。
- **引用之间的 `===` 静默按 false**：`strict_eq` 对 `Arr`/`Obj`/`EmptyObj` 一律返回
  false，但 `item.o === item.o` 在 JS 为 true（同一引用）。`Data` 游标没有身份信息，
  现在引用之间 `===`/`!==`、数组 `.includes`/`.indexOf` 的引用参数统一报
  `Unsupported`；引用与原始值比较因类型必不同，仍恒 false。
- **审计工具增强**：新增 `audit broad`（1596 组交叉组合）与 `audit fuzz`
  （2000 表达式 / 13520 组可复现差分），均把静默差异与契约外拒绝分开统计。
  本轮修复前 fuzz 有 19 个静默差异，修复后 0。

## [0.1.3] - 2026-12-01

### Fixed（第八轮审计 · 资源耗尽与注入）

- **字符串下标越界泄漏（上轮修复遗漏）**：数字下标分支已按 `d.len()` 裁剪，但
  `item["18446744073709551615"]` 走 `canonical_index` 用 `usize::parse`，能把
  `usize::MAX` 直接交给 `Data::at`，严格适配器实测 panic。现在字符串分支同样
  按 `d.len()` 裁剪。新增 `huge_string_array_index_never_reaches_adapter` 回归。
- **空值扫描 O(n²) CPU DoS**：`nulls::scan` 不受 `compile` 的 1024 节点预算约束，
  且有三处平方放大——每个 `typeof` 回头重扫前缀算括号深度、同一无边界区间内多个
  `typeof` 各自扫到区间末尾、`record` 对结果线性去重。Release 实测 88 KiB 输入
  307 ms 且随规模平方增长（外推 1 MB 需数十秒）。现在前缀深度一次预计算、
  `typeof` 遇到下一个 `typeof` 截断、去重改 `HashSet`；另修 `lhs_is_typeof`
  遇比较符截断。同规模实测 0.44 ms，代码线性。新增复杂度回归测试（4000 段，
  宽松 2 s 阈值）与语义测试（截断不漏真实判别）。
- **生成文档注释的代码注入**：`Segment::field` / `var_index` 是公开 API，名字可为
  任意字符串；`render_path` 原样拼进 `js_path`，调用方写进 `/// js:` 行注释时，
  含换行的字段名会注入新代码行。现在转义换行/回车/制表符/控制字符为可见序列。
  新增 `js_path_escapes_field_names_that_could_inject_doc_comments` 回归。

## [0.1.2] - 2026-12-01

### Fixed（第七轮审计 · panic 与 fail-open）

- **工作线程栈溢出（abort）**：`postfix()` 的 `.a` / `[i]` / `?.a` 链是循环，不受
  `MAX_DEPTH` 约束，但 `compile::build` 对左倾的 `Member`/`Index` 树递归下降；
  `binary()` 的同层左结合链同理。200 段链在 2 MiB 栈的工作线程上直接 SIGABRT
  （`catch_unwind` 抓不到，Release 因优化侥幸不触发）。现在两条路径各自在解析期
  截断到 64 段，超限返回 `ErrorKind::Limit`。新增 `tests/panic_regression.rs`
  做 2 万条随机输入 + 结构化深嵌套压测（Debug 构建）。
- **`??` 让空值判别漏报（fail-open）**：`nulls::scan` 的三处表达式边界表
  （typeof 前向扫描、`lhs_is_typeof`、`is_void_operand`）漏了 `Op::Nullish`。
  `typeof a ?? b === null` 中 `===` 作用于 `b`，但 `lhs_is_typeof` 一路回溯到
  `typeof` 而跳过，`check(Merge)` 不报——合并模型下会静默改写语义。现在 `??`
  与 `&&`/`||` 同为边界；同时修正 typeof 前向扫描未计入 typeof 之前未闭合
  左括号的缺陷（`(typeof a ?? b) === 'undefined'` 必须仍报 `TypeofUndefined`）。
- **越界下标流进外部适配器**：`item.arr[1e300]` 的 `n as usize` 饱和成
  `usize::MAX`，再交给 `Data::at`；用 `vec[i]` 实现的适配器会直接 panic。
  现在按 `d.len()` 裁剪，越界直接得 `undefined`（JS 本就如此），
  合法下标仍照常传递。

## [Unreleased]

### Added

- **`.startsWith` / `.endsWith` 进白名单**：此前只存在于 `chain::whitelisted_method`
  （给 js2rust 翻译期做类型检查），求值器本身不认。现在补进求值器：纯前缀/后缀比较，
  只收一个参数（`.startsWith(x, 2)` 编译期报 `Unsupported`），参数按 ToString 收，
  空串恒真，基座非字符串与 `.includes` 同一套判定（`Type`）。
  差分验证：`audit strings` 16 条表达式 × 21 行 = 336 组，与 rquickjs 0.6.2 零差异
  （覆盖空串、emoji 非 BMP、数字参数、可选链短路、`.some` 回调内调用）。

- **空值合并 `??`**：新增运算符，语义严格对齐 JS —— 只在左值为 `null`/`undefined`
  时求右值；`0`/`''`/`false`/`NaN` 等 falsy 值原样保留（这正是不能拿 `||` 顶替的原因）。
  可选链短路的哨兵先归一成 `undefined` 再判空，因此 `item?.a ?? b` 在 `item` 缺失时取 `b`。
  编译期与 `&&`/`||` 同层混用直接报 `Syntax`（`a || b ?? c` 必须写成 `(a || b) ?? c`），
  左值常量可折叠；`??=` 仍按"赋值"拒绝。
  差分验证：`audit nullish` 覆盖常量与可选链的交叉组合，与 rquickjs 0.6.2 零差异；
  业务样本回归零硬差异。

### Fixed（第六轮复查 · 检查侧与 ASI）

- **JSDoc 字典的 `|null` 联合**：`Object.<string, string>|null` 原先因 `strip_suffix('>')`
  静默失败，把 `string>|null` 当成元素类型（可空性丢失、值类型变垃圾串）。现在先按
  顶层 `|` 拆联合（剥 `{}`/`()` 包裹，只允许一个非空成员 + `null`/`undefined`/`void`），
  再剥 `>`；`MapType` 增加 `is_nullable()` 与 `seg_type()`。
- **可空字典缺模型**：新增 `SegType::OptMap`。`tags: Object.<string,T>|null` 之后的
  非可选访问现在报 `E_NONOPT_ON_OPTIONAL`（旧模型只有 `Map`，这条 TypeError 被放过）；
  常量下标、变量键、混合值类型检查与去重键同步覆盖。
- **基座可空的双份事实**：删掉 `Chain::base_nullable`，可空性只由 `base_ty` 表达，
  避免"空链 `returns_option`"与"首段容器可空"两处结论打架。
- **常量下标命名**：只有真实数组下标（`0..2^32-1`）进函数名；`1e300 as u64` 会饱和成
  `u64::MAX` 与 `[18446744073709551615]` 撞名，现在统一记 `i_invalid`。
- **字典值类型的括号联合**：`Object.<string, (A|B)>` 原先被括号遮住，判成单一类型；
  现在剥括号后再判 `E_MAP_VALUE_MIXED`。
- **折叠掩盖 TypeError**：`item.detail[-1]`（detail 可空、没写 `?.`）原先把下标折成
  `undefined` 并不报错，JS 实为 TypeError；可空性判定改为排在折叠之前。
- **ASI**：第五轮"声明必须带 `;`"会拒掉换行结尾的合法声明（一批换行结尾的合法声明被误拒）。
  词法器现在记录"记号前是否跨行"（含块注释内换行），声明以 `;` 或换行结束：同一行的
  `const a = 1 a === 1` 仍报 `Syntax`，换行写法恢复可编译。
  行注释同时支持 CR-only 行尾。
- **`nulls` 覆盖**：宽松 `x == void 0` / `void 0 == x` 原先完全不入账，现在记为宽松
  undefined（distinct 模式的调用方看得到）；`typeof` 形态文案不再写死 `===`。

### Fixed（第五轮审计 · 随机对拍）

- **浮点常量集合的 `±0`**：`total_cmp` 把 `-0` 排在 `+0` 前，原先只按探针符号查一次，
  `[-0.5, 0].includes(-0)` 静默为 false；现在两个符号都查（SameValueZero）。
- **JS 空白集**：`char::is_whitespace` 多算 U+0085(NEL)，`"\u00851\u0085" == 1` 与
  `parseInt` 都会错判；改为按规范枚举 WhiteSpace/LineTerminator 全集。
- **词法/语法放行**：`01.5`/`00.5` 前导零、字符串内字面换行、缺分号的多条声明
  原被静默接受，现按 JS 报 `Syntax`/`Unsupported`。
- **编译期短路**：`false && [1,2][0]` 原先因右值不可编译而拒绝整条表达式；
  现在左值已定结果时不编译右值。`${(1)}` 等括号常量插值也能折叠。
- **`nulls` 等价形态**：`a === (null)`、`a === void 1`、`typeof a === \`undefined\``
  原漏报；括号包裹、任意 `void` 操作数、单片段模板均已识别。`typeof a === null`
  不再误报；`!=` 形态的诊断文案不再谎称 `===`。
- **`chain` 去重键**：Map 值类型名未加长度前缀，可被 JSDoc 里的 `)`/`|` 注入，
  使两条不同链同名；现统一前缀。混合值类型字典的 `E_MAP_VALUE_MIXED`
  不再只在变量下标时触发。
- **ToPrimitive 边界**：数组/对象参与 `==`/`!=`/关系比较原静默按 false 处理，
  `[] == false`、`[] <= 'hello'` 与 Node 相反；改为显式 `Unsupported`。
  `===`/`!==` 的引用身份恒 false 契约不变。
- 2000 条随机组合表达式对 Node 对拍：1879 条零静默差异，121 条显式契约外拒绝。

### Added

- 仓库骨架：`Cargo.toml`（edition 2024、MSRV 1.85、运行时零依赖、无 feature）、
  CI（fmt / clippy `-D warnings` / test / doc）、MIT LICENSE、`.gitignore`、
  `audit/`（`publish = false`，样本目录不入库）。
- 值模型：`Kind`（Null/Bool/Number/String/Array/Object）、
  `Data<'a>` 只读 Copy 游标（`kind`/`get`/`at`/`len`/`as_str`/`as_f64`/`as_bool`）。
- 错误模型：`Error`、`ErrorKind`（Syntax/Unsupported/Type/Runtime/Limit），带源码偏移。
- 语义层：`truthy`、`strict_eq`、`loose_eq`、`compare`、`to_number`、
  `utf16_len`、`parse_int`，逐条单测覆盖（真值 / 严格相等 / 抽象相等 / 定序 / 长度 / 解析）。
- 词法器：数字/字符串（含转义）/模板字面量/标识符/运算符，正则、`@`、单 `&`/`|` 直接回 `Unsupported`。
- Pratt 解析器：`&&`/`||` 短路、`===`/`!==`/`==`/`!=`、关系比较、`!`、负数字面量、成员/下标/白名单调用、
  `const/let/var` 多语句、`.some(x => expr)` 回调、`Array.isArray`、`parseInt`；
  契约外语法（正则、循环、函数、`new`、`Date`/`Math`、`typeof`、`map/filter/reduce`、对象字面量、
  `instanceof`/`in`、三元、赋值、算术）全部在编译期报错并带源码偏移；节点数上限 1024、嵌套 32、槽位 16。
- 编译器：路径预绑定（`item.myself.code` → 段列表）、字面量数组特化（`[...].includes(x)` → 预建常量表）、
  常量折叠（`!true`、`true && x`、常量 `===`）、模板常量拼接。
- 求值器：`Program::eval(&'a self, row, params)`，零分配、无虚表；`&&`/`||` 返回操作数、
  `?.` 短路、`==`/`===`/关系比较、`.length`（UTF-16 码元）、`.includes`/`.indexOf`/`.some`、
  `parseInt`/`Array.isArray`，线性槽位数组承载 `const` 绑定。
- `M4` 字面量数组两档常量表（`src/set.rs`）：元素支持**字符串与数字**（同类型），≤31 元素编译期排序 + 二分，
  ≥32 元素转哈希（自实现 FxHasher，绕开 SipHash）；整数走 `i64` 比较，避免十位以上数字的 `f64` 精度问题。
  唯一判等语义：类型敏感严格相等（`[22].includes("22")` 为 false）。
- `M4` 分层基准 `examples/bench.rs`：4 子句混合 **135 ns/行**、单 `.includes`（3/25/40 元素）**26–33 ns/行**，
  计数 allocator 实测 200k 行**热路径 0 次分配**（2026-11-30 Apple Silicon 复测）。
- `M5` 审计闭环（`audit/`，`publish = false`）：从业务侧提取 `@filter` 样本；
  用 **rquickjs 0.6.2**（生产 pin）复刻生产侧拼接与逐行 `eval::<bool>` 做 goldens；
  派生行生成器按字段值域扫描 + 字段对组合，每表达式最多 160 行、12 组 params。
  结果：可编译样本全量对拍 → **零差异**（硬差异 0 / 放宽 0）。
- `M4` 适配示例 `examples/serde_json_adapter.rs`：两种数据源收敛为 `enum AnyVal` + 协变 impl，可直接照搬到调用方。
- 测试：28 条（语义层 12 + 集成 16），含可选链短路、缺失键、`!= null`、UTF-16 长度、类型敏感相等。

### Added（编译期检查 API）

- `chain` 模块：把《定型 struct 链式访问翻译规范》的检查逻辑做成可复用 API——
  段序列（`Base`/`Segment`/`SegKind`/`SegType`/`IndexTy`）→ `plan` 生成计划与诊断，
  `assign_names` 确定性命名（去重 + `__2` 消歧 + `_v` 保留字），`jsdoc_map` 解析
  `Object.<string, T>`，`whitelisted_method` 判定五个白名单方法。
  `Step` 语义为"这一段取到什么值"（`Field`/`OptField`/`Index`/`VarIndex`），
  `?` 由下一步按 `Step::is_option()` 记账。
- `nulls` 模块：词法器级空值判别扫描（`=== null`/`=== undefined`/`typeof … === "undefined"`/`void 0`），
  合并模型下报 `E_NULL_STRICT`；字符串字面量与注释不会误判。
- 测试：`tests/chain_api.rs` 8 条（外部视角）+ `chain`/`nulls` 模块内 25 条，
  总数 36 → 93；`examples/chain_check.rs` 演示 codegen 侧的完整调用链。

### Fixed（第三轮收敛复核）

- **可选链整链短路**：`item?.a.length` / `item?.a['x']` / `item?.a.includes()` / `item?.a.indexOf()` /
  `item?.a.some()` 在基座为 null 时此前报 `Runtime`（把短路得到的 `undefined` 当成空基座解引用），
  Node 全为 `true`。新增内部 `Val::ShortCircuit` 哨兵，从短路点透传到整条链尾，进入比较/真值判断前归一。
- **`.some` 回调参数遮蔽**：`some(item => item.id === 2)` 的 `item` 此前被当成行数据而恒 `false`；
  现在局部绑定优先于根名与内建名。保留字/字面量作形参名（Node 的 SyntaxError）改为 `Syntax`。
- **模板插值跳过注释**：`${ /* } */ 3}` 与 `${ // } \n 3}` 里的 `}` 不再被当成插值终结符。
- **对象自有 `length` 与 ToPropertyKey**：`({length:3}).length === 3`、`obj[0]` ≡ `obj["0"]`、
  `'abc'['1']` ≡ `'abc'[1]` 均与 Node 对齐。
- **`nulls` 比较链**：`a == null === b` / `a === null === undefined` 的第二个比较此前被误记成空值判别，
  现在每个运算符最多一条、且布尔比较不算判别。
- **`chain` 命名与计划**：`Base::Local("item")` 与 `Base::Item` 的去重键撞车已消歧；
  空段链 Local 名（`.some(_ => _)`）走标识符规范化；Map 非规范数字键截断 steps
  （不再留下饱和 `Step::Index`）；`Map` 上的静态键改走 `Step::MapField`，`is_option()` 与
  `returns_option()` 与同类下标步骤一致。

### Fixed（发布审计·收敛轮）

- **长 `!` 链不再栈溢出**：`unary()` 的递归此前绕过 `expr()` 的深度计数，800 个 `!`
  在 debug 构建下直接 SIGABRT；现在递归前记账，超 32 层回 `Limit`。
- **`String(n)` 等距 tie 记录为已知边界**：f64 精确值落在两个最短十进制表示的
  中点时（如 `771558860699787.3` 真实值 `.25`），ECMAScript 取偶数尾数（`.2`）、
  Rust `{:e}` 取 `.3`。这类值极罕见（约 20000 个随机 f64 中 5 个，与 `compile.rs` 注释同口径），
  且真实谓词不含模板常量数字比较，不引入高精度判定，保留零依赖与热路径开销。
- **`nulls` 一个运算符只记一条判别**：`void 0 === null` 曾在同一 offset 记两条
  （`VoidZero` + `StrictNull`），合并模型下报两条 `E_NULL_STRICT`；现按 offset 去重。
  `void` 操作数支持任意层括号（`void (((0)))`）。
- **前导零数字不再静默当十进制**：`0123` 在 sloppy JS 里是八进制 `83`，此前折成 `123`；
  现在显式回 `Unsupported`。
- **词法器补齐合法 JS 形式**：`.5` / `0.`、`\x41`、`\u{1F600}`、`\uD83D\uDE00`（代理对）；
  孤立代理仍报 `Unsupported`。
- **转义错误偏移修正**：此前按引号/反引号位置起算少 1（`'a\q'` 报 1、实际反斜杠在 2），
  现按片段起点起算；非 ASCII 不支持字符的错误消息显示字符本身而非 UTF-8 首字节数值。
- **`nulls` 扫描补齐四种形态**：`void(0)` / `void (0)` / `void 0 === x`、
  `typeof x == "undefined"`、`typeof (a && b) === 'undefined'`、任意深成员链
  （去掉 16 记号固定窗口）；字段名 `undefined`/`null` 不再误报；正则直接回 `Unsupported`
  而不是把内容拆成记号误报。
- **命名与下标边界**：`_` / `$` / 单非 ASCII 字段名生成 `f_` 前缀（此前生成 `fn _()`）；
  去重键加长度前缀，`Field("a|r.b")` 与两段 `a`/`b` 不再撞名；
  Map 上的非规范数字键（`-1` / `1.5` / 超大值）报 `E_MAP_NONCANON_INDEX`，
  此前会折成 `undefined` 或饱和下标。
- **MSRV 与发布门禁**：`impl SegType<'_>` 消除 1.85 clippy 告警；
  CI 增 1.85 作业；publish workflow 用 `cargo publish --dry-run` 做真实验证，
  并校验 tag 与 `Cargo.toml` 版本一致。

### Fixed（发布审计）

- **`typeof` 扫描补上括号形态**：`typeof (item.a) === 'undefined'` 与 `(typeof item.a) === 'undefined'`
  原先漏判，合并模型下会静默放行；现在按括号深度识别操作数内的比较与外层比较。
- **`typeof` 扫描不再跨逻辑运算**：`typeof item.a && item.b === 'undefined'` 原先误报 `E_NULL_STRICT`，
  现在遇 `&&`/`||` 收手。
- **命名补齐 Rust 2024 保留字**：`gen`/`try`/`box`/`typeof` 等 14 个保留字原先会生成非法 `fn` 名，
  现在统一加 `_v`；`fooBAR` → `foo_bar`、`XMLHttpRequest` → `xml_http_request`。
- **常量下标不再饱和**：`chain::plan` 对 ≥2^32 的数组下标直接折成 `undefined`，不再产出 `usize::MAX`。
- **`parseInt` 数值实参按 JS 语义**：先 `String(n)` 再取十进制前缀，`parseInt(1e21)` 与 `parseInt(1e-7)` 均为 `1`。
- **非 BMP 中间码元显式报错**：JS 会返回孤立代理，Rust `str` 无法表达；
  `"😀"[1]` 从错误的 `undefined` 改为 `ErrorKind::Unsupported`，并在 README 标注。
- 文档与 CI：对齐性能数字、`compile.rs` 模板注释、发布 workflow 的 token 传入方式。

### Fixed（第三轮评审，检查 API 自身）

- **命名键补齐类型**：`assign_names` 原先把 `item.a.b` 在 `b: Option<T>` 与 `b: T` 下判成同一条链，
  会生成同名但返回类型不同的 accessor（直接编译失败）。键改为「基座 + 基座可空性 + 每段形态/可选标记/类型」。
- **`Base::Local` 带变量名**：诊断与 `/// js:` 注释从占位符 `local.b` 变成 `row.b`，整改建议可直接照抄。
- **`typeof … === "undefined"` 的扫描改为边界感知**：原先固定回看 5 个记号，`typeof item.myself.code === "undefined"`
  直接漏判，且会跨过逗号误判隔壁表达式；现在按本表达式内的第一个 `===`/`!==` 判，遇 `,` `;` `&&` `||` 收手，
  括号按深度处理（后续发布审计补齐了括号形态）。
- **空链的 Option 性**：`plan(&Chain{segs: []})` 原先恒 `returns_option == false`，与「基座可空」矛盾，已改为取基座可空性。
- 新增 `chain::check_method`：非白名单方法直接给出 `E_CHAIN_HAS_CALL` 诊断，省掉调用方手拼。
- `used` 名单由 `Vec` 线性扫描改 `BTreeSet`，长链集下命名分配从 O(n²) 降到 O(n log n)。

### Fixed（第二轮代码审计）

- **槽位越界不再 panic**：求值器里所有槽位读写改走 `get`/`get_mut`，越界返回 `Runtime`。
- **模板插值不能绕过上限**：`${...}` 的子解析器继承主解析器的深度与节点预算，
  嵌套模板不再能把计数清零（此前可借深层嵌套打穿栈）。
- **大整数字面量数组不再塌缩**：超出 `i64` 精确范围的整数字面量退回浮点集合，
  避免 `as i64` 饱和后让不同大整数互相命中。
- **数字转字符串与 `String(n)` 对齐**：补上 `e+21` / `e-7` 指数记法边界，
  修掉 `|n| ≥ 2^63` 时整数分支溢出（此前 `1e19` 会被印成 `i64::MAX`）。
- **`Array.prototype.includes` 改用 `SameValueZero`**：`NaN` 命中自身、`±0` 互通。
- **`Number(string)` / `parseInt` 的空白裁剪**覆盖 Unicode 空白与 BOM（此前只认 ASCII）。
- `ErrorKind::Type` 终于有产出：`.length` 用于对象、`.some` 用于字符串、下标类型错等
  形状不符改报 `Type`，`Runtime` 只留给"复刻 JS TypeError"的空基座解引用。
- 清理残余 panic 点：`lexer` 两处 `unwrap`、`compile` 两处 `unreachable!`、
  `parser` 的记号下标直取；`Error::shift` 改用 `saturating_add`。

### Fixed（第二轮代码审计，续）

- `.some` 回调参数不再污染外层绑定：参数查找改反向（内层优先），解析完回退作用域栈；
  此前 `const x = ...; list.some(x => ...)` 会命中错误的槽位，`some(x => x === 1)` 与 JS 相反。
- 重复 `const`/`let` 声明改报 `Syntax`（`var` 仍允许，后者遮蔽前者），不再静默取第一条。
- 非容器取 `.length` 返回 `undefined`（对齐 JS），不再报 `Type`。
- 字符串比较改用 UTF-16 码元序（ASCII 走字节序快路径），修掉增补平面字符与 Rust 码点序的偏差。
- `parseInt(Infinity)` 给 `NaN`；`Number("0x10")`/`0o`/`0b`/`Infinity` 按 JS 转换，
  且不再误收 Rust 的 `inf`/`nan`。
- `NumSorted` 集合补 `±0` 互通；`[].includes(x)` 编译通过并返回 `false`；
  `item.list?.[0]` 支持（`f?.()` 仍明确报"不支持可选调用"）。
- 数组的字符串键：`arr["length"]` 取长度、规范数字串当下标、`"01"` 等视为键缺失。

### Changed

- `tests/**`、`examples/**` 业务字段中性化后纳入发布包（`include` 白名单），
  包内测试可直接 `cargo test`；当时包体积 17 → 21 文件、37.2 KiB 压缩（当前发布面为 25 文件）。
- 移除源码里 8 处 `dead_code` 豁免（6 个 crate 级 `#![allow(dead_code)]` + 2 个条目级），
  改为让编译器真正守门；顺带删掉 4 个从未被调用的内部项（`Tok::Question`、
  `PathBase::to_node`、`Val::kind`、`ConstSet::len`）。`Program.slots` 改为在
  `eval` 里 `debug_assert!` 校验上限，把"字段没人读"变成"字段守一条约束"。

### Fixed（M5 审计发现，均为对齐生产语义）

- **`params` 缺省是空对象，不是 `undefined`**：生产端先 `JSON.parse("{}")`，
  所以 `params.service_operation` 得到 `undefined` 而不是抛 TypeError。此前实现会报
  `Runtime`，导致 `item?.a.b === params.b` 这类表达式在参数缺省时行为不一致（审计命中 33 组）。
- **表达式结果必须是布尔**：生产的 `ctx.eval::<bool>` 对 `undefined`/数字/字符串
  抛转换错误，不做 truthiness 兜底。此前实现在结果为 `undefined` 时返回 `false`
  （审计命中 314 组）；现在与生产一致报 `ErrorKind::Runtime`。
- **`parseInt(布尔)` 应为 `NaN`**：先转字符串 `"true"`/`"false"`，无数字前缀。
  此前返回 1/0，使 `parseInt(x) <= 100` 在布尔字段上反转（审计命中 2 组）。

### Notes

- 模板字面量只支持常量片段，运行期片段（`` `code_${item.id}` ``）回 `Unsupported`——**不做 arena 补丁**：
  实测业务样本里表达式内无真模板，动态拼接应在调用方静态化（值搬 `params`）。
- 字面量数组**不做**「展开成 N 个 `x === "a" || x === "b"`」：展开会把被比较的路径求值 N 次，
  而 `item.status.status_id` 这类多段路径每段的键比较都不便宜。判据是「1 次路径 + N 次值比较」优于「N 次路径」。
- 阈值 32 来自 `N·log₂N` 与 SipHash/FxHash 的固定开销估算，未做系统性扫描；样本里的数组规模都在二分档内，
  哈希档尚未被真实数据覆盖。
- `Data<'a>` 与 `eval(&'a self)` 是为零分配借用字符串而加的生命周期，适配器需写成协变态 `impl<'a, 'x: 'a>`。
