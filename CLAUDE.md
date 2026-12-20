# Working on Invid Desktop

## Where and how to work

- Do the development work on this machine, in this checkout. Build, test and run here; don't hand it off to another machine or a cloud session.
- Always develop on `develop`. Commit there, or on a short-lived feature branch cut from `develop` and merged back into `develop`.
- Never commit to `master` directly, and never merge a feature branch straight into `master`.
- When a release is ready for production, open a pull request from `develop` into `master`. If `develop` doesn't contain `master`'s latest merge commit, merge `master` into `develop` first, so the pull request merges cleanly.
- Releasing then follows [the desktop release guide](docs/native/release.md).
