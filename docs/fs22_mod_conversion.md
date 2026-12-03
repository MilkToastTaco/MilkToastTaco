# Farming Simulator mod conversion

The Modding Toolkit can prepare an FS22 mod as a local MTT mod. FS25 is shown
as work in progress and cannot be converted yet.

## Converting a package

Open **MTT Mod Converter** from the launcher's Tools view, or choose **Convert
a Farming Simulator Mod** from the Mod Editor startup screen. Choose **Farming
Simulator 22**, then select either an extracted mod folder or its ZIP archive.
Start the conversion to create a folder in MTT's per-user `mods` directory.
Existing output folders are never overwritten.

The converter shows live progress in its activity panel, including files
scanned and copied, warnings, and errors. Different colours distinguish scan,
check, copy, and install operations; warnings are orange and errors are red.
It reports whether the new mod was installed and summarizes the file and issue
counts when the operation ends. Archives and folders are inspected without
running scripts. ZIP paths are validated before copying, symbolic links are
rejected, and conversion is limited to 50,000 package entries and 2 GiB of
uncompressed data. Use **Copy output** beside the activity heading to copy the
full conversion log to the clipboard.

## What is converted

The converter reads `modDesc.xml` and creates a native `moddata.xml` with the
mod's ID, title, version, author, description, and source descriptor version
when available. Converted manifests include:

```xml
<converted_from>fs22</converted_from>
```

Original package files are copied unchanged alongside the new manifest. If the
source already contains a root `moddata.xml`, it is preserved as
`fs_original_moddata.xml`.

This first conversion pass translates metadata only. Farming Simulator
vehicle definitions, store items, assets, and scripts are retained but are not
converted into MTT's native vehicle/content formats, so a converted mod may
appear in MTT's local mod inventory without its Farm Sim content working in
game. The converter never executes FS scripts.

## FS mod inventory

The launcher's separate Farming Simulator inventory remains read-only. It can
show package metadata from the configured FS mods directory, but it no longer
creates `fs_moddata` metadata while scanning. Use the converter to make a
separate native MTT mod copy.
