-- 仅使用内置练习，修改先进入预览。
local base = snapshotBase()
assert(base == 0x10000000 and snapshotSize() == 0x4000,
       "请先载入内置教程")

local hp, value = base + 0x1A0, base + 0x2B0
local current = readInteger(hp)
assert(current == 100 or current == 73,
       "请使用初始或受伤练习")
emit("原始生命值", current, hp)
emit("原始单精度", readFloat(value), value)

-- 读取仍返回原始值。应用后可一次撤销整批。
writeInteger(hp, 1000)
writeFloat(value, 42.5)
