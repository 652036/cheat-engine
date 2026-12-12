# ce-cli 0.2.0 命令行练习

[桌面与构建](README.md) · [文件格式与版本差异](docs/MIGRATION.md)

在**二进制包或源码的根目录**运行。下文用 `ce-cli` 表示实际的可执行文件。请按所在目录替换命令开头的 `ce-cli`，已在 `PATH` 中时可直接照抄。

| 环境 | Windows PowerShell | Linux |
| --- | --- | --- |
| 已解压发行包 | `.\ce-cli.exe` | `./ce-cli` |
| 已执行 `cargo build --locked --release -p ce-cli` | `.\target\release\ce-cli.exe` | `./target/release/ce-cli` |

`ce-cli --help` 列出命令，`ce-cli scan --help` 或 `ce-cli records write --help` 可查参数。输出路径请用新名称，以下练习会在当前目录创建 `tutorial/`。单独运行后面的例子时，先生成练习样本。每个输出使用独立路径，同一条命令若要写出多个文件，请分别检查结果。程序不会用其他格式覆盖本次打开的受保护输入。

已有原版 CE 的数据时，可先看[导入指针分片与扫描文件对](docs/IMPORTS.md)。已有 CT 或 CSX 时，可直接查看[地址表](docs/RECORDS.md)、[结构布局](docs/INSPECT.md)和[类型绑定](docs/TYPES.md)。

## 1. 找到一个值，另存并核对

```sh
ce-cli demo --out tutorial
ce-cli scan tutorial/initial.bin --base 10000000 --type u32 --value 100 --align 4 --save-session tutorial/healthy.cescan
ce-cli scan --resume tutorial/healthy.cescan --next tutorial/damaged.bin decreased
ce-cli scan --resume tutorial/healthy.cescan --next tutorial/damaged.bin exact --next-value 1=73 --save-session tutorial/hits.cescan --export-csv tutorial/hits.csv
ce-cli edit tutorial/damaged.bin 100001A0 1000 --base 10000000 --type u32 --out tutorial/repaired.bin
ce-cli dump tutorial/repaired.bin 100001A0 --base 10000000 --type u32
ce-cli dump tutorial/repaired.bin 100001A0 --base 10000000 --bytes 4
```

`demo` 创建 `initial.bin`、`damaged.bin`、`relocated.bin` 和 `tutorial.CT`。三个快照长 16 KiB，基址均为 `10000000`。

| 检查点 | 预期结果 |
| --- | --- |
| 初始快照中按 4 字节对齐查 `100` | 6 项 |
| 用 `decreased` 筛选受伤后的整份样本 | `10000080` 降到 `99`，`100001A0` 降到 `73` |
| 从同一首轮改用精确值 `73` 筛选 | 唯一结果 `100001A0`。桌面教程的「模拟受伤」只改生命值，命令行样本还改了干扰值。 |
| 读取另存后的快照 | 整数 `1000`，原始字节 `E8 03 00 00`。`damaged.bin` 保持原样。 |

命令中的基址和绝对地址按十六进制解析，可带 `0x` 前缀。整数值默认按十进制解析，`--hex` 可切换进制。常规数值类型和指针默认按小端读取。`dump` 子命令读取原始快照，在下一次打开 `.bin` 时还要指定基址。

## 2. 筛选、比较和批量恢复

```sh
ce-cli --json scan --resume tutorial/hits.cescan
ce-cli scan --resume tutorial/hits.cescan --rows 1 --batch-value 1000 --out tutorial/batch.bin
ce-cli scan tutorial/initial.bin --base 10000000 --type u32 --value 100 --align 4 --remember 0=start --next tutorial/damaged.bin decreased --reference-at 1=@start --keep-rows 2 --rows 1 --restore "@start" --out tutorial/restored.bin
ce-cli dump tutorial/restored.bin 100001A0 --base 10000000 --type u32
```

第三条命令把初始快照命名为 `start`，以它为参照找出下降的两项，保留第 2 行，再把剩下的第 1 行还原成初值。末条命令应读到 `100`。

