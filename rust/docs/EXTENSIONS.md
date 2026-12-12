# 离线 Lua 与本地插件

在原生桌面按 **Ctrl+7** 打开「脚本与扩展」。脚本只能看到本次选定的离线快照和当前地址表中的数据。打开脚本、检查语法、导入 CT、安装或启用插件都不会运行代码。

## 用教程验证一批修改

1. 按 **Ctrl+T** 进入内置练习。若已在教程中，这个快捷键会返回原来的练习。批量编辑示例要求生命值为 `100` 或 `73`，如果之前已改为 `1000`，先保存要保留的内容，再点「重置教程」。按 **Ctrl+7** 切到脚本页。默认的「快照概览」处于只读模式。按 **Ctrl+Enter** 可查看前 16 个字节和整数解释。单击结果中的地址可跳到内存查看，右键单击文本可复制完整内容。
2. 从「示例」选择「教程批量编辑」。它会勾选「允许修改建议」。用 **Ctrl+Enter** 预览，右侧「输出」显示运行前的数值，「修改」列出两处原始字节及建议替换内容。此时快照和文件都保持原样。
3. 单击「应用整批…」，核对目标、来源和地址范围，选择「确认应用整批」。切回 **Ctrl+1**，生命值应为 **1000**，单精度值为 **42.5**。使用工具栏的撤销可一次恢复整批。若要保留结果，可另存快照。
4. 外部打开的 `.lua` 默认只读。勾选「允许修改建议」后须重新预览。脚本页按 **Ctrl+S** 另存源码。未打开快照时仍可编辑、保存和检查语法。

![原生工作台使用内置合成数据预览两处变更，尚未应用](extensions.png)

脚本只读取运行前的同一个快照。越界、修改区间重叠、脚本报错、超出限额或取消都会放弃整批建议。切换数据源会取消尚在运行的任务。应用时会重新核对快照身份、脚本或插件源码、权限、地址表和解析设置。快照已编辑、插件已禁用或替换、存在冻结项时须先处理这些变化。

连接协作缓冲区期间无法运行脚本或应用建议。要检查该数据，可先另存独立快照并打开，或断开连接后在保留的离线副本上操作。

## 从命令行复现

以下命令从源码仓库根目录运行。将 `ce-cli` 换成实际的可执行文件路径，例如 `./target/debug/ce-cli` 或 `.\ce-cli.exe`。二进制发行包中的示例请按实际解压路径引用。

```sh
ce-cli demo --out sample
ce-cli lua rust/examples/extensions/overview.lua sample/initial.bin --base 10000000 --read-only
ce-cli lua rust/examples/extensions/records.lua sample/damaged.bin --base 10000000 --table sample/tutorial.CT
ce-cli lua rust/examples/extensions/tutorial.lua sample/damaged.bin --base 10000000 --json
ce-cli lua rust/examples/extensions/tutorial.lua sample/damaged.bin --base 10000000 --out edited.bin
ce-cli dump edited.bin 100001A0 --base 10000000 --type u32
```

在 `damaged.bin` 中，地址 `100001A0` 的生命值从 73 变为 1000，地址 `100002B0` 的单精度值从 20.25 变为 42.5。最后一次读取的结果应为 1000。原文件保持不变。省略 `--out` 只输出建议。指定 `--out` 会重新运行脚本并仅在成功且确有改动时创建新文件，目标已存在则拒绝覆盖。执行前请核对本次输入文件、脚本或插件是否仍为需要的版本。

- `--base` 使用十六进制，默认为 0。`--module app.bin=10000000` 可重复提供不同模块。`--pointer-width` 接受 4 或 8，默认 8。
- `--table` 仅读入可识别的地址表数据。CT 内嵌 Lua 和自动汇编代码均不会执行。导入警告显示在结果中。
- `--read-only` 禁止脚本使用写入建议接口，且不能与 `--out` 合用。`--json` 返回结构化的 `rows`、`changes`、`warnings` 和输出路径，失败时在标准错误中返回错误对象。

## 安装和审核插件

桌面切到「插件管理」，通过「安装示例」选择「字节分布」「Q16.16 定点解码」或「教程批量编辑」。也可用「导入清单…」打开自含源码的 JSON 文件。确认安装后，插件默认禁用。选中插件，点击「启用…」核对源码和权限。能提出修改的插件还要勾选授权。启用之后，只有显式选择「预览运行」才会执行。更改插件后可点「刷新」读取其他实例保存的状态。

CLI 可用 `--dir` 创建独立的演示库。以下步骤会检查、安装、查看、启用、运行、禁用并移除一个只读解码器。

```sh
ce-cli plugin check rust/examples/extensions/q16.json
ce-cli plugin --dir demo-plugins install rust/examples/extensions/q16.json
ce-cli plugin --dir demo-plugins list
ce-cli plugin --dir demo-plugins show samples.q16
ce-cli plugin --dir demo-plugins enable samples.q16
ce-cli plugin --dir demo-plugins run samples.q16 sample/initial.bin --base 10000000
ce-cli plugin --dir demo-plugins disable samples.q16
ce-cli plugin --dir demo-plugins remove samples.q16
```

