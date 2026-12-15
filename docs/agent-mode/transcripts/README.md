# Agent transcripts

Each file records one headless session of a coding agent with `sas-language-server --mcp`. The sessions ran on Windows 11 with `sas-language-server` 0.1.0 installed by `cargo install --path . --locked` on the PATH. The fixture folder held `macros.sas` and `main.sas` of section 7 of `../SPEC.md` and unmodified copies of `.mcp.json`, `.codex/config.toml` and `.agents/mcp_config.json` of this repository. The agent started the server through those files, and the server used the folder of the session as its root.

The prompt of every session is `prompt.txt`. The agent calls all 25 tools, reports the diagnostics of `main.sas`, renames the macro `Report` to `Summary` with `sas_rename`, applies the returned edits to both files and calls `sas_references` again. Home paths, the user name, session identifiers and the configuration of the machine are replaced or removed. The tool calls and results are unchanged.

| File | Agent | Command |
|---|---|---|
| `claude-code.jsonl` | Claude Code 2.1.339 | `claude -p "$(cat prompt.txt)" --output-format stream-json --verbose --strict-mcp-config --mcp-config .mcp.json --allowedTools "mcp__sas__*" Read Edit --permission-mode acceptEdits` |
| `codex.jsonl` | Codex CLI 0.174.0 | `codex exec --json --sandbox workspace-write -c 'mcp_servers.sas.default_tools_approval_mode="approve"' "$(cat prompt.txt)"` |
| `antigravity.jsonl` | Antigravity CLI 1.5.22 | `agy -p "$(cat prompt-antigravity.txt)" --output-format stream-json --mode accept-edits --settings '{"permissions":{"allow":["mcp(sas/*)"]}}'` |

Codex reads `.codex/config.toml` of a project only when the project is trusted, so its session ran in a fixture folder inside a trusted checkout of this repository. `codex mcp list` there shows the `sas` server of the project file.

Antigravity loads MCP tools lazily and the agent reads their schemas from files. In headless mode the agent first tried to read them with a shell command, which `agy -p` cannot approve. `prompt-antigravity.txt` is `prompt.txt` with one sentence that tells the agent to call the tools through `call_mcp_tool` and to read schemas with its file tool. Neither the server nor the configuration file differs from the other sessions.

Results.

| Agent | Tools called successfully | Calls | Tool errors | Rename applied |
|---|---|---|---|---|
| Claude Code | 25 | 26 | 0 | `Summary` in both files |
| Codex CLI | 25 | 26 | 0 | `Summary` in both files |
| Antigravity CLI | 25 | 29 | 3 | `Summary` in both files |

The three tool errors of the Antigravity session are calls with arguments of the wrong type, `"item": 1` for the call hierarchy tools and `"diagnostics": [1, 2]` for code actions. The server answers them with `Invalid arguments` as section 6 of the specification requires, and the agent repeated each call with the right arguments.

GitHub Copilot in VS Code has no headless mode. Its transcript needs a session in VS Code agent mode with the extension installed, the same prompt, and the chat exported.
