# `calcit:db@0.1.0` 有界 WASI 数据库能力边界

为避免在 WASI WebAssembly Component 中打包重型数据库驱动与 TLS 协议栈，并维持默认拒绝（default-deny）与闭合静态类型契约，`calcit-bindgen` 提供了版本化的 `calcit:db@0.1.0` WIT 数据库宿主能力合约、`package_wasi_http_service` 封装入口、代码生成产物，以及可选的 `wasmtime-db` 宿主适配层。

## WIT 合约与封装世界

[`src/wasi_db_wit/db.wit`](../src/wasi_db_wit/db.wit) 定义：

- `interface types`：`db-param`、`db-error`、`db-exec-result`、`db-query-result`，成员名称严格按字典序排列以对齐 Calcit nominal `defenum` / `defstruct` 的 Canonical ABI 判别式与字段布局。
- `interface sql`：`query`、`exec`、`tx-begin`、`tx-query`、`tx-exec`、`tx-commit`、`tx-rollback`（全部同步调用，参数化绑定、返回结构化 `result<_, db-error>`）。
- `interface kv`：`get`、`set`、`delete`（支持字节值、前缀权限校验与可选毫秒 TTL）。
- `world http-service`：通过 `include wasi:http/proxy@0.2.12;` 组合 WASI HTTP 服务导出与 `sql` / `kv` 导入。

`calcit_bindgen::package_wasi_http_service(core_module)` 会拒绝 WASI Preview 1 导入（`E_WASI_HTTP_PREVIEW1_IMPORT`）与预先嵌入的 `component-type*` 自定义段（`E_WASI_EMBEDDED_COMPONENT_TYPE`），并在产物 Component 中按核心模块实际导入精确裁剪未使用的功能接口（例如只导入 `sql` 时省略 `calcit:db/kv@0.1.0`），同时保留被在用签名引用的 WIT 类型依赖接口（例如 `db-error` 所在的 `calcit:db/types@0.1.0`）。

## 生成产物与零 `Dynamic` 查询解码

当 Component Interface IR 包含 `calcit:db/sql@0.1.0` 或 `calcit:db/kv@0.1.0` 同步导入并严格匹配上述 nominal shape 时，`generate` 与 `check` 会额外生成并由 manifest 校验三个受管文件（并将数据库 WIT 放在 `wit/` 根目录之外，避免与宿主自身的 `wit/interface.wit` 冲突）：

- `wit-db/db.wit`：固定版本的 `calcit:db@0.1.0` WIT 合约。
- `calcit/db_bindings.cirru`：包含 `DbParam`、`DbError`、`DbExecResult`、`DbQueryResult`、全部带显式 `:schema` 条目的 `defwasm-import` 定义，以及零 `Dynamic` 泄漏的 `query-as` / `tx-query-as` 宏（严格 `Macro` schema）：内部顺序执行 `sql-query` / `tx-query` -> `try-parse-json` -> `try-decode-map-as parsed (List ~row-type)`，直接返回 `Result (List RowStruct) DbError`（JSON 或结构解码错误统一收敛为 `DbError :decode-error`）。
- `rust/wasmtime_db_adapter.rs`：启用 `wasmtime-db` feature 时重新导出宿主端类型与运行器。

## 默认拒绝的 `wasmtime-db` 宿主实现

在宿主 crate 启用 `features = ["wasmtime-db"]` 可使用 `calcit_bindgen::wasmtime_db`：

```rust
use calcit_bindgen::wasmtime_db::{
    DbConfig, HttpDbServiceRunner, InMemoryKvBackend, SqlBackend, SqliteSqlBackend,
    WasmtimeDbState,
};

let mut sql = SqliteSqlBackend::in_memory()?;
sql.exec(
    &DbConfig::default().allow_sql_ddl(),
    "CREATE TABLE items (id INTEGER PRIMARY KEY)",
    &[],
)?;

let config = DbConfig::default()
    .allow_sql_read()
    .allow_sql_write()
    .allow_kv_prefix("app:")
    .max_rows(256)
    .max_result_bytes(60 * 1024);

let db = WasmtimeDbState::new(config, Box::new(sql), Box::new(InMemoryKvBackend::new()));
let mut runner = HttpDbServiceRunner::new(&component_bytes, db, Some(8 * 1024 * 1024)).await?;
```

宿主侧安全与有界约束：

- `DbConfig::default()` 默认拒绝所有 SQL read / write / DDL 与所有 KV 键，需由宿主显式授权。
- SQLite 后端 `SqliteSqlBackend` 拒绝多语句拼接、未闭合字面量以及显式 `BEGIN` / `COMMIT` / `ROLLBACK` / `ATTACH` / `PRAGMA` 等控制语句；事务通过宿主管理的 `SAVEPOINT` 追踪，并在每次 HTTP turn 结束后自动回滚泄漏的未提交事务。
- 查询行数上限默认 `1024`、`rows-json` 字节上限默认 `60 KiB`（匹配 Calcit `try-parse-json` 64 KiB 输入上限），超出上限直接返回 `DbError::InvalidQuery`。
- `HttpDbServiceRunner` 为每个 guest 线性内存设置硬上限（默认 `8 MiB`）。响应中的峰值是观察到的最大单个线性内存大小，同时单独报告本次回滚的事务数。
- 宿主按组件导出选择 P2 incoming-handler 或 P3 handler。P3 服务可通过相同的 `handle_request` 入口使用已授权的 SQL/KV，宿主收集响应时仍限制正文大小。P3 同时提供标准系统时钟和安全随机数，服务可以生成事件键并把 Unix 时间写入获准的 KV 前缀；请求出站网络权限由后续工作处理。生成的 http-service WIT 仍为 P2。

Preview 3 服务可通过 `HttpDbServiceRunner::new_with_upstream` 接收部署指定的 HTTP(S) 来源。宿主向 guest 提供 `CALCIT_HTTP_UPSTREAM`，并在打开连接前核对请求的协议、主机和端口。普通 `new` 入口下，Preview 3 的出站请求返回 `http-request-denied`。KV 与 SQL 授权继续由 DbConfig 单独设置。
