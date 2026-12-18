# CLI 验证

```sh
./build.sh
./rein.sh daemon start
./rein.sh agent add codex coder --directory "$PWD"
./rein.sh agent up coder
./rein.sh agent ls
./rein.sh agent inspect coder
./rein.sh agent down coder
./rein.sh agent up coder
```

在 daemon 输出的 Console 地址中选择 Agent，测试发送、续聊、审批和停止。

```sh
cargo test --locked
npm run test:e2e --prefix console
```

原生执行使用 a2alinker 自带的确定性 Pi/Codex 协议 fixture，不消耗模型额度。


Agent 协作闭环的确定性验证：

```sh
cargo test --locked --test cli -- agent_coordination_defers_spec delegation_blockers_and_cancellation --test-threads=1
```

测试覆盖主 Agent 忙时延迟启动 Spec、重复委派幂等、Coding 结果回收、阻塞通知、自动进入验收、协调权限范围、重启后的事件恢复、失败事件重试及委派取消。测试使用 Pi/Codex 协议 fixture，无需模型额度。
