import { macRelease } from "./release.mjs";
import Memory from "./Memory";
import { Terminal, Direction } from "./Showcase";
import { TopHub, HubPreview } from "./TopHub";
import { Timeline } from "./Timeline";
import logo from "./rein.svg";
import { Fragment, useState, useEffect, useRef } from "react";
import { createRoot } from "react-dom/client";
import { motion, MotionConfig } from "motion/react";
import "@fontsource-variable/inter";
import "./style.css";

const repo = "https://github.com/reinsman/rein";

const shots = import.meta.glob(
  "./screenshot/{todo,side-chat,create-spec,spec-tasks,work-session,memory-setting,agent-role}.jpg",
  { eager: true, import: "default" },
);
const shotMeta = {
  "todo-list": { file: "todo", w: 2400, h: 1432 },
  group: { file: "todo", w: 2400, h: 1432 },
  "side-chat": { file: "side-chat", w: 2216, h: 2146 },
  "task-session": { file: "work-session", w: 1510, h: 2108 },
  "spec-workflow": { file: "create-spec", w: 1176, h: 1034 },
  "spec-tasks": { file: "spec-tasks", w: 1528, h: 1502 },
  "agent-memory": { file: "memory-setting", w: 2062, h: 1428 },
  "agent-role": { file: "agent-role", w: 2052, h: 1168 },
};
const zh = {
  "Group chat": "群聊",
  "Side chat": "侧边对话",
  "Task session": "任务会话",
  Observe: "观察",
  Workflow: "工作流",
  "New Spec": "新建 Spec",
  "Task progress": "任务进度",
  Memory: "记忆",
  Graph: "图谱",
  Stick: "浮动贴",
  Settings: "设置",
  Agents: "智能体",
  "Role settings": "角色设置",
  "Task overview": "任务总览",
  "System settings": "系统设置",
  CLI: "命令行",
};
const stories = [
  [
    "一场讨论。",
    "在主对话里推进需求，在侧边对话里追问细节。点名一位智能体，或邀请全组一起讨论。",
  ],
  [
    "抬头一瞥。",
    "无需切回窗口，屏幕顶部的状态条实时呈现每个智能体的运行流光、订阅额度、交互提醒与异常预警。",
  ],
  [
    "一路顺畅。",
    "采用 SDD（Spec 驱动开发）模式，从需求、设计、任务拆解到验证逐阶段推进。每项任务按 Spec 顺序落地，进度与交付一目了然。",
  ],
  ["记住每一次决定。", "下次讨论时，智能体能找回之前的决策和相关背景。"],
  [
    "一支队伍。",
    "每个智能体都能承担多个角色，也能按需召集更多智能体，分头开发、测试和评审。",
  ],
  [
    "随手一条命令。",
    "Rein CLI 是本地快捷工具。您可以在终端查看进度，智能体也能调用同一套命令，领取任务、提交结果。",
  ],
];
const panels = [
  [
    "Group chat",
    "One conversation. Many minds.",
    "Mention a teammate to ask for a second opinion, or bring the whole group into a discussion. Keep each conversation tied to the requirement.",
    {
      "Group chat": "group",
      "Side chat": "side-chat",
      "Task session": "task-session",
    },
  ],
  [
    "Observe",
    "Always in sight.",
    "Track every agent's live run sheen, quota rings, pending prompts and alerts from a glanceable bar at the top of your screen.",
    {
      Hub: "hub",
    },
  ],
  [
    "Workflow",
    "From spec to sign-off.",
    "Built around Spec-Driven Development (SDD), guiding work from requirements and design to task breakdown and verification—each task lands against the spec with clear progress and handoffs.",
    {
      "New Spec": "spec-workflow",
      "Task progress": "spec-tasks",
    },
  ],
  [
    "Memory",
    "Pick up where you left off.",
    "Keep project decisions available across sessions.",
    { Graph: "graph", Stick: "stick", Settings: "agent-memory" },
  ],
  [
    "Agents",
    "One agent, a whole team.",
    "Each agent can take on multiple roles and bring in other agents to code, test and review in parallel.",
    { "Role settings": "agent-role" },
  ],
  [
    "CLI",
    "One CLI for you and your agents.",
    "Use Rein CLI to check progress locally. Agents can run the same commands to pick up tasks and hand off their work.",
    { "System settings": "system1" },
  ],
];
function Shot({ cn, name, label, hero = false }) {
  const meta = shotMeta[name];
  const ref = useRef(null);
  const [centered, setCentered] = useState(false);

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const observer = new IntersectionObserver(
      ([entry]) => setCentered(entry.isIntersecting),
      { rootMargin: "-28% 0px -28% 0px", threshold: 0 },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  return (
    <div
      ref={ref}
      className={"shot" + (centered ? " is-centered" : "")}
      data-shot={name}
    >
      <motion.img
        key={name}
        initial={hero ? false : { opacity: 0.75 }}
        whileInView={{ opacity: 1 }}
        viewport={{ once: true }}
        transition={{ duration: 0.55 }}
        width={meta.w}
        height={meta.h}
        loading={hero ? "eager" : "lazy"}
        src={shots[`./screenshot/${meta.file}.jpg`]}
        alt={"Rein · " + (cn ? zh[label] : label)}
      />
      <span className="shotVeil" aria-hidden="true" />
    </div>
  );
}
function Panel({ cn, data, index }) {
  const [topic, title, copy, views] = data;
  const labels = Object.keys(views);
  const [label, select] = useState(labels[0]);
  return (
    <section
      id={topic.toLowerCase().replace(" ", "-")}
      className={topic === "CLI" ? "dark" : ""}
    >
      <div className={"wrap panel " + (index % 2 ? "reverse" : "")}>
        <div>
          <small>
            {topic === "Agents" ? (
              <>
                Rein<strong>force</strong>
              </>
            ) : cn ? (
              zh[topic]
            ) : (
              topic
            )}
          </small>
          <h2>{cn ? stories[index][0] : title}</h2>
          <p>{cn ? stories[index][1] : copy}</p>
        </div>
        <div className="min-w-0">
          {labels.length > 1 && (
            <div className="panel-tabs flex gap-5 mb-4 text-sm">
              {labels.map((l) => (
                <button
                  key={cn ? zh[l] : l}
                  aria-pressed={label === l}
                  onClick={() => select(l)}
                >
                  {cn ? zh[l] : l}
                </button>
              ))}
            </div>
          )}
          {topic === "CLI" ? (
            <Terminal cn={cn} />
          ) : topic === "Observe" ? (
            <HubPreview cn={cn} />
          ) : ["Graph", "Stick"].includes(label) ? (
            <Memory key={label + cn} cn={cn} stick={label === "Stick"} />
          ) : (
            <Shot cn={cn} name={views[label]} label={label} />
          )}
        </div>
      </div>
    </section>
  );
}
function Mark() {
  return (
    <a
      href="#top"
      className="flex gap-2 items-center text-2xl font-semibold tracking-tight"
    >
      <img width="34" height="34" src={logo} alt="" />
      Rein
    </a>
  );
}
function App() {
  const [cn, setCN] = useState(true);
  useEffect(() => {
    document.documentElement.lang = cn ? "zh-CN" : "en";
    document.title = cn
      ? "Rein · 本地多智能体工作台"
      : "Rein — Local multi-agent workspace";
  }, [cn]);
  const override = import.meta.env.VITE_MAC_ARM64_URL;
  const [release, setRelease] = useState(null);
  useEffect(() => {
    if (override) return;
    const controller = new AbortController();
    fetch("https://api.github.com/repos/reinsman/rein/releases", {
      signal: controller.signal,
    })
      .then(response => response.ok ? response.json() : [])
      .then(rows => setRelease(macRelease(rows)))
      .catch(() => {}); // Keep the releases page accessible offline or at rate limits.
    return () => controller.abort();
  }, [override]);
  const download = override || release?.url || repo + "/releases";
  const label = release?.beta
    ? (cn ? "下载 Mac 预览版" : "Download Mac Preview")
    : (cn ? "下载 Mac 版" : "Download for Mac");

  return (
    <MotionConfig reducedMotion="user">
      <TopHub cn={cn} />
      <header>
        <div className="wrap flex items-center justify-between h-18">
          <Mark />
          <nav className="hidden sm:flex gap-8">
            <a href="#group-chat">{cn ? "产品" : "Product"}</a>
            <a href="#workflow">{cn ? "工作流" : "Workflow"}</a>
            <a href="#cli">CLI</a>
            <a href={repo + "/tree/main/docs"}>{cn ? "文档" : "Docs"}</a>
          </nav>
          <div className="flex items-center gap-5">
            <button onClick={() => setCN(!cn)}>
              {cn ? "English" : "中文"}
            </button>
            <a className="hidden sm:block" href={repo}>
              GitHub
            </a>
            <a className="pill" href={repo + "/releases"}>
              {cn ? "获取 Rein" : "Get Rein"}
            </a>
          </div>
        </div>
      </header>
      <main id="top">
        <section className="wrap hero">
          <h1>
            {cn ? (
              <>
                Rein 是您的编程工作台，
                <br />
                让多个智能体协作开发软件。
              </>
            ) : (
              "Rein is a workspace for coordinating coding agents to build software together."
            )}
          </h1>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
            <a href={download} className="pill">
              <svg
                width="17"
                height="17"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                <polyline points="7 10 12 15 17 10" />
                <line x1="12" y1="15" x2="12" y2="3" />
              </svg>
              {release ? label + " " + release.tag : label}
            </a>
            <span className="text-xs text-stone-500">
              {cn ? "仅支持 Apple 芯片" : "Apple silicon only"}
              {release?.beta && (cn ? " · Beta 内测，未公证" : " · Preview, not notarized")}
              {release && (cn ? " · 发版于 " : " · Released ") + release.date}
            </span>
          </div>
          <div className="stage">
            <Shot cn={cn} hero name="todo-list" label="Task overview" />
          </div>
        </section>
        {panels.map((data, index) => (
          <Fragment key={data[0]}>
            <Panel cn={cn} data={data} index={index} />
            {data[0] === "Agents" && (
              <section id="timeline" className="wrap timelineSection">
                <div className="timelineHead">
                  <small>{cn ? "时间线" : "Timeline"}</small>
                  <h2>{cn ? "只需一眼。" : "At a glance."}</h2>
                  <p>
                    {cn
                      ? "并行推进、排队等待、需要审批还是执行出错，多智能体的每一步进展都在一条时间线上清晰汇聚。"
                      : "Parallel runs, queued work, pending approvals and errors—every agent's progress converges onto a single live timeline."}
                  </p>
                </div>
                <Timeline cn={cn} />
              </section>
            )}
          </Fragment>
        ))}
        <Direction cn={cn} />
        <section id="start" className="wrap py-24 border-t border-black/15">
          <small>{cn ? "开放共建" : "Open source"}</small>
          <h2>{cn ? "一起创造 Rein" : "Build Rein with us"}</h2>
          <p>
            {cn
              ? "Rein 是一个开源的本地多智能体工作台。无论你想适配新的智能体、打磨协作体验，还是分享真实的使用场景，都欢迎加入一起构建。"
              : "Rein is an open-source local multi-agent workspace. Whether you want to connect new agents, refine the workflow, or share real-world ideas, join us in building it."}
          </p>
          <div className="contributeGrid">
            <a className="contributeCard" href={repo + "/issues"}>
              <strong>{cn ? "提出想法与反馈" : "Share ideas & feedback"}</strong>
              <span>
                {cn
                  ? "提交 Issue、反馈体验细节，或讨论你期待的多智能体协作方式。"
                  : "Open an issue, report rough edges, or propose new multi-agent workflows."}
              </span>
              <em>{cn ? "前往 Issues →" : "Open Issues →"}</em>
            </a>
            <a className="contributeCard" href={repo + "/pulls"}>
              <strong>{cn ? "贡献代码与适配" : "Contribute code"}</strong>
              <span>
                {cn
                  ? "一起完善 Rust 核心、交互界面或新的 ACP 智能体接入，随时欢迎 PR。"
                  : "Improve the Rust core, workspace UI, or ACP agent adapters via pull requests."}
              </span>
              <em>{cn ? "提交 Pull Request →" : "Submit a PR →"}</em>
            </a>
            <a
              className="contributeCard"
              href={repo + "/blob/main/docs/development.md"}
            >
              <strong>{cn ? "本地源码开发" : "Build locally"}</strong>
              <span>
                {cn
                  ? "准备 Rust 1.89+ 与 Node.js 22.12+，克隆仓库即可运行与调试。"
                  : "Clone the repo with Rust 1.89+ and Node.js 22.12+ to run and hack locally."}
              </span>
              <em>{cn ? "阅读开发指南 →" : "Development guide →"}</em>
            </a>
          </div>
          <div className="mt-8 flex flex-wrap items-center gap-y-3">
            <a className="pill" href={repo}>
              {cn ? "前往 GitHub 一起创造" : "Join on GitHub"}
            </a>
            <a className="download" href={repo + "#readme"}>
              {cn ? "查看项目说明" : "Read the README"}
            </a>
          </div>
        </section>
      </main>
      <footer className="wrap border-t border-black/15 py-8 flex justify-between">
        <Mark />
        <a href={repo + "/tree/main/docs"}>{cn ? "文档" : "Documentation"}</a>
      </footer>
    </MotionConfig>
  );
}
createRoot(document.getElementById("root")).render(<App />);
