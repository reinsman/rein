import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { arch, platform } from "node:os";

const repo = "reinsman/rein";
const usage = "用法: ./release.sh beta|stable [--dry-run | --notes | --resume]";
const read = path => readFileSync(path, "utf8");
const run = (cmd, ...args) => execFileSync(cmd, args, { stdio: "inherit" });
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
function check(ok, message) {
  if (!ok) throw new Error(message);
}

function plan(mode, resume) {
  const current = JSON.parse(read("desktop/package.json")).version;
  const match = /^(\d+\.\d+)\.(\d+)(?:-beta\.(\d+))?$/.exec(current);
  check(match, "不支持的版本号 " + current);
  const [, minor, patch, beta] = match;
  const base = minor + "." + (Number(patch) + (beta ? 0 : 1));
  const version = resume ? current : mode === "beta"
    ? base + "-beta." + (Number(beta ?? 0) + 1) : base;
  check(version.includes("-beta.") === (mode === "beta"), "恢复时请使用原发布类型");
  const files = new Map();
  function update(path, pattern) {
    const before = read(path);
    const matches = [...before.matchAll(pattern)];
    check(matches.length === 1 && matches[0][2] === current, path + " 版本不一致");
    files.set(path, before.replace(pattern, (_, prefix) => prefix + version));
  }
  for (const [dir, name] of [["", "rein"], ["desktop/", "rein-desktop"]]) {
    const pattern = new RegExp('(^name = "' + name + '"\\nversion = ")([^"]+)', "gm");
    update(dir + "Cargo.toml", pattern);
    update(dir + "Cargo.lock", pattern);
  }
  for (const dir of ["console", "desktop"]) {
    for (const file of ["package.json", "package-lock.json"]) {
      const path = dir + "/" + file;
      const json = JSON.parse(read(path));
      for (const item of file === "package.json" ? [json] : [json, json.packages[""]]) {
        check(item.version === current, path + " 版本不一致");
        item.version = version;
      }
      files.set(path, JSON.stringify(json, null, 2) + "\n");
    }
  }
  return { current, version, files };
}

