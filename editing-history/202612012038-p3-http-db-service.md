# P3 HTTP 数据库服务

在现有 HttpDbServiceRunner 中按服务导出绑定 P2/P3，复用 SQL/KV 权限、响应上限和事务清理流程。增加跨请求 KV、拒绝、泄漏、trap、取消及正文超限的 P3 组件回归，保留原 P2 打包合同。

The existing runner supports P3 HTTP services using the same bounded database state and turn cleanup as P2 proxies. The fixture builds against the production DB WIT and uses a real Wasmtime store.
