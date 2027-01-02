import { useRef, useState } from "react";
import { motion, useScroll, useTransform } from "motion/react";
import {
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  Blocks,
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  CirclePause,
  Code,
  Ellipsis,
  Flag,
  GripVertical,
  ListFilter,
  ListTodo,
  Moon,
  PanelLeft,
  Plus,
  Reply,
  Search,
  Settings,
  Users,
  Workflow,
} from "lucide-react";
import annie from "../console/public/providers/antigravity.svg?inline";
import chris from "../console/public/providers/codex.svg?inline";
import peter from "../console/public/providers/pi.svg?inline";
import github from "../console/public/icons/connector-github.svg?inline";
import ones from "../console/public/icons/connector-ones.png?inline";

const themes = [
  ["ram", "羊羊得意", "Year of the Goat"],
  ["paper", "宣纸朱砂", "Vermilion"],
  ["rein", "Rein 默认", "Rein"],
  ["classic", "经典黑白", "Classic"],
];
const members = [
  ["Annie", annie, ["Coding"]],
  ["Chris", chris, ["主 Agent", "Review"]],
  ["Peter", peter, ["Coding"]],
];
const tasks = [
  "制作 Agent Inbox HTML Demo",
  "@Peter 创建个测试任务",
  "执行 Agent Inbox HTML Demo",
  "交付 A · 极简清单",
  "交付 B · 状态优先",
  "交付 C · 可展开步骤",
  "交付 D · 一行摘要并复核",
];

function Sidebar() {
  return (
    <div className="wp-side">
      <div className="wp-line wp-logo">
        <svg viewBox="0 0 512 512">
          <path
            fill="none"
            stroke="var(--brand)"
            strokeWidth="38"
            d="M148 422V217 A108 108 0 1 1 286.24 320.68 A42 42 0 0 0 298 403H383"
          />
          <circle cx="256" cy="217" r="40" fill="var(--dot)" />
        </svg>
        Rein <Search className="ml-auto" />
      </div>
      <div className="wp-line wp-label">
        项目 <Plus className="ml-auto" />
      </div>
      <div className="wp-line">
        <ChevronDown />
        <Blocks /> 神器的魔法
      </div>
      <div className="wp-line wp-label wp-requirement">
        需求 <Plus className="ml-auto" />
      </div>
      <div className="wp-line wp-active">
        <Flag /> inboxxxx
      </div>
      <div className="wp-line wp-spec">
        <Workflow /> todo任务卡片
      </div>
      <div className="wp-line wp-label mt-auto">
        <ChevronDown />
        连接 <Plus className="ml-auto" />
      </div>
      <div className="wp-line">
        <img className="wp-monotone" src={github} alt="" /> GitHub
      </div>
      <div className="wp-line">
        <img src={ones} alt="" /> ONES
      </div>
      <div className="wp-line wp-label wp-rule">
        <ChevronDown />
        Agents <Plus className="ml-auto" />
      </div>
      {members.map(([name, src, roles]) => (
        <div className="wp-line wp-agent" key={name}>
          <img
            className={src === chris ? "wp-monotone" : undefined}
            src={src}
            alt=""
          />
          <i />
          <div>
            {name}
            <div>
              {roles.map((role) => (
                <small key={role}>{role}</small>
              ))}
            </div>
          </div>
        </div>
      ))}
      <div className="wp-line wp-rule wp-account">
        <span className="wp-avatar">H</span>
        <div>
          Haibin
          <br />
          <small>本机用户</small>
        </div>
        <Moon className="ml-auto opacity-60" />
      </div>
    </div>
  );
}

function Exchange({ index, prompt, children }) {
  const [name, src] = members[index];
  const date = "2026年12月30日 " + (index ? "00:32" : "00:31");
  return (
    <>
      <div className="wp-own">
        <div className="wp-line">
          <small>{date}</small>
          <b>Haibin</b>
          <span className="wp-avatar">H</span>
        </div>
        <div className="wp-line wp-bubble">
          <span>
            <Bot />
            {name}
          </span>
          {prompt}
        </div>
      </div>
      <div className="wp-response">
        <div className="wp-line">
          <img src={src} alt="" />
          <b>{name}</b>
          {index !== 0 && (
            <small className="wp-tag">
              yicloud/deepseek-flash-latest · high
            </small>
          )}
          <small>{date}</small>
        </div>
        <div className="wp-line wp-quote">
          <Reply />
          Haibin @{name} {prompt}
        </div>
        <div className="wp-line wp-time">
          用时 {index ? 2 : 13}秒 <ChevronRight />
        </div>
        {children}
      </div>
    </>
  );
}