function releaseNotes(tag, mode) {
  const sections = read("CHANGELOG.md").split(/^##[ \t]+/m).slice(1);
  const matches = sections.filter(section => section.split("\n", 1)[0].trim() === tag);
  check(matches.length === 1, "CHANGELOG.md 必须包含唯一的章节 ## " + tag);
  const body = matches[0].split("\n").slice(1).join("\n").trim();
  check(body.replace(/<!--[\s\S]*?-->/g, "").replace(/^#+[ \t].*$/gm, "").trim(),
    "CHANGELOG.md 中 " + tag + " 的变更说明为空");
  const install = "### 安装说明\n\n仅支持 Apple Silicon Mac。将 Rein.app 拖入应用程序。Agent 需另行安装和认证。";
  const warning = "Beta 内测版采用 ad hoc 签名，未经 Apple 公证，首次打开可能被 macOS 拦截。";
  return [body, install, ...(mode === "beta" ? [warning] : [])].join("\n\n");
}

function main([mode, option, ...extra]) {
  if (mode === "--help") return console.log(usage);
  check(["beta", "stable"].includes(mode) && !extra.length &&
    [undefined, "--dry-run", "--notes", "--resume"].includes(option), usage);
  const resume = option === "--resume";
  const { current, version, files } = plan(mode, resume);
  const tag = "v" + version;
  const dmg = "desktop/target/release/bundle/dmg/Rein-" + version + "-macos-arm64.dmg";
  function digest() {
    const sha = createHash("sha256").update(readFileSync(dmg)).digest("hex");
    check(read(dmg + ".sha256").trim() === sha + "  " + dmg.split("/").pop(), "DMG 校验失败");
    return "SHA256: " + sha;
  }
  const title = "Rein " + tag + " · macOS Apple Silicon";
  if (option === "--notes") return console.log(releaseNotes(tag, mode));
  console.log(current + " → " + tag, mode === "beta" ? "(Pre-release)" : "(正式版)", dmg);
  if (option === "--dry-run") return console.log("仅预览版本和产物，未构建或发布。");
  const notes = releaseNotes(tag, mode);
  check(platform() === "darwin" && arch() === "arm64", "请在 Apple Silicon Mac 上运行");
  check(git("branch", "--show-current") === "main" && !git("status", "--porcelain"),
    "请先整理未提交的文件，并在干净的 main 分支上发布");
  const origin = git("remote", "get-url", "--push", "--all", "origin");
  check(/^(git@github\.com:|https:\/\/github\.com\/)reinsman\/rein(\.git)?$/.test(origin)
    && git("remote", "get-url", "origin") === origin, "请确认 origin 指向 " + repo);
  if (!resume && mode === "stable") {
    check(process.env.REIN_SIGNING_IDENTITY?.startsWith("Developer ID Application: ") &&
      process.env.REIN_NOTARY_PROFILE, "请配置 Developer ID 和公证凭据");
  }
  run("gh", "auth", "status", "--hostname", "github.com");
  const head = git("rev-parse", "HEAD");
  const remote = git("ls-remote", "origin", "refs/heads/main", "refs/tags/" + tag, "refs/tags/" + tag + "^{}");
  const refs = new Map(remote.split("\n").map(line => line.split("\t").reverse()));
  const remoteMain = refs.get("refs/heads/main");
  const ref = "refs/tags/" + tag;
  const localTag = git("tag", "--list", tag);
  if (resume) {
    check(git("log", "-1", "--format=%s") === "release: " + title &&
      (!localTag || git("rev-parse", ref + "^{}") === head) &&
      (!refs.has(ref) || refs.get(ref + "^{}") === head), "当前提交与待恢复的发布不匹配");
    check(git("log", "-1", "--format=%b") === digest(), "请恢复原始安装包和校验文件");
    check([head, git("rev-parse", "HEAD^")].includes(remoteMain), "远端 main 已变化");
  } else {
    check(!localTag && !refs.has(ref), tag + " 已存在");
    check(remoteMain === head, "请先同步本地与远端 main");
    const originals = new Map([...files.keys()].map(path => [path, read(path)]));
    try {
      for (const [path, content] of files) writeFileSync(path, content);
      delete process.env.REIN_SKIP_CONSOLE_BUILD;
      run("npm", "--prefix", "console", "ci");
      run("npm", "--prefix", "desktop", "ci");
      run("npm", "--prefix", "desktop", "run", mode === "beta" ? "beta" : "release");
      run("bash", "desktop/verify-dmg.sh", dmg);
      const otherChanges = git("status", "--porcelain", "--", ".",
        ...[...files.keys()].map(path => ":(exclude)" + path));
      check(!otherChanges && git("branch", "--show-current") === "main" &&
        git("rev-parse", "HEAD") === head && [...files].every(([p, s]) => read(p) === s),
        "构建期间工作区或 HEAD 发生变化");
      run("git", "commit", "-m", "release: " + title, "-m", digest(), "--", ...files.keys());
    } finally {
      if (git("rev-parse", "HEAD") === head) {
        for (const [path, content] of originals)
          if (read(path) === files.get(path)) writeFileSync(path, content);
      }
    }
  }
  try {
    if (!localTag) run("git", "tag", "-a", tag, "-m", title);
    if (!refs.has(ref) || remoteMain !== git("rev-parse", "HEAD"))
      run("git", "push", "--atomic", "origin", "HEAD:refs/heads/main", ref);
    execFileSync("gh", ["release", "create", tag, dmg, dmg + ".sha256", "--repo", repo,
      "--verify-tag", "--title", title, "--notes-file", "-",
      ...(mode === "beta" ? ["--prerelease", "--latest=false"] : [])],
      { input: notes + "\n", stdio: ["pipe", "inherit", "inherit"] });
  } catch (error) {
    console.error("请检查远端和 GitHub 草稿，确认尚未发布后重试 ./release.sh " + mode + " --resume");
    throw error;
  }
}

try { main(process.argv.slice(2)); }
catch (error) { console.error(error.message); process.exitCode = 1; }
