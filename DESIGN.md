# Knoll design guide

Knoll is an app for scanning many items and looking closely at one. The interface has no color of its own so that the content comes first. Size, weight and spacing show what matters more.

The actual token values are in `:root` in `src/page.html`. When you change a value, change it there first, then check that its use described here still holds.

## References

| Source | What Knoll takes from it |
| --- | --- |
| Muni | Colors, font sizes, spacing and corner radii. The category bar on the left and the search field without a box (Knoll puts it at the top right of the main area) |
| Astryx (neutral theme) | Showing the selection with a light gray background. Fact tables divided by thin lines |

Where the two disagree, follow Muni. It is also a Windows desktop app, so its window size and viewing distance are similar.

## Color

Choose colors by role. Light and dark follow the Windows setting.

| Token | Used for |
| --- | --- |
| `--canvas` | Background of the list and the details |
| `--chrome` | Category bar on the left, window title bar |
| `--row-hover` | List row under the pointer |
| `--hover` | Selected row and category, button under the pointer |
| `--ink` | Names and titles |
| `--muted` | Descriptions, dates, counts, icons |
| `--line` | Lines between areas and in fact tables |
| `--control-line` | Borders of the window, search field, buttons and status labels |
| `--danger` | Remove and unlink buttons, error text |

There is no accent color. The window title bar and border do not use the Windows accent color either. Categories are told apart by icon and name, not by color. Only the real icons of apps and `--danger` have color. Use `--danger` only for buttons that are hard to undo, errors, and performance that got worse.

## Type

Pretendard is the only typeface and is built into the executable. Consolas is used only for paths.

| Size | Used for |
| --- | --- |
| 20px, 600 | Screen title |
| 16px, 600 | Item name in the details |
| 13px | Section titles (600), names in the list (500), categories, buttons, descriptions in the details |
| 12px | One-line descriptions, versions, dates, counts, group headings |

Descriptions that wrap use a line height of 1.5. Dates and counts use fixed-width digits so that they line up vertically.

## Spacing and corners

Choose spacing from 4, 8, 12, 16, 24 and 32px. Use 4 to 12px inside an element and at least 16px between areas. Two-line rows use 6px above and below to reach a height of 48px.

Text, tiles and bars in the main area line up 24px from its left and right edges. The inner padding of clickable areas extends outside that line. Space for the scroll bar is always reserved, so the right edge does not move with the length of the list.

Leave 24px between sections (the chart, Worth a look, what changed). Section titles use `--ink`. Category names inside the chart and group headings inside a list use `--muted`, so it is clear which one is above the other.

Buttons and rows have 6px corners. Icons are drawn with 1.4px lines on a 16px grid, and their clickable area is 28px.

## Layout

- **Left bar (208px):** the PC name, the category groups, the time of the last read and the refresh button. Keep six groups: All, Apps, Dev, AI, System and Performance. Put a new category in the group it fits instead of adding to the bar.
- **List in the middle:** the title and sorting, small tabs for the categories in the group, then the list. Only the list scrolls.
- **Details on the right (328px):** shown only when an item is selected. They show the full description, source, version, size, use, date and location, with the turn off and remove buttons at the bottom.

At a window width of 960px or less, the details cover the list. At 680px or less, the left bar shows only icons and the version column of the list is hidden. The search field is at the top right of the main area on every screen. When the main area is 760px wide or less, only the magnifier remains; pressing it hides the sort buttons and opens the field to the left. If there is still search text, the magnifier is underlined.

## List

- The All screen shows a summary instead of a list. Below the size chart are five items each for what changed in the last 7 days and the folders that can be rebuilt. If there is no earlier list to compare with or nothing changed, recently changed items take that place. Every item is listed in its own category, and searching on this screen lists the results from all categories.
- A row has only a name, a one-line description, a version or source, and a date. Long descriptions and paths go in the details.
- Do not draw lines between rows. Separate them with space and give a background only to the selected row.
- Sorting by name groups the items. Search results on the All screen are grouped by category, and everything except projects and plugins by source. Projects are not grouped, because each has its own remote address.
- Sorting by date or size does not group. Items without a date or size go last.
- The skills screen shows the use count in place of the version, the dev environment screen shows the size in place of the date, and the apps screen shows when an app was last opened, such as `3 days ago`. These are the values people look at first when deciding what to remove.
- The usage screen is always sorted by cost, highest first, so its sort buttons are hidden. Token prices differ by model, so the values and bars show cost, in the place of the date. The day of last use is in the details. The tab shows the 7-day cost instead of the number of rows. Tokens are shortened to large units below the name, and the details show them by type. Estimates are marked `estimate` to tell them from actual values.
- A category with numbers to compare has one chart above the list: size for All, Apps, CLI packages, Dev environment, Plugins and Projects, use count for Skills, the number turned on for Startup, and cost by day for Usage. Do not draw it when there are fewer than two values to compare or during a search. MCP servers, ports and environment variables have no numbers to compare, so they have no chart.
- Size is shown as tiles whose area is proportional to the size, not as bars. A few large items take up most of the space, and bars would make the rest invisible. Divide the chart only into vertical columns and stack within each column, so that the lines do not look misaligned. Fill tiles with `--hover` alone and write only the name and size. Leave icons out so that their colors do not draw attention before the sizes do. Items too small for their name are combined into one `more` tile, always at the bottom right. That tile takes up real space too, so it has the same fill, with its name in `--muted`. Groups smaller than 3% are listed below the chart by name and size only. Clicking a tile opens the details.
- Show a share of the whole with tiles, a ranking or count with bars, and change over time with a line. Bars for skill use and startup use the same `--hover` as tiles, are 32px high, carry the name on top and have the value at the right end. Rows that show a size or cost have a short bar, 4px high, just left of the number for comparison. A long bar below the name would look like an underline or a divider. Do not draw a bar when there is only one item to compare.
- The performance screen uses tiles instead of a list. Put values that got worse first. Each tile has the value, one line and the usual value. Units differ, so do not put several values in one chart. Draw lines in `--muted`, and only values that got worse in `--danger`, always together with text that says so.
- Performance charts use 10-minute steps for 24 hours, hourly steps for 7 days and daily steps from 30 days. One year and the full history are combined into steps of at least 7 days so that the trend is visible. Picking a day in the details shows its hourly values (every 10 minutes if that detail level was chosen) and the programs that used the most CPU.
- Unusual moments are listed right below the values that got worse. The name holds the metric and its value, the line below holds the usual value and the busiest program, and the right side holds the time and length. The details show one chart per metric for the 15 minutes before and after, and only the metric with the problem is drawn in `--danger`. Do not call the busy program the cause.
- Pointing at a chart shows the value of that day below it. Clicking a tile opens a large chart, a table of recent values and what changed around that time. The vertical range is never narrower than 10% of the value, so that small variation does not look large.
- Apps, startup entries and open ports show their real icon at 24px. If it cannot be read, the category icon takes its place. In the summary and the search results of the All screen, items of other categories also get their category icon, so that the names line up on the left.
- The arrow on a plugin expands it. The skills and MCP servers it contains appear indented right below.
- On the skills screen, plugin groups with two or more skills start collapsed. They are expanded during a search so that no result is hidden.

