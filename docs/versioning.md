# Versioning guide

Which number the next release of Tidemail gets, and what goes with it. The steps to build and publish one are in the [README](../README.md#release).

## The number

A version is `MAJOR.MINOR.PATCH`, for example `0.2.4`. The biggest change in the release decides:

| The release has | Raise | Example |
| --- | --- | --- |
| only fixes and small improvements | PATCH | 0.2.4 to 0.2.5 |
| a new feature, a changed way of working, or a new platform | MINOR, and PATCH becomes 0 | 0.2.5 to 0.3.0 |
| the promise that the app is stable | MAJOR, and the others become 0 | 0.9.0 to 1.0.0 |

- Changes that users do not see (clean-up, tests, documents) need no release of their own.
- Do not skip numbers. 0.2.2 and 0.2.3 do not exist: 0.2.4 was chosen by hand, before this guide.
- The number is in one place, `version` under `[workspace.package]` in `Cargo.toml`. The installer reads it from there, and the release workflow refuses a tag that does not match it.

## Database changes

A new file in `crates/db/migrations` upgrades the user's mailbox at the first start. After that an older Tidemail does not open it. So a release with a migration:

- raises at least MINOR;
- says in its release text that there is no way back to an older version.

## Tags and published releases

- A tag is `v` and the version (`v0.2.4`), signed, on a commit of `main`.
- A published version never changes: do not move its tag and do not replace its installer. If it has a fault, publish the next PATCH.
- A draft that was never published may be deleted together with its tag, and the number used again.

## Release text

GitHub lists the pull requests. Above that list, write a few lines for users:

- what is new or different for them, not how it was built;
- anything they have to do, and a database change (see above).

## Test builds

An installer for a test has `TEST` in its file name, gets no tag and is not published on GitHub. It carries the number of the last release, so compare the hash of the installed `tidemail.exe` to know which build runs.