### 打包自己的脚本

```sh
ce-cli plugin pack rust/examples/extensions/codepages.lua --id local.text --name "多编码查找" --description "查找 UTF-8、GBK、Big5 文本" --out local-text.json
```

默认权限为 `inspect`。只有显式加上 `--preview` 才会生成 `preview` 清单，允许脚本提出修改。`--plugin-version` 默认 `1.0.0`。插件文件无需引用任何外部源码。也可按以下格式手写清单。

```json
{
  "format": 1,
  "id": "local.first-byte",
  "name": "首字节",
  "version": "1.0.0",
  "description": "显示开头的一个字节，可跳转到对应位置。",
  "access": "inspect",
  "source": "local a = snapshotBase()\nemit('首字节', readByte(a), a)"
}
```

- 只接受格式 1。ID 以小写英文字母开头，最多 64 个 ASCII 字符，可包含小写字母、数字、点、下划线、连字符。禁止连续的点或以点结尾。版本号由三组无符号十进制数组成。未知字段、重复字段、路径和动态加载配置都会被拒绝。
- 插件以 ID 区分。完全相同的清单再次安装会保留启用状态。同一 ID 的新内容须明确替换，CLI 用 `install 文件名 --replace`。即使版本号相同，每次替换也会重新禁用。移除时保留原始 JSON。
- 安装时复制审核过的源码和元数据。修改原始文件不会更新已安装的副本。插件库以 `installed-v1.json` 存储，写入时加锁并原子替换。每份清单最多 512 KiB，整库最多 128 项和 8 MiB。插件库是本地用户配置，请保护好目录权限，清单不带作者签名。
- 默认目录在 Windows 的 `%APPDATA%\ce-rs\plugins`、Linux 的 `$XDG_CONFIG_HOME/ce-rs/plugins` 或 `$HOME/.config/ce-rs/plugins`、macOS 的 `$HOME/Library/Application Support/ce-rs/plugins`。省略 `--dir` 时桌面与 CLI 共用插件库。

## Lua 接口速查

运行时为 Lua 5.4.8。表、函数、闭包、循环、局部变量和位运算遵循 Lua 5.4 语义。以下接口采用 CE 风格的部分名称，并为离线用途指定了各自的参数和返回值。`[]` 表示可选参数。

### 地址、读取与输出

| 调用 | 结果和注意事项 |
| --- | --- |
| `snapshotBase()`, `snapshotSize()`, `pointerSize()` | 当前基址、快照长度、指针宽度。长度和宽度均按字节计。 |
| `getAddress(expr)`, `addressHex(addr)` | 解析 Lua 整数或十六进制地址表达式、输出大写十六进制文本。支持 CT 符号和调用方提供的模块基址，外部基址优先。例如 `getAddress('"app.bin"+1A0')`。 |
| `readByte(a[, signed])`, `readSmallInteger`, `readInteger`, `readQword` | 分别读取 1、2、4、8 字节小端整数。传入 `true` 可按有符号整数读取。Lua 整数为有符号 64 位，最高位为 1 的八字节值显示为负数，位模式保持完整。 |
| `readPointer(a)`, `readFloat(a)`, `readDouble(a)` | 分别按当前指针宽度、单精度和双精度读取。 |
| `readBytes(a[, n, asTable])` | 默认读一个字节。省略 `asTable` 时最多返回 256 个独立整数。传 `true` 返回从 1 开始的字节数组，最多 4096 个元素。 |
| `readString(a[, n, wide])` | 最多读取 `n` 个 UTF-8 字节，或在 `wide=true` 时读取 UTF-16LE 编码单元。默认 256 个，遇零终止，读取范围还受快照尾部限制。 |
| `readValue(a, kind[, length, hex, bitStart])` | 按类型格式化为字符串。无符号 64 位十进制值可用 `readValue(a,"u64")` 精确读取。 |
| `emit(label, value[, address])`, `print(...)` | 输出数据行。`emit` 带地址时可跳转。脚本的顶层 `return` 也会生成结果行，最多 64 个标量。只输出可表示为 UTF-8 的字符串、数字、布尔值或 `nil`。 |

类型名称支持 `u8`、`u16`、`u32`、`u64`、`i8`、`i16`、`i32`、`i64`、`f32`、`f64`、`bytes`、`bits`、`utf8`、`utf16`、`gbk`、`gb18030`、`big5`、`windows-1252`、`shift_jis`。也支持[自定义数值格式](TYPES.md)。例如 `readValue(a, "i32be:2")` 读取大端定点数并返回字符串，`findValue("i32be:2", "12.34")` 按同一格式搜索。地址表中的自定义类型需已绑定有效格式。`length` 对文本和字节数组通常以字节为单位，`utf16` 以编码单元计，`bits` 以位计。`bitStart` 是首字节中从最低位数起的偏移，范围 0 至 7。无法无损编码的字符及非法字节序列会报错。