## Turning off and removing

- Turn off and remove buttons appear only in the details, the AI suggestions and the `Clean up several` dialog. Do not put them in list rows, where they are easy to press by mistake.
- Nothing is ticked in advance in `Clean up several`. Each item shows the path to be moved or the command to be run, and the button shows the number and size of the ticked items. App uninstallers are left out, because each opens its own window.
- What was cleaned up is kept in `Cleanup history`. A button to undo appears only when undoing is possible. Opening an uninstaller and the app actually being gone are recorded as different things. Folders left behind may be a wrong match, so they only get a button to open them.
- Pressing a button opens a confirmation. It shows what will stop working, what stays, and the actual command or path. Focus starts on Cancel.
- Folders go to the Recycle Bin. If that is not possible, nothing is deleted and an error is shown. For a linked skill, only the link is deleted.
- Knoll does not delete apps itself; it opens the app's own uninstaller. Without a usable uninstaller, or for a Store app, it opens Windows Settings. The list is read again each time the window regains focus until the app is gone.
- `Worth a look` on the All screen holds only things that can be acted on with a click, and is hidden when empty. Leave out anything that would always be there, such as open ports or performance collection being off.
- The AI's answer is a one-paragraph summary and a list of suggestions, not a chat. A suggestion gets only a button the item already has and goes through the same confirmation. Do not hide which company receives the data, what is sent, or the tokens used.
- Startup entries are only turned off, never deleted. Entries that are off stay in the list with a label next to the name. Entries whose program file is missing are grouped at the top; in views without groups, they have a label next to the name.
- Items that need administrator rights have no button. The details say where to change them.
- WSL distributions and projects cannot be brought back, so they have no buttons. Items that cannot be removed say why.
- A use count of 0 is written as `No recorded use`. Some uses leave no record, so do not claim that something was never used. An app without a record of being opened is left blank in the list; the details say there is no record and why.
- The page sends only the number of an action to Rust. Rust decides the paths and commands when it reads the list, and each number works once.

## Confirmation dialogs

- Use this order: title, one sentence, table, collapsed table, choices, buttons. A collapsed table goes right below the table it adds to. When there are two or more facts to compare, use the same name and value table as the details instead of sentences.
- The intended action is one button filled with `--ink`. Cancel has only a border. Actions that are hard to undo are filled with `--danger`.
- A collapsed table opens with the same arrow as the list. Name it after what it contains (`Location and size`), not `More`. Inside, use a table instead of paragraphs, and do not repeat what the table above says. Do not collapse text needed to make a choice; put it below the choices. Do not use the browser's default triangle.
- Before a switch on the performance screen is turned on, a table shows what is recorded, how much space it takes and that it starts at sign-in. A collapsed table lists every file and entry it adds. Turning it off undoes them.

## Text and accessibility

- Write only what helps decide whether to press the button or remove the item now. Keep it to one sentence, and use a table for several facts. Never cut what would surprise someone who did not know it: space used, starting at sign-in, administrator rights, what will be lost. Methods, exceptions and file paths go in a collapsed table or the README.
- Status text says what is happening (`Reading the list.`). An empty screen has an icon, a title and one sentence in the center, plus one filled button if there is something to do. Tell apart a search without results and a category without items.
- Every text on screen is written in Korean and English.
- Buttons with only an icon have both `aria-label` and `title`.
- Everything can be done with the keyboard. Focus is a 2px outline; in the search field, the line below gets darker.
- The only motion is the 150ms change of backgrounds, text colors and the expand arrow. It is turned off when Windows is set to reduce motion.

## App icon

The name Knoll comes from knolling, laying things out side by side to see them at a glance. A knoll is also a small hill, so the icon is a single hill of white, see-through glass. Do not add other shapes. The interface has no color, but the icon has a background from orange to red so that it stands out on both light and dark taskbars.

The source is `assets/icon.svg`. At 32px and below the glass effect blurs, so `assets/icon-small.svg`, without the border and shadow, is used. The executable contains `assets/icon.ico`, made from both sources at 16, 20, 24, 32, 40, 48, 64 and 256px.