function Chat() {
  return (
    <div className="wp-chat">
      <div className="wp-line wp-heading">
        <Users />
        <div>
          inboxxxx<small>群聊</small>
        </div>
        <Settings className="ml-auto" />
      </div>
      <div className="wp-meta">
        <div className="wp-line">
          {members.map(([name, src]) => (
            <span className="wp-line" key={name}>
              <img src={src} alt="" />
              {name}
            </span>
          ))}
        </div>
        神器的魔法 / inboxxxx
      </div>
      <div className="wp-log">
        <Exchange index={0} prompt="接着说">
          <p>哈哈，那我就顺着新年这个由头接着唠两句～</p>
          <p>
            新的一年马上就到了，希望咱们「神器的魔法」这个项目越做越顺，「inboxxxx」也能一路丝滑落地。如果接下来有具体想聊的方案、需要核对的进度，或者单纯想测测我在群里响应稳不稳，我都在这儿接着聊！你这边有想先展开的方向吗？
          </p>
        </Exchange>
        <Exchange index={2} prompt="该你说">
          <p>新年快乐！🎉 我是 Peter，来交发言了。</p>
          <p>
            回顾这一年在「神器的魔法」小组里的工作：我们从零做出了「Agent
            Inbox」HTML Demo，之后又陆续完成了 A、B、C、D
            四个交付版本——从共用基础与样例顺序，到状态优先、可展开步骤，再到一行摘要并复核四页，每一版都站在前一版的肩膀上打磨。中间还经历了工作目录配置的小插曲，最终也顺利解决了。
          </p>
          <p>感谢 Chris 的协调与复核、Annie 的协作，也谢谢用户的信任与耐心。</p>
          <p>
            新的一年，祝各位身体健康、工作顺利、灵感不断！愿我们继续在「神器的魔法」里，把魔法一点点变成现实。
            <span className="whitespace-nowrap">新年快乐！</span>
          </p>
        </Exchange>
      </div>
      <div className="wp-compose">
        发送消息，@ 成员、任务或 Spec...
        <div className="wp-line">
          <Plus />
          <span className="ml-auto">Chris</span>
          <ArrowUp />
        </div>
      </div>
      <GripVertical className="wp-grip" />
    </div>
  );
}

function Card({ title, index }) {
  const waiting = index === undefined;
  return (
    <div className="wp-card">
      <div className="wp-line">
        <Code />
        <span className="truncate">{title}</span>
        {waiting ? (
          <CirclePause color="#ae6900" className="ml-auto" />
        ) : (
          index === 0 && <Ellipsis />
        )}
      </div>
      <div className="wp-line">
        <img src={index === 2 ? annie : peter} alt="" />
        {index === 2 ? "Annie" : "Peter"} ·{" "}
        {waiting ? "昨天 00:20" : Math.max(7, 9 - index) + "天前"}
        {index === 0 && <ChevronDown className="ml-auto" />}
      </div>
    </div>
  );
}

function Board() {
  return (
    <div className="wp-board">
      <div className="wp-line wp-heading">
        <ListTodo color="#0866ff" />
        Todo
        <ListFilter className="ml-auto" />
        <Settings />
      </div>
      <div className="wp-columns">
        <div>
          <div className="wp-line">
            <i />
            待开始 <small>1</small>
          </div>
          <Card title="测试任务A" />
        </div>
        <div>
          <div className="wp-line">
            <i />
            进行中 <small>0</small>
          </div>
          <small className="block text-center mt-[2em]">暂无任务</small>
        </div>
        <div>
          <div className="wp-line">
            <Check color="#08a56d" />
            已完成 <small>7</small>
          </div>
          {tasks.map((title, index) => (
            <Card key={title} title={title} index={index} />
          ))}
        </div>
      </div>
    </div>
  );
}

export default function WorkspacePreview({ cn }) {
  const [theme, setTheme] = useState("ram");
  const frame = useRef(null);
  const { scrollYProgress } = useScroll({
    target: frame,
    offset: ["center 70%", "center 30%"],
  });
  const veil = useTransform(scrollYProgress, [0, 0.35, 0.65, 1], [1, 0, 0, 1]);
  return (
    <div className="stage">
      <div
        className="wp-themes"
        role="group"
        aria-label={cn ? "预览主题" : "Preview theme"}
      >
        {themes.map(([id, zh, en]) => (
          <button
            key={id}
            data-skin={id}
            aria-pressed={theme === id}
            onClick={() => setTheme(id)}
          >
            <span />
            {cn ? zh : en}
          </button>
        ))}
      </div>
      <div
        ref={frame}
        className="wp-frame shot"
        data-skin={theme}
        role="img"
        aria-label={
          cn
            ? "Rein 工作台，智能体群聊与 Todo 看板"
            : "Rein workspace with agent group chat and Todo board"
        }
      >
        <div className="wp-window" lang="zh-CN">
          <div className="wp-line wp-bar">
            <i />
            <i />
            <i />
            <PanelLeft />
            <ArrowLeft />
            <ArrowRight className="opacity-30" />
            神器的魔法 <span>/</span> inboxxxx
          </div>
          <Sidebar />
          <Chat />
          <Board />
        </div>
        <motion.span
          className="shotVeil"
          aria-hidden="true"
          style={{ opacity: veil }}
        />
      </div>
    </div>
  );
}
