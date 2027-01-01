# Rein 官网部署与下载验证

**可以先发布 GitHub Release，再部署官网。** [桌面发布脚本](../release.sh) 负责上传 DMG 和校验文件，官网由静态站点托管服务单独部署。两者可以独立执行。

| 线上官网的状态 | 发布新版本后会发生什么 | 需要做什么 |
| --- | --- | --- |
| 旧版页面写死了下载链接 | 仍指向旧版本，新包可从 [GitHub Releases](https://github.com/reinsman/rein/releases) 下载 | 部署一次带自动查询功能的官网 |
| 已启用自动查询 | 重新打开或刷新页面时查询已发布的安装包 | 仅发新版无需改官网、改版本号或重新部署 |
| 构建时指定了 `VITE_MAC_ARM64_URL` | 下载按钮始终使用指定地址，页面不查询版本信息 | 要恢复自动查询，移除该变量后重新构建并部署 |

## 首次部署或更新页面

使用完整仓库构建，官网会引用仓库中的 Console 组件和静态资源。准备 Node.js 22.12+ 和 npm，在仓库根目录执行以下命令。

```sh
npm --prefix website ci
npm --prefix website run build
npm --prefix website run preview
```

打开预览命令输出的本地地址。验证通过后将 `website/dist/` 内的文件和目录原样部署到静态托管服务。预览命令只启动本地服务。若由托管平台构建，使用上面的前两条命令，发布目录设为 `website/dist`，无需运行预览命令。

默认将 `VITE_MAC_ARM64_URL` 留空。只有需要固定下载地址时才在构建环境中设置它。修改此变量后，已部署的静态文件不会自动改变。

## 下载按钮如何选择版本

页面加载时，[首页](main.jsx) 请求 [GitHub Releases 列表](https://api.github.com/repos/reinsman/rein/releases)。[选择逻辑](release.mjs) 按接口第一页的返回顺序取首个符合以下条件的版本。

- 已发布，有发布时间，且不是草稿。
- 标签为 `vX.Y.Z` 或 `vX.Y.Z-beta.N`。Beta 和正式版都可显示。
- 附件中有上传完成的 Apple Silicon DMG，文件名中的版本号不带 `v`。

例如，标签 `v0.1.0-beta.2` 对应 `Rein-0.1.0-beta.2-macos-arm64.dmg`。只有标签、安装包改名或上传未完成时，页面会跳过该版本。下载按钮使用匹配版本的标签和文件名生成地址。请求期间、请求失败或没有匹配项时，按钮指向 GitHub Releases 列表。

## 发版后验证

1. 按[桌面发版说明](../desktop/README.md#一键发布到-github)发布。检查 GitHub 上的版本、说明和预发布标记，确认 DMG 及同名 `.sha256` 均已上传。
2. 刷新已部署的官网，核对下载按钮的版本、发布日期和目标地址。Beta 应显示未公证提示。若旧官网尚未更新，先从 GitHub 验证下载，官网部署后再核对按钮。
3. 将 DMG 和校验文件下载到同一目录，在该目录执行校验。以下文件名仅为示例，请替换成实际版本。

   ```sh
   shasum -a 256 -c Rein-0.1.0-beta.2-macos-arm64.dmg.sha256
   ```

若页面仍显示旧版本，先看浏览器网络面板中是否发出了 Releases 请求。没有请求时检查线上构建版本、缓存和构建环境中的固定地址。请求成功时对照返回的标签、草稿状态和附件名称。请求失败时检查网络、接口限流及站点是否允许访问 `api.github.com`。无需为排查官网问题重复发布桌面版本。

修改下载逻辑后，可在仓库根目录运行 `node --test scripts/release.test.mjs` 检查版本选择规则。
