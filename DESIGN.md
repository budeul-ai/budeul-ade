<a href="README.md"><img src="src/dashboard/ade.svg" alt="budeul ADE home" width="36" height="36"></a>

# budeul ADE operator view

Start from the operator's question. What is this agent doing, what changed, and what evidence supports the result? The output stays visible while the operator inspects a diff or reads a test log. Metadata belongs in Details.

## Visual language

The [ADE mark](src/dashboard/ade.svg) uses a dark forest tile and pale code brackets to distinguish it from the [white Browser tile](https://github.com/budeul-ai/budeul-browser/blob/main/packaging/desktop/icon.svg). The green leaf doubles as the slash in the code symbol and ties the two products together.

The toolbar and documentation use the SVG directly. After changing it, run `scripts/build-icons.sh` to regenerate the desktop PNG and ICNS and the small PNG shared by browser tabs and MCP clients. The macOS packaging step runs `scripts/build-icons.sh --check` and verifies the icon inside the app.

Capture the [repository preview](docs/images/social-preview.html) at 1280 × 640 and upload the [PNG](docs/images/social-preview.png) under the repository's **Settings → Social preview**. For the README screenshot, use the [offline demo](README.md#inspect-a-run-locally) to keep private sessions out of the image.

The [Browser palette](https://github.com/budeul-ai/budeul-browser/blob/main/packaging/desktop/app/shell.css) and [Navigator type and surface choices](https://github.com/budeul-ai/agent-navigator-web/blob/main/src/index.css) guide both themes.

| Role | Dark | Light |
| --- | --- | --- |
| Document | `#141619` | `#ffffff` |
| Session rail | `#101215` | `#f6f9f7` |
| Primary type | `#eef0f3` | `#15241f` |
| Accent | `#79e5be` | `#096f50` |
| Selection | `#203b33` | `#dcefe7` |

Use system sans with Pretendard when available. Set messages at 14 px with generous line height, controls at 12–13 px, and code in a 12 px system monospace. Give code and prose independent scrolling when needed. Use text, symbols and line prefixes alongside color.

## Layout and behavior

- Keep a session rail, a central transcript and a resizable inspection pane. Group controls in narrow toolbars with separators. Avoid a summary grid above the conversation.
- Keep the selected turn consistent across Output, Changes, Tests and Details. Preserve the operator's place during a live update. Use the same underlying data on mobile, with a collapsible rail below 1121 px and a single visible pane below 821 px.
- Separate provider progress, tool requests, final answers and independently collected evidence. Treat model text as untrusted. Never render raw HTML or fetch remote images, links, scripts, fonts or avatars.
- Keep the page usable as a private local file. A live view may read only its operator-generated companion files. Static exports have no execution controls. The Tauri app uses a native IPC bridge. The optional browser console uses a separate UI credential. Both use the same composer and operator policy. Keep run, queue, withdraw and cancellation states distinct. The host can still operate through MCP without opening a browser.
- Test ordinary, empty, active, cancelled, failed, withheld and quarantined states. Use `python3 scripts/test-dashboard.py` for the optional browser checks.

## References

The [awesome-design-md collection](https://github.com/VoltAgent/awesome-design-md) links to the [Linear](https://getdesign.md/linear.app/design-md) and [Warp](https://getdesign.md/warp/design-md) analyses. Their relevant patterns here are restrained surface contrast and grouped terminal output. Orca's [activity feed](https://orca.dev/docs/activity) and [session restore model](https://orca.dev/docs/model/session-restore) informed the separation of navigation, visible output and process ownership. In ADE, the supervisor and SQLite retain execution state even when no operator view is open.
