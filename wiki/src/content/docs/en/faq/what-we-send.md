---
title: What we send
sidebar:
  order: 5
---

This page says what Razdor sends to the server, why, and how long it is kept. The game works fully
without the server. Nothing is sent until you answer "Yes" in the window "Help Razdor?". There are two
exceptions: the daily ping and clicks on Thorny Times (see below).

## What is sent

**The daily ping** (always sent, no consent needed). It holds nothing about you:

- the Razdor version and the platform (Windows, Linux, macOS, Android, iOS).
- the game or mod: DT, Community Update, Evolution, or the mod's name.
- the interface language.
- a random install ID. It is made at the first start and is not tied to the device.

The server does not keep your IP address. It finds the country for the address once, in a DB-IP country table kept on the server, and stores only the country code, such as RU, or "unknown" if it cannot tell. The address is dropped at once and never written down.

**Downloads from the Razdor server** (razdor.indicozy.dev/hub/). The server keeps a log with one line per request: the time, the file's path, the status code, the bytes sent, the file's size and the country. The log has no address and no browser or program name. This is ordinary file serving, so no consent is needed.

**Everything else is sent only after "Yes".** You can switch it off in the settings at any time:

- **Crash reports.** The error text, the stack trace, the last 200 or so log lines, the version, the
  platform, the game or mod, the open screen and the settings. Folder paths in the log are replaced with
  `<home>` and `<dt>`, and save names are hidden. A save is sent only if you click "Send".
  If the game crashes at the system level, the report holds the crash code, the addresses in
  the program and the names of the system libraries involved instead of the error text. It also
  lists the background jobs that were running, such as music or the cloud. On Android, the report
  also holds the reason the system gave for closing the game, the system's description and how much
  memory the game used. On Windows, the report and the start of the log also say how much memory
  the computer has, how much is free and how much the game uses. If the game closes on Windows
  because memory ran out, the report says how much memory it asked for.
- **Battle records.** Each battle you fight: its start (armies, items, terrain, rules, experiments), every
  move by you and by the AI in order, and the result (the winner, the losses, the number of turns). Records
  are sent at most once an hour.
- **Play events.** The start and end of a session and its length, the screen size, the graphics preset, the
  start of a map, a campaign or a mod (its name and file hash, difficulty, AI strength, experiments),
  progress every 5 game days (the day, the hero's level, the army size), how a map ended (win, loss, or
  left), loading an older save, settings that differ from the defaults (no typed values), and counters of
  the windows and «?» hints you opened. There are no click streams.
- **Performance.** The device model, the system, the graphics card and driver, the CPU, the memory, the
  screen, the scale and the phone model. Frame times per screen (the median, the worst 1% and 0.1%), load
  times, peak memory, and Android low-memory warnings. Once a session, if it lasts longer than 5 minutes, a
  short profile of the five slowest parts of a frame.

**Never sent:** the names of heroes and saves, chat, typed text, and anything outside the game.

## A click on the Thorny Times picture

A click on the Thorny Times picture in the main menu sends one anonymous note to the server. No consent is needed.

The note holds four things:

- which link was opened
- where it was clicked: on a computer, or on a phone held upright or sideways
- whether it is the first click on this device
- the day

The note has no ID, so "Delete my data" does not touch it. The server does not keep your address. It keeps only the daily total of clicks. The Razdor website counts its Thorny Times clicks the same way.

## Why

- To see how many people play, on which versions and platforms.
- To see which maps and mods are played, and where players quit them.
- To find the causes of crashes and slow play on real devices.
- Battle records train the AI on real games. Only checked records go into the training data.

## How long it is kept

- The downloads log from the server: 14 days, then only daily totals per file and country.
- The address behind a ban is kept in the ban list as a salted hash, not as the address itself. The entry stays until the ban is lifted by hand.
- Raw events and performance data: 180 days. Raw pings: 90 days. After that only daily totals are kept, with no ID.
- Battle records: forever. They hold no personal data.
- Crash reports: 1 year. Saves from crash reports: 90 days.

## Your rights

Three rows in the settings:

- **My ID** shows your install ID.
- **Delete my data** deletes everything the server holds under this ID, including its files.
- **New ID** makes a new install ID. The old data stays under the old ID until you delete it.

Deleting cannot be undone. If you want your data removed, press "Delete my data" before you press "New ID".

## Server code

The server code is public: [github.com/indicozy/razdor, folder server](https://github.com/indicozy/razdor/tree/main/server).
The data format the game sends is in [crates/wire](https://github.com/indicozy/razdor/tree/main/crates/wire).
