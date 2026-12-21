# Working on Invid Desktop

## Where and how to work

- Do the development work on this machine, in this checkout. Build, test and run here; don't hand it off to another machine or a cloud session.
- Always develop on `develop`. Commit there, or on a short-lived feature branch cut from `develop` and merged back into `develop`.
- Never commit to `master` directly, and never merge a feature branch straight into `master`.
- When a release is ready for production, open a pull request from `develop` into `master`. If `develop` doesn't contain `master`'s latest merge commit, merge `master` into `develop` first, so the pull request merges cleanly.
- Releasing then follows [the desktop release guide](docs/native/release.md).

## Interface rules

- A button that opens a menu, picker or popover toggles it: pressing the button again closes what it opened, as in Discord. This covers the composer's + and emoji buttons, "More" (⋯) buttons, and any new button of this kind.
  - Popovers (`ui::Popover`) already do this, because they ignore presses on their own trigger.
  - A context menu (`ui::context_menu`) closes on any press outside it. Without a guard, the press on its button closes it and the click that follows opens it again. A button that opens one must check `context_menu::toggle(opener, click, window, cx)` before opening, and call `context_menu::opened_by(opener, cx)` after.
  - Right-click menus don't need this.
