# mcspectate

Watch someone's Minecraft world live from a real, unmodified Minecraft client.

mcspectate is a small server that your friends join like any other. Instead of a world of its own, it
shows them exactly what one player (the **subject**) sees: the terrain, mobs, other players, weather,
chat, and the subject themselves walking around in their own skin. Spectators fly through it in
spectator mode, ride along behind the subject's eyes, peek at their inventory, and wait on a little
floating island when the subject is offline.

Nothing a spectator does ever reaches the subject or the real server. It's a read-only window.

Built for Minecraft **26.3** (protocol 777).

```
  real server ──▶ subject's client ── tap ──feed──▶ mcspectate ◀── spectators' Minecraft clients
                  (e.g. a mineflayer bot)                          (127.0.0.1:25566)
```

The **tap** runs inside the subject's client and streams the exact bytes the server sends it, plus a
little live state (pose, health, inventory). mcspectate caches the world from that stream and serves it.
The feed preserves original packet bytes. The camera reuses relevant world packets and builds its own spectator sessions, camera entities and HUD.

## Features

- **Live world**: terrain, entities, block changes, weather, sounds, particles, the locator bar
  (with the subject marked in aqua), boss bars, scoreboards, the tab list.
- **Roam everywhere they've been**: every chunk the subject has seen is cached (and saved to disk), and
  each spectator gets terrain streamed around *them*, nearest first.
- **Follow**: `/follow` puts you behind the subject's eyes; sneak to let go. Left-click any mob to ride
  its camera instead.
- **Inventory**: `/inv` opens the subject's inventory (armor, off hand, main, hotbar), live.
- **Status sidebar**: health, food, position, dimension, held item and ping, with real game icons.
  `/status` toggles it. Their head and health also show as the boss bar.
- **Lobby**: when the subject is offline you wait on a floating island in a frozen sunset: walk, jump
  on the slime pads, climb the parkour spiral, and see (and bonk) everyone else who's waiting. When
  the subject comes back, everyone is warped in automatically.
- **Approvals**: with `require_approval`, newcomers wait in the lobby until an admin lets them in:
  a clickable prompt in chat, `/approve <name>`, or `mcspectate ctl approve <name>` from a shell.
- **Spectator chat**: chat stays among spectators.
- **Online mode**: real Mojang account verification (and real skins).

## Join the camera

From the repository root, build the bot and camera with `mise run setup`. Start the configured bot with `mise run start`. In a second terminal at the repository root:

```sh
mise run spectate
```

Open **Multiplayer → Add Server** in Minecraft Java **26.3**. Enter **localhost:25566**, join, and type `/follow`. Use `/inv` to see the inventory or sneak to leave the camera. The included bot loads its tap automatically on loopback port 25567.

The camera can start before the bot. On a fresh installation it needs one feed session to learn the world's registries. Once it has saved them, spectators can join the lobby during later outages. When the feed resumes, approved watchers can return to the live world.

### Standalone Rust build

On a Unix host with Rust 1.96.1 and a native linker, run these from the **repository root**:

```sh
cd spectator
cargo build --release --locked
./target/release/mcspectate
```

Defaults work without a TOML file. To override them, run `cp mcspectate.example.toml mcspectate.toml` in `spectator/`, edit the copy, then restart mcspectate. The default listener, feed, access controls and cache settings are listed in [the example configuration](mcspectate.example.toml).

### Operate and share

In another terminal, start in the **repository root**. Use the local Unix socket to see whether the feed is live, list waiting players and approve a request:

```sh
cd spectator
./target/release/mcspectate ctl status
./target/release/mcspectate ctl pending
read -rp 'Waiting player name: ' player
./target/release/mcspectate ctl approve "$player"
```

The same CLI accepts `deny <player>`, `revoke <player>`, `kick <player>` and `approved`. In game, configured admins have `/pending`, `/approve`, `/deny`, `/revoke` and `/kick`. Approvals are saved in `data/approved.json`.

Before sharing, set `require_approval = true` under `[access]` in the TOML file. Keep `online_mode = true` so Mojang verifies each connecting account. Forward **only the spectator listener**. For a watcher with SSH access to the bot host, run the following on the watcher's machine, keep the tunnel open, and join `localhost:25566` in Minecraft:

```bash
read -rp 'SSH destination: ' destination
ssh -N -L 25566:127.0.0.1:25566 "$destination"
```

Pending players share a separate lobby and chat. Spectator chat stays inside the camera. The server list hides watcher names by default, and `public_subject_name` can replace the subject's account name in the list. The local feed contains world and inventory data. The separate bot control panel can execute JavaScript. Keep both on loopback.

### Feed another client

The included bot records configuration and play packets starting at login, before spawn. Its feeder replays that history to a new camera connection, then streams live updates. For another Mineflayer bot, provide the same `globalThis.rawLog` recorder as `bot.js` and install the feeder on spawn. The tap needs the initial configuration packets even if spectators connect hours later. For bots with a compatible local control panel, the optional `[feed.inject]` settings can reload a missing tap. For another kind of client, implement the feed protocol below.

## Performance

Measured on a desktop, the subject being a mining bot on a busy server, three spectators in its world:

| | |
|---|---|
| mcspectate CPU, steady | about 0.3% of one core (190 ms per minute) |
| mcspectate CPU, a spectator joining | about 15 ms (cached, pre-compressed chunks) |
| mcspectate memory | about 20 MB resident |
| bandwidth per spectator | about 3 MiB for the initial terrain, then small (live packets only) |
| tap overhead in the bot | negligible: event-loop delay p99 5 ms, no stalls on joins |
| terrain cache on disk | about 4 MB per 500 chunks |

