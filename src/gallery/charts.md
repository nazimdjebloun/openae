```text
Requests / day (thousands)

140 ┤                                    ╭─╮
120 ┤                           ╭────────╯ ╰╮
100 ┤                  ╭────────╯            ╰╮
 80 ┤          ╭───────╯                      ╰─╮
 60 ┤     ╭────╯                                ╰╮
 40 ┤ ╭───╯                                      ╰
 20 ┤─╯
  0 ┼─────┬──────┬──────┬──────┬──────┬──────┬─────
     Mon    Tue    Wed    Thu    Fri    Sat    Sun
```

```text
Traffic by region

North America  ██████████████████████ 42%
Europe         ████████████████       31%
Asia           ██████████             19%
Other          ████                    8%
```

```text
Builds per week

 30 ┤     ██
 20 ┤     ██  ██
 10 ┤ ██  ██  ██
  0 └────────────
      W1  W2  W3
```

```text
Activity

        00   04   08   12   16   20
Mon     ░    ░    ▒    █    █    ▓
Tue     ░    ░    ▓    █    █    ▓
Wed     ░    ▒    ▓    █    ▓    ▒

legend:  ░ low   ▒ med   ▓ high   █ peak
```

```text
Quality score

[█████████████████░░░]  85 / 100
```

```text
Tokens/sec        ▅▆▇█▇▆▅▄▅▆▇█
Error rate (%)    ▁▁▂▁▁▁▂▁▁▁▁▁
```

```text
┌──────┐     ┌───────┐
│ Chat │ ──► │ Agent │
└──────┘     └───────┘
```

| Metric       | Q3 2026 | Q4 2026 | Change |
| ------------ | ------: | ------: | -----: |
| Requests     |   1.2 B |   1.8 B | +50.0% |
| Active users |   4.1 M |   5.6 M | +36.6% |
| Error rate   |   0.42% |   0.31% | −26.2% |

| Commit | What's in it | Why it is needed | Files |
| --- | --- | --- | ---: |
| `feat(chat): paste pictures and files into a message` | Ctrl+V attaches them, and pasted pictures are kept while a chat or a draft uses them | Dragging every screenshot in from a folder takes too long | 10 |
| `fix(chat): keep background tasks on one line` | The strip above the composer and the rows in the chat | A command with line breaks ran out of its row | 5 |
