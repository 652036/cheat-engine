# Cheat Engine · Rust 0.2.0

[中文使用指南](rust/README.md) · [命令行练习](rust/CLI.md) · [从 0.1 迁移与上游功能对照](rust/docs/MIGRATION.md) · [上游原版](https://github.com/cheat-engine/cheat-engine)

`ce-rs` 是 Windows 和 Linux 上的中文原生桌面程序，用于扫描本地快照、检查转储、维护地址表和调试主动提供数据的程序。`ce-cli` 可在终端执行同类任务并输出 JSON。桌面使用 `eframe/egui` 绘制窗口，直接启动即可，无需浏览器或本地网页服务。

![原生窗口中，左侧为首轮六个候选，右侧为再次扫描条件，下方为已载入的示例地址表。选中的生命值已改为 1000。](rust/docs/scan.png)

## 启动

| 使用方式 | 在解压目录或源码根目录操作 |
| --- | --- |
| Windows 10 及以上 x86-64 | 解压后双击 `ce-rs.exe`，或在 PowerShell 运行 `.\ce-rs.exe --tutorial` |
| Linux x86-64 | 在图形会话中解压并运行 `./ce-rs --tutorial`。发行包需要 glibc 2.35 或更高版本 |
| [源码分支](https://github.com/652036/cheat-engine/tree/rust-rewrite) | 按[构建说明](rust/README.md#从源码构建)准备 Rust 1.89+ 和 C 工具链，运行 `cargo build --locked --workspace --release` |

源码自检用 `cargo test --locked --workspace`。也可以按[验收步骤](rust/README.md#验证构建结果)核对桌面写入的字节、命令行读回的结果和测试流程。

## 先找出生命值

1. 按 **Ctrl+T** 打开练习，保留默认的 4 字节无符号整数和数值 `100`。按 **F5**，左侧应出现 6 项。
2. 点 **模拟受伤**，生命值降到 `73`。再次按 **F5**，按「已减少」筛选后只剩 `100001A0`。
3. 双击该结果，将它加入下方地址表。在底部输入 `1000`，点 **写入数值**，观察顶部生命值。按 **Ctrl+Z** 可以撤销这次修改。

图中另外载入了「示例地址表」，并用结果区的「撤销」回看首轮。回看扫描记录会保留当前快照中的新值。快照和地址表要分别保存。

## 接下来可以做什么

| 任务 | 入口 |
| --- | --- |
| 打开自己的数据、选择基址和设置界面 | [桌面与快捷键](rust/docs/DESKTOP.md) |
| 迁移原版 `.PTR` 分片和已保存的扫描文件对 | [原版文件导入](rust/docs/IMPORTS.md) |
| 按字节序和小数位读取定点数，绑定旧表中的自定义类型 | [自定义数值格式](rust/docs/TYPES.md) |
| 比较多份快照、筛选结果、复核迁移后的指针 | [扫描与指针](rust/docs/SEARCH.md) |
| 编辑分组、符号、冻结和热键，检查 CT 导入提示 | [地址表](rust/docs/RECORDS.md) |
| 比较字节、检查转储、读取节区和结构 | [内存与文件分析](rust/docs/INSPECT.md) |
| 查看 .NET / Mono 程序集或 Java `.class` 的类型与成员声明 | [托管类型浏览](rust/docs/MANAGED.md) |
| 让示例程序在生命值变化时暂停并回放轨迹 | [协作调试器](rust/docs/DEBUGGER.md) |
| 预览离线 Lua 修改、检查本地插件 | [脚本与扩展](rust/docs/EXTENSIONS.md) |

## 来源与边界

此分支从 [Cheat Engine 上游提交 ec45d5f](https://github.com/cheat-engine/cheat-engine/commit/ec45d5f47f92a239ba0bf51ec5d04a7509c3fd37) 派生。原版源码与构建说明保留在 [master](https://github.com/652036/cheat-engine/tree/master) 和 Git 历史中。`rust-rewrite` 独立构建 Rust 核心库、桌面和命令行。脚本解释器通过 `mlua` 编译并嵌入 [Lua 5.4.8 的 C 实现](rust/examples/extensions/LUA-LICENSE.txt)。

Rust 版只读入支持的 CT 数据字段，不执行表内脚本。实时读写和断点需要目标程序主动发布缓冲区或检查点。这里没有任意进程附加、代码注入、系统驱动或虚拟化后端。详见[兼容范围与文件限制](rust/docs/MIGRATION.md)。
