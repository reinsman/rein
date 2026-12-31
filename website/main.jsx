import { Terminal, Direction } from "./Showcase";
import logo from "./rein.svg";
import { useState, useRef } from "react";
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
    { "Agent memory": "agent-memory" },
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
    "Use the browser console or the CLI to control the same local daemon. Run these examples from the repository root after building Rein.",
    { "System settings": "system1" },
    "cli",
  ],
];
function Shot({ name, label, hero = false }) {
  const dialog = useRef(null);
  const src = shots["../docs/images/" + name + ".png"];
  return (
    <>
      <button
        className="shot"
        data-shot={name}
        aria-label={"Enlarge " + label}
        onClick={() => dialog.current.showModal()}
      >
        {name === "system1" ? (
          "View console settings ↗"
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
            alt={"Rein console — " + label}
          />
        )}
      </button>
      <dialog
        ref={dialog}
        aria-label={label}
        onClick={() => dialog.current.close()}
      >
        <button className="pill fixed right-4 top-4">Close ×</button>
        <img loading="lazy" src={src} alt={label} />
      </dialog>
    </>
  );
}
function Panel({ data, index }) {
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
          <small>{topic}</small>
          <h2>{title}</h2>
          <p>{copy}</p>
          {index === 4 && (
            <div className="settings">
              <Shot name="system1" label="System settings" />
            </div>
          )}
          <a className="more" href={docs + page + ".md"}>
            Explore {topic.toLowerCase()} →
          </a>
        </div>
        <div className="min-w-0">
          {labels.length > 1 && (
            <div className="flex gap-5 mb-4 text-sm">
              {labels.map((l) => (
                <button
                  key={l}
                  aria-pressed={label === l}
                  onClick={() => select(l)}
                >
                  {l}
                </button>
              ))}
            </div>
          )}
          {index === 4 ? (
            <Terminal />
          ) : (
            <Shot name={views[label]} label={label} />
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
  return (
    <MotionConfig reducedMotion="user">
      <header id="top" className="wrap flex items-center justify-between h-18">
        <Mark />
        <nav className="hidden sm:flex gap-8">
          <a href="#group-chat">Product</a>
          <a href="#workflow">Workflow</a>
          <a href="#cli">CLI</a>
          <a href={repo + "/tree/main/docs"}>Docs</a>
        </nav>
        <div className="flex items-center gap-5">
          <a href={repo}>GitHub ↗</a>
          <a className="pill" href="#start">
            Get Rein
          </a>
        </div>
      </header>
      <main>
        <section className="wrap hero">
          <h1>
            Rein the agents.
            <br />
            Steer the workflow.
          </h1>
          <p>
            A local workspace for coding agents. Plan together, run tasks and
            review changes in one place.
          </p>
          <a href="#start" className="pill">
            Get started ↓
          </a>
          <div className="stage">
            <Shot hero name="todo-list" label="Task overview" />
          </div>
        </section>
        {panels.map((data, index) => (
          <Panel key={data[0]} data={data} index={index} />
        ))}
        <Direction />
        <section id="start" className="wrap py-24">
          <h2>Take the reins.</h2>
          <p>
            On macOS or Linux, install Rust 1.89+, Node.js 22.12+ and npm. Then
            build Rein from source.
          </p>
          <pre className="overflow-auto bg-[#edece6] p-6 my-6 text-sm">
            {"git clone " + repo + ".git\ncd rein\n./build.sh\n./run.sh"}
          </pre>
          <a className="pill" href={repo + "#readme"}>
            Connect your first agent ↗
          </a>
        </section>
      </main>
      <footer className="wrap border-t border-black/15 py-8 flex justify-between">
        <Mark />
        <a href={repo + "/tree/main/docs"}>Documentation ↗</a>
      </footer>
    </MotionConfig>
  );
}
createRoot(document.getElementById("root")).render(<App />);
