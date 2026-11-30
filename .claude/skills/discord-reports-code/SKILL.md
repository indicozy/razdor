---
name: discord-reports-code
description: "discord-reports MCP tools as Python (reports_status, reports_fetch_recent, reports_get_message, reports_reporters). Use when you need discord-reports data; write a script instead of calling tools one by one."
---

# discord-reports code mode

Call the discord-reports MCP server from one short Python script, not one tool call per turn.
Filter and aggregate in the script; print only what matters.

## Usage

    python3 -I - <<'EOF'
    import sys; sys.path.insert(0, "/home/indicozy/Documents/projects/razdor/.claude/skills/discord-reports-code"); import client
    res = client.reports_fetch_recent()
    print(len(res))
    EOF

## Tools (allowlisted, read-only)

- reports_status() - Check the setup: token present, which channel/thread is read, the cursor.
- reports_fetch_recent(limit?, channel?, before?, after?) - The newest messages regardless of the cursor, oldest first.
- reports_get_message(message_id, channel?) - One message by id or link (e.g. the one a report replies to), in the reports channel or any channel/thread the bot can see.
- reports_reporters(issues) - The Discord users recorded for these issues, with their <@id> mention text.

## Rules

- Filter and aggregate in the script; print at most about 40 lines.
- Never print secrets, tokens, env values or auth headers.
- Tools outside this list raise PermissionError before anything is sent.
- JSON text results come back as Python objects; other text comes back as str.
