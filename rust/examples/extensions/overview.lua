-- 使用任意离线快照。点击输出地址可跳转。
local base = snapshotBase()
local size = snapshotSize()
local head = readValue(base, "bytes", math.min(16, size))
emit("快照字节数", size, base)
emit("开头的字节", head, base)

if size >= 4 then
    emit("首个无符号整数", readInteger(base), base)
    emit("首个有符号整数", readInteger(base, true), base)
end
