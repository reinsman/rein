# CLI 验证

独立检出 Rein 仓库即可运行全部自动化测试，底层使用仓库内官方 ACP Rust SDK 实现的 `fake-acp-agent`，无需模型额度或外部仓库。

```sh
./build.sh
./rein.sh daemon start
./rein.sh agent add coder --command codex-acp --provider codex --directory "$PWD"
./rein.sh agent probe coder
./rein.sh agent up coder
./rein.sh agent ls
./rein.sh agent inspect coder
./rein.sh agent down coder
./rein.sh agent up coder
```

在 daemon 输出的 Console 地址中选择 Agent，测试发送、模型/思考强度/模式切换、续聊、审批、排队/中断指导和停止。

```sh
cargo test --locked
cargo test --locked --test acp_client
cargo test --locked --test cli -- --test-threads=1
npm run test:e2e --prefix console
```

Agent 协作闭环的确定性验证：

```sh
cargo test --locked --test cli -- agent_coordination_defers_spec delegation_blockers_and_cancellation --test-threads=1
```

测试覆盖主 Agent 忙时延迟启动 Spec、重复委派幂等、Coding/Review CLI 收据回收、阻塞通知、自动进入验收、协调权限范围、重启后的事件恢复、失败事件重试、Checkpoint/工作区快照、Soft Fork、会话恢复及委派取消。
