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
