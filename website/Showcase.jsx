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
export function Terminal() {
  const [tab, setTab] = useState("Agents");
  const [notice, setNotice] = useState("Copy");
  const [hint, ...commands] = examples[tab];
  const lines = commands.map((c) => "./rein.sh " + c);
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
            key={key}
            aria-pressed={key === tab}
            onClick={() => {
              setTab(key);
              setNotice("Copy");
            }}
          >
            {key}
          </button>
        ))}
      </div>
      <div className="shell">
        <div className="flex justify-between border-b border-white/15 pb-4">
          <span>rein / CLI</span>
          <button onClick={copy} aria-live="polite">
            {notice}
          </button>
        </div>
        <div aria-live="polite">
          <p>{hint}</p>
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
export function Direction() {
  const ref = useRef(null);
  const visible = useInView(ref, { once: true, amount: 0.5 });
  const reduced = useReducedMotion();
  const [run, replay] = useState(0);
  return (
    <section ref={ref} className="wrap panel">
      <div>
        <h2>Intelligence needs direction.</h2>
        {!reduced && (
          <button className="more mt-6" onClick={() => replay(run + 1)}>
            Replay motion ↻
          </button>
        )}
      </div>
      <div className="drawing">
        <svg
          key={run}
          viewBox="0 0 512 512"
          role="img"
          aria-label="An agent follows the Rein stroke and settles inside the R"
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
            d={track}
            stroke="#FFA484"
            fill="none"
            strokeWidth="38"
            initial={{ pathLength: reduced ? 1 : 0 }}
            animate={{ pathLength: visible || reduced ? 1 : 0 }}
            transition={{ duration: reduced ? 0 : 2.6, ease: "easeInOut" }}
          />
          {reduced ? (
            <circle cx="256" cy="217" r="40" fill="#fff2eb" />
          ) : (
            <motion.circle
              r="40"
              fill="#fff2eb"
              style={{
                offsetPath: 'path("' + track + '")',
                offsetRotate: "0deg",
              }}
              initial={{ offsetDistance: "0%", x: 0, y: 0 }}
              animate={
                visible ? { offsetDistance: "100%", x: -127, y: -186 } : {}
              }
              transition={{
                offsetDistance: { duration: 2.6, ease: "easeInOut" },
                x: { delay: 2.6, duration: 0.85, ease: "easeOut" },
                y: { delay: 2.6, duration: 0.85, ease: "easeInOut" },
              }}
            />
          )}
        </svg>
      </div>
    </section>
  );
}
