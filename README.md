# beichen-worlds

Independent Rust/WASM multi-world and portal management plugin for BeichenMC with Multiverse-compatible `/mv` (`/worlds`) and `/mvp` commands.

Target runtime: **BeichenMC `v0.3.0-mc26.4`** (`beichenmc:plugin@0.14.0` WIT / `wasm32-wasip2`).

## Features

- **Runtime multi-world lifecycle**: list, inspect, create (normal/nether/end/void), import from ZIP bundles, and unload custom levels via `beichenmc:plugin@0.14.0` `world` APIs.
- **Per-world settings**: difficulty, enforced gamemode on world change (with `worlds.gamemode.bypass`), PvP, animal/monster spawn toggles, weather, time, spawn location, gamerules, respawn-world, and display aliases.
- **Chunk-indexed cuboid portals (`/mvp` / `/mv portal`)**: world-spawn or exact coordinate destinations, permission gates, per-player cooldowns, and O(portals-in-chunk) checks.
- **Zero idle overhead**: dynamically mutes `PlayerMove` when 0 portals exist, `EntityDamage` when all worlds allow PvP, and `CreatureSpawn` when no world filters animals/monsters.
- **YAML persistence**: `worlds.yml` and `portals.yml` stored in plugin data directory.

## Commands & Permissions

| Command | Permission | Description |
|---|---|---|
| `/mv list` | `multiverse.core.list.worlds` | List loaded worlds |
| `/mv info [world]` | `multiverse.core.info` | Inspect world config |
| `/mv tp <world> [player]` | `multiverse.teleport.self.*` / `.other.*` | Teleport across worlds |
| `/mv create <name> [env] [void]` | `multiverse.core.create` | Create a runtime world |
| `/mv import <name> [env] [bundle]` | `multiverse.core.import` | Import a world or ZIP bundle |
| `/mv unload <world>` | `multiverse.core.unload` | Unload a custom world |
| `/mv setspawn` / `/mv spawn [world]` | `multiverse.core.spawn.set` / `.self` | Manage world spawns |
| `/mv modify <prop> <val> [world]` | `multiverse.core.modify` | Modify world properties |
| `/mv gamerule <rule> [val] [world]` | `multiverse.core.gamerule` | Get or set gamerules |
| `/mvp <wand\|pos1\|pos2\|create\|remove\|list\|info\|modify>` | `multiverse.portal.*` | Manage portals |
| `/mv reload` | `multiverse.core.reload` | Reload YAML configs |

## Build & Test

```bash
rustup target add wasm32-wasip2
cargo build --release -p worlds --target wasm32-wasip2
```

Output component: `target/wasm32-wasip2/release/worlds.wasm` (deploy alongside `worlds/plugin.toml` renamed to `worlds.toml`).

### Host unit tests (`worlds-core`)

```bash
cargo test --target x86_64-pc-windows-gnu -p worlds-core
```

## Interoperability Notice

This is an independent Rust implementation built for BeichenMC. No upstream source code is copied or bundled. Not affiliated with or endorsed by Multiverse or its authors.

## License

MIT License (see `LICENSE`).
