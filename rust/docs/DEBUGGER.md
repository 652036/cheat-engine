# 协作调试器

CE Rust 可以调试主动发布本机检查点的 Rust 程序。目标决定何时暂停、哪些源码片段和变量可以显示，以及哪些数据可以修改。调用栈由目标逐帧提供。所有单步操作都以检查点为单位，程序中的其他线程可以继续工作。

## 在原生桌面试用

1. 启动 `ce-rs`，按 `Ctrl+6` 进入「调试器」，点「启动调试示例」。工作台在独立线程中创建练习程序，并在 `turn` 入口暂停。此时 `health` 为 100。
2. 在 `health` 行点「观察」，再点「继续」。程序进入 `take_hit`，计算生命值并在 `applied` 暂停。此时可看到 `100 → 73`，左侧是三个实际发生的事件。
3. 点击调用栈中的 `run`，切换到调用处的源码。蓝色高亮表示选中行。点击可用行号或「本行断点」可添加或移除无条件断点。已发布过的位置可直接点击，其他行可在「源码行」表单中手工指定。目标实际报告对应行时才会命中。
4. 点「跳出」停在 `turn_end`。点「打开关联数据」可扫描这份练习缓冲区。生命值位于十六进制地址 `100001A0`，类型为 4 字节无符号整数。该示例只接受这个字段的修改。暂停时修改并收到目标确认后，回到调试器即可看到一次「目标更新」。
5. 点「停止示例」。工作台结束示例线程、删除临时端点并保留最终轨迹。点「保存轨迹」新建 `.cetrace` 文件。再次打开即可离线回放。

![原生调试器在生命值变化时暂停，显示调用栈、源码和命中的观察点](debugger.png)

左侧选择事件后，右侧显示当时的值，实时控制暂时禁用。点「跟随最新」回到实时状态。点击「播放」按事件时间差回放，单次间隔限制在 80 到 2000 毫秒。小窗口中可以展开「源码」，并滚动右侧面板。已停止的示例在关闭记录或退出前会提醒保存。

## 用独立进程复现

命令假定 `ce-cli` 和 `ce-rs` 位于可执行文件搜索路径中。请在当前用户专用的本机空目录中运行。编译工作区可在仓库根目录运行 `cargo build --locked -p ce-cli -p ce-rs`，对应程序位于 `target/debug`。

在第一个终端启动练习程序。程序会创建 `practice.cedbg` 和 `practice.cedbg.ce-debug` 两个文件。若文件已存在，应换用新名称。这里设置为三分钟后正常结束。

```sh
ce-cli debug demo practice.cedbg --duration-ms 180000
```

在第二个终端打开同一目录。也可以通过 `ce-rs --debug practice.cedbg` 打开原生窗口，或在「发布目录」中点「列出目标」后连接。

```sh
ce-cli debug list .
ce-cli debug status practice.cedbg
ce-cli debug step practice.cedbg into
ce-cli debug watch practice.cedbg health --condition "health <= 73"
ce-cli debug resume practice.cedbg
ce-cli debug wait practice.cedbg --after 2
ce-cli live read practice.cedbg.ce-debug --address 100001A0 --type u32
ce-cli live edit practice.cedbg.ce-debug 100001A0 1000 --type u32
ce-cli debug wait practice.cedbg --after 3
ce-cli debug step practice.cedbg out
ce-cli debug trace practice.cedbg --out steps.cetrace
ce-cli debug replay steps.cetrace --event 4
ce-rs --debug steps.cetrace
```

在没有其他控制操作且入口未超时的情况下，事件 1 至 5 依次是入口、进入 `take_hit`、生命值变为 73、获准改为 1000、返回 `turn_end`。命令行导出轨迹会拒绝覆盖同名文件。`--json` 可放在 `debug` 前，查看稳定的事件编号、控制版本、类型和栈帧。

### 控制和断点

| 操作 | 规则 |
|---|---|
| `debug pause`、`debug resume` | 在程序下一次轮询时处理。暂停时保留当前检查点。 |
| `debug step` 后指定 `into`、`over`、`out` | 分别停在下一个检查点、下一处同层或更浅的检查点、下一处更浅的检查点。最外层无法跳出。 |
| `debug break practice.cedbg --label applied` | 每次报告该检查点时匹配。 |
| `debug break practice.cedbg --file game.rs --line 39` | 按发布的文件名和行号精确匹配。示例行号可随版本改变。请以当前源码面板为准。当前帧逐次匹配，上层调用位置在首次出现在该深度时匹配。 |
| `debug watch practice.cedbg health` | 相邻两个检查点都提供该变量，且值或类型有变化时暂停。 |
| `debug remove practice.cedbg 1`、`debug clear practice.cedbg` | 按编号移除一项或清空全部规则。 |
| `debug interval practice.cedbg 200` | 目标允许时把检查点间隔调为 200 毫秒。可用范围为 10 至 5000 毫秒。 |
| `debug wait practice.cedbg --phase paused --after 3` | 等待比事件 3 更新的暂停状态。也支持 `running` 和 `finished`。 |

