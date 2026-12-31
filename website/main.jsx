import Memory from "./Memory";
import { Terminal, Direction } from "./Showcase";
import logo from "./rein.svg";
import { useState, useRef, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { motion, MotionConfig } from "motion/react";
import "@fontsource-variable/inter";
import "./style.css";

const repo = "https://github.com/reinsman/rein";
const docs = repo + "/blob/main/docs/";
const shots = import.meta.glob(
  "../docs/images/{todo-list,side-chat,spec-tasks,spec-workflow,task-session,task-artifact,agent-memory,agent-role,system1}.png",
  { eager: true, import: "default" },
);
const zh = {
  "Group chat": "群聊",
  "Side chat": "双栏对话",
  "Task session": "任务会话",
  Workflow: "工作流",
  Planning: "规划",
  Tasks: "任务",
  Changes: "代码变更",
  Memory: "记忆",
  Graph: "记忆图谱",
  Stick: "浮动贴",
  "Agent memory": "记忆设置",
  Agents: "智能体",
  "Role settings": "角色设置",
  "Task overview": "任务总览",
  "System settings": "系统设置",
  CLI: "命令行",
};
const stories = [
  [
    "一场讨论，多方协作。",
    "在主对话里推进需求，在侧边对话里追问细节。点名一位智能体，或邀请全组一起讨论。",
  ],
  [
    "从需求到验收。",
    "先确认设计和计划，再逐项执行。打开任务就能查看代码变更，决定验收还是返修。",
  ],
  [
    "让项目记住每次决定。",
    "接入 OpenViking，保存项目决策。下次讨论时，智能体可以找回相关背景。",
  ],
  [
    "让每个智能体各司其职。",
    "谁来统筹，谁写代码，谁做评审？可以让一个本地 ACP 智能体兼任，也可以分别指派。",
  ],
  [
    "在终端掌控进度。",
    "命令行和浏览器控制台连接同一个本地服务。列出智能体、查看任务分布，或定位失败的运行记录。",
  ],
];
const panels = [
  [
    "Group chat",
    "One conversation. Many minds.",
    "Mention a teammate to ask for a second opinion, or bring the whole group into a discussion. Keep each conversation tied to the requirement.",
    { "Side chat": "side-chat", "Task session": "task-session" },
    "group-routing",
  ],
  [
    "Workflow",
    "From spec to sign-off.",
    "Review the design and task plan before work starts. Follow each task through implementation, inspect the diff and request changes.",
    {
      Planning: "spec-workflow",
      Tasks: "spec-tasks",
      Changes: "task-artifact",
    },
    "spec-workflow",
  ],
  [
    "Memory",
    "Pick up where you left off.",
    "Connect OpenViking to record decisions and retrieve context for the next session.",
    { Graph: "graph", Stick: "stick", "Agent memory": "agent-memory" },
    "memory",
  ],
  [
    "Agents",
    "Give each agent a role.",
    "Choose who coordinates the work, writes code and reviews the result. Start with one local ACP agent or assign a different one to each role.",
    { "Role settings": "agent-role" },
    "cli",
  ],
  [
    "CLI",
    "Run it on your machine.",
    "Use the browser console or the CLI to control the same local daemon. List agents, check progress or investigate failed runs.",
    { "System settings": "system1" },
    "cli",
  ],
];
function Shot({ cn, name, label, hero = false }) {
  const dialog = useRef(null);
  label = cn ? zh[label] : label;
  const src = shots["../docs/images/" + name + ".png"];
  return (
    <>
      <button
        className="shot"
        data-shot={name}
        aria-label={(cn ? "放大" : "Enlarge ") + label}
        onClick={() => dialog.current.showModal()}
      >
        {name === "system1" ? (
          cn ? (
            "查看控制台设置 ↗"
          ) : (
            "View console settings ↗"
          )
        ) : (
          <motion.img
            key={name}
            initial={hero ? false : { opacity: 0.75 }}
            whileInView={{ opacity: 1 }}
            viewport={{ once: true }}
            transition={{ duration: 0.55 }}
            width="1918"
            height="1314"
            loading={hero ? "eager" : "lazy"}
            src={src}
            alt={"Rein · " + label}
          />
        )}
      </button>
      <dialog
        ref={dialog}
        aria-label={label}
        onClick={() => dialog.current.close()}
      >
        <button className="pill fixed right-4 top-4">
          {cn ? "关闭" : "Close"} ×
        </button>
        <img loading="lazy" src={src} alt={label} />
      </dialog>
    </>
  );
}
function Panel({ cn, data, index }) {
  const [topic, title, copy, views, page] = data;
  const labels = Object.keys(views);
  const [label, select] = useState(labels[0]);
  return (
    <section
      id={topic.toLowerCase().replace(" ", "-")}
      className={index === 4 ? "dark" : ""}
    >
      <div className={"wrap panel " + (index % 2 ? "reverse" : "")}>
        <div>
          <small>{cn ? zh[topic] : topic}</small>
          <h2>{cn ? stories[index][0] : title}</h2>
          <p>{cn ? stories[index][1] : copy}</p>
          {index === 4 && (
            <div className="settings">
              <Shot cn={cn} name="system1" label="System settings" />
            </div>
          )}
          <a className="more" href={docs + page + ".md"}>
            {cn
              ? "查看" + zh[topic] + "文档"
              : "Explore " + topic.toLowerCase()}{" "}
            →
          </a>
        </div>
        <div className="min-w-0">
          {labels.length > 1 && (
            <div className="flex gap-5 mb-4 text-sm">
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
          {index === 4 ? (
            <Terminal cn={cn} />
          ) : ["Graph", "Stick"].includes(label) ? (
            <Memory key={label} cn={cn} stick={label === "Stick"} />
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
  const download = import.meta.env.VITE_MAC_ARM64_URL;

  return (
    <MotionConfig reducedMotion="user">
      <header id="top" className="wrap flex items-center justify-between h-18">
        <Mark />
        <nav className="hidden sm:flex gap-8">
          <a href="#group-chat">{cn ? "产品" : "Product"}</a>
          <a href="#workflow">{cn ? "工作流" : "Workflow"}</a>
          <a href="#cli">CLI</a>
          <a href={repo + "/tree/main/docs"}>{cn ? "文档" : "Docs"}</a>
        </nav>
        <div className="flex items-center gap-5">
          <button onClick={() => setCN(!cn)}>{cn ? "English" : "中文"}</button>
          <a className="hidden sm:block" href={repo}>
            GitHub ↗
          </a>
          <a className="pill" href="#start">
            {cn ? "获取 Rein" : "Get Rein"}
          </a>
        </div>
      </header>
      <main>
        <section className="wrap hero">
          <h1>
            {cn ? "调度智能体，" : "Rein the agents."}
            <br />
            {cn ? "掌控工作流。" : "Steer the workflow."}
          </h1>
          <p>
            {cn
              ? "在自己的电脑上，让多个编程智能体一起讨论需求、执行任务、评审代码。"
              : "A local workspace for coding agents. Plan together, run tasks and review changes in one place."}
          </p>
          <a href="#start" className="pill">
            {cn ? "快速开始 ↓" : "Get started ↓"}
          </a>
          <a className="download" href={download || repo + "/releases"}>
            {cn ? "下载 Mac 版" : "Download for Mac"} ↗
          </a>
          <div className="mt-3 text-sm text-stone-600">
            {cn ? "仅支持 Apple 芯片" : "Apple silicon only"}
            {!download &&
              (cn
                ? " · 暂未发布，查看发布页"
                : " · Pending release, see GitHub")}
          </div>
          <div className="stage">
            <Shot cn={cn} hero name="todo-list" label="Task overview" />
          </div>
        </section>
        {panels.map((data, index) => (
          <Panel cn={cn} key={data[0]} data={data} index={index} />
        ))}
        <Direction cn={cn} />
        <section id="start" className="wrap py-24">
          <h2>{cn ? "从源码开始。" : "Build from source."}</h2>
          <p>
            {cn
              ? "在 macOS 或 Linux 上准备 Rust 1.89+、Node.js 22.12+ 和 npm，然后运行以下命令。"
              : "Install Rust 1.89+, Node.js 22.12+ and npm on macOS or Linux."}
          </p>
          <pre className="overflow-auto bg-[#edece6] p-6 my-6 text-sm">
            {"git clone " + repo + ".git\ncd rein\n./build.sh\n./run.sh"}
          </pre>
          <a className="pill" href={repo + "#readme"}>
            {cn ? "接入第一个智能体 ↗" : "Connect your first agent ↗"}
          </a>
        </section>
      </main>
      <footer className="wrap border-t border-black/15 py-8 flex justify-between">
        <Mark />
        <a href={repo + "/tree/main/docs"}>{cn ? "文档" : "Documentation"} ↗</a>
      </footer>
    </MotionConfig>
  );
}
createRoot(document.getElementById("root")).render(<App />);