### 查找与地址表

`AOBScan(pattern[, start, last, limit])` 支持 `"6? 00 ?? 00"` 这样的十六进制通配符。`findValue(kind, value[, start, last, limit])` 按指定类型进行区分大小写的精确搜索，也支持位模式和上述代码页。分组查询请在扫描页执行。二者都逐字节尝试匹配，地址范围包含首尾，默认为完整快照。

无匹配时返回 `nil`，否则返回带 `Count`、`Truncated` 和从 **0** 开始的十六进制地址字符串的 Lua 表。`limit` 默认 4096，取值 1 至 4096。以下脚本只列出前八处小端整数 100。

```lua
local found = findValue("u32", 100, nil, nil, 8)
if not found then
    print("没有找到")
    return
end
for i = 0, found.Count - 1 do
    local a = getAddress(found[i])
    emit("候选", readInteger(a), a)
end
if found.Truncated then print("还有更多结果") end
```

`getAddressList()` 返回按深度优先顺序排列的地址表视图。`list.Count` 为总数，`list[0]` 与 `list.getMemoryRecord(0)` 等价，也可用 `list.getMemoryRecordByID(id)` 或 `list.getMemoryRecordByDescription(text)` 查找第一条对应记录。找不到时返回 `nil`。记录副本包含 `ID`、`Description`、`IsGroupHeader`，并按实际情况提供 `Address`、`CurrentAddress`、`Type`、`ByteSize`、`Value` 或 `Error`。给副本字段赋值不会修改地址表。

### 提出修改

`canProposeChanges()` 表示这次运行是否获准提出建议。所有修改 API 都在预览中记录替换字节，成功返回 `true`，失败会终止脚本。再次读取同一地址仍得到修改前的值。

- `writeByte(a, value)`、`writeSmallInteger`、`writeInteger`、`writeQword`、`writeFloat`、`writeDouble` 按对应宽度编码。完整 `u64` 可传十进制字符串。
- `writeBytes(a, 1, 2, 3)` 或 `writeBytes(a, {1, 2, 3})` 提交连续字节。数组必须从 1 开始，没有空洞。
- `writeString(a, text[, wide])` 仅写入编码后的字符串，不自动附加终止符。写定长文本可用 `writeValue(a, kind, value[, length, hex, bitStart])`，剩余位置补零。写位字段会保留相邻位。
- `stageRecord(id, value)` 按 CT 条目的地址、类型和输入约束提出修改。例如 `stageRecord(1, 1000)` 可用于上面的 `tutorial.CT`。

## 执行范围与资源限制

脚本每次使用新的解释器，只接受 UTF-8 文本。不能加载字节码、动态链接库、外部模块或原生插件。未开放文件、系统、进程、网络、协作连接、调试反射、FFI、协程、`pcall` 和 `xpcall`。错误与执行限额不能由脚本自行捕获。程序只提供上述离线数据接口和以下标准库子集。

- 基础函数包括 `assert`、`error`、`ipairs`、`next`、`pairs`、`select`、`type`、`tonumber` 和仅接受标量的 `tostring`。`math` 不含随机数接口。
- `string` 包含 `len`、`sub`、`upper`、`lower`、`reverse`、`byte`、`char`、`format`、`rep`、`find`。`find` 只做普通文本查找。`format` 禁止 `%p`。`table` 提供 `pack`、`concat`、`insert`、`remove`。
- 脚本源码最多 64 KiB，Lua 堆上限 8 MiB。执行大约 100 万条指令或达到 2 秒时中止，每 128 条指令和进入数据接口时检查。扫描还会在循环中检查。计时属于协作式限制，原生调用结束前可能略超时。桌面在后台线程执行，界面可请求取消。解释器与程序共用进程，请仅运行已审核的来源。
- 单个标量文本最多 16 KiB。脚本输出最多 1024 行、64 KiB。每轮最多 32,768 次数据接口调用、512 次记录查询或编辑。单个字段最多 4096 字节，累计字段读取上限 16 MiB。修改建议最多 4096 项、64 KiB。
- 单次查询文本最多 1024 字节，编译后的匹配模式最多 256 字节。所有查询的「搜索区间长度 × 模式字节数」总和不得超过 256 MiB。大快照请明确选择较小区间。

## 构建与验证

`ce-core` 使用 `mlua` 和随依赖源码构建的 Lua 5.4.8 C 运行时。编译需要目标平台的 C 编译器与归档工具，无需在运行时安装 Lua。Windows GNU 交叉构建应让 `CC_x86_64_pc_windows_gnu`、`AR_x86_64_pc_windows_gnu` 和 Cargo 目标链接器分别指向对应的 MinGW-w64 编译器、归档程序和链接驱动。见 [Lua 许可证](../examples/extensions/LUA-LICENSE.txt) 和 [示例目录](../examples/extensions/)。

```sh
cargo test --locked -p ce-core --test extensions
cargo test --locked -p ce-cli --test extensions
cargo test --locked -p ce-rs extensions::
```
