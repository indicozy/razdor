---
title: Razdor Studio editor
description: How to open Razdor Studio, work with .rzpack package maps, and what the editor cannot do yet.
sidebar:
  order: 1
---

Razdor Studio ("Editor" in the main menu) edits Razdor packages: folders in the `.rzpack` format that hold maps, texts and other data. The Studio shows a package map, lets you paint terrain and place objects, buildings, armies and points, and saves your changes into the package files.

The Studio is part of the desktop builds of Razdor (Linux, Windows, macOS). It is not on phones.

![Razdor Studio with a package map](../../../../assets/shots/studio.webp)

## Opening the Studio

In the main menu, at the bottom left next to "Maps and mods", click "Editor". A start page opens: recent packages (up to eight), buttons for a new package and for choosing a folder, and the example package "Pepelnaya Marka".

You can open the Studio straight on a package from the command line:

```
razdor --studio <package-folder>
```

Without a folder, the example opens.

## Windows

* On the left, the palette: the "Palette" tab for terrain and objects (hills, forest, dead forest and others), and the "Stamps" tab.
* In the centre, the map.
* On the right, the package file tree ("Files") and "Layers" with the minimap.
* At the bottom, "Problems" (package errors) and "Output".

You can drag, close and reopen the windows. The layout is kept.

## Map tools

| Tool | Key | What it does |
|---|---|---|
| Select and move | `V` | selects objects and moves them |
| Brush | `B` | paints the terrain chosen in the palette |
| Eraser | `E` | removes objects |
| Fill | `G` | fills an area with one terrain type |
| Eyedropper | `I` | takes the terrain type from a cell |
| Marquee | `M` | selects a rectangle of cells |
| Lasso | `L` | selects cells with a freehand shape |
| Magic wand | `W` | selects neighbouring cells of the same type |
| Stamp | `S` | places a set of objects from the "Stamps" tab |
| Army | `A` | places and moves armies |
| Building | `U` | places and moves buildings |
| Point | `P` | places lanterns and event points |
| Hand | `H` | moves the view and does not change the map |

Trigger zones show in the layers, but you cannot draw them yet: the package format does not describe them. The "Trigger zone" tool (`R`) is disabled.

## Layers and overlays

Each layer (terrain, objects, buildings, armies, points, trigger zones) can be hidden with its eye icon or locked with its lock icon, so you do not change it by accident. The overlays show reach, the grid and building areas.

## Commands and search

The "Commands and objects" box at the top and the `Ctrl+Shift+P` shortcut open the command palette. Use it to find a command or an object by name. You can change the keys in the settings (the gear icon at the top right).

## Undo and saving

* `Ctrl+Z` undoes the last action. `Ctrl+Y` or `Ctrl+Shift+Z` redoes it.
* Typing in a script file is one undo step, recorded after a short pause.
* `Ctrl+S` saves the current file. `Ctrl+Shift+S` saves everything.
* The Studio rebuilds the package about 0.3 seconds after your last change. While a build runs, the window shows the last good result.

The Studio watches the package folder. If a file changes in another program, the Studio reads the change itself.

## What the Studio cannot do yet

* Unit and item forms.
* Story and dialogues.
* Scenario forms.
* The battle tester.

Maps imported from `.DTm` open and edit only in part: data the package format does not know yet is kept as it is and does not change in the Studio. See [Importing .DTm maps](./import-dtm/).

## The old editor

The old `.DTm` map editor (started with the `--editor` flag) is abandoned: it is not updated and may have bugs. For maps in the original game's format, use the original DTMapEdit.
