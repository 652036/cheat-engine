# 导入原版 CE 的扫描结果

先准备**与原结果对应的连续离线快照**，确认快照首字节的地址。打开快照后，从「文件 → 导入原版 CE 数据」进入。导入器只读你选定的文件，核验后给出预览。点击「取消」不会更改现有扫描或指针结果。

| 手里的文件 | 要确认的参数 | 导入后 |
| --- | --- | --- |
| `样本.PTR` 和一个或多个同目录 `样本.PTR.results.*` 分片 | 快照中的目标地址、目标数据的指针宽度、实际模块基址 | 只保留在快照上复核成功的链，可另存为 `.ceptr` |
| `ADDRESSES.FIRST` 和 `MEMORY.FIRST`，地址文件标识为 `NORMAL` | 写出文件的 CE 程序地址宽度、原单一数值类型 | 逐项核对原始字节，将匹配地址加入新扫描页 |
| 同名配对文件，标识为 `REGION` | 64 位 CE 的区域布局、要读取的数值类型、候选对齐字节数 | 核对每个区域后，在区域内重新选取候选，加入新扫描页 |

**请保留原件。** 这两类原版文件都没有快照身份校验。同样的原始字节可以代表不同类型，文件长度也无法证明所选宽度正确。若缺少历史快照或无法确认类型，请保留文件，待信息齐备后再导入。原版结果中的模块名不会用于查找文件、加载模块或解析脚本。

## 迁移指针链

1. 选择「导入原版 CE 指针结果」，打开主文件。检查版本、压缩方式、最大层数和模块列表。
2. 点「添加 .results 分片…」逐个选择要核验的分片。主文件没有记录完整分片数量，计数只覆盖所选分片。不要混用不同轮次的同名文件。
3. 选择 4 或 8 字节的**目标指针宽度**。填入快照中要验证的目标地址，地址按十六进制输入。
4. 按模块序号填写实际基址，序号从 0 开始。若原记录里的非零基址仍适用，可勾选「允许使用文件内的非零模块基址」。手动值优先。原基址为零时，须手填实际值，允许明确填 `0`。同名模块按序号区分，旧编码中无法显示的字符可能显示为问号。
5. 点「核验并预览」，核对保留及排除数量，再点「导入指针页」。替换未保存的指针结果前会提示。用「保存当前结果…」另存为 `.ceptr`，之后可在另一份快照上复核。

命令行示例使用基址为 `1000` 的 `image.bin`。先检查文件头，再选择分片并指定基址。最后一行用同一份快照复查已保存的路径。

```sh
ce-cli --json import inspect compact.PTR
ce-cli import pointers image.bin compact.PTR --part compact.PTR.results.0 --base 1000 --target 1040 --pointer-width 8 --module-base 0=1010 --save kept.ceptr
ce-cli pointers image.bin 1040 --base 1000 --load-paths kept.ceptr
```

多个分片重复传入 `--part`。多个模块重复传入 `--module-base 序号=基址`，也可使用 `--use-saved-bases` 确认沿用文件中的非零基址。原版会按十六进制解析普通分片号，例如 `.results.A` 排在 `.results.10` 前。本实现先按十进制号读 `.results.child4` 等本地分片，再按数值读取普通分片。重复编号、错目录、不同主文件名和残缺记录会导致整次导入失败。

原版偏移按目标端在前的顺序保存。例中原始偏移为 `8, 4`，工作台按解引用顺序显示 `1000 → +4 → +8`。第一次在 `1000` 读到 `1010`，加 `4` 后在 `1014` 读到 `1038`，再加 `8` 得到目标 `1040`。所有读取都在快照范围内。循环路径、无法读取的链、未指向指定目标的链会计入排除数量。结构损坏、地址算术溢出和缺失模块映射会报错。

## 迁移保存的扫描

1. 选择「导入原版 CE 扫描结果」，打开 `ADDRESSES.*`，再点「选择 MEMORY 文件…」，手动选择同目录、同后缀的 `MEMORY.*`。可用 `FIRST`、已完整写出的 `TMP`、`UNDO` 或原版自定义保存名。请先把一整对稳定文件复制到工作目录。
2. 确认**写出文件的 CE 程序所用的地址宽度**。即使其中的值为 4 字节，地址记录也可能是 8 字节。选择或输入一个数值格式，如 `u32`、`i64`、`f32`。若字节有明确的其他解释，可输入[完整数值格式](TYPES.md)，例如 `i32le:2`。
3. `NORMAL` 已记录候选地址。导入器会按顺序比较每条地址上的原始字节，任何一处不符都会停止。快照中未列入候选的内容仍来自你提供的快照。
4. `REGION` 保存未知初始值扫描的内存区间。必须指定新候选的绝对地址对齐。填 `1` 表示逐字节尝试，填 `4` 表示只在地址为 4 的倍数处取值。每个值必须完全落在一个已核验的区间内，连续的两个区间也不会跨界取值。
5. 点「核验并预览」后检查前几项，再点「加入新扫描页」。可在新页用「下一快照…」继续[再次扫描](SEARCH.md)，或通过「文件 → 保存扫描会话」另存为 `.cescan`。**扫描会话包含完整快照，分享前请核对内容。**

