# Changelog

Moon Player's own changes. What came with Vivi is in
[Vivi's changelog](https://github.com/Loafer19/vivi/blob/master/CHANGELOG.md).

## [0.2.0]

### Added
- **Pictures**: Moon Player opens pictures too, from Explorer, by drag and drop, with *Open file* or from the new *Pictures* button in the library. There is a gallery of the folder, zoom, a strip with the neighbours, fullscreen, and moving animations. JPEG, PNG, WebP, GIF, BMP, TIFF and ICO always work; HEIC, AVIF and JPEG XL when Windows has the codec for them.
- **Editing pictures**: crop with fixed shapes, turn, mirror and straighten; brightness, contrast, highlights, shadows, saturation, warmth, sharpness and vignette; eight filters; pen, marker, arrow, box, circle and text; *Hide* makes names and faces unreadable. Everything can be undone, and the original stays as it is until you choose *Replace original*.
- Saving as JPEG, PNG, WebP, TIFF or BMP, smaller if you like, with or without the photo's details (date, camera, place).
- **Default picture viewer**: chosen in Windows separately from the player (Settings → General → Default apps, or the installer).

## [0.1.0]

The first Moon Player, based on Vivi 0.16.9.

### Added
- **The Moon look**: the *Moon night* (default) and *Moon day* themes, rounder shapes, the violet accent and Moon accent colours. *OLED* and *System* are still there.
- **Moon backgrounds** behind Home and the library in the night theme: Moon night, Crescent, Horizon, Starry sky or none, with a visibility slider (Settings → Interface → Appearance).
- The Moon Player name and icon. Settings and library live in their own folders, so Vivi can be installed next to it.
- **Default player**: Moon Player is in Windows' default apps and in "Open with" for its video and music files. The installer and Settings → General → Default player open the Windows page where you choose it.
- Updates come from this repository's releases; *Download* gets the installer.

### Removed
- Everything that is not for Windows: Linux, macOS, Flatpak and Nix packages, and `vivi-mcp`, which does not run on Windows.
