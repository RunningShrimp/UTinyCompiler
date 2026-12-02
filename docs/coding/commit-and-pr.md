<!-- SuperProject template v0.1.0 -->
# 提交与评审

每个检查点只处理一个任务或一个可回滚行为。功能、格式化和无关文档不混提。提交信息使用 Conventional Commits。

评审正文固定包含三段。

## 范围

引用任务、规格、AC 和测试 ID，说明用户可观察行为。

## 验证

列出实际运行命令和退出状态。Compiler oracle 和 Harness contract 分开记录。未运行的 Cargo、Hook 或覆盖率命令标记待执行。

## 回滚

列出可回滚提交和产物边界。失败的 build 不替换已有可运行 .utir，失败的缓存写入不发布未完成条目。

验证：git log -1 --pretty=%s。
