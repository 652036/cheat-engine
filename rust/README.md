# Cheat Engine · Rust 工作台

面向开发者自有样本的中文桌面工具和命令行。用它扫描字节快照、比较不同版本、维护地址表，或读写由调试目标主动发布的缓冲区。内置教程使用可重复生成的数据，可直接练习从候选值找到目标再修改。

![数值扫描页显示多类型教程练习的筛选结果](docs/scan.png)

## 构建和启动

使用发布包时，解压后在包目录运行 `./ce-rs --tutorial`，或在 Windows PowerShell 中运行 `.\ce-rs.exe --tutorial`。用 `./ce-cli --help` 或 `.\ce-cli.exe --help` 查看同包的命令行。发布包中的 CLI 用法与源码构建一致。[命令行指南](CLI.md)

从源码构建时，使用 Rust 1.89 或更新的稳定工具链，在仓库根目录运行以下命令。桌面程序需要图形会话及 OpenGL，中文字体随程序打包。

```sh
cargo build --locked --workspace --release
cargo test --locked --workspace
cargo run --locked -p ce-rs -- --tutorial
cargo run --locked -p ce-cli -- --help
```

- 桌面程序为 `target/release/ce-rs`，命令行为 `target/release/ce-cli`。Windows 输出追加 `.exe` 扩展名。
- `ce-rs --open <路径> --base <十六进制地址>` 打开原始字节快照。省略 `--base` 时从地址 `0` 起算。
- `ce-rs --live <路径>` 连接已发布的协作缓冲区。直接启动 `ce-rs` 进入欢迎页。
- Cargo 缓存已有锁定依赖时，可以为构建和测试加上 `--offline`。

