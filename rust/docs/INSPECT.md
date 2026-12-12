# 内存、转储和结构查看

按 **Ctrl+2** 进入「内存查看」，按 **Ctrl+5** 进入「文件分析」。可以用 `ce-rs --tutorial` 打开练习快照，或者打开自有程序导出的原始字节、转储和结构布局。分析文件只读取本地内容，既不执行其中的程序和脚本，也不联网取符号。处理协作缓冲区时，写入仍受发布程序的权限和范围限制。

## 找到一个值，验证它的含义

1. 启动教程，按 **Ctrl+2** 和 **Ctrl+F**，选择「十六进制」，输入 `64 00 00 00` 并按 Enter。第一个命中从 `10000080` 开始，右侧按小端 U32 解释为 `100`。
2. 按 **F3** 到下一处，按 **Shift+F3** 回到上一处。多个位置都可能有相同的值。要检查教程中的生命值，按 **Ctrl+G**，输入 `100001A0` 并按 Enter，再按 **Ctrl+B** 加书签。
3. 选择「比较快照 → 固定当前字节作为参照」。在「按类型写入」选择 U32，填 `73`，点「写入数值」。改动的字节会着色，可以用「上个差异」「下个差异」按连续区间移动。
4. 点击字节区让输入框失去焦点，按 **Ctrl+Z** 撤销。若要保留编辑后的文件，使用「另存快照」并记录十六进制基址。导出的原始字节文件没有基址字段。

![原生桌面窗口中选中的四个小端字节，右侧按 U32 显示 100](inspect-memory.png)

### 选择、跳转和编辑

| 目的 | 操作 |
| --- | --- |
| 移动和选区 | 在十六进制或 ASCII 栏拖动，或按住 Shift 点击、按方向键。Home / End 到行首行末，配合 Ctrl 到整份快照首尾。Page Up / Page Down 翻页。也可填写十进制「长度」再点「选取」。 |
| 回看地址 | **Ctrl+G** 支持十六进制地址、地址表表达式和相对当前光标的 `+10`、`-10`。**Alt+← / →** 后退和前进。「相对偏移」以勾选时的光标为原点。 |
| 保留位置 | **Ctrl+B** 添加或移除当前书签。跳转历史与书签各保留至多 128 项。同一布局的下一快照保留选区和书签。切换到其他来源时会重置。 |
| 查找 | 十六进制支持 `??`、`A?`、`?F`。也可按文本或数值查找。重复查找允许重叠，到达边界后回绕，文件首尾不会拼成一次命中。 |
| 复制和提取 | **Ctrl+A** 全选，**Ctrl+C** 复制十六进制。「复制」菜单也能按编码复制文本。复制最多 64 KiB，大范围用「另存选区」。 |
| 快速修改 | **F2** 或双击十六进制字节先把内容放入编辑框，双击 ASCII 栏按 UTF-8 编辑。最多 4096 字节。按 Enter 或点写入按钮后才应用。选中多个字节时写入不能超出选区。 |
| 重复写入 | 输入一组原始字节，点「循环填充选区」。选区最多 1 MiB，长度必须是模式长度的整数倍。整次填充可一次撤销。 |
| 继续检查 | 可将选中位置加入地址表、查看指令或从此处分析结构。参照可用固定字节、最近一次扫描、扫描器当前选定的参照或同长度文件。 |

右侧的「大端预览」影响数值解释。按大端实际读写时，可选用自定义数值格式，例如 `u16be`。文本预览支持 UTF-8、UTF-16LE、GBK、GB18030、Big5、Windows-1252 和 Shift_JIS。原始字节仍以左侧选区为准。

命令行示例在新目录运行。所有命令都可在 `ce-cli` 后加 `--json`。地址和偏移按十六进制输入，字节数、段号、对齐和结果上限用十进制。

```sh
ce-cli demo --out practice
ce-cli inspect find practice/initial.bin "64 00 00 00" --base 10000000
ce-cli inspect find practice/initial.bin "练习开始" --type utf8 --base 10000000
ce-cli inspect find practice/initial.bin "64 00 ?? 00" --base 10000000 --from 100001A0 --skip-current --backwards --wrap
ce-cli inspect diff practice/initial.bin practice/damaged.bin --base 10000000 --limit 3
```

`diff` 比较两份等长快照，返回变化字节总数和连续区间总数。`--limit 3` 只列前三段，`--limit 0` 只统计，单次最多列出 100000 段。

## 读取多段转储

