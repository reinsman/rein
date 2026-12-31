import codex from "../console/public/providers/codex.svg?inline";
import pi from "../console/public/providers/pi.svg?inline";

import antigravity from "../console/public/providers/antigravity.svg?inline";
import deepseek from "./marks/deepseek-color.svg?inline";
import opencode from "./marks/opencode.svg?inline";
import gemini from "./marks/gemini-color.svg?inline";
import qwen from "./marks/qwen-color.svg?inline";

const radius = 40;
const markSize = 52;
const agents = [codex, antigravity, pi, deepseek, opencode, gemini, qwen];
import { useState, useRef, useEffect } from "react";
import { useReducedMotion, useInView } from "motion/react";
import logo from "./rein.svg?raw";

const examples = {
  Agents: {
    hint: "List enabled agents, then group them by provider.",
    entries: [
      {
        cmd: "agent ls --enabled true --json",
        out: {
          agents: [
            {
              name: "planner",
              provider: "antigravity",
              enabled: true,
              busy: false,
            },
            {
              name: "coder",
              provider: "codex",
              enabled: true,
              busy: true,
            },
          ],
        },
      },
      {
        cmd: "agent ls --count --group-by provider --json",
        out: {
          total: 3,
          groups: {
            antigravity: 1,
            codex: 1,
            pi: 1,
          },
        },
      },
    ],
  },
  Tasks: {
    hint: "Check the queue, then narrow it to coding work.",
    entries: [
      {
        cmd: "todo list --count --group-by status --json",
        out: {
          total: 8,
          groups: {
            done: 5,
            running: 1,
            todo: 2,
          },
        },
      },
      {
        cmd: "todo list --role coding --limit 5 --json",
        out: {
          tasks: [
            {
              id: "task_01j9",
              title: "Implement OAuth callback",
              status: "running",
              agent_id: "coder",
              role: "coding",
            },
          ],
          pagination: {
            has_more: false,
            next_cursor: null,
          },
        },
      },
    ],
  },
  Diagnostics: {
    hint: "Check the daemon and inspect the five most recent failed runs.",
    entries: [
      {
        cmd: "daemon status",
        out: "reind is running (pid 48210)",
      },
      {
        cmd: "run list --state failed --limit 5 --json",
        out: {
          runs: [
            {
              run_id: "run_01j8k",
              agent_id: "coder",
              state: "failed",
              finished_at: "2026-12-31T12:40:18Z",
            },
          ],
          pagination: {
            has_more: false,
            next_cursor: null,
          },
        },
      },
    ],
  },
};
function ShellOutput({ data }) {
  if (typeof data === "string") {
    return <pre className="output plain">{data}</pre>;
  }
  const text = JSON.stringify(data, null, 2);
  const tokens = text.split(
    /("(?:\\.|[^"\\])*"(?=\s*:)|"(?:\\.|[^"\\])*"|\b(?:true|false|null)\b|-?\d+(?:\.\d+)?)/g,
  );
  return (
    <pre className="output">
      {tokens.map((tok, i) => {
        if (!tok) return null;
        if (tok.startsWith('"') && tokens[i + 1]?.startsWith(":"))
          return (
            <span key={i} className="j-key">
              {tok}
            </span>
          );
        if (tok.startsWith('"'))
          return (
            <span key={i} className="j-str">
              {tok}
            </span>
          );
        if (/^(true|false|null)$/.test(tok))
          return (
            <span key={i} className="j-lit">
              {tok}
            </span>
          );
        if (/^-?\d/.test(tok))
          return (
            <span key={i} className="j-num">
              {tok}
            </span>
          );
        return tok;
      })}
    </pre>
  );
}
export function Terminal({ cn }) {
  const [tab, setTab] = useState("Agents");
  const [notice, setNotice] = useState("Copy");
  const bodyRef = useRef(null);
  const { hint, entries } = examples[tab];
  useEffect(() => {
    const el = bodyRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [tab]);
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
  const lines = entries.map((e) => "rein " + e.cmd);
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
      <div className="panel-tabs flex flex-wrap gap-x-5 text-sm">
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
          <span className="shellLights" aria-hidden="true">
            <i />
            <i />
            <i />
          </span>
          <span>rein — zsh</span>
          <button onClick={copy} aria-live="polite">
            {cn ? labels[notice] : notice}
          </button>
        </div>
        <div ref={bodyRef} className="shellBody" aria-live="polite">
          <div className="comment"># {cn ? hints[tab] : hint}</div>
          {entries.map((entry) => (
            <div key={entry.cmd} className="entry">
              <code>
                <span>~ % </span>
                {"rein " + entry.cmd}
              </code>
              <ShellOutput data={entry.out} />
            </div>
          ))}
          <code aria-hidden="true">
            <span>~ % </span>
            <i className="caret" />
          </code>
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
const clamp = (x) => Math.min(1, Math.max(0, x));
const smooth = (x) => clamp(x) ** 2 * (3 - 2 * clamp(x));
// Each pair is a landing time and a horizontal distance from the valley.
// Negative and positive offsets put successive impacts on opposite slopes.
const flights = [
  [
    [0, -516],
    [1.2, -438],
    [2.25, -533],
    [3.45, -402],
    [4.6, -330],
    [5.88, 259],
    [6.85, 125],
    [7.74, 0],
  ],
  [
    [0, -332],
    [0.83, -253],
    [2.05, -350],
    [3.16, -288],
    [4.29, 186],
    [5.15, 111],
    [6.04, 0],
  ],
  [
    [0, -161],
    [1.05, -110],
    [1.9, -210],
    [3.1, -157],
    [4.25, -93],
    [5.34, 0],
  ],
  [
    [0, 0],
    [0.74, 55],
    [1.75, -48],
    [2.54, 45],
    [3.44, -75],
    [4.66, 0],
  ],
  [
    [0, 163],
    [1.27, 222],
    [2.32, 135],
    [3.55, 280],
    [4.83, -226],
    [5.7, -126],
    [6.59, 0],
  ],
  [
    [0, 332],
    [0.92, 412],
    [2.16, 286],
    [3.34, 370],
    [4.5, 300],
    [5.73, -251],
    [6.64, -152],
    [7.48, -89],
    [8.35, 0],
  ],
  [
    [0, 517],
    [1.29, 560],
    [2.35, 473],
    [3.31, 530],
    [4.45, 425],
    [5.47, 310],
    [6.24, 166],
    [7.15, 0],
  ],
];
const arrivals = flights
  .map((path, index) => path.at(-1)[0])
  .sort((a, b) => a - b);
const finish = arrivals.at(-1) + 0.28;
function terrain(t) {
  const lift = smooth((t - 1.8) / 2);
  const depth =
    lift *
    (185 +
      62 * smooth((t - 4) / 3) +
      25 * Math.sin(t * 4) * (1 - smooth((t - 5) / 2)));
  const span = 390 - 172 * smooth((t - 2.6) / 4.9);
  const floor = 425 - 163.8 * smooth((t - 2.3) / 5.9);
  return {
    lift,
    floor,
    surface: (x) => floor + depth * (Math.exp(-((x / span) ** 2)) - 1),
  };
}
// Height of a disk tangent to the terrain, accounting for the stroke.
function support(field, x) {
  let y = Infinity;
  const r = radius + 1.2 + 3 * field.lift;
  for (let dx = -Math.floor(r); dx <= r; dx++)
    y = Math.min(y, field.surface(x + dx) - Math.sqrt(r * r - dx * dx));
  return y;
}
const arcs = flights.map((path, index) =>
  path.map(([time, x], i) => ({
    time,
    x,
    y: i ? support(terrain(time), x) : [68, 225, 111, 287, 42, 181, 38][index],
  })),
);
function gather(nodes, t, field) {
  nodes.forEach((node, i) => {
    const path = arcs[i];
    const landing = path.at(-1).time;
    const fuse = smooth((t - landing) / 0.28);
    node.setAttribute("opacity", 1 - fuse);
    if (fuse === 1) return;
    const j = path.findIndex((point) => point.time > t);
    let x = 0,
      y = field.floor - (radius + 4.2);
    if (j > 0) {
      const a = path[j - 1],
        b = path[j],
        duration = b.time - a.time;
      const f = (t - a.time) / duration;
      x = a.x + (b.x - a.x) * f;
      const gravity = 1100;
      y = Math.min(
        support(field, x),
        a.y +
          (b.y - a.y) * f -
          0.5 * gravity * duration * duration * f * (1 - f),
      );
    }
    node.setAttribute("transform", `translate(${256 + x} ${y})`);
    node.children[1].setAttribute("opacity", 1 - fuse);
  });
}

function play(line, dot, background, onComplete) {
  const swarm = dot.previousElementSibling;
  const nodes = Array.from(swarm.children);
  const start = performance.now();
  let frame;
  function draw(now) {
    const t = (now - start) / 1000;
    const field = terrain(t);
    const fade = smooth((t - finish - 0.25) / 0.72);
    const ink = smooth((t - finish - 0.32) / 0.66);
    const first = smooth((t - arrivals[0]) / 0.28);
    swarm.setAttribute("opacity", t < finish ? 1 : 0);
    if (t < finish) {
      gather(nodes, t, field);
      // Trim both ends in sync with the impacts, keeping the valley centered.
      const count = arrivals.reduce(
        (sum, time) => sum + smooth((t - time + 0.16) / 0.44),
        0,
      );
      const extent = 666 * (1 - count / arrivals.length);
      let d = "";
      for (let i = 0; i <= 400; i++) {
        const x = extent * (i / 200 - 1);
        d += (i ? "L" : "M") + (256 + x) + " " + field.surface(x);
      }
      line.setAttribute("d", d);
      line.setAttribute("stroke-width", 2 + 6 * field.lift);
      line.setAttribute("stroke", "#322236");
      line.removeAttribute("stroke-dasharray");
      line.setAttribute("opacity", smooth((t - 1.45) / 0.5));
    } else {
      line.setAttribute("d", track);
      line.setAttribute("opacity", ink > 0 ? 1 : 0);
      line.setAttribute("stroke", "#FFA484");
      line.setAttribute("stroke-width", 38);
      line.setAttribute("stroke-dasharray", ink + " 1");
    }
    dot.setAttribute("opacity", first);
    dot.setAttribute(
      "transform",
      `translate(256 ${field.floor - radius - 4.2})`,
    );
    dot.firstChild.setAttribute(
      "fill",
      `rgb(${237 + 18 * fade},${109 + 133 * fade},${73 + 162 * fade})`,
    );
    background.setAttribute("opacity", fade);
    if (t < finish + 1.1) frame = requestAnimationFrame(draw);
    else onComplete();
  }
  draw(start);
  return () => cancelAnimationFrame(frame);
}
export function Direction({ cn }) {
  const ref = useRef(null),
    line = useRef(null),
    ball = useRef(null),
    bg = useRef(null);
  const visible = useInView(ref, { once: true, amount: 0.4 });
  const reduced = useReducedMotion();
  const [done, finishMotion] = useState(false);
  const [run, replay] = useState(0);
  useEffect(() => {
    if (visible && !reduced)
      return play(line.current, ball.current, bg.current, () =>
        finishMotion(true),
      );
  }, [visible, reduced, run]);
  return (
    <section className={"wrap direction" + (done || reduced ? " settled" : "")}>
      <div className="brandCopy">
        <p>Don't swarm,</p>
        <h2>
          Just Rein<span className="brandDot">.</span>
        </h2>
      </div>
      <div>
        {!reduced && (
          <button
            className="replay shrink-0"
            aria-label={cn ? "重播" : "Replay"}
            onClick={() => {
              finishMotion(false);
              replay(run + 1);
            }}
          >
            <svg
              width="22"
              height="22"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.6"
              aria-hidden="true"
            >
              <path d="M4 11a8 8 0 1 1 2 6M4 5v6h6" />
            </svg>
          </button>
        )}
      </div>
      <div className="drawing" ref={ref}>
        <svg
          viewBox="-430 -140 1372 760"
          role="img"
          aria-label={
            cn
              ? "多个智能体沿曲线汇聚成一个圆点，曲线消失后描出 R"
              : "Agent icons converge into one dot before the R is drawn"
          }
        >
          <rect
            ref={bg}
            width="512"
            height="512"
            rx="112"
            opacity={reduced ? 1 : 0}
            fill="#231429"
          />
          <path
            ref={line}
            pathLength="1"
            d={reduced ? track : "M-410 425H922"}
            stroke={reduced ? "#ffa484" : "#322236"}
            strokeWidth={reduced ? 38 : 2}
            fill="none"
            strokeLinejoin="round"
          />
          <g opacity="0" aria-hidden="true">
            {agents.map((src) => (
              <g key={src}>
                <circle
                  r={radius - 1}
                  stroke="#c6c2b9"
                  strokeWidth="2"
                  fill="white"
                />
                <image
                  x={-markSize / 2}
                  y={-markSize / 2}
                  width={markSize}
                  height={markSize}
                  href={src}
                />
              </g>
            ))}
          </g>
          <g
            opacity={reduced ? 1 : 0}
            ref={ball}
            transform={reduced ? "translate(256 217)" : "translate(-275 118)"}
          >
            <circle r={radius} fill="#fff2eb" />
          </g>
        </svg>
      </div>
    </section>
  );
}
