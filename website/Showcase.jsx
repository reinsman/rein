import { useState, useRef } from "react";
import { motion, useReducedMotion, useInView } from "motion/react";
import logo from "./rein.svg?raw";

const examples = {
  Agents: [
    "List enabled agents, then group them by provider.",
    "agent ls --enabled true --json",
    "agent ls --count --group-by provider --json",
  ],
  Tasks: [
    "Check the queue, then narrow it to coding work.",
    "todo list --count --group-by status --json",
    "todo list --role coding --limit 5 --json",
  ],
  Diagnostics: [
    "Check the daemon and inspect the five most recent failed runs.",
    "daemon status",
    "run list --state failed --limit 5 --json",
  ],
};
export function Terminal({ cn }) {
  const [tab, setTab] = useState("Agents");
  const [notice, setNotice] = useState("Copy");
  const [hint, ...commands] = examples[tab];
  const labels = {
    Agents: "智能体",
    Tasks: "任务",
    Diagnostics: "诊断",
    Copy: "复制",
    Copied: "已复制",
    "Select text to copy": "请选中文字复制",
  };
  const hints = {
    Agents: "查看已启用的智能体，再按提供方统计数量。",
    Tasks: "按状态统计任务，再列出五项编码任务。",
    Diagnostics: "检查后台服务状态，查看最近五次失败的运行。",
  };
  const lines = commands.map((c) => "rein " + c);
  async function copy() {
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      setNotice("Copied");
    } catch {
      setNotice("Select text to copy");
    }
  }
  return (
    <div className="terminal">
      <div className="flex flex-wrap gap-x-5">
        {Object.keys(examples).map((key) => (
          <button
            key={cn ? labels[key] : key}
            aria-pressed={key === tab}
            onClick={() => {
              setTab(key);
              setNotice("Copy");
            }}
          >
            {cn ? labels[key] : key}
          </button>
        ))}
      </div>
      <div className="shell">
        <div className="flex justify-between border-b border-white/15 pb-4">
          <span>rein / CLI</span>
          <button onClick={copy} aria-live="polite">
            {cn ? labels[notice] : notice}
          </button>
        </div>
        <div aria-live="polite">
          <p>{cn ? hints[tab] : hint}</p>
          {lines.map((line) => (
            <code key={line}>{line}</code>
          ))}
        </div>
      </div>
    </div>
  );
}

// Reuse the exact arcs of the app icon for both the stroke and the moving agent.
const track = new DOMParser()
  .parseFromString(logo, "image/svg+xml")
  .querySelector("path")
  .getAttribute("d");
export function Direction({ cn }) {
  const ref = useRef(null);
  const visible = useInView(ref, { once: true, amount: 0.5 });
  const reduced = useReducedMotion();
  const [run, replay] = useState(0);
  return (
    <section ref={ref} className="wrap panel">
      <div>
        <h2>{cn ? "智能，也需要方向。" : "Intelligence needs direction."}</h2>
        {!reduced && (
          <button className="more mt-6" onClick={() => replay(run + 1)}>
            {cn ? "重播动画" : "Replay motion"} ↻
          </button>
        )}
      </div>
      <div className="drawing">
        <svg
          key={run}
          viewBox="0 0 512 512"
          role="img"
          aria-label={
            cn
              ? "小球沿曲线弹跳，最终停在 R 的中心"
              : "An agent follows the Rein stroke and settles inside the R"
          }
        >
          <rect width="512" height="512" rx="112" fill="#231429" />
          <path
            d={track}
            fill="none"
            stroke="#ffa484"
            strokeOpacity=".16"
            strokeWidth="38"
          />
          <motion.path
            style={{ transformOrigin: "50% 100%" }}
            d={track}
            stroke="#FFA484"
            fill="none"
            strokeWidth="38"
            initial={{ pathLength: reduced ? 1 : 0 }}
            animate={{
              pathLength: visible || reduced ? 1 : 0,
              scaleY: visible && !reduced ? [1, 0.94, 1.035, 0.985, 1] : 1,
            }}
            transition={{
              delay: reduced ? 0 : 1,
              scaleY: { delay: 3.72, duration: 0.56 },
              duration: reduced ? 0 : 1.99,
              ease: "easeInOut",
            }}
          />
          {reduced ? (
            <circle cx="256" cy="217" r="40" fill="#fff2eb" />
          ) : (
            <motion.g
              initial={{ y: 0 }}
              animate={visible ? { y: [0, -114, 0, -56, 0] } : {}}
              transition={{
                duration: 1,
                ease: ["easeOut", "easeIn", "easeOut", "easeIn"],
              }}
            >
              <motion.g
                initial={{ x: 0, y: 0 }}
                animate={
                  visible
                    ? {
                        x: [0, 0, 36, 0, -157, -120, -127],
                        y: [0, 0, -156, 0, -165, -200, -186],
                      }
                    : {}
                }
                transition={{
                  duration: 4.6,
                  times: [0, 0.65, 0.74, 0.81, 0.9, 0.96, 1],
                  ease: [
                    "linear",
                    "easeOut",
                    "easeIn",
                    "easeOut",
                    "easeInOut",
                    "easeInOut",
                  ],
                }}
              >
                <motion.circle
                  r="40"
                  fill="#fff2eb"
                  style={{
                    offsetPath: 'path("' + track + '")',
                    offsetRotate: "0deg",
                  }}
                  initial={{ offsetDistance: "0%" }}
                  animate={visible ? { offsetDistance: "100%" } : {}}
                  transition={{ delay: 1, duration: 1.99, ease: "easeInOut" }}
                />
              </motion.g>
            </motion.g>
          )}
        </svg>
      </div>
    </section>
  );
}
