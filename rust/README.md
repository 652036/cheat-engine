# Rust 工作台使用指南 · 0.2.0

[项目首页](../README.md) · [命令行](CLI.md) · [旧版迁移、架构和兼容范围](docs/MIGRATION.md)

## 启动原生窗口

**已下载二进制包**　解压到可读写的目录。在 Windows 10 或更新的 x86-64 系统上双击 `ce-rs.exe`，在 Linux x86-64 图形终端运行 `./ce-rs`。程序直接进入数值扫描页。要直接打开内置教程，在解压目录执行对应命令。

| 平台 | 教程 | 查看命令行帮助 |
| --- | --- | --- |
| Windows PowerShell | `.\ce-rs.exe --tutorial` | `.\ce-cli.exe --help` |
| Linux | `./ce-rs --tutorial` | `./ce-cli --help` |

**使用源码**　请从 [rust-rewrite 分支](https://github.com/652036/cheat-engine/tree/rust-rewrite)或源码包的根目录开始。目录中应有 `Cargo.toml`、`Cargo.lock` 和 `rust/`。构建步骤见[从源码构建](#从源码构建)。

## 在教程里走完一次扫描

1. 按 **Ctrl+T** 进入「整数 · 生命值」。右侧数据类型为 `u32`，即 4 字节无符号整数。按 **F5** 精确查找 `100`，左侧找到 6 项。
2. 点 **模拟受伤**。生命值变为 `73`，匹配方式变为「已减少」。再按 **F5**，应只剩 `100001A0`。地址是十六进制，数值默认按十进制输入。
3. 双击结果，把它加入下方地址表。若表格已收起，按 **F6** 展开。选中这一行，在底部输入 `1000`，点 **写入数值**。顶部应显示 `1000 HP`。
4. 点 **查看内存**，在 `100001A0` 处核对四个小端字节 `E8 03 00 00`。退出文本输入后按 **Ctrl+Z** 回到 `73`，按 **Ctrl+Y** 恢复 `1000`。
5. 按 **Ctrl+1** 回到数值扫描页，按 **Ctrl+S** 另存快照，再按 **Ctrl+Shift+S** 导出 CT。重新打开快照时填基址 `10000000`，再用 **Ctrl+Shift+O** 导入 CT 即可核对。

![原生桌面第二轮只剩生命值所在的一行，当前值为 1000。图中下方另载入了全部六项示例记录。](docs/tutorial.png)

上图的「示例地址表」会载入 6 个已知条目，替换当前表。手动双击结果只会添加选中的条目。左上角的扫描「撤销」回看候选集，**Ctrl+Z** 撤销离线快照字节，**Alt+Z** 撤销地址表定义的修改。

换一道练习时，在顶部选择未知初始值、单精度、双精度、文本或多级指针。要在终端生成相同的练习数据和示例表，见[命令行分步验证](CLI.md)。

## 用自己的数据

| 要做什么 | 操作 |
| --- | --- |
| 扫描原始字节 | **Ctrl+O** 选文件并填十六进制基址。未知时可填 `0`，此时显示地址等于文件偏移。首次扫描后用「下一快照…」载入同基址、同长度的新样本，再按 **F5**。普通「打开」会开始新的数据源。 |
| 迁移原版 CE 记录 | 先打开对应的离线快照，再从「文件 → 导入原版 CE 数据」选择 `.PTR` 和分片，或 `ADDRESSES.*` 与 `MEMORY.*` 文件对。核验后才可加入当前工作台。[原版数据导入](docs/IMPORTS.md) |
| 解释大端或定点字段 | 在类型菜单选「自定义数值…」。例如 `i32be:2` 将大端有符号整数 `1234` 显示为 `12.34`。仅有名称的旧 CT 自定义类型需要手动绑定。[数值格式与预设](docs/TYPES.md) |
| 比较两个时刻、保存指针路径 | **Ctrl+1** 选择比较参照。**Ctrl+4** 用已知目标地址搜索指针链，载入迁移后的样本和新地址复核。[扫描与指针](docs/SEARCH.md) |
| 检查字节、文件或转储 | **Ctrl+2** 后用 **Ctrl+G** 跳转、**Ctrl+F** 查找。**Ctrl+5** 查看文件节区、结构样本和只读 x86 解码。对于 Minidump 或 ELF Core，可浏览捕获段，在指定段中统一查找，或载入选中的范围。[内存与文件分析](docs/INSPECT.md) |
| 核对 .NET 或 Java 方法签名 | 在「工具 → 选择托管文件」打开程序集或单个 `.class`，也可用 **Ctrl+5** 进入「托管类型」。只查看类型、字段和方法声明，无需运行目标程序。[托管类型浏览](docs/MANAGED.md) |
| 整理地址表 | **Ctrl+3** 打开独立表格，与扫描页底栏共享数据。导入 CT 后先读提示，再核对模块基址、指针宽度和字符集。热键和冻结须显式启用。[地址表](docs/RECORDS.md) |
| 调试主动提供数据的程序 | **Ctrl+6** 点「启动调试示例」，在 `health` 行点「观察」，再点「继续」。在 `100 → 73` 处查看源码和调用栈。用「停止示例」结束运行后可保存轨迹。[协作调试器](docs/DEBUGGER.md) |
| 用脚本处理一批数据 | 按 **Ctrl+T** 回到教程。若已写入 `1000`，先保存需要的文件，再点「重置教程」。按 **Ctrl+7** 打开脚本页。从示例选择「教程批量编辑」，按 **Ctrl+Enter** 预览两处建议。核对来源和范围后再应用。[离线 Lua 与插件](docs/EXTENSIONS.md) |

**F1** 查看快捷键，**Ctrl+,** 修改缩放、刷新间隔和最近文件设置。窗口较小时可隐藏工具栏或收起地址表。更多菜单、拖放和布局操作见[桌面指南](docs/DESKTOP.md)。

### 从终端选择数据源

以下写法省略可执行文件所在目录。将 `ce-rs` 换成解压目录中的 `./ce-rs` 或 `.\ce-rs.exe`。每次启动选一种输入方式。

| 启动参数 | 用途 |
| --- | --- |
| `ce-rs --open tutorial/initial.bin --base 10000000` | 按原始字节打开文件。省略 `--base` 默认从零起算。 |
| `ce-rs --session tutorial/hits.cescan` | 打开离线单页扫描结果，沿用文件中记录的基址。 |
| `ce-rs --workspace tutorial/workspace.cework` | 离线恢复已保存的扫描页、参照和当前快照。 |
| `ce-rs --table tutorial/tutorial.CT` | 导入地址表。观察实际数值还需要数据源。 |
| `ce-rs --dump sample.dmp` | 浏览转储目录。对扩展名为 `.elf` 的 Core 也请明确使用 `--dump`。 |
| `ce-rs --managed sample.dll` | 将 .NET / Mono 程序集或 Java `.class` 按托管类型浏览。 |
| `ce-rs --live practice.ce-debug` | 连接仍在运行的协作主机。也可在窗口内按 **Ctrl+L**。 |
| `ce-rs --debug practice.cedbg` | 打开本地调试目标。换成 `.cetrace` 文件可离线回放。 |
| `ce-rs --script rust/examples/extensions/overview.lua` | 打开脚本文本，等待手动预览。 |

也可直接把单个文件拖进窗口或把路径传给 `ce-rs`。`.class` 默认打开「托管类型」，`.exe` 和 `.dll` 默认打开「文件与节区」。对于 .NET 的 `.exe` 或 `.dll`，用 `--managed` 查看声明。若要按原始字节打开任意后缀的文件，用 `--open`，需要时再加 `--base`。基址只改变地址的解释方式。

## 退出前保存什么

- **编辑后的字节**用「另存快照」写出。`.bin` 只包含字节，请记下基址。`.CT` 存放地址和显示定义，无法代替这些字节。
- **地址表**删除最后一项后仍可导出空表。尚未修改的新空表无法导出。输入文件若已有导入提示，应保留原件并另存。当前使用的其他格式文件和只读分析文件受覆盖保护。
- **单轮扫描结果**通过扫描页「会话」保存为 `.cescan`。它记录选中轮次扫描时的数据。例如在第 2 轮找到 `73` 后手动写成 `1000`，此时直接保存该轮 `.cescan`，重新打开时仍是 `73`。要保留 `1000`，可以另存快照或保存扫描工作区。
- **多页扫描**用「文件 → 保存扫描工作区」写出 `.cework`。核对提示并确认包含原始字节。工作区包括当前快照、各扫描页、仍保留的轮次与命名参照。打开时按离线数据处理，地址表、脚本、调试轨迹和编辑撤销记录均不随工作区保存。
- **其他资料**分别导出 `.ceptr` 指针路径、`.CSX` 结构布局、`.cetrace` 轨迹或 `.lua` 源码。**Ctrl+S** 在地址表和脚本页会保存该页对应的文档。
- **临时状态**包括字节撤销记录、书签、冻结、热键授权和活动连接。重新启动时需重新建立。常用数值格式可保存为本机预设，至多 12 种。最近文件默认最多记录 12 项，可在选项中清空或关闭。打开程序不会自动重连目标、激活表格或运行脚本。

如果修改、撤销或重做会改变其他冻结记录保护的位，工作台会拒绝整批操作。请按提示核对记录编号和地址，解除相关冻结后再试。[冻结与冲突处理](docs/RECORDS.md)

快照、扫描文件和轨迹可能含有原始数据或源码片段，分享前请核对内容。详见[保存范围和上限](docs/MIGRATION.md)。

## 从源码构建

需要 Rust 1.89 或更高版本的稳定工具链、Cargo 以及目标平台的 C 编译器和链接器。核心库通过 `mlua` 编译 Lua 5.4.8 的 C 源码，单独构建命令行也需要 C 工具链，无需另装 Lua 解释器。

### Windows x86-64

安装 [Rust](https://rustup.rs/) 的 `x86_64-pc-windows-msvc` 工具链及 Visual Studio Build Tools 的「使用 C++ 的桌面开发」组件和 Windows SDK。打开 x64 开发者 PowerShell，进入源码根目录运行以下命令。

```powershell
cargo build --locked --workspace --release
.\target\release\ce-cli.exe --version
.\target\release\ce-rs.exe --tutorial
```

Windows 发行包使用 GNU 目标构建。使用 Wine 10 做兼容性验证，尚未在原生 Windows 上验证 MSVC 构建和桌面行为。

### Linux x86-64

需有 C 工具链，例如 Debian 或 Ubuntu 的 `build-essential`。桌面需要可用的 X11 或 Wayland 会话、键盘库和 OpenGL 驱动。系统文件选择器通过 XDG Desktop Portal 工作，也可直接在程序中输入路径。桌面已嵌入[中文字体子集](desktop/assets/README.md)。

```sh
cargo build --locked --workspace --release
./target/release/ce-cli --version
./target/release/ce-rs --tutorial
```

在无图形会话的机器上可以只构建 `cargo build --locked --release -p ce-cli`。Linux x86-64 发行包要求 glibc 2.35 或更高版本。若系统库版本不匹配，可在本机从源码构建。

## 验证构建结果

1. 启动上面构建的教程，按[扫描练习](#在教程里走完一次扫描)完成两轮筛选并写入 `1000`。在源码根目录将快照另存为 `check.bin`，地址表导出为 `check.CT`。若文件名已被占用，请另选名称。
2. 在源码根目录执行下表命令。若文件名或保存目录不同，请把两个文件名换成实际路径。最后一列应显示 `1000`，即地址 `100001A0` 对应的记录值。
3. 继续[命令行练习](CLI.md)可核对快照差异、扫描工作区、批量恢复和调试回放。需要复测时使用新的输出目录。

| 平台 | 通过刚导出的 CT 读回快照 |
| --- | --- |
| Windows PowerShell | `.\target\release\ce-cli.exe table watch check.bin check.CT --base 10000000` |
| Linux | `./target/release/ce-cli table watch check.bin check.CT --base 10000000` |

在源码根目录执行 `cargo test --locked --workspace`。安装 rustfmt、Clippy 后，可在 POSIX shell 运行 `sh scripts/check.sh` 做格式、静态检查、测试和文档构建。安装 Rust 1.89.0 后加入 `--msrv` 还会用最低支持版本执行检查。依赖已缓存时，可给 Cargo 构建与测试命令加 `--offline`。

[检查脚本](https://github.com/652036/cheat-engine/blob/rust-rewrite/scripts/check.sh) · [工作区清单](https://github.com/652036/cheat-engine/blob/rust-rewrite/Cargo.toml) · [锁定依赖](https://github.com/652036/cheat-engine/blob/rust-rewrite/Cargo.lock)