使用「文件 → 打开转储」或 `ce-rs --dump samples.dmp`。打开时只解析目录。每行列出段号、虚拟基址、文件偏移和文件里实际存下的字节数。段号从 **0** 开始。支持 Windows Minidump 的 MemoryList、Memory64List，以及小端 ELF32 / ELF64 Core 的 PT_LOAD。

- **查看指定段**　在「段目录」中选段，可以只取一段内的子范围。载入后快照的基址是原虚拟地址加段内偏移。一次最多载入 512 MiB。对快照做编辑不会写回转储。
- **跨段查找**　选择当前段、全部有数据段或指定的若干段，设置类型、值、地址范围和对齐。查找期间可取消。结果按段号和地址排列，单击虚拟地址即可载入该段并定位。大段仅载入命中周围最多 16 MiB，当前数据有未保存更改时先确认。
- **判断边界**　起点和终点都包含在内，匹配的全部字节都须在范围中。对齐以原始虚拟地址为准。每块覆盖最多 2 MiB 个候选起点，并额外读取完成末尾匹配所需的字节。同段跨块不会漏计或重复，不同段即便地址相邻也不会拼接。未捕获的空洞和 ELF 映射的补零尾部不参加查找。

可使用以下 Python 3 代码在空目录生成只有 112 字节的双段测试文件。`xb` 模式会保护已有同名文件。

```python
import struct

data = bytearray(112)
struct.pack_into("<4sIII", data, 0, b"MDMP", 0xA793, 1, 32)
struct.pack_into("<IIII", data, 32, 5, 36, 44, 2)
struct.pack_into("<QIIQII", data, 48, 0x10000000, 16, 80, 0x10010000, 16, 96)
struct.pack_into("<IIII", data, 80, 100, 45, 12, 250)
struct.pack_into("<IIII", data, 96, 75, 45, 16, 250)
with open("samples.dmp", "xb") as file:
    file.write(data)
```

```sh
ce-cli inspect regions samples.dmp
ce-cli inspect scan samples.dmp 75 --all --type u32 --align 4
ce-cli --json inspect scan samples.dmp "4? 00 00 00" --type bytes --region 0,1 --start 10000000 --end 1001000F --limit 1
ce-cli inspect extract samples.dmp 1 --offset 0 --length 16 --out sample.bin
ce-cli scan samples.dmp --dump-region 1 --value 75
```

查找 `75` 会命中第 1 段的 `10010000`，该处四个字节为 `4B 00 00 00`。用 `--all` 或 `--region` 明确选择范围。`--type` 默认 `u32`，文本可加 `--ignore-case`，数值可用 `--hex`。`--limit` 默认 1000，最多保留 100000 项，设为 0 仍会完整计数。超过 64 字节的命中仅预览前 64 字节。若需继续多轮筛选，使用普通扫描命令的 `--dump-region`、`--dump-offset` 及 `--dump-len` 选择一个连续范围。

输入目录最多 65536 项，目录数据读取量有 16 MiB 上限。截断、范围溢出和不支持的格式会报错。查找与载入复用打开的文件，并检查文件长度和修改时间。处理期间请保持原文件不变。转储、快照和选区可能包含私有信息，分享前请检查。

## 并排比较结构

在「文件分析 → 结构视图」填写基地址，另加最多 7 个以逗号分隔的比较地址。使用「自动识别」从 1 至 1024 字节的样本推测文本、对齐数值和字节数组。结果用于起草布局，仍需按数据定义核对。双击字段名可修改偏移、类型或名称。字段可复制、排序、移动和删除，支持 16 步撤销与重做。

单击数值回到内存，右键可复制或加入地址表。「只看差异」也会保留读不到的字段。普通字段比较完整存储字节，包括字符串尾部的填充字节。位字段只比较选定位。

```sh
ce-cli inspect compare practice/damaged.bin --base 10000000 --at 100001A0,10000080 --length 4 --save-layout health.csx
ce-cli inspect compare practice/initial.bin --base 10000000 --at 100001A0,10000080 --layout health.csx --changed
ce-cli analyze layouts health.csx
ce-cli analyze structure practice/damaged.bin 100001A0 --base 10000000 --layout health.csx
```

第一条命令显示 `73` 和 `99`，并把布局保存成 CSX。切回初始快照，两处都是 `100`，所以第二条命令的差异列表为空。

### 展开命名引用和内嵌定义

