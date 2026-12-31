# Roadmap

Written on 2026-12-30 and last updated on 2026-12-31. It reflects judgment formed while building Knoll, not market research, and will change after user testing.

## Goal

Give a trustworthy answer to "Can I delete this?" Many apps already list installed programs or free up space. Knoll shows apps, dev folders and AI tools in one place and lets you check the evidence before cleaning up.

## Done

These six were added on 2026-12-30.

- When each app was last opened, and sorting by `Least used`
- Cleanup history and undo
- What changed compared with 7 days ago
- Cleaning up several items at once
- Showing folders left by removed apps
- Asking AI why the PC got slower

## Order

### 1. Testing with 3 to 5 people

The maintainer runs these tests in person. Let people use Knoll without an explanation, then ask:

- What did you press first?
- What did you remove, and what did you check before removing it?
- What did you decide not to remove, and why?
- Would you open it again? If so, when?

This is also the first run on other PCs. If the window does not open or the list is empty, collect `%LOCALAPPDATA%\Knoll\knoll.log`.

### 2. Changes based on the answers

Cut back screens nobody uses, and add evidence where people hesitated.

### 3. Release

- Knoll was made public on GitHub on 2026-12-31, and 0.2.0 was released without a signature.
- Sign the executable once people use it. Apply first to SignPath Foundation, which signs open source projects for free.
- Register with winget and decide how to announce new versions.

## Later

- Test more on macOS. It has been built and opened on one Mac, but removing items has not been tried. Last opened dates, undo and leftover folders work only on Windows.
- Tune the floors for unusual moments after about two weeks of performance history.
- Replace the `trash` library. Its author has said there will be no more security fixes.

## Not planned

- Registry cleaning and memory optimization: the benefit is uncertain and they can break a PC.
- A live task manager: good ones already exist.
- AI that deletes on its own: one wrong deletion is enough to lose trust.
