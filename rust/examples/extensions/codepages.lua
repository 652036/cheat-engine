-- 在前 64 KiB 查找几种编码的同一段文字。
-- 可把“中文”改成已知会出现的短语。
local text = "中文"
local start = snapshotBase()
local last = start + math.min(65536, snapshotSize()) - 1
for _, kind in ipairs({"utf8", "gbk", "big5"}) do
    local hits = findValue(kind, text, start, last, 8)
    if hits then
        for i = 0, hits.Count - 1 do
            emit(kind, text, hits[i])
        end
        if hits.Truncated then print(kind, "仅列前 8 项") end
    else
        emit(kind, "未找到")
    end
end
