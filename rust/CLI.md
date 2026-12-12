# CE Rust 命令行

`ce-cli` 可以扫描和编辑原始快照、读取 CT 地址表、复核指针链、检查文件结构，以及连接由应用主动发布的调试缓冲区。所有示例从仓库根目录执行。先运行 `cargo build --locked --release -p ce-cli`，然后在命令中以 `target/release/ce-cli`（Windows 为 `target/release/ce-cli.exe`）替换 `ce-cli`，或把该目录加入 `PATH`。

`ce-cli --help` 列出子命令。`ce-cli scan --help` 等子命令帮助提供参数详情。`--json` 输出结构化结果，可加在命令开头或结尾。地址、地址偏移及基址默认按十六进制读入，可使用 `0x`、`$` 或省略前缀。整数值默认按十进制解释，`--hex` 切换为十六进制。整数、浮点数和指针使用小端字节序。

## 快照练习

```sh
ce-cli demo --out tutorial
ce-cli scan tutorial/initial.bin --base 10000000 --type u32 --value 100 --align 4
ce-cli scan tutorial/initial.bin --base 10000000 --type u32 --value 100 --align 4 --next tutorial/damaged.bin changed --next tutorial/damaged.bin exact --next-value 2=73
ce-cli edit tutorial/damaged.bin 100001A0 1000 --base 10000000 --type u32 --out tutorial/repaired.bin
ce-cli dump tutorial/repaired.bin 100001A0 --base 10000000 --type u32
```

`demo` 生成三个快照 `initial.bin`、`damaged.bin`、`relocated.bin` 和一个地址表 `tutorial.CT`。这三个快照都使用基址 `10000000`。首轮在六处找到 `100`。受伤后两处发生变化，其中生命值由 `100` 降至 `73`。第二个筛选条件将候选缩小到 `100001A0`，随后可将生命值修改为 `1000` 并验证输出快照。

隐藏整数练习从未知值开始，使用两份快照之间的增量进行筛选。

```sh
ce-cli scan tutorial/initial.bin --base 10000000 --type i32 --mode unknown --align 4 --next tutorial/damaged.bin increased-by --next-value 1=55101
ce-cli scan tutorial/initial.bin --base 10000000 --type f32 --value 37.5 --next tutorial/damaged.bin exact --next-value 1=20.25
ce-cli scan tutorial/initial.bin --base 10000000 --type f64 --value 62.125 --next tutorial/damaged.bin exact --next-value 1=44.5
ce-cli scan tutorial/damaged.bin --base 10000000 --type utf8 --value 练习进行中
ce-cli dump tutorial/damaged.bin 10000310 --base 10000000 --type utf8 --len 16
```

首轮支持 `exact`、`between`、`greater`、`less` 和 `unknown`。后续可按当前值筛选，也可选择 `changed`、`unchanged`、`increased`、`decreased`、`increased-by`、`decreased-by` 或 `refresh`。`refresh` 保留候选地址并更新显示的快照。`--next-value` 和 `--next-value2` 的编号对应从 `1` 开始的 `--next` 顺序。`--reference first` 比较首轮快照，`--reference last` 比较上一轮快照，也可以给出另一份同布局快照。`--align` 接收十进制对齐字节数，`--suffix` 接收十六进制地址后缀。

模式扫描可用 `--type bytes --value '48 8B ?? A? ?F'` 匹配字节及半字节通配符，或用 `--type group --value '4:100 2:*'` 匹配顺序分组。定宽文本、字节和位字段的未知值扫描需要 `--len`。UTF-8 的长度以字节计，UTF-16 的长度以 16 位编码单元计。`bits` 的 `--len` 表示位数，`--bit-start` 指定从首字节最低位算起的起始位置。

`--type all` 同时按 `u8`、`u16`、`u32`、`u64`、`f32` 和 `f64` 扫描。同一地址可能以多个类型匹配，每一行都带有自己的类型和宽度。负数或分数可在浮点类型中匹配，十六进制查询值只用于无符号整数类型。后续筛选沿用这些类型。

```sh
ce-cli scan tutorial/initial.bin --base 10000000 --type all --value 100 --align 4 --next tutorial/damaged.bin exact --next-value 1=73 --json
```

长字段的扫描结果显示字节预览。JSON 中用 `value_truncated` 标明预览，`dump` 可以读取所选地址处的内容。

### 保存并继续扫描

```sh
ce-cli scan tutorial/initial.bin --base 10000000 --type u32 --value 100 --align 4 --save-session tutorial/healthy.cescan
ce-cli scan --resume tutorial/healthy.cescan --next tutorial/damaged.bin exact --next-value 1=73 --save-session tutorial/damaged.cescan
ce-cli scan --resume tutorial/damaged.cescan --json
```

`.cescan` 文件保存结果地址、扫描类型、轮次和原始快照数据，包含首轮、当前轮和上次比较基准所需的快照字节。它可以在桌面端与命令行之间传递。继续扫描沿用会话中的基址和类型。只有显式使用 `--save-session` 才写入会话文件。已有的会话文件需要 `--overwrite-session` 才能覆盖。

## 地址表与指针链

