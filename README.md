# OmaDisk

See what’s taking up disk space on [Omarchy](https://omarchy.org/). Click a slice to open a folder, press **Space** to preview a file and drag what you want to remove into the Collector.

<picture>
  <source media="(max-width: 700px)" srcset="media/omadisk-mobile.png">
  <source media="(prefers-reduced-motion: reduce)" srcset="media/omadisk.png">
  <img src="media/omadisk.gif" alt="OmaDisk zooms into a home folder and shows how much space Downloads and Music take up together in the Collector.">
</picture>

[Disks](media/disks.png) · [Disk map](media/omadisk.png) · [Collector](media/collector.png) · [21-second demo](https://github.com/maxart/OmaDisk/releases/download/v0.1.0/omadisk.mp4)

## Install

Download [amd64](https://github.com/maxart/OmaDisk/releases/latest/download/omadisk-linux-amd64.tar.gz), [x86 (32-bit)](https://github.com/maxart/OmaDisk/releases/latest/download/omadisk-linux-x86.tar.gz) or [arm64](https://github.com/maxart/OmaDisk/releases/latest/download/omadisk-linux-arm64.tar.gz). Extract the archive and run `./install.sh` in that folder as your regular user. Open **OmaDisk** from the app launcher.

To build from source, run the same script with Rust 1.92+, GTK 4.14+ and `pkg-config` installed. To uninstall, run `./install.sh --uninstall`.

## Clean up

Review the files and total size in the Collector. **Delete** is permanent. Press **Esc** during the five-second countdown to cancel.

Change the default under **Settings → Cleanup**. **Move to Trash** keeps files until you empty it. **Delete securely** overwrites file data once before removal. Copies can remain on SSDs, in snapshots and on copy-on-write filesystems.

## License

[MIT](LICENSE)
