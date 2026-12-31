# Knoll

[한국어](README.ko.md)

Knoll is a Windows app that shows what is on your PC, what changed, and when it slowed down. One window lists installed apps, CLI packages, dev environments, AI skills, plugins, MCP servers, projects, startup entries, open ports, environment variables and the tokens your AI tools used. If you turn on performance collection, it keeps a record of how the PC performs, tells you when it gets slower, and shows what changed around then. You can turn off or remove items you do not need after seeing what will go. It is written in Rust and runs as a single executable.

## Use

[Download Knoll-Setup.exe](https://github.com/Jaeooo/knoll/releases/latest/download/Knoll-Setup.exe)

Knoll is not signed yet, so Windows may show "Windows protected your PC" the first time you run it. If you got the file from the [release page](https://github.com/Jaeooo/knoll/releases/latest), click `More info`, then `Run anyway`. To check the file against the SHA-256 on that page, run `Get-FileHash Knoll-Setup.exe` in PowerShell. Smart App Control in Windows 11, if it is on, may block Knoll.

Run `Knoll-Setup.exe` to install Knoll for your account and open it from the Start menu, or double-click `knoll.exe` to use it without installing. The window opens and reads the list. To read it again, press the refresh button at the bottom left or F5. Click an item to see its full description and location on the right. Ctrl+F searches, the up and down arrows move between items, and Esc closes the details.

Projects are searched up to 5 levels deep in your user folder. To search other drives or folders too, pass them as arguments.

```
knoll.exe D:\work E:\projects
```

The interface is Korean when the Windows display language is Korean, and English otherwise. Set the environment variable `KNOLL_LANG` to `ko` or `en` to choose one.

With `--json`, Knoll writes the list to standard output without opening a window. Send it to a file or a pipe, as in `knoll.exe --json > list.json`.

Uninstall Knoll from Windows Settings. This also turns off performance collection. Your history stays in `%LOCALAPPDATA%\Knoll`; delete that folder to remove it too.

## Turn off and remove

Press a button in an item's details and confirm to run it.

| Item | What happens |
| --- | --- |
| Claude plugins (user scope) | Turned off or removed with the `claude plugin` command. Data saved by the plugin is kept. |
| Skills you added | The folder goes to the Recycle Bin. For a linked skill, only the link is deleted. |
| npm, pnpm, bun, uv, pipx, cargo, Homebrew and Scoop packages, VS Code extensions | The uninstall command of that tool runs. |
| Virtual environments, node_modules, Rust target folders, dev tool caches | The folder goes to the Recycle Bin. |
| Desktop apps | The app's own uninstaller opens, as registered in Windows. Some uninstallers remove the app without asking again. |
| Store apps, and apps without a usable uninstaller | The installed apps page of Windows Settings opens. |
| Startup programs and scheduled tasks of your account | Turned on or off; the entry itself stays. Startup programs use the same setting as Task Manager. |

WSL distributions, runtimes, projects, services, open ports and environment variables are view only. So are startup programs that apply to all users, scheduled tasks created with administrator rights, and Store app startup; their details say where to change them. Use counts come from the skill history that Claude Code keeps on this PC. They do not include hooks, MCP servers or anything used in Codex.

The first screen starts with "Worth a look" when there is something to act on: performance that got worse, unusual moments of the last 7 days, startup entries whose file is missing, plugins whose skills were never used, apps not opened for over 90 days, and folders left by apps you removed in the last 7 days. Plugins with hooks or MCP servers are left out, because their use is not counted.

On Windows, the app list shows when each app was last opened. Knoll reads this from the launch record Windows keeps for the Start menu (UserAssist) and from Steam. Apps that start on their own or are opened by other apps leave no record, so "No record" does not mean unused.

`Clean up several` lists everything in the current view that can be removed or turned off, with its path or command. It runs only what you tick. Apps that need their own uninstaller are left out and are opened one at a time.

### Cleanup history

`Cleanup history` on the first screen lists what you cleaned up in Knoll, up to the last 500. On Windows, a folder moved to the Recycle Bin can be put back until you empty it, and a startup entry you turned off can be turned on again. An app counts as uninstalled only after it is gone from the list. If a folder with the same name as that app is still in a common data location, Knoll shows it and can open it, but does not delete it. Such a folder may belong to something else, so check inside first.

### What changed

Knoll saves the names and sizes on the list once a day and compares them with the list from about 7 days ago. The first screen shows new and removed apps, packages, plugins and startup entries, and anything that grew or shrank by 512 MB or more. Days when Knoll is not opened are not recorded.

## Ask AI

If Claude Code or Codex is installed and signed in, the first screen has an `Ask AI` button. Choose the tool, type a question or leave it empty, and Knoll sends the list to that tool. The answer is a short summary and up to 12 suggestions, each with the button that item already has. The AI only suggests; nothing is removed until you press the button and confirm.

- Sent: names, descriptions, versions, sizes, dates, last opened dates, which apps are running, use counts, and whether each performance value is worse than usual. You can read the full text before sending. Project names are left out unless you tick the box, but a name that also appears as an app, a running program or in a skill description is still sent.
- In the details of an unusual moment or a value that got worse, `Ask AI why` sends that record instead of the list: the values, the names of busy programs, and what changed around that time. The answer is a guess.
- Not sent: file paths, environment variables, the PC name and Git addresses.
- The tool runs without file access, commands, MCP servers or your settings, and leaves no session behind. Codex uses the model set in its `config.toml`; Claude Code uses its default.
- It counts toward your own subscription or API usage. The tokens used are shown under the answer.

## System items

The list is read from Windows each time.

- Startup shows startup programs, Store apps, scheduled tasks and services that start automatically. Scheduled tasks under `\Microsoft\` and `\SoftLanding\` and services in the Windows folder are left out. Each time the list is read, entries whose program file no longer exists are grouped as "Program file missing". Files on disconnected drives or network paths, or started through `cmd` or `rundll32`, are not checked.
- Open ports shows programs waiting for connections. Ports opened by Windows are left out. For dev servers, the location of the script is shown too.
- Environment variables shows names only. PATH is split by folder, with missing and duplicate folders marked.
- Caches are looked up only in the default locations of npm, pnpm, Yarn, Bun, uv, pip, Cargo, Go, Gradle, NuGet and Playwright.

## Usage

The usage view adds up the tokens actually used in the last 7 days and converts them to cost, by model and by project, from history kept on this PC. That history can be several GB, so it is read in the background when you start Knoll or refresh, and the last result is shown until the new one is ready. The view does not appear on a PC without such history.

- Claude Code is read from `~/.claude/projects` and Codex from `~/.codex/sessions`. Locations moved with `CLAUDE_CONFIG_DIR` and `CODEX_HOME` are followed.
- Cost is in US dollars, worked out for each call at the API list price of its model. It is not what a subscription charges you. It accounts for how long cache writes are kept, Claude's fast mode and the higher price of long prompts. It does not account for Codex's fast mode or web search fees.
- Prices are built into the app, as of December 30, 2026. Models without a known price show `No price` and are left out of the cost.
- Tokens that claude-mem used in the background are read separately from its database.
- Use on the web or on other PCs, and conversations whose history was deleted, are not included. The totals do not match how fast a subscription limit goes down.
- Description tokens in plugin details are the estimate given by `claude plugin details`.

## Performance

The performance view appears only on Windows. It is off at first. `Turn on collection` starts a collector without a window, which keeps running after you close Knoll and starts at sign-in.

| What is collected | When | Kept for |
| --- | --- | --- |
| CPU usage and clock, memory, disk response time, GPU temperature, names of the busiest programs | Every minute | 7 days; summaries (hourly unless you change it) and daily values stay |
| Speed tests: one core, all cores for 2 minutes, disk read and write | Once a day | Indefinitely |
| App crashes, unexpected shutdowns, Windows updates, stability score | Every 6 hours; the first run also imports what Windows has kept | Indefinitely |
| Changes in app and driver versions, startup entries, power mode and cache size | Once a day | Indefinitely |
| SSD temperature and life, boot time | Every hour; turned on separately | Indefinitely |

Hourly summaries keep the average, lowest, highest and worst 5% point of each value, along with the busiest programs of that hour. Pick a day in the details of a value to see it by hour. With the PC on all day, the history grows by about 10 MB a year; with the collector and one-minute values, the first year takes about 20 MB. `Detail`, chosen when you turn collection on and changeable later, sets how closely history older than 7 days is kept: every 10 minutes (about 55 MB a year), every hour (the default, about 10 MB) or every day (about 1 MB).

The speed test runs only when you have been away for more than 10 minutes, the CPU and GPU are idle, the PC is plugged in, and no app is full screen. Any input stops it and that result is discarded. Each test writes and deletes a 128 MB file, about 47 GB a year. `Test speed now` runs it right away.

Unusual moments are times when the PC did much worse than usual for a few minutes. Knoll takes the worst 1% point of each day and treats the median of the last 30 days as usual. A moment is recorded when a value is clearly worse than that, also passes a fixed floor, and stays there for at least 3 minutes. The floors are 20 ms disk response, 90% committed memory, 80°C GPU temperature and a 15% drop in clock under load. Trouble that returns within 15 minutes counts as one moment. One-minute values and busy programs from 15 minutes before and after are kept past the usual 7 days, up to 2 hours each and 10 a day. Learning takes 7 days with at least 60 minutes of use; Knoll then also checks the last 7 days it still has. `It was just slow` keeps a moment whatever the values are. Because values are one-minute averages, a freeze of a few seconds is not found on its own. Unusual moments do not trigger notifications.

A value counts as worse when its median over the last 7 days is worse than over the 30 days before and each of the last 3 days agrees. Windows then shows one notification. The threshold is 10% for speed tests and clock, 20% for most other values, and 10°C for temperatures. Crashes and errors count when there are at least 3 in a week and at least twice the usual number. Values are also compared with the first 2 weeks, so that slow decline is not missed. Judging needs about 10 days of history.

The changes shown next to a worse value are only close in time; they are not necessarily the cause. Knoll does not read CPU temperature, because that needs a separate kernel driver. Instead it compares the clock under load and the start and end of the 2-minute test.

`Turn on SSD and boot records` shows one Windows approval prompt and registers a script in `C:\Program Files\Knoll` as a scheduled task that runs as SYSTEM. The task only reads values and writes them to the same folder; the Knoll window and the collector read that file with normal rights. Turning either feature off deletes what it registered and installed and keeps the history. After turning collection off, `Delete history` moves the history to the Recycle Bin.

## Privacy

Knoll does not send the list anywhere unless you press `Send` in `Ask AI`, which passes it to Claude Code (Anthropic) or Codex (OpenAI). To show it at once the next time you open the window, it saves the last list in `%LOCALAPPDATA%\Knoll\list.json` and the last usage totals in `usage.json` next to it, with nothing beyond what is on screen. `done.json` holds the cleanup history, including the folder paths, and `seen.json` holds the daily names and sizes, which are dropped once they are no longer needed for the comparison. Only when performance collection is on does it write to `%LOCALAPPDATA%\Knoll\perf.db`. Programs are recorded by name only, without window titles, command arguments or file names. From conversation history it uses only the model, folder, time and token counts, not the content. For MCP servers and environment variables it reads names only (except PATH). For startup entries and ports it shows the path of the executable and script without the command arguments. Credentials in Git remote addresses are dropped. `%LOCALAPPDATA%\Knoll` also holds working files of WebView2, which draws the interface, and `knoll.log`, which is written after an unexpected error.

## License

[MIT](LICENSE). The Pretendard font is under the [SIL Open Font License](assets/PretendardVariable-LICENSE.txt). [SECURITY.md](SECURITY.md) explains how to report a vulnerability and what rights Knoll uses.

## Development

```
cargo test
cargo build --release
```

The result is `target/release/knoll.exe`. To make the installer `target/Knoll-Setup.exe`, run `makensis windows/knoll.nsi` with [NSIS](https://nsis.sourceforge.io) 3 after that. The window uses tao and the interface uses wry (WebView2 on Windows). The interface code is `src/page.html`, and its design rules are in [DESIGN.md](DESIGN.md) (Korean). Every text on screen is written in Korean and English side by side: `tr` and `trf!` in Rust, `L` and `data-en` in the page. The Pretendard font in `assets/` is built into the executable. 

### macOS

There is code for macOS 14.5 and later. It has been built and opened on one Mac (macOS 27, Apple silicon), where the lists, sizes and token usage worked. Removing items has not been tried on a Mac, so there is no Mac download yet. It covers apps, CLI packages, dev environments, projects, AI skills, plugins, MCP servers and token usage. Startup entries, open ports, environment variables, app icons and performance are Windows only. On a Mac, `sh mac/bundle.sh` produces `target/Knoll.app`.