- `--next 文件 模式` 可重复，后续原始样本须与首轮同布局。`--next-value 1=73` 中的 `1` 表示第一次后续筛选。`--next-value2` 提供上限。`--remember 0=名称` 的 `0` 指本次命令起点的快照。`--reference` 适用于全部后续轮次，`--reference-at` 只覆盖指定轮次。
- 首轮可选 `exact`、`between`、`greater`、`less`、`unknown`。后续还可用 `changed`、`unchanged`、`increased`、`decreased`、`increased-by`、`decreased-by`、`refresh`。`refresh` 在保留候选的同时更新扫描图像。
- `--keep-rows` 和 `--exclude-rows` 会改变候选集，保存的 `.cescan` 也会反映此筛选。`--rows 1-3,5` 指筛选后的结果行号，从 1 开始，仅选择输出或修改范围。`--apply-to` 可指定另一份同布局样本供展示和批量编辑。使用 `--batch-value` 或 `--restore` 时用 `--out` 指定独立文件。
- `--json` 的 `count` 为候选总数，`results` 中含 `address_hex`、`type` 和字符串形式的 `value`。`--limit` 只限制显示数。导出 CSV 默认写出全部结果，除非提供 `--rows`。长值可能仅显示预览，请检查 `value_truncated` 或 CSV 的 `truncated` 标记。
- `--save-session` 写入本轮结果和扫描时的原始字节。`--out` 单独保存修改后的快照。已有文件默认受保护，仅在确认可替换时给对应输出加 `--overwrite-session`、`--overwrite-csv` 或 `--overwrite`。

比较和恢复时，`first` 指首轮，`last` 指最近扫描，`previous` 指按时间顺序的上一轮，`compared` 指本轮实际采用的比较快照。曾选择命名参照时，后两者可能不同。没有上一轮时，`previous` 回退到 `compared`。亦可使用 `@名称` 或同布局文件。PowerShell 中请用引号包住以 `@` 开头的参数。

### 与桌面交换扫描工作区

```sh
ce-cli scan tutorial/initial.bin --base 10000000 --type u32 --value 100 --align 4 --remember 0=start --save-workspace tutorial/workspace.cework
ce-cli scan --workspace tutorial/workspace.cework --page 1 --next tutorial/damaged.bin decreased --reference-at 1=@start --save-workspace tutorial/again.cework
ce-cli --json scan --workspace tutorial/again.cework
ce-cli scan --workspace tutorial/again.cework --new-page text --type utf8 --value 练习进行中 --both-strings --save-workspace tutorial/lab.cework
ce-cli scan --workspace tutorial/lab.cework --list-pages
ce-cli scan --workspace tutorial/lab.cework --page 2 --run-draft --save-workspace tutorial/text.cework
```

第 1 页保留两轮历史和名为 `start` 的参照，当前轮有 2 项。`--new-page` 在共享的当前快照中查找文本，页号从 1 开始。`--list-pages` 列出两页，星号标出活动页。末条命令在第 2 页执行一次保存的条件，相当于桌面按 **F5**，结果仍是 `10000310`。

省略 `--page` 使用活动页。只在显式传入 `--save-workspace` 时写出工作区。打开 `ce-rs --workspace tutorial/text.cework` 查看各页和当前共享快照。若同时做了批量修改，工作区会保留改过的当前字节。已有工作区需显式使用 `--overwrite-workspace` 才能覆盖。`.CT`、脚本、调试资料和快照编辑撤销记录另行管理。

### 尝试不同类型

```sh
ce-cli scan tutorial/initial.bin --base 10000000 --type i32 --mode unknown --align 4 --next tutorial/damaged.bin increased-by --next-value 1=55101
ce-cli scan tutorial/initial.bin --base 10000000 --type f32 --value 37.5 --next tutorial/damaged.bin exact --next-value 1=20.25
ce-cli scan tutorial/initial.bin --base 10000000 --type all --value 100 --align 4 --next tutorial/damaged.bin exact --next-value 1=73
ce-cli scan tutorial/damaged.bin --base 10000000 --type utf8 --both-strings --value 练习进行中
ce-cli scan tutorial/damaged.bin --base 10000000 --type bytes --value "49 00 ?? 00" --start 100001A0 --end 100001A3
ce-cli scan tutorial/initial.bin --base 10000000 --type bits --any-bit --decimal-bits --len 8 --value 100 --start 100001A0 --end 100001A3
ce-cli scan tutorial/initial.bin --base 10000000 --type group --value "4:100 2:*" --limit 1
```

整数增量和浮点筛选分别找到 `10000258` 和 `100002B0`。`all` 搜索 `u8/u16/u32/u64/f32/f64`，此例同一地址以 `u8`、`u16`、`u32` 匹配三次。`--both-strings` 同时查 UTF-8 和 UTF-16LE。另可显式选 `gbk`、`gb18030`、`big5`、`windows-1252`、`shift_jis`。

`--len` 对 UTF-8、代码页和字节数组表示字节数，对 UTF-16 表示编码单元数，对位字段表示位数。`--start` 和 `--end` 包含两端。`--align` 按十进制字节数对齐，`--suffix` 使用十六进制地址后缀。浮点舍入、分组语法和反向筛选见[扫描指南](docs/SEARCH.md)。

