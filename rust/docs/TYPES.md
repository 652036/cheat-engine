# 自定义数值格式

同一组字节可以按不同字节序、符号和小数位读取。例如一份快照的前四字节是 `00 00 04 D2`，选择 `i32be:2` 就会显示 `12.34`。写回时按相同格式编码，扫描、比较和地址表也使用这一定义。

## 选择格式

| 格式 | 储存方式 | 示例字节 | 十进制显示 |
| --- | --- | --- | --- |
| `u16be` | 16 位大端无符号整数 | 12 34 | 4660 |
| `u16le` | 16 位小端无符号整数 | 12 34 | 13330 |
| `i16be:2` | 16 位大端有符号整数，两位小数 | FF 9C | -1.00 |
| `i32le:2` | 32 位小端有符号整数，两位小数 | D2 04 00 00 | 12.34 |
| `f32be` | 32 位大端 IEEE 754 浮点数 | 3F A0 00 00 | 1.25 |
| `u64be:6` | 64 位大端无符号整数，六位小数 | FF FF FF FF FF FF FF FF | 18446744073709.551615 |

格式由储存类型、字节序和可选的小数位组成，不区分大小写，保存为小写。

- 储存类型可选 `u8`、`u16`、`u32`、`u64`、`i8`、`i16`、`i32`、`i64`、`f32`、`f64`。u 表示无符号，i 表示有符号，f 表示浮点数。
- 字节序用 `be` 表示大端，高位字节在前，`le` 表示小端，低位字节在前。省略字节序时保留原有的内置小端类型，如 `u32`。定点数必须明确字节序。
- 整数可以追加 `:0` 到 `:18` 指定小数位数。设位数为 n，显示值为储存整数除以 10ⁿ。0 位表示整数，保存时省略后缀。浮点数不能追加小数位。
- 定点数按十进制字符精确转换，比较和增减都使用整数。两位小数允许 `12.3400`，拒绝 `12.345`、`1e-2` 和越界值。单次增减量必须非负。百分比筛选沿用普通数值的定义。
- 浮点数采用所选 IEEE 754 精度和原有浮点扫描模式。自定义浮点写入拒绝无穷、NaN 和非零值下溢至零。十六进制输入输出表示数值的原始位模式，不受定点缩放影响。查看文件实际顺序可使用原始字节视图。

## 桌面操作

1. 打开快照，在数据类型菜单选择“自定义数值…”，点击格式按钮。第一次选择时显示 `u16be …`。
2. 选择储存类型和字节序。整数还可拖动或点击小数位输入框修改位数。下方会显示格式、字节宽度和缩放关系。
3. 需要再次使用时点击“保存预设”，再点“完成”。最多保存 12 个格式。预设可在扫描、内存查看、转储查找、地址表和结构字段中复用，随本机设置在正常退出时保存。选择已保存的格式可移除该预设。
4. 输入数值后按 F5。结果会固定本轮类型，双击结果即可按原格式加入地址表。想切换格式时可以新建扫描页或重置扫描。内存查看中的“大端预览”只影响内置数值，自定义数值始终按定义的字节序读写。

“全部数值”仍只使用六种内置类型。组合扫描可混用多个明确的格式。例如 `i32be:2rp:12.30..12.35 u16lep:4660 f32berp:-2..0` 依次匹配定点范围、小端整数和大端浮点范围。r 表示范围，p 表示加入地址表时选取此字段。

## 命令行练习

在空目录运行下面的命令。这里把练习文件当作基址为零的字节数组，地址 0 表示文件开头。

```sh
ce-cli demo --out demo
ce-cli edit demo/initial.bin 0 12.34 --type i32be:2 --out fixed.bin
ce-cli dump fixed.bin 0 --bytes 4
ce-cli dump fixed.bin 0 --type i32be:2
ce-cli scan fixed.bin --type i32be:2 --value 12.34 --save-session fixed.cescan --save-workspace fixed.cework
ce-cli scan --resume fixed.cescan --rows 1 --batch-value -0.01 --out changed.bin
ce-cli dump changed.bin 0 --type i32be:2
ce-cli scan --workspace fixed.cework --run-draft
ce-cli records add --name 价格 --address 00000000 --type i32be:2 --custom-name 金额 --out fixed.CT
ce-cli table watch fixed.bin fixed.CT
ce-cli analyze structure fixed.bin 0 --field 金额:0:i32be:2
```

第一次读取应看到 `00 00 04 D2` 和 `12.34`。批量编辑后 `changed.bin` 显示 `-0.01`，原工作区仍会命中 `12.34`。会话和工作区包含原始数据，分享前请检查内容。

## 迁移旧 CT 和 CSX

上游 CT 的 CustomType 只记录名称，同名类型在不同机器上可以有不同实现。导入后，如果缺少有效的 RustNumericFormat，条目会保留名称并显示“待绑定”。即使名称恰好是 `i32be:2`，也不会据此推断格式。此时无法读取数值、改写、冻结或授权热键。导入有警告的 CT 时原文件受保护，请另存新文件。

先根据文件说明确认实际数值表示，再双击条目选择正确格式并保存。命令行也能显式绑定，例如把旧表中编号 7 的条目绑定为两位小数的大端 32 位有符号整数。

```sh
ce-cli records list old.CT
ce-cli records edit old.CT 7 --type i32be:2 --out bound.CT
```

保存时保留原名，可使用 `--custom-name` 修改标签。新建类型默认使用“CE-RS ”加规范格式作为标签。CT 条目使用三个字段。

```xml
<VariableType>Custom</VariableType>
<CustomType>金额</CustomType>
<RustNumericFormat>i32be:2</RustNumericFormat>
```

结构布局使用同名扩展属性，并单独校验 Bytesize。缺少定义或字节数不符时会提示并保留未绑定的字段，比较结果标为无法读取，可编辑字段后重新绑定。

```xml
<Element Offset="0" Vartype="Custom" Bytesize="4" Customtype="金额" RustNumericFormat="i32be:2" Description="价格"/>
```

RustNumericFormat 是本分支的扩展。其他工具可能忽略或移除该扩展，在原版 CE 中使用仍需相应的自定义类型实现。任何导入的类型名称、脚本、自动汇编或机器码都不会作为转换函数执行。现有类型、代码页、UTF 编码和旧版 .cescan 类型编号保持原义，旧程序无法读取新增的自定义格式。更多操作见[地址表](RECORDS.md)和[结构布局](INSPECT.md)。