![原生工作台核对了两个独立区域的 14 字节，生成 8 个候选。预览中的地址从 1002 跳到 1008。](imports.png)

以下示例分别导入两组保存结果。第一组保留原有单类型地址，第二组从区域重选候选。最后一行用同布局的新样本筛选发生变化的地址。

```sh
ce-cli import inspect ADDRESSES.NORMAL
ce-cli import scan image.bin ADDRESSES.NORMAL MEMORY.NORMAL --base 1000 --address-width 8 --type u32 --save normal.cescan
ce-cli import scan image.bin ADDRESSES.REGION MEMORY.REGION --base 1000 --address-width 8 --type u32 --region-align 1 --save region.cescan
ce-cli scan --resume normal.cescan --next later.bin changed
```

省略 `--save` 只预览。指定 `--save` 时只新建文件，目标已存在会报错。默认显示前 20 项，可用 `--limit 0` 至 `--limit 1000` 调整预览，保存时保留全部核验结果。用全局选项 `--json` 获取机器可读的计数、预览和输出路径。

## 兼容范围与上限

- **文件**必须由用户逐一选定。只读取普通文件，拒绝目录、设备及文件符号链接。文件选择后保留只读句柄，核验时再次检查路径、长度和时间信息。导入来源在对应工作台页使用期间受另存保护。若文件发生变化，请重新选择整组文件。
- **指针结果**支持小端 `.PTR` v1 和 v2 的定长记录和位压缩记录，包括 32 或 64 位根偏移、对齐偏移和固定尾偏移。v2 保存的扫描范围起点仅供查看。主文件最多 2 MiB，模块最多 8,192 个，每个名称 1 至 1,024 字节。深度 1 至 16 层，最多 128 个分片、128 MiB、100 万条输入，保留结果最多 10 万条。超限时报错，可减少所选分片。未实现 pointermap、恢复队列、数据库、分布式扫描协议或写回原格式。
- **扫描文件**的前 7 字节是 Pascal 短字符串 `06 NORMAL` 或 `06 REGION`，首字节为十六进制 `06`，后接 6 个 ASCII 字节。原版保存逻辑使用文件对，未发现统一的 `.scanresults` 容器。仅支持单一、定长、已明确声明的数值。混合类型、位地址、字符串、组合、无长度或无定义的自定义类型不在范围内。部分错误解释可能恰好通过长度和字节核验，务必核对来源。
- **NORMAL** 地址宽度为 4 或 8 字节，地址必须严格升序且不重复。历史值文件长度须等于地址数乘以数值宽度。**REGION** 只支持经核验的 64 位、每条 32 字节布局。区域起点和长度在偏移 `0`、`8`，布尔字段在 `16`，偏移 `24` 的旧指针被忽略。各段长度必须为正且按地址升序互不重叠，所有历史字节必须与同一份连续快照相符。没有对应连续快照时不会填充空洞。最多 65,536 个区域、128 MiB 历史值、100 万个候选。输入快照最多 512 MiB。
- **迁移语义**为已核验的地址或路径。原脚本、搜索条件、分布式任务状态和之前各轮操作不会被重建。相同记录出现于不同分片时，按所选记录逐条计数。

## 格式依据与验证

依据原版提交 [ec45d5f](https://github.com/cheat-engine/cheat-engine/commit/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37) 的[指针主文件写出](https://github.com/cheat-engine/cheat-engine/blob/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37/Cheat%20Engine/pointerscancontroller.pas#L4688-L4741)、[分片打包](https://github.com/cheat-engine/cheat-engine/blob/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37/Cheat%20Engine/pointerscanworker.pas#L559-L613)、[指针读取](https://github.com/cheat-engine/cheat-engine/blob/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37/Cheat%20Engine/PointerscanresultReader.pas#L412-L689)、[单类型保存](https://github.com/cheat-engine/cheat-engine/blob/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37/Cheat%20Engine/memscan.pas#L3676-L3689)、[区域定义](https://github.com/cheat-engine/cheat-engine/blob/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37/Cheat%20Engine/commontypedefs.pas#L37-L44)、[首次扫描写出](https://github.com/cheat-engine/cheat-engine/blob/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37/Cheat%20Engine/SaveFirstScan.pas#L60-L89)和[历史值读取](https://github.com/cheat-engine/cheat-engine/blob/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37/Cheat%20Engine/savedscanhandler.pas#L721-L791)逐项核对。

使用独立的 x86-64 Free Pascal 3.2.2 Delphi 模式小程序生成合成记录，确认短字符串、结构尺寸和字段偏移。[核心测试](https://github.com/652036/cheat-engine/blob/rust-rewrite/rust/core/tests/imports.rs)固定了上述样本的字节。Linux 原生窗口和命令行对相同的压缩指针、数值列表及双区域样本另存的文件逐字节一致。验证使用合成数据，未运行原版 CE，也未覆盖所有历史发行版的编译布局。

```sh
cargo test --locked -p ce-core --test imports
cargo test --locked -p ce-cli --test imports
cargo test --locked -p ce-rs imports::tests
```