### 核对自定义数值的字节顺序

```sh
ce-cli edit tutorial/initial.bin 10000000 12.34 --base 10000000 --type i32be:2 --out tutorial/fixed.bin
ce-cli dump tutorial/fixed.bin 10000000 --base 10000000 --bytes 4
ce-cli scan tutorial/fixed.bin --base 10000000 --type i32be:2 --value 12.34
ce-cli records add --name 价格 --address 10000000 --type i32be:2 --custom-name 金额 --out tutorial/price.CT
ce-cli table watch tutorial/fixed.bin tutorial/price.CT --base 10000000
```

`i32be:2` 表示两位小数的大端有符号 32 位整数。文件前四字节为 `00 00 04 D2`，即整数 `1234`，扫描和地址表均显示 `12.34`。`--custom-name` 设置显示名称。只有名称的原版自定义类型需明确[绑定数值格式](docs/TYPES.md)。

## 3. 按地址表记录编辑和恢复

```sh
ce-cli records list tutorial/tutorial.CT
ce-cli table watch tutorial/damaged.bin tutorial/tutorial.CT --base 10000000
ce-cli records write tutorial/damaged.bin tutorial/tutorial.CT --base 10000000 --set 1=1000 --set 3=42.5 --out tutorial/team.bin
ce-cli records restore tutorial/team.bin tutorial/tutorial.CT --base 10000000 --baseline tutorial/damaged.bin --id "1,3" --out tutorial/undo.bin
ce-cli records freeze tutorial/damaged.bin tutorial/tutorial.CT --base 10000000 --baseline tutorial/initial.bin --id 1 --mode increase --out tutorial/checked.bin
ce-cli dump tutorial/checked.bin 100001A0 --base 10000000 --type u32
```

`--set` 和 `--id` 使用 CT 的记录 ID。批量写入把生命值和单精度数值改为 `1000` 与 `42.5`。恢复后 `undo.bin` 与 `damaged.bin` 逐字节相同。`increase` 只允许数值增加，因此 `checked.bin` 的生命值为 `100`。命令行的冻结只检查一次输入样本。

旧命令 `table edit`、`table freeze`、`table export` 仍可用。需要分组、地址表达式、代码页、模块基址、热键定义或表格导入提示时，请看[地址表命令和 CT 限制](docs/RECORDS.md)。

## 4. 复核迁移后的指针

```sh
ce-cli pointers tutorial/damaged.bin 100001A0 --base 10000000 --max-depth 2 --max-offset 64 --save-paths tutorial/paths.ceptr
ce-cli pointers tutorial/relocated.bin 10000980 --base 10000000 --load-paths tutorial/paths.ceptr
```

第一份快照找到 3 条路径。切换到 `relocated.bin`，生命值移动到 `10000980`，只剩 `10000040 → +18 → +28`。偏移按解引用顺序显示为十六进制。`--max-offset 64` 按十进制字节数限制每级偏移。指针宽度默认 8，也支持 `--pointer-width 4`。可用 `--recheck` 和 `--recheck-target` 在一次命令中搜索并复核。

### 迁移原版保存的结果

`import inspect` 可先检查原版 `.PTR` 或 `ADDRESSES.*` 头信息。接下来需提供与结果对应的离线快照。`import pointers` 逐个指定 `--part` 分片和所需的模块基址，`import scan` 读取同目录的 `ADDRESSES.*` 和 `MEMORY.*` 文件对。只有 `REGION` 需要 `--region-align` 重新选择候选。两种导入都可以先省略 `--save` 查看预览。完整示例与限制见[原版文件导入](docs/IMPORTS.md)。

## 5. 查看差异、结构和转储

```sh
ce-cli inspect find tutorial/initial.bin "64 00 00 00" --base 10000000
ce-cli inspect diff tutorial/initial.bin tutorial/damaged.bin --base 10000000
ce-cli analyze structure tutorial/damaged.bin 100001A0 --base 10000000 --field 生命值:0:u32 --field 隐藏整数:B8:i32
ce-cli inspect compare tutorial/initial.bin --base 10000000 --at "10000080,100001A0" --length 8 --save-layout tutorial/fields.CSX
ce-cli analyze layouts tutorial/fields.CSX
ce-cli analyze structure tutorial/damaged.bin 100001A0 --base 10000000 --layout tutorial/fields.CSX
```

