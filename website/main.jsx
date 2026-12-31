import Memory from "./Memory";
import { Terminal, Direction } from "./Showcase";
import logo from "./rein.svg";
import { useState, useEffect } from "react";
import { createRoot } from "react-dom/client";
import { motion, MotionConfig } from "motion/react";
import "@fontsource-variable/inter";
import "./style.css";

const repo = "https://github.com/reinsman/rein";

const shots = import.meta.glob(
  "../docs/images/{todo-list,side-chat,spec-tasks,spec-workflow,task-session,task-artifact,agent-memory,agent-role}.png",
  { eager: true, import: "default" },
);
const zh = {
  "Group chat": "群聊",
  "Side chat": "侧边对话",
  "Task session": "任务会话",
  Workflow: "工作流",
  Planning: "规划",
  Tasks: "任务",
  Changes: "代码变更",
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
    "一场讨论，多方协作。",
    "在主对话里推进需求，在侧边对话里追问细节。点名一位智能体，或邀请全组一起讨论。",
  ],
  [
    "从需求到验收。",
    "先确认设计和计划，再逐项执行。打开任务就能查看代码变更，决定验收还是返修。",
  ],
  ["让项目记住每次决定。", "下次讨论时，智能体能找回之前的决策和相关背景。"],
  [
    "一个智能体，一支队伍。",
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
    "Workflow",
    "From spec to sign-off.",
    "Review the design and task plan before work starts. Follow each task through implementation, inspect the diff and request changes.",
    {
      Planning: "spec-workflow",
      Tasks: "spec-tasks",
      Changes: "task-artifact",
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
  return (
    <div className="shot" data-shot={name}>
      <motion.img
        key={name}
        initial={hero ? false : { opacity: 0.75 }}
        whileInView={{ opacity: 1 }}
        viewport={{ once: true }}
        transition={{ duration: 0.55 }}
        width="1918"
        height="1314"
        loading={hero ? "eager" : "lazy"}
        src={
          shots[
            "../docs/images/" + (name === "group" ? "todo-list" : name) + ".png"
          ]
        }
        alt={"Rein · " + (cn ? zh[label] : label)}
      />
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
      className={index === 4 ? "dark" : ""}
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
  const download = import.meta.env.VITE_MAC_ARM64_URL;

  return (
    <MotionConfig reducedMotion="user">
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
            <a className="pill" href="#start">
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
          <a href="#start" className="pill">
            {cn ? "快速开始" : "Get started"}
          </a>
          <a className="download" href={download || repo + "/releases"}>
            {cn ? "下载 Mac 版" : "Download for Mac"}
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
            {cn ? "接入第一个智能体" : "Connect your first agent"}
          </a>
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
