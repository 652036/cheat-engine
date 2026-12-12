-- 读入 .CT 后，展开显示前 100 条数据。缺失地址保留错误提示。
local rows = getAddressList()
print("条目总数", rows.Count)
for i = 0, math.min(100, rows.Count) - 1 do
    local row = rows[i]
    if row.IsGroupHeader then
        emit("组", row.Description)
    elseif row.Error then
        emit(row.Description, row.Error)
    else
        emit(row.Description, row.Value, row.CurrentAddress)
    end
end