首个匹配在 `10000080`。两份样本有 17 个字节不同，分布在 6 个区间。手动指定的 `--field` 偏移按十六进制读取，CSX 文件中的 `Offset` 按有符号十进制读取。`compare` 在一份快照内比较两个地址。自动推测的字段类型须对照数据定义核实。已有带命名引用或内嵌定义的结构时，用 `--layout-index` 选择主结构，`--expand "1,2"` 按字段编号依次展开两层，编号从 1 开始，最多展开 16 层。见[逐层展开示例](docs/INSPECT.md#展开命名引用和内嵌定义)。

**以下命令需要自行提供转储**。假设 `sample.dmp` 的第 1 号段至少有 8 个字节。先列出目录，按实际段号和范围替换下例参数。

```sh
ce-cli inspect regions sample.dmp
ce-cli inspect scan sample.dmp 500 --type u32 --all --align 4
ce-cli scan sample.dmp --dump-region 1 --type u32 --value 500
ce-cli inspect extract sample.dmp 1 --offset 4 --length 4 --out tutorial/extracted.bin
```

段号从 0 开始。`inspect scan --all` 逐段查找，保留每项的段号和真实虚拟地址。用 `--region "0,1"` 替换 `--all` 可缩小范围，`--limit 0` 仅统计命中数。需要再次筛选时用 `scan --dump-region` 指定一个段或其子范围。段内偏移按十六进制，长度按十进制字节数。导出后按命令提示的基址重开原始字节。文件节区、内置符号、虚拟地址换算和只读指令解码见[内存与文件分析](docs/INSPECT.md)。

### 只读查看托管声明

以下命令需要自行提供 .NET 程序集或单个 Java 类文件。将文件名换成自己的路径。

```sh
ce-cli --json inspect managed mscorlib.dll --filter System.String --member Substring
ce-cli inspect managed JrtFileSystem.class --member getPath --limit 5
```

按区分大小写的子串查找类型与成员名称。结果来自文件中的声明，工具不会运行程序，也不会读取实时对象。支持的元数据表和输入限制见[托管类型](docs/MANAGED.md)。

## 6. 预览本地脚本

```sh
ce-cli lua rust/examples/extensions/overview.lua tutorial/initial.bin --base 10000000 --read-only
ce-cli lua rust/examples/extensions/tutorial.lua tutorial/damaged.bin --base 10000000 --json
ce-cli lua rust/examples/extensions/tutorial.lua tutorial/damaged.bin --base 10000000 --out tutorial/script.bin
ce-cli plugin check rust/examples/extensions/q16.json
```

[教程脚本](examples/extensions/tutorial.lua)给出两处修改建议，`--out` 会重新运行脚本并写入新文件。此例的 `script.bin` 应与第 3 节的 `team.bin` 一致。`plugin check` 只检查清单和语法。插件权限、Lua 接口和资源限制见[脚本与扩展](docs/EXTENSIONS.md)。

## 7. 观察实时变化并回放

下面的练习需要两个终端，都进入当前用户专用的同一目录。使用新的端点文件名。先在第一个终端发布示例程序，它会在入口暂停，三分钟后自动结束。

```sh
ce-cli debug demo practice.cedbg --duration-ms 180000
```

在第二个终端确认入口状态，并在默认两分钟暂停超时前执行以下命令。运行期间请勿让其他客户端同时控制这个示例。

```sh
ce-cli debug status practice.cedbg
ce-cli debug watch practice.cedbg health --condition "health <= 73"
ce-cli debug resume practice.cedbg
ce-cli debug wait practice.cedbg --after 2
ce-cli live read practice.cedbg.ce-debug --address 100001A0 --type u32
ce-cli live edit practice.cedbg.ce-debug 100001A0 1000 --type u32
ce-cli debug wait practice.cedbg --after 3
ce-cli debug trace practice.cedbg --out steps.cetrace
ce-cli debug replay steps.cetrace --event 3
```

第 3 个事件应在 `applied` 暂停，`health` 为 `73`。目标确认获准的写入后，第 4 个事件显示 `1000`。回放第 3 个事件依然看到当时的 `73`。`.cedbg` 传递调试信息，`.ce-debug` 只提供目标选择公开的缓冲区。`.cetrace` 脱离目标也能查看。

只需发布练习数据时可单独运行 `ce-cli demo --serve practice.ce-debug --serve-for-ms 180000`。到时正常结束后保留最后一份只读数据，可用 `ce-cli --json live read practice.ce-debug` 核对 `can_submit` 为 `false`，`writable` 为空。异常中断可能留下旧状态，请勿据此判断写入成功。接入自有程序可参考[缓冲区示例](cli/examples/publish_buffer.rs)、[检查点示例](cli/examples/publish_debug.rs)和[协作调试器指南](docs/DEBUGGER.md)。
