# Workspace

## 🚧 WIP — Working prototype

Workspace is a desktop app for writing Markdown notes. Write, preview, and export your work without signing in. Keep a Markdown copy of important drafts while sync is still experimental.

- **Markdown notes.** Edit, preview, and save local Markdown files without signing in.
- **Encrypted local drafts.** Workspace stores account drafts in an encrypted local database and keeps the key in your system keyring. Offline access requires a previously verified sign-in and access to the keyring.
- **Optional cloud sync and assistant.** Sign in with GitHub to sync notes. When a model is configured, text messages from the Notes editor include the current draft, including unsaved edits. The assistant can also search the title and body of notes saved to your account. Prompts, attachments, draft context, and relevant search excerpts are sent to the configured model provider.
- **Experimental embedded browser.** On Linux and Windows, browse using your own internet connection without signing in. Optional cloud browsing requires an eligible account. Some sites may render incorrectly, and video playback is unavailable.

## Build and run on Linux

Install Rust and Cargo, Bash, and the native build dependencies for GPUI and Servo. You need a working Vulkan driver to run the app. Build locally from the repository root:

```sh
./build-desktop.sh --release
./target/release/workspace
```

The script builds the desktop app and places `workspace-web` and `workspace-cloud` alongside `workspace`.

- [Desktop guide](crates/workspace-desktop/README.md) for Windows builds, tests, and account settings.
- [Server guide](crates/workspace-server/README.md) for local startup, notes, and assistant configuration.

## License

Workspace is available under the MIT License. The third-party code in `vendor/` remains subject to its upstream licenses and notices. [Project license](LICENSE)
