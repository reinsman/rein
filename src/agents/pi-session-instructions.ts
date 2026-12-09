export default function (pi) {
  const instructions = JSON.parse(process.env.REIN_PI_SESSION_INSTRUCTIONS ?? '""');
  delete process.env.REIN_PI_SESSION_INSTRUCTIONS;
  if (!instructions) return;

  // Explicit --append-system-prompt replaces Pi's discovered APPEND_SYSTEM.md.
  pi.on("before_agent_start", (event) => {
    if (event.systemPromptOptions?.sections) {
      event.systemPromptOptions.sections.rein_session_instructions = instructions;
      return;
    }
    return { systemPrompt: `${event.systemPrompt}\n\n${instructions}` };
  });
}
