import { useEffect, useMemo, useRef, useState } from "react";
import codex from "../console/public/providers/codex.svg?inline";
import antigravity from "../console/public/providers/antigravity.svg?inline";
import pi from "../console/public/providers/pi.svg?inline";
import deepseek from "./marks/deepseek-color.svg?inline";
import rawTimelineHtml from "./timeline.html?raw";

export function Timeline({ cn }) {
  const frameRef = useRef(null);
  const iframeRef = useRef(null);
  const visibleRef = useRef(false);
  const [height, setHeight] = useState(560);

  const srcDoc = useMemo(() => {
    const icons = {
      dev1: codex,
      dev2: antigravity,
      rev1: pi,
      ops1: deepseek,
    };
    return rawTimelineHtml.replace("__AGENT_ICONS__", JSON.stringify(icons));
  }, []);

  const syncVisibility = (visible) => {
    visibleRef.current = visible;
    iframeRef.current?.contentWindow?.postMessage(
      { type: "rein-timeline-visibility", visible },
      "*",
    );
  };

  const syncLang = (isCn) => {
    iframeRef.current?.contentWindow?.postMessage(
      { type: "rein-timeline-lang", cn: isCn },
      "*",
    );
  };

  useEffect(() => {
    syncLang(cn);
  }, [cn]);

  useEffect(() => {
    const onMessage = (e) => {
      if (e.source !== iframeRef.current?.contentWindow) return;
      if (e.data?.type === "rein-timeline-height" && typeof e.data.height === "number") {
        setHeight(Math.max(200, e.data.height));
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  useEffect(() => {
    const el = frameRef.current;
    if (!el) return;
    const observer = new IntersectionObserver(
      ([entry]) => syncVisibility(entry.isIntersecting),
      { threshold: 0.15 },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  return (
    <div ref={frameRef} className="timelineFrame">
      <iframe
        ref={iframeRef}
        title={cn ? "需求任务时间线" : "Task timeline"}
        srcDoc={srcDoc}
        onLoad={() => {
          syncLang(cn);
          syncVisibility(visibleRef.current);
        }}
        style={{ height: `${height}px` }}
        className="timelineIframe"
        scrolling="no"
      />
    </div>
  );
}