「导入结构」可读现代 CSX 或 CT 的 Structures，也可从「地址表结构」载入当前表中的定义。选择主结构后，点「展开指针」或「展开内嵌」查看下一层。子层只读，显示展开时每个样本的基址。可返回上一级或直接返回主结构。原始布局和未保存的字段编辑仍然保留。

- `ChildStruct` 只在同一组布局里按名称解析。字段下的 `Structure` 是该字段的局部定义。
- 普通 `Pointer` 按 4 或 8 字节小端值读取，目标基址等于该值减去带符号的 `ChildStructStart`。`Nested="1"` 直接用字段所在的地址，保留原始位移属性。
- 按选择逐层展开，最多 16 层。缺少目标、重名、空指针、地址超界或同一样本再次到达同一布局的同一地址时，停止在当前层并提示。多个样本必须全部能展开。
- 结构编号和字段编号从 **1** 开始。命令行用 `--layout-index` 选主结构，`--expand 1,2` 依次展开第 1 个字段和下一层第 2 个字段。不传 `--expand` 时只读取当前字段。

可以复用前面的 `sample.bin`，将下列内容保存为 UTF-8 编码的 `inline.csx`。该布局把前 8 个字节视为两个各含一个 U32 的内嵌样本。

```xml
<Structures>
  <Structure Name="Container">
    <Elements>
      <Element Offset="0" Vartype="Pointer" Bytesize="4" Nested="1" ChildStruct="Item" Description="项目"/>
    </Elements>
  </Structure>
  <Structure Name="Item">
    <Elements>
      <Element Offset="0" Vartype="4 Bytes" Bytesize="4" Description="值"/>
    </Elements>
  </Structure>
</Structures>
```

```sh
ce-cli inspect compare sample.bin --base 10010000 --at 10010000,10010004 --layout inline.csx --layout-index 1 --expand 1 --save-layout saved.csx
ce-cli analyze layouts saved.csx
```

展开得到 `75` 和 `45`。保存后仍有两个布局。「导出全部 CSX」和 `--save-layout` 保留源文件中所有已支持的布局与局部定义，导出 CT 结构不会把脚本和地址记录写进 CSX。「追加整组结构到地址表」会跳过完全相同的已有布局，发生重名冲突时整组取消。

每个布局最多 256 个字段，单字段最多 4096 字节。偏移限有符号 32 位。全文件 XML 最多 16 MiB，最多 128 个顶层布局，内嵌和重复展开后合计最多 4096 个字段。导入提示会列出跳过的属性或字段。未绑定的 `Customtype` 保留名称和宽度，手动指定数值格式后才能读取。无法用 CSX 表示的类型或显示组合会在保存前报错。

CSX 用属性存储字段。XML 编者注释、处理指令或标签间的非空文本会触发导入提示，导出时省略这些内容。出现导入提示的 CSX 和用于提取结构的 CT 原件都受保护，请另存新文件。普通 XML 声明和排版空白可正常导入。

## 文件节区、符号与指令

「文件与节区」支持 PE、ELF 和单架构 Mach-O。可查看入口、节区和文件内定义的符号，包括具名 PE 导出。单击项目可检查对应字节，复制地址和文件偏移。原始文件快照未变时可跳回对应文件位置。「载入整个节区」会按节区虚拟基址生成单独的连续快照。地址转换只接受有实际文件字节且唯一映射的区间。

以下命令以本地构建的 Linux `ce-cli` 为例，在仓库根目录执行。其他文件可先用 `analyze binary` 查节名，重名时用从 0 开始的 `--index`。`map` 可选 `--offset` 或 `--address`，两者均用十六进制。

```sh
ce-cli analyze binary target/debug/ce-cli
ce-cli inspect symbols target/debug/ce-cli --filter main --limit 10
ce-cli inspect section target/debug/ce-cli --name .text --out section.bin
ce-cli analyze disassemble section.bin 0 --base 0 --bytes 32 --bitness 64
```

最后一条示范把节区文件的开头标成地址 `0`。要显示原地址，请将位置参数和 `--base` 同时改成提取时报告的节区虚拟基址。x86 页按 Intel 语法顺序解码 32 位或 64 位字节，起点和位数由用户指定。无效或不完整的指令保留原始字节。此视图不会判断某段数据是否应作为指令执行。

单个分析文件最多 512 MiB，最多显示 16384 个节区和 32768 个符号。界面一次解码最多 4096 字节，命令行最多 1 MiB 和 16384 条指令。读取本地 Java 或 .NET 类型元数据的方法见[托管类型浏览](MANAGED.md)。完整桌面操作见[桌面使用指南](DESKTOP.md)。
