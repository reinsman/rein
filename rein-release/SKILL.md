---
name: rein-release
description: 为 Rein 编写和预览中文更新日志。用户明确要求发布 macOS Beta 或正式版时，自动检查、测试、提交当前开发变更，生成 CHANGELOG.md，推送并执行 release.sh。适用于“准备更新日志”“发布新版 Beta”“发正式版”等请求。
---

# Rein 发版

在仓库根目录工作。只要求分析、写说明或预览时，完成相应步骤即可，不提交、推送或发布。实际发布需明确发布意图和渠道。使用 beta 或 stable 作为下文的 MODE。

## 新发版前自动提交

只在明确要求发布新版本时执行本节。恢复已有发布直接走下文恢复流程。无需用户先暂存、提交或推送。

1. 核对 [发布前提](../desktop/README.md)、仓库 origin、当前分支和 GitHub 身份。执行 `git fetch origin --tags`，检查 `git status -sb` 和 `git log --oneline origin/main..HEAD`。在 main 上发布，允许本地领先。若仅落后且工作区干净，可用 `git merge --ff-only origin/main` 同步。遇到分叉、未解决冲突或正在合并、变基时保留现场，不强推或重写历史。若有未完成的同渠道版本提交，先核对发布状态。
2. 用 `git status --short --untracked-files=all`、`git diff --cached` 和 `git diff` 审查暂存与未暂存变更，逐项检查新文件、删除和二进制资源。包括当前开发所需的源码、测试、配置、依赖锁、资源和文档。保留 CHANGELOG.md 人工编辑，留到说明步骤提交。排除凭据、机器私有配置、系统杂项、临时文件和构建产物。不要直接全量暂存，不删除或重置用户文件。只在归属不清且影响发布时询问。
3. 运行 `git diff --check HEAD`，按改动范围执行 [开发检查](../docs/development.md) 和 [CI](../.github/workflows/ci.yml) 中相关的本地测试。桌面端变更按 desktop/README.md 准备并运行桌面测试，官网变更运行 `npm --prefix website run build`。检查失败时定位原因，修复可明确处理的问题后复测，仍失败则停止发布并报告。
4. 按功能分组，用 `git add -- <已审查路径>` 暂存，复核 `git diff --cached --check -- <路径>` 和对应差异。确认没有混入测试产物或检查后新增的改动，用 `git commit --only -m "<描述实际变化的提交信息>" -- <路径>` 提交，避免夹带其他暂存内容。无开发变更时跳过空提交。检查提交结果，确保应发布的代码全部进入 HEAD。若仅剩无关本机文件妨碍脚本的干净工作区检查，保留原文件，等说明提交、推送和 CI 完成后，在临时目录用 git clone 从本地 main 创建干净副本，设置与原仓库一致的 origin，核对 HEAD 后执行打包。成功后将原 main 快进到发布提交，若无法安全快进或需要恢复则保留副本和产物并报告路径。

## 确定范围

1. 开发提交完成后运行 `./release.sh MODE --dry-run`，记录目标标签和 `git rev-parse HEAD`。只准备说明时以当前 HEAD 为准，提示尚未提交的变化不在范围内。
2. 确认标签和历史完整，浅克隆需补齐历史。若无法确认历史完整性，说明缺口，避免误判为首次发布。
3. 用 `git tag --merged HEAD --sort=-version:refname` 查找当前分支可达的发布标签，核对 GitHub Releases，排除草稿和仅推送了标签的失败发布。Beta 取最近发布的正式版或 Beta，正式版只取最近的正式版。标签格式为 vX.Y.Z 或 vX.Y.Z-beta.N。同一基础版本的正式版晚于其 Beta，优先按主线发布顺序选择，可用 `git log --first-parent --decorate --oneline` 核对。
4. 有基线时执行 `git log --oneline BASE..HEAD`、`git diff --stat BASE HEAD`，按路径查看具体差异。没有符合渠道的基线时，从仓库起点分析至 HEAD，包括首个提交。首次正式版需覆盖全部内测期间的有效功能。记录实际基线和终点。

## 编写与预览

在根目录 CHANGELOG.md 顶部标题下插入或更新唯一的 `## vX.Y.Z-beta.N` 或 `## vX.Y.Z`，与预览标签完全一致。保留历史章节及人工编辑。正文用中文，按需要使用三级标题“新增功能”“体验改进”“问题修复”“升级注意事项”。以用户能做什么、哪些问题得到修复为主。核对最终代码，合并重复内容，排除已回退的功能、纯重构、测试和内部配置。没有可确认的用户变化时如实说明，不编造。不要重复脚本附加的安装与公证提示。

运行 `./release.sh MODE --notes` 检查最终正文。若 HEAD 发生变化，重新核对范围并更新说明。

## 发布与恢复

用户明确要求发布时，复核 CHANGELOG.md 的差异，有变化时单独暂存并用 `git commit --only -m "docs: 更新目标版本发布说明" -- CHANGELOG.md` 提交，消息中填写实际版本号。检查待推送的提交范围，将开发提交和更新日志一起用 `git push origin main` 推送。已同步则跳过推送。核对该 HEAD 对应的 GitHub CI 结果，等待通过。失败时不要发布，修复后重新检查、提交并刷新说明。

执行脚本前确认 main 与 origin/main 一致，发布工作区干净。执行一次 `./release.sh MODE`，核对 GitHub Release 正文、预发布标记、DMG 和校验文件，返回版本、自动提交的摘要、变更范围和发布链接。

发布中断时检查本地提交、远端标签、草稿和已发布版本。若已发布，不要重复创建。版本提交已生成但未发布时，确认原始产物仍在且无冲突草稿，再用 `./release.sh MODE --resume` 恢复。遇到重复失败或状态不明时停止并报告，不自动删除标签、覆盖草稿或递增新版本。
