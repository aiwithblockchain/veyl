-- 建机时 DO 开了 IPv6（`createDroplet` 的 `ipv6: true`），agent 客户端也不限地址族。
-- 只记 IPv4 时，IPv6 出口的节点每次重入网都会在来源 IP 校验里被判成 origin_ip_mismatch：
-- 重入网是 agent 丢掉 state.json 后的唯一恢复路径，误判会让它无限重试。
-- 这里只追加一列；存量行为 NULL，重入网按「无法判定」放行并留痕。
ALTER TABLE servers ADD COLUMN ipv6 TEXT;
