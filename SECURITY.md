# Security

[한국어](SECURITY.ko.md)

Please do not describe a vulnerability in a public issue. Report it on GitHub under **Security > Report a vulnerability**.

## What Knoll protects

- The Knoll window and the collector run with normal rights only. Administrator rights are used once, when you press `Turn on SSD and boot records` and approve the Windows prompt. An uninstaller opened from an app's details is a separate program that may ask for administrator rights itself; Knoll runs the command that the app registered in Windows.
- The scheduled task that runs as SYSTEM runs a single script in `C:\Program Files\Knoll` and writes results only to that folder. It does not read files that normal rights can change.
- The interface shows only what is built into the executable and does not navigate to outside addresses. It sends only action numbers and fixed names; Rust decides paths and commands.
- DLLs used by Knoll and Windows commands such as `reg` and `powershell` are loaded only from System32. Files of the same name placed next to the executable are not used. WebView2 uses the DLLs in its own install folder.
- Knoll's own code sends nothing over the network. WebView2, which draws the interface, may contact Microsoft for updates and similar purposes. External tools that a remove button runs, such as `npm`, may use the network themselves.
- `Ask AI` sends the list, or one performance record, through the Claude Code or Codex you installed, only when you press `Send`. The tool runs with its tools turned off, and Rust accepts only item numbers on the list and actions those items already have, so text hidden in an app description cannot make Knoll remove anything. Suggestions can still be wrong.
- Several items are cleaned up only through the same one-time numbers. App uninstallers are refused when more than one item is sent. Folders that may be left by a removed app are only shown and opened.
- Values of environment variables (except PATH) and command arguments are neither shown nor saved.

## What Knoll cannot prevent

Malware already running under the same user account can change the collector file and the history.