`break` 和 `watch` 都支持 `--condition`。条件由变量名、一个比较运算符和值组成，支持 `==`、`!=`、`<`、`<=`、`>`、`>=`。值可以是整数、有限浮点数、布尔值或带双引号的 JSON 文本。可以尝试 `turn >= 2`、`low == true` 或 `scene == "battle"`。变量缺失或类型不兼容时条件不成立。条件没有函数调用或脚本执行能力。多项命中时采用编号最小的一项，已有断点也可以提前中断单步操作。

控制命令可带 `--revision N`，要求目标仍处于用户看到的控制版本。`--timeout-ms` 限制等待时间。单步默认还会等待下一次停止，`--no-wait` 仅等待目标的命令回执。出现超时或其他客户端抢先修改状态时，应先读 `debug status`，避免重复执行。`debug demo --observe-only` 同时关闭控制能力和数据写入，`--running` 可跳过入口暂停。

## 给自己的程序加入检查点

完整示例见 [publish_debug.rs](../cli/examples/publish_debug.rs)。在仓库根目录运行 `cargo run --locked -p ce-cli --example publish_debug -- sum.cedbg`，随后从另一个终端打开 `ce-rs --debug sum.cedbg`。示例在 `main` 和 `add` 中发布 `turn`、`total`，不开放可写数据。继续完成 20 轮加法后总和为 210。

```rust
use ce_core::debugger::{Checkpoint, DebugHost, Frame, HostOptions};

fn run(path: &std::path::Path) -> ce_core::Result<()> {
    let options = HostOptions {
        pause_on_entry: true,
        interval_ms: Some(250),
        ..HostOptions::new("计数器")
    };
    let mut host = DebugHost::publish(path, options, None)?;
    for count in 0_u64..20 {
        host.wait_at(
            Checkpoint::new("tick", Frame::here("run"))
                .variable("count", count),
        )?;
    }
    host.finish()
}
```

- `Frame::here` 只取得调用处的基本文件名和行号。`Frame::at` 可指定逻辑位置。需要源码时，程序可调用 `Frame::here("run").with_source(include_str!("main.rs"), 3, 5)?`，明确附上当前行及前 3 行、后 5 行。请改成实际文件名并检查所选范围是否可公开。查看器不会按记录中的名称读取磁盘文件。
- `Checkpoint::caller` 从内到外添加调用者。`variable` 接收有符号整数、无符号整数、浮点数、布尔值和文本。每个事件的变量属于该检查点。切换栈帧只切换源码位置。
- `wait_at` 适合可以在检查点等待的程序。需要处理其他工作时，先调用 `checkpoint`，暂停期间定期调用 `poll`，收到恢复状态后再前进。长任务也要定期轮询，以维持心跳。`allow_control = false` 要求 `pause_on_entry = false`。
- 如果还需要共享数据，使用 `linked_buffer_path(path)` 得到旁边的 `.ce-debug` 路径，单独创建 `LiveHost` 并明确批准可写范围，再把 `Some(&data)` 传给 `DebugHost::publish`。数据主机必须自行轮询、验证和应用请求。暂停时可以用 `refresh_variables` 发布经确认的变化，结束时用 `LiveHost::retire` 撤销可写范围。可参考 [示例主机](../core/src/debugger/demo.rs) 和 [实际程序逻辑](../core/src/debugger/demo/game.rs)。

## 生命周期和边界

- 调试器不枚举操作系统进程，也不启动网络监听。仅在用户指定目录中非递归寻找 `.cedbg`，最多检查 2048 个目录项并列出 128 个目标。忙碌、损坏、已结束和心跳失效的端点会跳过。忙碌时可手动刷新。
- 使用当前用户专用的本机目录，避免网络盘和共享目录。Unix 调试端点默认为 `0600`，拒绝组或其他用户可访问的权限和额外硬链接。Windows 依赖私有目录的访问控制，并拒绝 UNC 和重解析点端点。端点身份用来检测替换，校验和用来发现损坏。能改写同一用户私有文件的程序仍属于信任边界。
- 主机在轮询时约每 500 毫秒更新一次心跳。超过 4 秒没有更新时，客户端禁止控制并保留最后的记录。每次只容许一条待处理命令，控制请求最长有效 4 秒。目标会自行重新核对身份、控制版本、允许的操作和请求期限。
- 练习目标默认每个检查点间隔 400 毫秒。单次暂停默认上限为 120 秒，可用 `--pause-timeout-ms` 设置为 100 至 3600000 毫秒。到期后自动恢复并清空断点。关闭外部调试视图不会结束外部程序，主动继续可以避免等待超时。
- 桌面内置示例正常停止时回收临时文件。独立练习程序正常结束后保留最后的调试记录并撤销数据编辑范围，便于另存轨迹。异常终止可能留下旧文件，数据端点也可能保留旧的可写范围显示，但没有主机确认就不能视为编辑成功。确认主机已退出后再归档或删除这些文件。
- 上限为 64 个断点、单个检查点 32 个栈帧和 64 个变量。每帧最多附带 25 行源码、每行 512 字节、合计 2048 字节。单个事件编码最多 8 KiB，历史保留最近 192 个事件且总计不超过 256 KiB。超过限制时先移除最早事件，剩余事件保留原序号。
- `.cetrace` 只保存目标名称与已发布事件，包括源码片段、变量和栈帧。它不含连接凭据或可以重放的控制命令。程序加载时检查格式版本、长度、CRC32 和各事件字段。轨迹中可能含有敏感值，分享前请查看实际内容。
