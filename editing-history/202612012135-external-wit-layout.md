为 validate 增加可选的外部 WIT 对照。组件 IR 的 WIT 复用 generator 生成，再与指定 world 按函数边界逐层比较。类型别名先解析，record 与 variant 的成员顺序保留；不同的顶层参数名不影响 Canonical ABI。此项检查针对调用者声明的值布局。外部 WIT 的完整链接、资源及宿主权限仍由组件封装和实例化验证。
