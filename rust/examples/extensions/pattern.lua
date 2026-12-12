-- 用通配符找出教程中以 0x6 开头并由三个零字节跟随的数据。
-- result 从 0 开始，地址字符串按十六进制解释。
local base = snapshotBase()
local last = base + math.min(snapshotSize(), 0x10000) - 1
local result = AOBScan("6? 00 00 00", base, last, 32)
if result == nil then
    print("范围内没有匹配")
    return
end
for i = 0, result.Count - 1 do
    local address = getAddress(result[i])
    emit("四字节整数", readInteger(address), address)
end
if result.Truncated then print("仅列出前 32 项") end
