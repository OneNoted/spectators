# spectators

Watch a survival bot work from inside Minecraft. Join its camera with an ordinary Java 26.3 client, follow it down a mine shaft, or open its inventory to see what made it back to the farm.

## Watch it live (mcspectate)

With the bot running, open a second terminal in the checkout and run `mise run spectate`. In Minecraft **Java Edition 26.3**, add **localhost:25566** to the multiplayer server list. The Rust server receives a read-only feed from the bot. Spectators can fly through previously seen terrain, and their movements, chat and inventory clicks stay on the spectator server.

| In game | What you see |
| --- | --- |
| `/follow` | Ride the bot's camera. Sneak to detach, or click a mob to follow it. |
| `/inv` | Live armor, offhand, inventory and hotbar. |
| `/status` | Toggle the sidebar showing position, dimension, health, food, ping and held item. |
| While the bot is offline | Meet other watchers on the floating lobby island. The lobby needs the registries from one successful feed session. |

The default camera binds to loopback and authenticates spectators with Mojang. To share it, forward the spectator port and enable approvals. The tap and operator panel belong on the bot host. See the [mcspectate operator guide](spectator/README.md).

## Quick start

You need Git, [mise](https://mise.jdx.dev) and a C linker. Run the last command in a second terminal.

```bash
git clone https://github.com/OneNoted/spectators.git
cd spectators
mise trust && mise run setup
mise run start
mise run spectate
```

Setup installs pinned Node and Rust, assembles the patched dependencies, builds mcspectate, and prompts for your connection settings on a terminal. On a headless install, copy `config.example.json` to `config.json` and edit it, or set `MC_HOST` and `MC_USERNAME`. Microsoft sign-in prints a device-code link on first start. The bot uses **your own Microsoft account**. Follow the target server's rules about bots and automation.

Without mise, use Node **26.13.1** with npm, Git, Bash and Rust **1.96.1**. Run `npm run setup`, then `cargo build --manifest-path spectator/Cargo.toml --release --locked`. Use `npm start` for the bot and `(cd spectator && ./target/release/mcspectate)` for the camera. Chromium is optional for panel screenshots and curl is required for `./ctl`.

## What the bot does

- Harvests wheat and melons, replants, bakes bread, and keeps supplies in a farm chest.
- Lights surface and cave spawn sites, records hostile spawns, clears nearby spawners and renders top-down maps.
- Mines ore veins, gathers coal, crafts equipment, deposits valuables and retrieves dropped gear after death.
- Eats, surfaces for air, fights back, takes shelter, and disconnects in an emergency. It can leave briefly so other players can sleep.
- Runs watched jobs, reports progress in game, and optionally mirrors chat and short status updates to Discord.

## Configuration and state

`config.example.json` documents every bot setting. A minimal private `config.json` looks like this:

```json
{
  "server": { "host": "localhost", "port": 25565 },
  "username": "survival-bot",
  "auth": "microsoft"
}
```

`MC_HOST`, `MC_PORT`, `MC_USERNAME` and `MC_AUTH` take precedence. Choose `offline` only for an upstream server that accepts offline identities. Spectator authentication is configured independently. By default the base is the reported spawn or the first join position. The lighting and spawner jobs centre on the recorded farm when one exists. You can override individual landmarks in `world`.

For an existing farm, supply `world.farm` or restore your private `farm.json`. Its format is illustrated in `farm.example.json`. For a new one, approach the base with a stone or diamond hoe, bucket, seeds, logs for the border and a chest. Pause the autopilot, stop its job and wait for `J.status()?.done` before running the farm example. The example searches loaded ground near the base, checks for nearby construction, builds the plot and places storage just outside its south edge.

```bash
./ctl eval 'AP.off(); J.stop()'
./ctl eval 'J.status()'
./ctl eval "$(cat examples/build-farm.js)"
./ctl eval 'AP.on()'
```

| Private file | Purpose |
| --- | --- |
| `config.json` | Server, account, auth and optional world overrides. |
| `auth-cache/` | Microsoft session credentials. |
| `farm.json`, `jobs-resume.json`, `spawns.json`, `storage.json` | Farm layout, unfinished job and prelude, spawn sightings and last chest inventory. |
| `owners.json` | Optional JSON list of players allowed to issue in-game `!commands`. Read on each command. |
| `notify.json` | Optional Discord webhook. Copy `notify.example.json`, set `webhook` and restrict file permissions. An empty or missing webhook disables Discord delivery. |
| `spectator/mcspectate.toml`, `spectator/data/`, `spectator/relay/` | Optional camera configuration, cached terrain/approvals and private deployment files. |

Keep a separate checkout and state directory for each world. Restore the original farm layout and Microsoft cache when migrating an existing installation. Runtime state and logs are ignored by Git.

## Control panel and CLI

Open **http://127.0.0.1:3007/** for the command box, log and first-person view. The browser viewer also runs at **http://127.0.0.1:3008/**. The operator API can execute arbitrary JavaScript in the bot process. Keep port 3007 private.

```bash
./ctl status
./ctl log 30
./ctl cmd 'help'
./ctl eval 'J.status()'
./ctl eval "J.runFile('scripts/job-ore.js', 'globalThis.oreWant = { raw_iron: 20 };')"
./ctl shot
```

`GET /status` reports position, inventory and health. `GET /log?n=30` returns text. `POST /cmd` accepts a plain command body and returns JSON. It returns HTTP 503 while disconnected. `GET /shot` captures the browser view and `GET /shot.png` serves the latest capture. `./ctl stop` stops a foreground command. Use `J.stop()` for a watched job and `AP.off()` to pause scheduling another. The in-game allowlist cannot grant access to `js`.

### Running under systemd

For a checkout in `~/src/spectators`, save the following as `~/.config/systemd/user/spectators.service`. Replace `/usr/bin/mise` with the output of `command -v mise`. Complete setup first.

```ini
[Unit]
Description=Minecraft survival bot
After=network-online.target

[Service]
WorkingDirectory=%h/src/spectators
ExecStart=/usr/bin/mise run start
Restart=on-failure
RestartSec=20

[Install]
WantedBy=default.target
```

Run `systemctl --user daemon-reload` and `systemctl --user enable --now spectators`. Read the sign-in prompt with `journalctl --user -u spectators -f`. A duplicate-login kick leaves the process offline so the account holder can play. Restart the service when the account is free.

## Architecture

`bot.js` owns the connection, control API and raw packet recorder. At each new connection's first spawn it clears the module cache and reinstalls the following factories with `(bot, mcData, log)`. Their namespaces are available to operator scripts. Timers, hooks and session state survive or are replaced explicitly on reload.

| Module in scripts/ | Global | Responsibility |
| --- | --- | --- |
| guards.js | G | Hand queue, breathing, defense, shelter, death record and junk sweep. |
| tunnel.js | T | Protected excavation, local route planning, bridging and vein mining. |
| lib.js | L | Crafting grid, workbench, armor and tree harvesting. |
| surface.js | S | Surface travel, pickup, sugar cane, leather and chest deposits. |
| farm.js | F | Farm geometry, crop cycle, bread, chest storage and timer. |
| minimap.js | M | Terrain scans, light propagation and PNG maps. |
| triggers.js | — | Sleep and chat triggers. |
| spawns.js | S2 | Spawn log and hotspot queries. |
| jobs.js | J | Job execution, progress, watchdog and reconnect recovery. |
| notify.js | N | Status messages, chat mirror and quoted replies. |
| autopilot.js | AP | Job selection, supply preemption and cooldowns. |

`viewer.js` translates 26.3 block states for prismarine-viewer's 1.21.4 assets. `spectator.js` loads the separate native-client feed. Changes to `bot.js`, configuration or shared process helpers take effect on restart.

### Jobs and autopilot

Each `scripts/job-*.js` file is an async function **body**. The API supplies `bot, H, Vec3, mcData, goals, log, sleep`. A body starts work with `return J.run(name, async ctx => { … })`. Set the current step with `ctx.step()`, report progress or failure with `ctx.ok()` and `ctx.fail()`, and call `ctx.check()` or `ctx.wait()` in loops. `ctx.calm()` waits for combat to subside. Combat interruptions do not count toward fail-fast thresholds.

`J.runFile(file, prelude)` saves the file and prelude so a recent unfinished job can restart after reconnect. The watchdog reports **STALL** for lack of progress, **STUCK** for lack of movement on a travel step, and **LOWHP** below ten health points. Repeated stalls at the same position interrupt movement, ask nearby players for help, then relog.

The autopilot checks every ten seconds and selects new work after thirty idle seconds. Recovery after death takes priority, followed by supplies, torch crafting or coal, lighting, spawners and farm tending. Gear, loaded terrain and cooldowns determine which jobs can make progress.

## Safety and Minecraft 26.3 caveats

- The pathfinder walks with digging disabled. The tunneller checks the farm footprint, spawn radius, nearby liquids and overhead dripstone before excavating. It accepts natural block types, recognized mineshaft/dungeon terrain, its own blocks and common rubble deep underground. Block type and nearby features are heuristics for detecting builds.
- Animal harvesting is off by default. Even if an operator sets `globalThis.allowAnimalKills`, the leather routine skips animals near builds and in detected enclosures.
- Hand operations share `bot.withHand`. Hand equips resend `held_item_slot` because the server can keep an old slot. The offhand sweep moves non-shield items from slot 45. A wrong solid block placed during torch work is recovered, and repeated desync triggers a relog.
- The junk sweep sends the drop-stack player action (status 4 on 26.3). Window drops to slot −999 desync inventory. During jobs the sweep runs between tunnel steps.
- Eating has a deadline and a periodic retry. Combat avoids changing weapons mid-bite. Damage packets encode the attacker's ID plus one. Whispers use the directly signed `/msg` command.
- Walking races a hard timeout. A frozen mid-air position triggers a jump nudge and then a relog. Grid crafting uses explicit window clicks for the bot's 3×3 recipes.
- The client misses light updates. `M.computeLight` propagates light from loaded sources with breadth-first search. Ore, lighting and spawner jobs search from a grid because distant blocks can be missed from one origin.

## Development and credits

`mise run check` compiles every owned JavaScript file for syntax, lints it, tests the configuration and runtime helpers with a mock bot, checks Rust formatting, runs Clippy with warnings denied and runs the Rust tests. These checks do not require a Minecraft or Microsoft session. Use `npm run check` and `npm run lint` for the JavaScript checks alone.

The 26.3 stack builds on [PrismarineJS](https://github.com/PrismarineJS) and on the authors of the unmerged 26.3 pull requests it pins. Thank you all. The exact upstream PRs, pinned revisions and local fixes are documented in the [dependency notes](patches/README.md). Project code is available under the [MIT license](LICENSE).
