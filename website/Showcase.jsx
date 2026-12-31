import codex from "../console/public/providers/codex.svg?inline";
import pi from "../console/public/providers/pi.svg?inline";
import claude from "../console/public/providers/claude.svg?inline";
import antigravity from "../console/public/providers/antigravity.svg?inline";
import deepseek from "./marks/deepseek-color.svg?inline";
import opencode from "./marks/opencode.svg?inline";
import gemini from "./marks/gemini-color.svg?inline";
import qwen from "./marks/qwen-color.svg?inline";

const agents = [
  codex,
  antigravity,
  pi,
  deepseek,
  opencode,
  claude,
  gemini,
  qwen,
];
const periods = [1.18, 0.81, 1.34, 0.93, 1.09, 1.27, 0.74, 1.03];

function gather(nodes, t, surface, halfStroke) {
  nodes.forEach((node, i) => {
    const lane = (i - 3.5) * 157;
    const ring = Math.abs(i - 3.5) - 0.5;
    const arrival = 5.42 + 0.64 * ring + (i % 2) * 0.12;
    const merge = smooth(
      (t - arrival + 1.5 + 0.24 * ring) / (1.5 + 0.24 * ring),
    );
    const color = smooth((t - arrival + 1.12) / 0.85);
    const radius = 53 - 17 * color;
    // Bound the whole disk against the surface, including steep shoulders.
    const clearance = radius + halfStroke + 0.1 + 1.5 * (1 - color);
    const period = periods[i];
    const phase = (t / period + i * 0.381 + 0.13) % 1;
    const jump =
      830 *
      period *
      period *
      phase *
      (1 - phase) *
      (1 - smooth((t - 2.7) / 2.2));
    const drift = 57 * Math.sin(3 * t + i * 4) * (1 - smooth((t - 2) / 2));

    const spread = lane * (1 - merge);
    const x = 256 + spread + drift;
    let y = Infinity;
    for (let dx = -Math.floor(clearance); dx <= clearance; dx++) {
      y = Math.min(y, surface(x + dx) - Math.sqrt(clearance ** 2 - dx ** 2));
    }
    node.setAttribute(
      "transform",
      `translate(${x} ${y - jump}) scale(${radius / 53})`,
    );
    const [disk, mark] = node.children;
    disk.setAttribute(
      "fill",
      `rgb(${255 - 18 * color},${255 - 146 * color},${255 - 182 * color})`,
    );
    disk.setAttribute("stroke-opacity", 1 - color);
    mark.setAttribute("opacity", 1 - color);
  });
}
import { useState, useRef, useEffect } from "react";
import { useReducedMotion, useInView } from "motion/react";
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
const clamp = (x) => Math.min(1, Math.max(0, x));
const smooth = (x) => clamp(x) ** 2 * (3 - 2 * clamp(x));
function play(line, dot, background) {
  const guide = document.createElementNS("http://www.w3.org/2000/svg", "path");
  guide.setAttribute("d", track);
  const length = guide.getTotalLength();
  // Trace the well from right to left so both paths wind clockwise.
  // Unwrap each angle across ±π before blending around the stationary dot.

  let lastAngle = 0;
  const samples = Array.from({ length: 401 }, (_, i) => {
    const u = 922 - (i * 1332) / 400;
    const v = 40.1 + 280 * (Math.exp(-(((u - 256) / 195) ** 2)) - 1);
    const startAngle =
      Math.atan2(v, u - 256) + (u < 256 && v < 0 ? 2 * Math.PI : 0);
    const end = guide.getPointAtLength((length * i) / 400);
    const angle = Math.atan2(end.y - 217, end.x - 256);
    lastAngle =
      angle + 2 * Math.PI * Math.round((lastAngle - angle) / (2 * Math.PI));
    const radius = Math.hypot(u - 256, v);
    const endRadius = Math.hypot(end.x - 256, end.y - 217);
    return { u, startAngle, endAngle: lastAngle, radius, endRadius };
  });
  const swarm = dot.previousElementSibling;
  const nodes = Array.from(swarm.children);
  const start = performance.now();
  let frame;
  function draw(now) {
    const t = (now - start) / 1000;
    const lift = smooth((t - 2.35) / 1.8);
    const bend = smooth((t - 3.2) / 2.65);
    const settle = smooth((t - 6.7) / 1.55);
    const morph = smooth((t - 8.8) / 2.6);
    const fade = smooth((t - 11.4) / 1.15);
    const floor = 425 - 167.9 * lift;
    const span = 375 - 180 * settle;
    const surface = (u) =>
      floor +
      bend *
        (280 * Math.exp(-(((u - 256) / span) ** 2)) - 280 + 105 * (1 - settle));
    const merged = t >= 7.5;
    swarm.setAttribute("opacity", merged ? 0 : 1);
    dot.setAttribute("opacity", merged ? 1 : 0);
    if (!merged) gather(nodes, t, surface, 1 + 3 * lift);
    line.setAttribute("opacity", smooth((t - 2) / 0.6));
    line.setAttribute(
      "d",
      morph === 1
        ? track
        : samples
            .map(({ u, startAngle, endAngle, radius, endRadius }, i) => {
              const command = i ? "L" : "M";
              if (!morph) return command + u + " " + surface(u);
              // Interpolating radii keeps the full stroke outside the dot.
              const r = radius + (endRadius - radius) * morph;
              const angle = startAngle + (endAngle - startAngle) * morph;
              return (
                command +
                (256 + r * Math.cos(angle)) +
                " " +
                (217 + r * Math.sin(angle))
              );
            })
            .join(""),
    );
    line.setAttribute("stroke-width", 2 + 6 * lift + 30 * morph);
    line.setAttribute(
      "stroke",
      `rgb(${50 + 205 * fade},${34 + 130 * fade},${54 + 78 * fade})`,
    );
    dot.setAttribute("transform", `translate(256 ${surface(256) - 40.1})`);
    dot.firstChild.setAttribute("r", 36 + 4 * morph);
    dot.firstChild.setAttribute(
      "fill",
      `rgb(${237 + 18 * fade},${109 + 133 * fade},${73 + 162 * fade})`,
    );
    background.setAttribute("opacity", fade);
    if (t < 12.85) frame = requestAnimationFrame(draw);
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
  const [run, replay] = useState(0);
  useEffect(() => {
    if (visible && !reduced)
      return play(line.current, ball.current, bg.current);
  }, [visible, reduced, run]);
  return (
    <section className="wrap direction">
      <div className="flex items-center justify-between gap-4">
        <h2>{cn ? "智能，也需要方向。" : "Intelligence needs direction."}</h2>
        {!reduced && (
          <button
            className="replay shrink-0"
            aria-label={cn ? "重播" : "Replay"}
            onClick={() => replay(run + 1)}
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
              ? "多个智能体沿曲线汇聚成一个圆点，曲线收拢成 R"
              : "Agent icons converge into one dot as the curve folds into an R"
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
            d={reduced ? track : "M-410 425H922"}
            stroke={reduced ? "#ffa484" : "#322236"}
            strokeWidth={reduced ? 38 : 2}
            fill="none"
            strokeLinejoin="round"
          />
          <g opacity="0" aria-hidden="true">
            {agents.map((src) => (
              <g key={src}>
                <circle r="53" stroke="#c6c2b9" strokeWidth="3" fill="white" />
                <image x="-34" y="-34" width="68" height="68" href={src} />
              </g>
            ))}
          </g>
          <g
            opacity={reduced ? 1 : 0}
            ref={ball}
            transform={reduced ? "translate(256 217)" : "translate(-275 118)"}
          >
            <circle r="40" fill="#fff2eb" />
          </g>
        </svg>
      </div>
    </section>
  );
}