Linux 桌面程序使用 X11 或 Wayland。使用系统文件选择器时，桌面会话可通过 XDG Desktop Portal 提供文件对话框。Windows 上也可用本机 Rust 工具链构建。若从 Linux 交叉编译到 64 位 Windows GNU 目标，需要安装对应的 Rust 目标和 MinGW-w64 链接器。

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --locked --workspace --release --target x86_64-pc-windows-gnu
```

交叉构建的程序在 `target/x86_64-pc-windows-gnu/release/`。

### 平台验证

- **Linux x86-64**。发布版在 Debian 13 上验证，桌面程序使用图形会话和 OpenGL。命令行已运行练习扫描、会话保存与恢复、快照修改、指针复核和协作读写。较旧的 Linux 发行版若遇到系统库版本要求，可在本机从源码构建。
- **Windows x86-64**。使用 Windows GNU 工具链构建，建议在 Windows 10 或更新版本运行。在隔离的 Wine 10.0 环境中验证了桌面首轮教程扫描和命令行练习流程，包括中文路径、单类型和全部数值会话、指针复核及协作写入。

## 第一轮教程

1. 启动 `ce-rs --tutorial`，或从欢迎页选 **开始交互教程**。默认练习选择了 4 字节无符号整数和精确值 `100`。
2. 点 **首次扫描**。同一个值会出现在多个地址上。
3. 点 **模拟受伤**，生命值降到 `73`，扫描模式切换为 **已减少**。点 **再次扫描**，确认生命值所在的 `100001A0`。
4. 从扫描结果点 **加入地址表**，在 **地址表** 页选中该条目，输入 `1000` 后点 **写入数值**。教程会显示修改后的生命值。可撤销或重做修改，也可用 **另存快照…** 写出原始字节，用 **导出 CT** 保存地址表。
5. 从教程选择器继续练习未知初始值、单精度、双精度、UTF-8 和指针重定位。指针练习在目标迁移后用第二份快照复核迁移前找到的路径。

命令行的等价流程会在 `tutorial/` 下生成初始、受伤、重定位三份快照和 `tutorial.CT`。以下命令在源码目录直接运行。如相同输出文件已存在，请为这次练习选择新的路径。

```sh
cargo run --locked -p ce-cli -- demo --out tutorial
cargo run --locked -p ce-cli -- scan tutorial/initial.bin --base 10000000 --type u32 --value 100 --align 4 --next tutorial/damaged.bin exact --next-value 1=73
cargo run --locked -p ce-cli -- edit tutorial/damaged.bin 100001A0 1000 --base 10000000 --type u32 --out tutorial/repaired.bin
cargo run --locked -p ce-cli -- dump tutorial/repaired.bin 100001A0 --base 10000000 --type u32
```

`--next` 指定下一份快照与筛选方式，`--next-value 1=73` 给第一次筛选设置目标值。`dump` 读取的结果应为 `1000`。基址和地址按十六进制解析，`u32` 数值默认按十进制解析。单类型浮点扫描用十六进制精确值时，输入表示原始 IEEE 位模式。原始快照文件只存字节，重新打开时使用相同基址。其他命令和 JSON 输出见[命令行指南](CLI.md)。

### 同时扫描多个数值类型

在桌面数据类型中选择 **全部数值**，或在 CLI 使用 `--type all`，可同时扫描 `u8`、`u16`、`u32`、`u64`、`f32` 和 `f64`。匹配结果按类型分组。同一地址符合多个类型时，每个类型各显示一条记录，可按该条结果的实际类型加入地址表。首轮以后继续按各自类型筛选。

```sh
cargo run --locked -p ce-cli -- scan tutorial/initial.bin --base 10000000 --type all --value 100 --align 4
```

## 保存和迁移扫描会话

在 **数值扫描** 的 **扫描会话** 菜单里保存 `.cescan`，或从 CLI 使用 `--save-session`。在另一台机器上可从同一菜单打开，或通过 CLI 的 `--resume` 继续筛选。

```sh
cargo run --locked -p ce-cli -- scan tutorial/initial.bin --base 10000000 --type u32 --value 100 --align 4 --save-session tutorial/healthy.cescan
cargo run --locked -p ce-cli -- scan --resume tutorial/healthy.cescan --next tutorial/damaged.bin exact --next-value 1=73
```

单类型扫描和全部数值扫描均可保存。会话记录保存当前候选地址、类型、轮次、基址，以及恢复当前轮、首轮和上次比较基准所需的原始快照字节。最多保存三份不同快照，其原始字节合计上限 512 MiB。恢复后可载入同布局的下一份快照继续扫描。完整的界面轮次历史、地址表、冻结状态和实时连接配置各有自己的生命周期。协作缓冲区的会话文件打开后按离线快照使用。

## 连接协作缓冲区

在第一个终端发布练习数据。端点路径须使用新文件，并在操作期间保持主机运行。

```sh
cargo run --locked -p ce-cli -- demo --serve tutorial.ce-debug
```

随后在桌面欢迎页点 **连接协作缓冲区…** 并选中 `tutorial.ce-debug`，或在第二个终端读取、修改并复核同一地址。

```sh
cargo run --locked -p ce-cli -- live read tutorial.ce-debug --address 100001A0 --type u32
cargo run --locked -p ce-cli -- live edit tutorial.ce-debug 100001A0 1000 --type u32
cargo run --locked -p ce-cli -- live read tutorial.ce-debug --address 100001A0 --type u32
```

主机提供缓冲区版本和每个可写区间。客户端提交对指定版本的编辑请求，由主机再次检查请求，再发布新的版本和确认结果。读取的字节可用于桌面扫描。完成后在主机终端按 `Ctrl+C` 停止发布。

在自有程序里使用 `ce_core::LiveHost` 发布专门创建的调试缓冲区，设置可写区间并定期轮询。完整的四字节示例见[发布调试缓冲区](cli/examples/publish_buffer.rs)。

## 地址表与快照分析

地址表读入 `.CT` 时保留受支持的原始条目，包括嵌套分组、带地址的分组、绝对地址、上级相对地址、命名模块加偏移和多级指针。可读取和编辑有符号或无符号整数、浮点、UTF-8、UTF-16LE、字节数组与位字段。模块基址由使用者提供，例如给 `"sample.exe"+20` 中的 `sample.exe` 指定基址。上级相对条目从最近的可用祖先地址计算。CE 的字面值 `0` 用作祖先占位，需要显式以零为基址时可保存为 `00000000`。

导出使用 Cheat Engine 45 版 UTF-8 XML。导入支持 UTF-8 和 UTF-16，兼容其他版本的同名数据字段。指针偏移采用 CE 的 32 位有符号十六进制值，保存顺序与界面中的解引用顺序相反。文件上限为 16 MiB，最多 20,000 条记录和 64 级分组或指针步骤，单个数值最多占 64 KiB。

导入报告会列出忽略的字段和跳过的条目。Lua、自动汇编、激活状态、热键、下拉选项、自定义类型和未支持的地址表达式会被忽略或跳过。跳过脚本条目时，其子条目也会一并跳过。DTD 与外部实体不允许导入。地址表冻结由使用者在当前会话显式启用，导出内容只包含地址和类型等数据字段。

**文件分析** 可读取 PE、ELF、单架构 Mach-O 的文件头、入口和节区文件范围。**x86 指令**页按 x86 32 位或 64 位解码给定的快照字节。**结构视图**页在同一基址下按有符号偏移读取多个具名类型字段。**内存查看**提供地址跳转、十六进制编辑、类型解释和选区复制。

### 复用结构布局

在 **结构视图** 点 **导入结构**，可从现代 `.CSX` 或 `.CT` 中的 `Structures` 区段载入布局。点 **导出 CSX** 保存当前字段定义。布局保存名称、相对偏移、类型、宽度和显示方式，可在其他快照上填入新的基地址复用。基地址和快照字节由当前会话提供。

兼容字段包括整数、浮点、字节数组、UTF-8 和 UTF-16LE。布局的 `Offset` 用有符号十进制数表示，界面以带符号十六进制显示。连续重复的 CE 字段会按字节宽度展开。指针字段可按 4 或 8 字节数值读取。导入报告会提示已忽略的指针引用、嵌套结构、自定义类型、相关设置和脚本。每个布局最多 256 个字段，每个字段最多 4 KiB。超出 CSX 表达范围的字段（如位字段、同时要求有符号和十六进制显示的整数，或超出有符号 32 位范围的偏移）需要调整后才能导出。

CLI 可通过 `analyze layouts` 查看布局，通过 `analyze structure --layout` 应用布局。[结构布局命令示例](CLI.md#文件分析)

## 与上游版本的功能对应

| 范围 | 上游 Cheat Engine | Rust 工作台 |
| --- | --- | --- |
| 数据来源 | 进程内存与内存区域 | 本地字节快照、内置练习、主机主动发布的协作缓冲区 |
| 数值扫描 | 初次扫描和多轮筛选 | 多线程后台扫描。支持精确、范围、未知值、变化筛选、地址对齐与后缀。可与首轮、上轮或已保存的同布局快照比较 |
| 类型和模式 | 数值、字符串、字节数组等 | 有符号及无符号整型、浮点、UTF-8、UTF-16LE、位字段、带通配符的字节模式、有序群组查询和六种内置类型的全部数值扫描 |
| 数值修改 | 地址表读取、修改与冻结 | 有类型检查的快照编辑、撤销及重做、会话内的冻结，以及协作主机验证后才生效的修改 |
| 地址表 | `.CT` 文件与可执行内容 | 支持上述 `.CT` 数据字段。导入和导出只处理数据 |
| 指针 | 多级指针与扫描 | 快照内搜索 32 或 64 位小端指针，限制深度、偏移和结果数，在第二份快照中复核 |
| 内存查看和分析 | 查看器、反汇编、结构解析和调试器 | 十六进制视图、离线 x86 指令、文件节区、自定义结构字段及可复用的 CSX 数据布局 |
| 进程调试与扩展 | 进程附加、断点、注入、脚本、驱动、虚拟化辅助等 | 未移植到 Rust 工作台 |
| 用户入口 | 上游桌面程序与教程 | 中文桌面程序、带 JSON 输出的 CLI、可重放的六项离线教程 |

## 数据大小与保存

原始快照的上限为 512 MiB。协作缓冲区的上限为 1 MiB。类型化字段和匹配模式的宽度上限为 1 MiB，原始模式或数值输入文本的上限为 4 MiB，有序分组最多包含 4,096 个字段。地址表与结构布局采用各自的字段宽度限制。

撤销和重做最多保留 64 MiB 的补丁数据。单次编辑超出历史预算时仍整批应用，原有撤销和重做记录会清除。地址表和快照各自独立保存，保存时默认保护已有文件。桌面要求确认覆盖，CLI 通过显式的覆盖选项替换输出文件。

## 代码来源

此分支以 `cheat-engine/cheat-engine` 的提交 `ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37` 为起点。仓库中保留的 Pascal、驱动和其他上游目录是历史源码。Rust 工作区位于 `rust/`，核心库在 `core/`，桌面在 `desktop/`，命令行在 `cli/`。地址表兼容性参考了上游保存格式。[上游基准提交](https://github.com/cheat-engine/cheat-engine/commit/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37)

随桌面打包的字体遵循其[许可说明](desktop/assets/OFL.txt)。Rust 的第三方依赖由仓库根目录的 Cargo 清单和锁文件记录。