Each packet is compressed once and the result is shared by every spectator, so more spectators cost
little more than one. It runs wherever you run it: there's no hosted part and nothing to pay for.

## Feed protocol

TCP, both directions: `[u32 big-endian length of the rest][u8 type][payload]`.

From the tap:

| type | payload |
|---|---|
| 1 `HELLO` | JSON `{username, uuid, entityId}`; starts a session (resets the cache) |
| 2 `CONFIG` | a clientbound configuration packet, exact bytes (id + body) |
| 3 `PLAY` | a clientbound play packet, exact bytes |
| 4 `POSE` | `f64 x, f64 y, f64 z, f32 yaw, f32 pitch, u8 on_ground` (when it changes) |
| 5 `STATUS` | JSON `{health, food, x, y, z, dim, held, heldId, ping}` |
| 6 `CHAT` | JSON `{json, plain}`: a player chat line, already decoded |
| 7 `HISTORY_DONE` | the replay of everything before the connection is complete |
| 8 `POSITIONS` | JSON `{req, bot: pose, entities: [{id, uuid, x, y, z, yaw, pitch, headYaw, onGround}]}` |
| 9 `SWING` | the subject swung its arm |
| 10 `DIG` | JSON `{x, y, z, ms}` started digging, or `{end: true}` |
| 11 `EQUIPMENT` | JSON `{slots: [hex × 6]}`: main hand, off hand, feet, legs, chest, head (raw item stacks) |
| 12 `OFFLINE` | JSON `{reason}`: the subject left; a new `HELLO` follows when it's back |
| 13 `INVENTORY` | JSON `{slots: [hex × 46]}` in player-window order |

To the tap: `0x81` with JSON `{req}` asks for a `POSITIONS` reply. Joins use it to place every entity
exactly where the subject sees it, in stream order.

Packets must be the exact bytes the server sent. (mineflayer's protocol library rewrites
`set_equipment` buffers while parsing them; the mineflayer feeder puts the bits back.)

## Development

```sh
cargo fmt --check
cargo test --locked     # protocol primitives, crypto test vectors, and golden packets
cargo clippy --locked --all-targets -- -D warnings
```

Every packet mcspectate builds itself is pinned byte-for-byte by golden tests in
`src/protocol/packets.rs`. The expected bytes come from the real 26.3 encoders: a small Java harness
runs the server jar's own codecs (`tools/vanilla/`). During development, whole sessions were also captured from the client
side and decoded with the vanilla client codecs, with registries rebuilt from the captured
configuration.

### Building a space

The island design lives in `src/lobby/island.rs`. Use world coordinates, including negative values. A structure can be an ordinary function that accepts a `&mut Structure` and an origin. For example, a lookout with a light on each corner:

```rust
fn lookout(b: &mut Structure, (x, y, z): (i32, i32, i32)) {
    b.fill((x - 2, y, z - 2), (x + 2, y, z + 2), CALCITE);
    for dx in [-2, 2] {
        for dz in [-2, 2] {
            b.place((x + dx, y + 1, z + dz), END_ROD);
        }
    }
}
```

Call `lookout(&mut b, (4, FLOOR + 3, 0))` before `b.chunks(...)`. Use `b.ring(...)` for circular decoration. Block constants live in `protocol/ids.rs`. To add a state, run `python3 tools/block-state.py /path/to/reports/blocks.json 'purpur_pillar[axis=x]'` and add the resulting constant. The reports are only needed when adding a palette entry. The island fixture checks the complete packet stream against the original design. An intentional redesign needs a new reviewed fixture.

Place floating decorations with `Display::new(id, (x, y, z))` in `lobby/mod.rs` and extend the scene with `display.text(caption, scale)` or `display.item(item, scale)`. A tick can update the caption or interpolate the yaw and height.

Each entry in `session/commands.rs` supplies its aliases, availability, completion source, help, optional menu button and handler. For example, this admin command echoes a player name with completion from the online roster:

```rust
command!(["echo_player"], Admin, OnlinePlayer, "Echo a player name.", None,
    |s, name| s.say(Text::new(name.to_owned())).await),
```

Argument categories select suggestions and require a word. Handlers that need a current player must validate the name against their space when acting. For a sidebar line, add a row in `sidebar_packets` before the score loop. Its position in the list sets its order:

```rust
lines.push(row(Text::block("grass_block_side"), format!("Altitude {:.0}", s.y)));
```

The mirrored world and each multiplayer room own a `Space` with state and an event stream. Player rooms receive decoded `Input` in `space.rs`. A game rule can read the acting player and target in that room, change player state, and emit the resulting packets. Shared decorations update in the lobby ticker.

Layout:

```
src/
  main.rs          CLI: run, ctl
  config.rs        mcspectate.toml
  protocol/        codec (varints, framing), text (components, icons), crypto, ids, packets
  net.rs           framed, compressed, encrypted connections
  feed.rs          the link to the tap
  world.rs         the subject's world: what's cached, what's forwarded
  terrain.rs       the chunk cache (and its file format)
  hub.rs           shared state and events
  session/         a spectator: login, play loop, commands
  space.rs         space state, player membership and gameplay input
  lobby/           the waiting island, structures and display entities
  access.rs        admins and approvals
  control.rs       the ctl socket
feeders/
  mineflayer.js    the tap for mineflayer bots
```
