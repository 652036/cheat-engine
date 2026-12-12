# 浏览 .NET 和 Java 类型

**Ctrl+5 → 托管类型 → 选择托管文件…** 可以在扫描期间单独查看本地程序集或类文件。窗口只读取类型声明，不运行输入文件，不启动虚拟机，也不会根据文件里的名称去查找依赖项。无需安装 .NET 或 Java 运行时。

## 在窗口里查重载

1. 点「工具 → 选择托管文件」，选一份自己的 .NET 程序集或单个 Java `.class` 文件。如果已经按原始字节载入完整文件，可在「托管类型」页点「读取当前快照」。
2. 在第一个输入框筛选完整类型名，在第二个输入框筛选字段名或方法名。两项都按区分大小写的子串匹配。只填成员名可以跨类型查找。
3. 选择左侧类型，右侧查看字段类型、方法参数和返回值。左列数字是各类型的字段与方法总数。右侧标题单独列出当前类型的字段数、方法数和筛选后行数。
4. 悬停查看完整名称、声明签名或原始标志。双击类型名可复制完整类型名，双击成员名可复制带类型名和签名的声明。点「清空筛选」恢复所有声明。

例如在 Mono 的 `mscorlib.dll` 中，先输入 `System.String`，再输入 `Compare`，可同时看到 `String` 和 `StringComparer`。选中 `System.String` 后把第二项改成 `Substring`，能分辨接受一个整数和两个整数的重载。其他版本的声明数量可能不同。

![原生窗口按类型名 System.String 和方法名 Compare 筛选，选中的 System.String 显示 19 条匹配声明](managed.png)

### 文件与快照

- 将 `.class` 拖入窗口或直接传给 `ce-rs` 会打开托管类型页。`.exe` 和 `.dll` 默认打开[文件与节区](INSPECT.md)。可用 `ce-rs --managed 文件名` 明确指定托管类型，或用 `ce-rs --open 文件名` 打开原始快照。
- 单独选择文件会保留现有扫描、当前快照和地址表。读取成功后才替换已显示的类型表。取消选择或读取失败会保留上次结果。启用最近文件时，再从最近文件打开同一条目的 `.dll` 仍会回到托管页。
- 表中展示所选文件在读取时的内容。磁盘文件被其他程序修改后需重新选择。打开期间，程序会阻止将当前快照或地址表保存到这份托管文件上。
- 从当前快照读取的类型表绑定该份字节。编辑快照或切换数据源后，旧结果失效，需要重新读取。该操作需要完整文件，普通内存片段往往缺少文件头或元数据表。

## 命令行

以下示例使用本地已有的 `mscorlib.dll` 和 `JrtFileSystem.class`。请将文件名换成实际路径。仅查看类型和成员总数时，使用 `--limit 0`。

```sh
ce-cli inspect managed mscorlib.dll --filter System.String --member Compare
ce-cli --json inspect managed mscorlib.dll --filter System.String --member Substring
ce-cli --json inspect managed mscorlib.dll --limit 0
ce-cli inspect managed JrtFileSystem.class --members 0
ce-cli inspect managed JrtFileSystem.class --member getPath --limit 5
```

| 选项 | 含义 |
| --- | --- |
| `--filter` | 完整类型名包含指定子串 |
| `--member` | 成员名包含指定子串，只保留有匹配成员的类型 |
| `--limit` | 最多列出的类型数，默认 100 |
| `--members` | 所有列出类型合计最多显示的成员数，默认 500。设为 0 仅列类型和数量 |
| `--json` | 输出 JSON。`total_types` 和 `total_members` 是原始计数，`matched` 和 `matched_members` 是过滤后计数。任一数量限制使部分结果未列出时，`limited` 为 `true` |

命令行按文件中的类型顺序输出，每个类型中先列字段，再列方法。JSON 中各类型的 `field_count`、`method_count` 已应用名称过滤，未受行数上限影响。`flags` 保留相应格式中的整数标志。`version` 在 .NET 下表示元数据中的运行时版本标记，在 Java 下表示 class 文件的主次版本。

## 支持范围

| 来源 | 读取范围 | 限制 |
| --- | --- | --- |
| .NET / Mono | 含 CLI 元数据的 PE32 和 PE32+，读取 `#~` 优化表、`#Strings` 及 `#Blob`。展示命名空间、嵌套类型、字段和方法签名 | 不支持 `#-` 非优化表、增量编辑表、跨节区目录和没有 CLI 元数据的原生程序。嵌套名用 `+` 分隔。泛型参数按位置显示为 `!0`、`!!0`，部分类型规格保留 `TypeSpec#序号`。`<Module>` 也是一个类型定义 |
| Java | 单个 JVM ClassFile，按修改版 UTF-8 读取名称，解析字段和方法的描述符 | 读取编译后声明，包含编译器生成的成员。泛型擦除后的类型以描述符为准。不展开 JAR、注解、方法体或其他类文件 |

此页只显示声明，不会枚举运行中的对象、求值、反编译或读取实时字段。解析成功仅表明本页所需的元数据可读。未展示的项目和方法体不会逐项验证。

每份输入最多 512 MiB。类型定义最多 65,536 项，字段和方法合计最多 131,072 项。名称最长 4 KiB，单条签名最长 16 KiB。名称、成员、解析后的签名和部分中间名称共用 16 MiB 文本预算。过深的嵌套、循环父级、无效索引和超限内容会产生错误提示。

## 开发者回归

测试用 Rust 构造无方法体的文件片段，不需要外部程序集或类文件。可在源码根目录运行以下命令。

```sh
cargo test --locked -p ce-core --lib analysis::managed
cargo test --locked -p ce-core -p ce-cli --test managed
cargo test --locked -p ce-rs -- managed
```
