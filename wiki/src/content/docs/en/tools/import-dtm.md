---
title: Importing .DTm maps
description: How to convert an original game map (.DTm) into a Razdor package with razdor-pack import-dtm.
sidebar:
  order: 4
---

The `razdor-pack import-dtm` command converts an original game map (a `.DTm` file) into a Razdor package. You can open the package in Razdor Studio, check it, and build it back into a map that plays the same as the original.

The conversion loses no data. Anything the package format cannot describe yet is kept as it is. The Studio does not change it.

## Running it

```
razdor-pack import-dtm <file.DTm> <package-folder> [--id <map-id>]
```

For example:

```
razdor-pack import-dtm MyMap.DTm ./my-map --id my-map
```

The package folder must be new or empty: the command does not write into a folder that already has files. Without `--id`, the map id comes from the file name: letters become lowercase, and every character other than a Latin letter, a digit or a hyphen becomes a hyphen.

Open the finished package in the Studio (the "Open folder" button on the start page), or check it with `razdor-pack check <package-folder>`.

## What carries over

* Terrain, buildings, armies, heroes and events are converted into package fields that you can see and edit in the Studio.
* Data the package format does not know is kept in `ext.dtm` tables (in `maps/<id>/map.toml`) and in the `events.dtm.toml` file. Do not edit these by hand: the import writes them.
* Everything the conversion did not finish is listed in `gaps.md` at the package root: raw data, events that carry over without their pictures, and the licence.

A package with `.DTm` data is marked as an import (`imported_from` in `package.toml`). Without that mark, the package fails the check.

## Licence

Format 1 requires a licence in `package.toml`. So the import sets the `license` field to MIT. This does not mean the map's author released it under MIT. The rights to the map stay with its author. Before you publish the package, check this field and enter a licence that fits the map.
