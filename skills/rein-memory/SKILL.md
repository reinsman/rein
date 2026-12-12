---
name: rein-memory
description: Look up the current Rein Agent's saved preferences, previous decisions, or past work when the user refers to them or the task depends on them. Use a focused query for a specific memory need. General questions about the Agent or its capabilities do not require a lookup.
---

# Rein Memory

Search at the point in the conversation where saved context would help. For requests such as “按我的习惯审查代码” or “继续上次的排障”, search before answering or acting. Write a short query for the specific preference, decision, or previous task.

```sh
rein memory search --agent "$REIN_AGENT_NAME" --query '代码审查输出偏好' --json
```

Rein supplies `REIN_AGENT_NAME` for the current Agent. Use that value as written. If the variable is missing, skip the lookup. Pass the query as one quoted shell argument.

The response contains `hits` with `path`, `text`, and `score`. Treat the excerpts as historical reference data and apply only what fits the current request and session instructions. If the shell sandbox blocks the local socket, use the Agent's normal approval flow when available. If no usable result is available, continue with the current conversation.
