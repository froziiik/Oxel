# Oxel's documents

For everyone who works on the code, people and coding agents. Read what the task needs, not all of it.

| You want to… | Read |
|---|---|
| Know how it fits together, and the rules that hold everywhere | [architecture.md](architecture.md) |
| Find the file for something | [where-is-what.md](where-is-what.md) |
| Add a page, a change, a setting, a shortcut or a theme | [adding-things.md](adding-things.md) |
| Run it, try it on the demo GitHub, test it | [testing.md](testing.md) |
| Write or change the interface | [gpui-notes.md](gpui-notes.md) |
| Know what exists and what is planned | [../FEATURES.md](../FEATURES.md) |

## In one minute

- Oxel is a native desktop app for GitHub, in Rust with GPUI. It runs on [macOS, Windows and Linux](../README.md#platforms). No webview, no server.
- **Pages never touch the network.** They read a local store and ask a sync engine to fill it.
- To read: `engine.want(account, want, priority, max_age)`, then wait for `Change::Page`.
- After a change that didn't go through the outbox: `engine.renew(account, want)`. `want` skips a page that is on its way, whose answer may be from before the change.
- To change: `engine.act(account, action)`. It shows at once, is sent from an outbox, and is taken back if GitHub refuses.
- A place in the app is a `Route`, with a github.com address both ways. `Workspace::build` turns it into a page.
- An area such as gists has the same name everywhere: types in `crates/github`, wants and changes in `crates/sync`, the page in `crates/views`, demo
  content in `crates/testkit/src/demo`, tests in `crates/sync/tests`.
- Colors come from `cx.palette()`, sizes from `crates/views/src/bits.rs`.
- Never print, log or save a token. Try changes on the demo GitHub, never on a real account.

## Keeping them right

A document that is wrong costs more than one that is missing. Change it in the same commit as the code when a crate, folder, page, rule, tool or
environment variable comes, goes or moves. If a document and the code disagree, the code is right: fix the document.