```sh
ce-cli table watch tutorial/damaged.bin tutorial/tutorial.CT --base 10000000
ce-cli table edit tutorial/damaged.bin tutorial/tutorial.CT 1 1000 --base 10000000 --out tutorial/table-edit.bin
ce-cli table freeze tutorial/damaged.bin tutorial/tutorial.CT 1 1000 --base 10000000 --out tutorial/table-freeze.bin
ce-cli table export tutorial/tutorial.CT --out tutorial/exported.CT
ce-cli pointers tutorial/damaged.bin 100001A0 --base 10000000 --max-depth 2 --max-offset 64 --recheck tutorial/relocated.bin --recheck-target 10000980
```

`table watch` 会显示条目值、解析错误与导入警告。通过 `--module 游戏模块=10000000` 为含模块名称的地址提供基址。导入会报告跳过的脚本和字段。`--limit` 可调整显示条目数，宽字段显示字节预览。`table freeze` 对指定输出快照应用一次固定值。

指针练习在 `damaged.bin` 中找到多条指向生命值的路径，使用 `relocated.bin` 复核后，`10000040` 的两级指针链能够解析到 `10000980`。`--pointer-width` 可选 4 或 8 字节，`--max-offset` 按十进制字节数限制每级偏移。导出快照与地址表默认保留已有文件，`--overwrite` 允许替换。

## 文件分析

```sh
ce-cli analyze binary target/release/ce-cli
ce-cli analyze disassemble tutorial/initial.bin 100001A0 --base 10000000 --bytes 16 --bitness 64 --instructions 8
ce-cli analyze structure tutorial/damaged.bin 100001A0 --base 10000000 --field 生命值:0:u32 --field 隐藏整数:B8:i32
```

`analyze binary` 读取 PE、ELF 或 Mach-O 文件元数据和节区。`analyze disassemble` 将指定范围的字节按 x86 指令解码。`analyze structure` 对每个字段应用配置的偏移、类型和长度。

也可以用现有 `.CSX` 文件或 `.CT` 地址表里的结构布局读取快照。将下列内容保存为 `tutorial/fields.CSX`，然后列出布局并读取练习快照。

```xml
<Structures>
  <Structure Name="角色调试数据">
    <Elements>
      <Element Offset="0" Vartype="4 Bytes" Bytesize="4" DisplayMethod="unsigned integer" Description="生命值"/>
      <Element Offset="184" Vartype="4 Bytes" Bytesize="4" DisplayMethod="signed integer" Description="隐藏整数"/>
    </Elements>
  </Structure>
</Structures>
```

```sh
ce-cli analyze layouts tutorial/fields.CSX --json
ce-cli analyze structure tutorial/damaged.bin 100001A0 --base 10000000 --layout tutorial/fields.CSX
```

布局文件中的 `Offset` 使用带符号十进制字节数。命令的结构地址和 `--field` 偏移仍按十六进制解读。文件含多个布局时，使用 `--layout-index` 选择 `analyze layouts` 显示的编号。输出会报告被跳过的字段或布局。

## 实时练习缓冲区

在第一个终端发布练习缓冲区。程序运行期间会持续处理编辑请求。使用 `--start-damaged` 可以从生命值 `73` 开始，或使用 `--damage-after-ms 10000` 在启动十秒后将生命值从 `100` 更新到 `73`。

```sh
ce-cli demo --serve tutorial.ce-debug
```

在另一个终端读取值和当前版本，再提交编辑。`--generation` 可以验证修改依据的版本。以下命令使用刚创建的端点的初始版本 `1`。

```sh
ce-cli live read tutorial.ce-debug --address 100001A0 --type u32 --json
ce-cli live edit tutorial.ce-debug 100001A0 1000 --type u32 --generation 1
ce-cli live read tutorial.ce-debug --address 100001A0 --type u32 --out tutorial/live.bin
```

也可在桌面端连接同一个端点。主机按自己批准的地址范围验证每项请求，并返回确认。主机发布新版本后，旧版本的修改需要先刷新再提交。默认等待确认最多 2.5 秒，`--wait-ms 0` 只提交请求，之后可以用 `live read` 查看最新回执。若后续请求的回执已出现，请读取当前值核对早先请求的结果。按 `Ctrl+C` 结束主机后端点文件仍保留最后一次发布的数据。再次运行主机时使用新路径，或先自行移除旧端点文件。端点路径指向新文件时，重新连接即可切换到新端点。

## 发布应用自己的调试数据

仓库内的 [publish_buffer.rs](cli/examples/publish_buffer.rs) 创建一个四字节缓冲区，用 `LiveHost::create` 在新建的本地文件中发布，并通过 `LiveHost::poll` 接受批准范围内的请求。应用可读取 `host.state().snapshot` 获得更新后的数据，通过 `LiveHost::publish` 发布基址和尺寸相同的新版本。

在第一个终端启动示例。

```sh
cargo run --locked -p ce-cli --example publish_buffer -- own.ce-debug
```

在另一个终端提交修改并读取结果。

```sh
ce-cli live edit own.ce-debug 2000 250 --type u32
ce-cli live read own.ce-debug --address 2000 --type u32
```

主机提供非空的缓冲区，大小最多 1 MiB，使用零个或多个互不重叠的 `LiveRange` 控制可写区域。每项补丁必须完整落在某个获准范围内。选择仅向可信本地用户开放文件写权限的目录，并且只放入应用愿意公开的调试数据。
