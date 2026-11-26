# `kuku-core`

[![CI](https://github.com/kukuvm/kuku-core/actions/workflows/ci.yml/badge.svg)](https://github.com/kukuvm/kuku-core/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-green.svg)](./LICENSE)

**English** | [简体中文](./README.zh-CN.md)

**`kuku-core`** provides the foundational platform-agnostic input and target lifecycle models shared across the KuKu ecosystem:

<p align="center">
  <img src="./assets/multitouch-keymap-pipeline.svg" alt="kuku-core Normalized Multi-Touch Pipeline" width="840" />
</p>

- **10-Slot Normalized Multi-Touch (`TouchSlotCommand`)** & cross-resolution coordinate scaling.
- **Game Keymap Engine (`KeymapProfile`)**: WASD joystick synthesis, MOBA directional skill casting, FPS mouse-look lock, and JSON preset validation.
- **Deterministic Macro Recording & Playback** and multi-target input synchronization primitives.

## Usage

```toml
[dependencies]
kuku-core = { git = "https://github.com/kukuvm/kuku-core.git", branch = "main" }
```

```bash
cargo clippy --all-targets -- -D warnings
cargo test --locked
```

## Acknowledgements

Thanks to **[LINUX DO](https://linux.do/)** .

## License

Licensed exclusively under the **[Apache License, Version 2.0](./LICENSE)** (`SPDX-License-Identifier: Apache-2.0`).
