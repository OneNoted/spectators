# spectators

**A Minecraft spectator server: let friends watch someone play, live, from their own unmodified Minecraft client.**

spectators is a small server that your friends join like any other. It has no world of its own. Instead it shows exactly what one player, the **subject**, sees: the terrain, mobs, other players, weather and chat, plus the subject walking around in their own skin. Spectators fly through it in spectator mode, ride along behind the subject's eyes, peek at their inventory, and wait on a floating island while the subject is offline.

It also remembers. Every chunk the subject ever loads goes into a **world archive** on disk, so spectators can fly back to a cave from last week, and a **web map** shows everything that has been seen, what was found there, and where nobody has looked yet.

Nothing a spectator does reaches the subject or the real server. It's a read-only window. It's built for Minecraft Java **26.3** (protocol 777).

```
  real server ──▶ subject's client ── tap ──feed──▶ spectators ◀── spectators' Minecraft clients
                  (a player or a bot)                             (localhost:25566)
```

A **tap** inside the subject's client streams the exact bytes the server sends it, plus a little live state (pose, health, inventory). spectators rebuilds the world from that stream, serves it to everyone watching, and archives the terrain for good.

## Spectate yourself in normal Minecraft

1. Download the **spectators server** for your operating system and the **spectators-fabric** jar from [Releases](https://github.com/OneNoted/spectators/releases).
2. Install [Fabric Loader](https://fabricmc.net/use/installer/) for **Minecraft Java 26.3**. Put the jar in the `mods` folder of that launcher profile. Fabric Loader and this jar are the only additions the player needs.
3. Run the server binary on your computer. On macOS or Linux, give the downloaded binary execute permission with `chmod +x` first. From a source checkout, use `mise trust && mise run setup && mise run start`.
4. Launch your Fabric profile and join your usual **multiplayer** world. A message in your local chat confirms the feeder is enabled. Open vanilla Minecraft on the same computer and join **localhost:25566** to watch. Friends on other computers join your [shared address](#sharing-it). Type `/follow` to ride along or `/inv` to see the inventory.

The mod listens privately on `127.0.0.1:25567`. The spectator server can start before or after the player. It runs separately so friends can stay in its lobby when you close Minecraft. It learns the lobby registries on the first successful feed.

**What the game server sees.** The mod reads incoming packets after decryption and decompression and samples the player’s local state. All its network output goes to a separate camera connection. It sends and changes zero packets on the game connection, registers no plugin channels or custom payloads, and uses no Fabric networking. Movement, aiming, interaction, game timing and client brand stay under the game’s control. Fabric Loader itself reports its usual Fabric brand. The join notice is drawn directly in the local chat HUD. Spectators can see the terrain, inventory and player chat available to the subject.

To disable the mod for a profile, create `config/spectators.json` in its game directory and restart Minecraft. The default settings are:

```json
{"enabled": true, "address": "127.0.0.1:25567"}
```

Set `enabled` to `false` to turn it off. If you change the address, update `[feed].addr` in `spectators.toml` to match. The mod captures multiplayer network connections, including a dedicated server running on your own machine. Singleplayer uses an in-memory connection that skips the packet byte stream.

## What spectators can do

| In game | What happens |
| --- | --- |
| `/follow` | Ride the subject's camera. Sneak to let go, or left-click any mob to follow it instead. |
| `/inv` | Open the subject's live inventory: armor, offhand, main inventory and hotbar. Nothing in it can be taken. `/inv bot-b` opens another live subject's from wherever you are. |
| `/hop` | With several feeds: watch the next subject instead, straight from where you are and with the view you had (riding a camera, you arrive riding the next one). `/hop bot-b` picks one. Punching another subject does the same. |
| `/here` | Jump to right behind the subject. `/here bot-b` flies you to another subject in the same world while you keep watching yours. |
| Right-click a chest | See what was in it the last time a subject looked inside, as a normal chest window whose title says how long ago that was and who looked. Nothing in it can be taken. |
| `/status` | Toggle the sidebar: in a world, the subject's health, food, position, dimension, held item and ping, with real game icons; in the lobby, the list of feeds. |
| Roam | Fly anywhere the subject has ever been. What it has loaded now is live; the rest comes from the [world archive](#the-world-archive), and the action bar says how old it is. |
| Lobby | A floating island in a frozen sunset with a portal for every feed. A lit portal takes you to its feed; the label over it says who is on the other side, how many are watching and what they are up to. A feed that is offline has a dark portal, and you can wait there for it. Beside each portal hangs a live map of the land around its subject, with an arrow where they stand. Bounce on the slime pads, climb the stepping stones to the lookout, and bonk the other watchers. |
| Chat | Spectator chat stays among the spectators. |

It also mirrors entities, block changes, sounds, particles, boss bars, scoreboards, the tab list and the locator bar, with the subject marked in aqua. With online mode on, real Mojang accounts and skins are used.

## The web map

Open **http://127.0.0.1:25568** while the server runs.

- **Everything seen, and nothing else.** Stored chunks are drawn as a shaded relief map. Land nobody has loaded stays a blank sheet, so the edge of the known world is the edge of the drawing.
- **Layers.** Terrain, height, biomes, *last seen*, which colours the map by how long ago the subject was there, and *light*.
- **Light.** The land by night, from the light the server itself sent: lamplight glows around torches and lava, block by block, and every place a monster can spawn is red. Bright red spawns day and night (no sky above it), the darker wash only at night. What counts as a place to spawn comes from the game's own rules for each block ([`spawn-26.3.txt`](crates/atlas/data/spawn-26.3.txt)), so leaves, glass, slabs and water aren't marked. Zoomed out, one unlit block still shows. Hover for the exact level. It is the light as of when the subject last had the chunk loaded, and the Overworld's rule (no block light at all): the Nether's monsters also spawn in dim light.
- **Places.** Structures are recognised from what's in the stored chunks: villages by their bells, libraries by their bookshelves, spawners with their mob, strongholds, trial chambers, ancient cities, portals, geodes, bases and more. Click one to fly the view there or copy its coordinates. The rules are two small text files, [`poi.txt`](crates/atlas/data/poi.txt) and [`structures.txt`](crates/atlas/data/structures.txt).
- **Pins.** Right-click (or press and hold) to drop a named banner. Pins are saved by the server and shared by everyone who opens the map.
- **Explore.** Most structures generate on a grid: one candidate per cell, in a fixed corner of it (villages: one per 34×34 chunks, inside the first 26×26). The Explore tab draws that grid, shows how much of each cell's candidate area has been seen, and lists the nearest cells still worth a visit. Put the world seed in `[map] seed` and each cell shows the exact chunk instead.
- **Feed positions.** Each feed is on the map in its current world and dimension: its head in a ring, a point on the ring showing which way it looks, and its name (an arrow where heads are off). An offline feed stays at its last known position. Use the world and dimension selectors to explore other maps.
- **Who's there.** Whatever a feed can see is on the map, live: other players with their head and name, and from closer in monsters, animals and villagers with the face of their kind, boats, minecarts and dropped items as small grey squares. Several of a kind standing together are one face and a number, so a pen of forty cows is a cow and "40". Whatever is in a cave or a mine under the surface only shows from close up, faint, and its card says how far down it is. Feeds of the same world share one picture. A player who walks out of every feed's view stays where they were last seen, faded, with how long ago that was, for a day (or until the server restarts). The list beside the map has everyone in the world, search finds them by name, and *Follow* on a feed's card keeps the view on it. *Layers* is the key: each kind of mark has a switch with the mark beside it, and what you switch off stays off the next time you open the map. Positions are sent once a second, and only what changed.
- **Live, and honest about it.** Where the subjects are is sent ten times a second and they glide between reports. The server says something at least every two seconds; a page that hears nothing for six opens a new connection by itself (so does one that comes back from sleep or from a dead spot), catches up, and meanwhile says so with how long ago it last heard anything. A restart of the server, a proxy in between or an expired sign-in no longer leaves an open map frozen.
- **Animals, later.** Animals are remembered by kind and place (sheep, cows, villagers and the like; not monsters or fish). Search for `sheep` and the map lists where a feed last saw some, how many and how long ago, the most recent first. A herd is forgotten when a subject comes back and finds it gone, or after two weeks. The memory is kept on disk.
- **Containers.** The game only shows a chest's contents to whoever opens it, so the map remembers each look: every chest, barrel, shulker box, furnace, hopper and the like that a subject has opened is marked from close in, and a click lists what was in it and how long ago. Type an item into the search box (`leather`) to see where it is: on the subjects themselves, then in the containers, the most first, with what is packed inside shulker boxes counted too. The newest look wins whichever feed it came from, an ender chest belongs to its player wherever it was opened, and a container that gets broken is forgotten. The mineflayer tap reports containers; the Fabric feeder doesn't yet.
- **Themes.** The map is dark until a viewer chooses light, or whichever their system asks for; the choice is kept in their browser. The terrain and the marks on it are the same on either ground. The page is built from a few named roles (a ground, text, lines, one key colour, and scales for type, space and corners) and a handful of pieces made of them (button, field, tag, panel), all in [`web/src/ui.css`](web/src/ui.css). To give the map your own colours and typeface, point `[map] theme` at a folder with a `theme.css` that sets those roles and the marks' colours at the top of [`web/src/map.css`](web/src/map.css); fonts and images beside it are served under `theme/`.
- **A project.** Point `[map] status` at a JSON file and the map reports on it: a progress line above the list, a *Project* tab with the numbers and what each subject is doing, and the work's boxes shaded on the map. See [A project on the map](#a-project-on-the-map).
- **Heads.** Set `[map] heads` to a picture address with `{uuid}` in it, such as the face endpoint of an [NMSR](https://github.com/NickAcPT/nmsr-rs) skin renderer, and players and subjects are drawn with their heads, on the map and in the list. Creatures get a face the same way: each kind borrows a skin that looks like it ([`web/src/mobs.ts`](web/src/mobs.ts)), sent by its texture id where a player's uuid goes, which NMSR accepts. A kind without a look-alike, or a renderer that doesn't know texture ids, leaves the plain dot of its class: red for monsters, pale for animals. Browsers fetch the pictures themselves, so that service sees who is looking and at whom.
- **Watch in Minecraft.** Set `[map] join_address` to the address spectators join, and the map shows it with a copy button and says how to get to a subject's portal.
- **Links and embedding.** The address bar always holds the current view (`#dimension/x/z/zoom`). Add `?pin=x,z,Label` to point at a spot, or `?embed` for a bare map to put in an iframe; *Copy embed code* writes the tag for you.

The map listens on loopback. Whoever can reach it can see the whole stored world and who is in it, so think before exposing it. It only answers requests addressed to `localhost`, a loopback address or its own `listen` address; if you serve it under another name (a tunnel, a reverse proxy), list that name in `[map] allowed_hosts`. Pins can be edited from the same computer; set `[map] edit_token` to allow it from elsewhere.

Colours are the project's own hand-picked palette ([`assets/palette.txt`](assets/palette.txt)); no game textures are used or shipped. Point `[map] palette` at a file in the same format to change them.

Tools can use the same data over HTTP: `GET /api/w/<world>/<dimension>/structures?near=x,z`, `.../explore?set=villages&near=x,z` and the rest are described in [`web/src/api.ts`](web/src/api.ts).

## The world archive

Every `level_chunk_with_light` packet the subject receives is kept exactly as the server sent it: block sections, biomes, block entities, heightmaps and light. Later block changes are kept alongside, one per block, with the light the server resent since. Nothing is decoded or thrown away, so anything can be derived from it later, and sending an archived chunk to a spectator is one disk read.

- **On disk:** `data/world/<world>/<dimension>/r.<x>.<z>.spr`, one file per 32×32 chunks, about 6.5 KB per chunk. A world is identified by the hashed seed the server sends. Two worlds with the same seed would share an archive; `[archive] world_id` puts a name of your choice in front of the hash to keep them apart.
- **Lookup is O(1):** a region file starts with a table of its 1024 chunks. Nothing is loaded at startup; regions open when someone goes there, and a bounded number stay open.
- **Memory is bounded:** only the chunks the subject has loaded right now are in memory, plus a small cache of recently read ones (`[archive] cache_mb`).
- **The relay never waits for the disk:** the feed queues a write and moves on; a writer thread batches, syncs and compacts. Spectators' reads happen on their own, outside the lock the feed uses. If the disk falls so far behind that the queue fills up (512 MB), new writes are dropped rather than slowing the relay, and that is not kept quiet: the log warns, `spectators ctl status` counts them, and the web map shows a warning to everyone looking at it. A dropped chunk is stored again the next time the subject loads it.
- **Dated by the subject, not by the server:** a tap that restarts or reconnects replays what the subject received in the meantime. Each chunk is stored with the time the subject saw it, and a replay never overwrites something the archive already has from a later moment, so catching up neither rewrites the archive nor makes old terrain look freshly visited.
- **Crash-safe:** records are append-only and checksummed. After a crash, a region replays its tail and drops anything torn; at most the last second of writes is lost.
- **Compaction is local:** when half of a region file is superseded data, that one file is rewritten.
- **Live wins:** a chunk the subject has loaded is always served from the live copy and replaces an archived one a spectator already has.

The map's index (`data/map`) is derived from the archive and can be rebuilt with `spectators map reindex`. Pins live there too and survive a rebuild. `spectators map stats` shows what's stored.

A terrain cache from an earlier version (`data/terrain`) is moved into the archive the next time the subject joins that world.

## Feeding it

| Subject | How |
| --- | --- |
| A human player | Install the Fabric jar as described [above](#spectate-yourself-in-normal-minecraft). |
| A mineflayer bot | Load [`feeders/mineflayer.js`](feeders/mineflayer.js) in the bot: `require('./feeders/mineflayer.js')(bot, { port: 25567 })`. It needs the raw packet recorder from the bundled bot's `bot.js` (`globalThis.rawLog`, records of `{ state, name, buf, t }`), because the camera replays everything since login. |
| The bundled bot | `mise run bot:setup`, then `mise run bot:start`. It loads the tap by itself. See [bot/](bot/README.md). |
| Anything else | Implement the [feed protocol](#feed-protocol). |

### Watching several feeds

Replace the single `[feed]` table with one `[[feeds]]` per tap:

```toml
[[feeds]]
name = "bot-a"
addr = "127.0.0.1:25567"
world = "survival"

[[feeds]]
name = "bot-b"
addr = "127.0.0.1:25569"
world = "survival"
```

Set `BOT_SPECTATOR_PORT` separately in each mineflayer bot, or pass its port to the tap directly. A Fabric feeder uses the listen address in its own config. For control-panel injection, place `[feeds.inject]` beneath the corresponding entry with the same fields as `[feed.inject]`.

With multiple feeds, viewers start on the island, where every feed has its own portal: in the order they are configured, from left to right as you arrive. Walk through a lit portal, click a live name in chat, or run `/watch bot-a` from anywhere. From one feed, `/hop` goes straight to the next. Watchers on the same feed see each other's heads. A feed disconnect returns its viewers to the island, in front of its portal. The island has portals for the first twelve feeds; any more are reached through the list.

The map beside a portal is four map items in glowing frames: 256 blocks across, a pixel a block, north up, drawn from the chunks the subject has loaded and redrawn every two seconds while someone is on the island. It follows the subject in strides of 64 blocks, so it holds still while they work in one place. When a feed goes offline its map stays as it was: where the subject was last seen. Only approved spectators are shown the maps.

Use the same `world` for feeds watching the same server and a different value for each independent server. The archive groups observations by this name, the server's seed hash, and dimension. Full chunks replace older bases. Block changes from either feed survive an older base or an older change to the same block. Taps supply observation times, with arrival order breaking ties in memory. An archived snapshot takes precedence over a historical replay from the same second because the disk format stores whole seconds.

#### Subjects in the same world

Feeds whose subjects are in the same world and dimension share it. Watching one, you also see:

- **the others' terrain, live.** What any of them has loaded is streamed as it changes, not from the archive. Where two have the same chunk loaded, the watched subject's feed is the one that tells you about it.
- **the others themselves**: their player where they stand, moving, swinging and breaking blocks, with what they wear and hold, and a gold mark on the locator bar (unless the server already puts them there). While the watched subject can see another one, the server's own player is shown; out of its sight, the player is placed from the other feed. The vanilla spectator menu teleports to them, like `/here bot-b`.

The mobs, players and sounds around another subject stay with its own feed: `/hop` takes you there. Subjects share a world when their feeds have the same `world` (or none), the server reports the same seed hash, and they are in the same dimension. That is only true to life on one server, so give feeds on different servers different `world` names.

To keep an existing archive and its pins, leave `world` unset for feeds joining that world and keep your existing `[archive] world_id` setting. This also preserves a seed-only archive when no ID was configured. If upgrading a pre-archive `data/terrain` cache, list its original feed first.

### The land in three dimensions

*3D*, beside the layers, shows the land around the middle of the map as columns you can turn: with a finger, drag to turn and tilt the land, two fingers to move it, pinch to zoom; with a mouse, drag to look around (the view goes the way the mouse goes, as in the game), shift-drag to move, scroll to zoom. It is drawn from the same tiles as the flat map and follows them as they change, with the subjects and other players standing on it. `?view=3d` opens the map on it.

With a keyboard it flies the way the game's spectator mode does: click the land to take the mouse and look around (Esc gives it back), W A S D to fly along the ground in the direction faced, Space up, Shift down, W twice to go faster, and the wheel for the speed while flying. Ctrl is the sprint key too, but only in full screen: in a browser tab Ctrl+W closes the tab and no page can prevent that. The keys are shown once, until the first is used. On the flat map W A S D and the arrow keys move it and + and - zoom.

Browser extensions that steer pages with single letters (Vimium and the like) keep such keys from a page unless a text field has the keyboard, so while the map is steered with a mouse an unseen one has.

The buttons at the top left choose whom the view follows: it then stays behind and above that subject and turns as they turn, with the other players as heads and the creatures around as dots. Dragging still turns the eye around them; moving the view lets go.

With a project that has a target `surface` (below), three ways of looking at it are offered:

- **Now**: the land as it is. Ground above the target is tinted, the more the higher it stands; ground that has to be filled is tinted in the key colour.
- **To cut**: the ground as the project will leave it, with what still stands above it see-through.
- **Target**: the finished land, in the design's own colours and with what it stands on the ground, if the project supplies a design.

It is a height map, not the world: one top block and one height per column. So there are no caves, overhangs, trees with air under them or builds with rooms, and the side of a cliff is one earth colour whatever it is made of. It shows a square of 320 columns (192 on a narrow screen) around the point looked at.

### A viewer with real blocks

The map can also hand the world to a 3D viewer of your own: a page that draws real blocks from a subject's point of view, with whichever renderer you choose. spectators ships none. A renderer worth using needs the game's block models and textures, and those are Mojang's: they don't belong in this repository or its releases. What it does is serve your viewer and give it the world to draw.

Point `[map] viewer` at a folder with an `index.html` and whatever it loads. The folder is served under `view/`, and each subject's card on the map gets *Watch in 3D*, which opens `view/#<name>`. The map's own *3D* then opens the viewer too, where the map is looking and with nobody to follow: `view/?world=<id>&dimension=<id>&at=x,y,z,yaw,pitch` (the eye's place and the game's angles), and the land as columns becomes *Project*, shown when a project says where the land is heading. Only files in that folder are served, by plain names (page, scripts, styles, WebAssembly, pictures, fonts, JSON). Whoever can open the map can open the viewer; if its files shouldn't go to everyone the map goes to, give `view/` a rule of its own in whatever sits in front.

The viewer gets its data from two places:

- `GET /api/w/<world>/<dimension>/chunk/<x>/<z>` is one chunk as the game sent it: `(length: u32, packet)*`, gzipped. The first packet is the server's `level_chunk_with_light` (its id, then its body), the rest are the block updates, block entity data and light update that came after it, in the order to replay them. A chunk a subject has loaded right now is served as it stands (`x-live: 1`), any other from the archive, and `404` means nobody has seen it.
- `GET /api/view/<name>` is a feed as server-sent events: `place` (the world, the dimension and its height limits, the subject's name and id) when it changes, `pose` (`[x, y, z, yaw, pitch, on_ground]`, up to twenty times a second), `chunk` and `forgot` (`{x, z}`) as the subject loads and unloads chunks, `blocks` (`[[x, y, z, state], …]`) as blocks change, `light` (`{x, z}`: ask for that chunk again), `moved` (another dimension, or too far behind: start over) and `offline`. What other subjects in the same world load and change arrives on the same stream, since it is the same land.

Packets and block states are Minecraft 26.3's, so a renderer that reads the game's chunk packets can be fed without translating anything.

### A project on the map

The map can report on something the subjects are working on: a dig, a build, a farm. It doesn't work the numbers out. You write them to a JSON file, from a script, a cron job or the bot itself, and name the file in `[map] status`. The map reads it again whenever it changes and tells every open page. Write it to a temporary name and rename it, so it is never read half-written; a file caught halfway is ignored until it is whole.

Every field is optional:

```json
{
  "title": "Levelling the hill",
  "summary": "Down to y 70, west to east.",
  "updated": 1767225600,
  "progress": { "done": 41250, "total": 96000, "unit": "blocks" },
  "numbers": [
    { "label": "last hour", "value": "3,120", "icon": "pace" },
    { "label": "still above the plan", "value": "54,750", "icon": "scan", "parts": [{ "label": "soil", "value": 12400 }, { "label": "stone", "value": 42350 }] }
  ],
  "breakdown": {
    "label": "By zone",
    "rows": [{ "label": "west slope", "done": 0.82, "parts": [{ "label": "stone", "value": 5100 }], "note": "held: a cave mouth the plan keeps" }]
  },
  "history": { "label": "Blocks a minute, last hour", "values": [40, 52, 0, 61] },
  "subjects": [
    {
      "name": "bot-a",
      "doing": "cutting",
      "detail": "waiting for the server to confirm a batch",
      "numbers": [{ "label": "Last ten minutes", "value": 390 }],
      "history": { "values": [84, 0, 66, 67] }
    }
  ],
  "areas": [{ "dimension": "minecraft:overworld", "box": [-64, -32, -49, -17], "done": 0.6, "label": "west" }],
  "surface": {
    "dimension": "minecraft:overworld", "x0": -64, "z0": -32,
    "rows": [[70, 70, null], [70, 69, 69]],
    "tops": [[null, 75, null], [null, null, null]],
    "cover": [[0, 1, null], [0, 0, 2]],
    "colours": ["#62a336", "#4a8f28", "#3f6fd8"]
  }
}
```

- `updated` is in unix seconds. Numbers older than five minutes are marked as no longer updating.
- `progress` draws the bar; `done` over `total` is the share.
- A number is a tile: the amount, a few words under it, and a sign beside it if it names one (`dig`, `place`, `walk`, `eat`, `fight`, `store`, `craft`, `wait`, `left`, `pace`, `scan`, `hand`). `parts` says what it is made of, as small labelled amounts under it. Keep labels to a few words; the `summary` is tucked under *How this is counted* for whoever wants the long version.
- A `breakdown` is the work by part, shut until someone opens it: each row has a name, how far it is (`done`, 0 to 1), what is left in it as `parts`, and a `note` for why it waits.
- A `history` is drawn as a small line, oldest value first.
- A subject's `name` is the feed's name: pressing its line shows it on the map.
- An area's `box` is `[x0, z0, x1, z1]` in blocks, both corners included, and `done` is a share from 0 to 1. What is left is shaded, the more the darker. `world` and `dimension` say where it is; without them it is drawn in every one.

- A `surface` is where the work is heading: the y of the top block of each column when it is done, as rows going south from `z0`, each going east from `x0`, with `null` where the project has no say. The [3D view](#the-land-in-three-dimensions) draws the land against it. A surface may also say what the finished work looks like: `colours` (up to 256, as `#rrggbb`), `cover` (per column, which colour its top is; `null` keeps the colour the land has now) and `tops` (per column, the y of the top of whatever stands on the ground by then, a tree's crown, a boulder, a pond's surface; `null` where that is the ground). With a design, *Target* and *To cut* in the 3D view draw it instead of today's land cut to height, and *Project design* in the layers lays it over the flat map. Its rows are sent to a page once, not with every change of the file.
- A file that isn't a JSON object, or is larger than 4 MiB, is ignored.

Anyone who can open the map can read the file, so put nothing in it that they shouldn't see.

### What the subjects are doing

A second file, named in `[map] activity`, says what each subject is doing right now. It is meant to be rewritten every second, changed or not, by whatever drives the subjects; the map tells every open page within a tenth of a second. Write it the same way: to a temporary name, then rename.

```json
{
  "updated": 1767225600,
  "subjects": [
    {
      "name": "bot-a",
      "dimension": "minecraft:overworld",
      "state": "walking to work",
      "tone": "move",
      "reason": "to the west corner of the dig",
      "holding": "iron_pickaxe",
      "route": [[-40, 70, 12, "walk"], [-41, 70, 12, "walk"], [-42, 71, 12, "jump"], [-43, 71, 12, "dig"]],
      "at": 1,
      "target": [-60, 70, 8],
      "area": [-64, -32, -49, -17],
      "trail": [[-36.5, 70, 12.5], [-38.2, 70, 12.5]],
      "bag": [{ "item": "cobblestone", "count": 412 }, { "item": "torch", "count": 38 }],
      "recent": [{ "text": "dug 14 blocks", "seconds": 9, "kind": "dig" }, { "text": "walked 31 blocks", "seconds": 7, "ok": false, "kind": "walk" }]
    }
  ]
}
```

Every field but `name` is optional, and `name` is the feed's name.

- `state` is a word or two, shown as a chip on the subject's card and in the *Project* tab. `tone` colours it: `work`, `move`, `wait`, `danger` or `idle`. `reason` is the line under it: what it is waiting for, where it is going.
- `route` is the cells of the path it follows, in order, each with how the step there is taken: `walk`, `jump`, `drop`, `dig`, `place`, `swim` or `climb`. `at` is the cell it is on. The file is always a moment old, so the map doesn't take `at` at its word: the line starts at the subject's own marker and runs on from the cell nearest to it, and a subject more than six blocks from every cell has left that route, which is then not drawn. The map draws what is still ahead as a line, coloured by the kind of step, so a route that digs or climbs where it could walk shows at a glance.
- `target` is where it is heading, drawn as a ring. Leave it out while that isn't known: a route planned a stretch at a time doesn't end where the trip does.
- `area` is the box it works in, `[x0, z0, x1, z1]`, both corners included, drawn as a dashed outline. While the subject is somewhere else the outline is fainter and empty: its work, but not where it is.
- `trail` is where it has just been, oldest first, drawn as a faint line that ends at its marker.
- `recent` is the last things it did, newest first, each with how long it took; `"ok": false` marks one that failed, and `kind` picks the sign beside it (the same names as a number's `icon`). Six are shown.
- `holding` and `bag` (what it carries, the most of first, twelve shown) are drawn as pictures of the items when the site has pictures: `[map] items` is where, a URL with `{name}` in it, such as `theme/items/{name}.png` for a folder `items` in the theme. spectators ships none, since the game's art is Mojang's. Without pictures the held item is named and the bag is left out.
- A file that isn't a JSON object, or is larger than 256 KiB, is ignored. One that hasn't been rewritten for five seconds is stale: it is no longer served, and a page that hasn't heard for four takes everything it said off the map. What is shown is what is true now, or nothing.

The flat map and the [3D view](#the-land-in-three-dimensions) both draw it, and *Routes and work areas* in the layers turns the lines off. `GET /api/activity` returns the file as it is, and the event stream sends it as `activity` whenever it changes, for anything else that wants to draw it. As with the project's file, anyone who can open the map can read it.

## Sharing it

By default spectators listens on loopback only. Before letting other people in:

1. Copy `spectators.example.toml` to `spectators.toml`, then set `require_approval = true` under `[access]` and add yourself to `admins`.
2. Keep `online_mode = true` so Mojang verifies every account.
3. Expose **only** the spectator port (25566), using port forwarding, a TCP tunnel or SSH: `ssh -N -L 25566:127.0.0.1:25566 you@host`. Never expose the feed port (25567). It carries the subject's world and inventory.

Newcomers wait in a separate lobby until an admin approves them. Approval works through a clickable prompt in chat, `/approve <name>` in game, or from a shell:

```bash
mise run ctl -- status
mise run ctl -- pending
mise run ctl -- approve <player>      # also: deny, revoke, kick, approved
```

`status` lists everyone who is connected and where they are: watching a feed, in the lobby, or waiting for approval. It also counts connections that are still logging in. Restarting drops all of them, so restart when it says `0 connected`.

Approvals are saved in `data/approved.json`. The server list hides watcher names by default, and `public_subject_name` can replace the subject's name there. Every setting is optional and documented in [`spectators.example.toml`](spectators.example.toml).

To keep it running, start it from something that restarts it, such as a systemd unit with `Restart=on-failure`. If a part that must keep going fails (a feed's task, the lobby, anything that panics), spectators doesn't carry on half-working with a frozen picture: it logs what failed, saves the terrain and exits with an error.

## Performance

Measured on a desktop with a mining bot on a busy server as the subject and three spectators in its world:

| | |
|---|---|
| CPU, steady | about 0.3% of one core |
| CPU, a spectator joining | about 15 ms (pre-compressed chunks) |
| Memory | about 20 MB resident |
| Bandwidth per spectator | about 3 MiB of initial terrain, then live packets only |
| Tap overhead in the subject | negligible: event-loop delay p99 5 ms, no stalls on joins |
| World archive on disk | about 6.5 KB per chunk |

Each packet is compressed once and shared by every spectator, so extra spectators cost little. There's no hosted part and nothing to pay for.

### At a million chunks

Two synthetic benchmarks build a world of 1,000,000 chunks (1024 region files) on one desktop NVMe drive. Run them with `cargo run --release -p spectators-archive --example archive_bench` and `mise run map:bench`.

| Archive, 6.5 KB payloads, fsync on | |
|---|---|
| Ingest until durable | 29,000 chunks/s (190 MB/s) |
| Disk | 6,551 bytes per chunk, 0.7% over the payload |
| Open the archive and read the first chunk | 0.2 ms (nothing is scanned at startup) |
| Random chunk read from disk, payload cache off | p50 53 µs, p99 99 µs |
| The same after closing and reopening the archive | p50 9 µs, p99 17 µs |
| "Is this chunk stored?" | 5 million lookups/s |
| Rewrite 20% of the chunks and patch another 20% | 5 s, 11 region compactions |

| Archive and map index together, small synthetic chunks | |
|---|---|
| Ingest, decode, index and draw tiles | 14,500 chunks/s end to end |
| Index (places, coverage, tile versions) | 1.5 MB |
| Map tiles, all eight zoom levels | 580 MB in 1376 files |
| Structures nearest a point | p50 1.2 ms, p99 1.6 ms |
| Explore: nearest placement cells still worth visiting | p50 0.7 ms |
| Placement grid, 40×40 cells | p50 1.4 ms |
| Points of interest in a 2048-block box | p50 0.2 ms |
| Read one tile | p50 0.01 ms |
| Peak memory | 101 MB |

A real feeder delivers at most a few hundred chunks a second, so the writer and the indexer idle almost all the time.

## Feed protocol

The feed is TCP. Frames in both directions are `[u32 big-endian length of the rest][u8 type][payload]`.

From the tap:

| type | payload |
|---|---|
| 1 `HELLO` | JSON `{username, uuid, entityId}`. Starts a session and resets the cache. |
| 2 `CONFIG` | A clientbound configuration packet, exact bytes (id + body). |
| 3 `PLAY` | A clientbound play packet, exact bytes. |
| 4 `POSE` | `f64 x, f64 y, f64 z, f32 yaw, f32 pitch, u8 on_ground`, sent when it changes. |
| 5 `STATUS` | JSON `{health, food, x, y, z, dim, held, heldId, ping, doing}`. `doing` is optional: a short line on what the subject is up to, shown over its portal in the lobby. |
| 6 `CHAT` | JSON `{json, plain}`: a player chat line, already decoded. |
| 7 `HISTORY_DONE` | The replay of everything from before the connection is complete. |
| 8 `POSITIONS` | JSON `{req, bot: pose, entities: [{id, uuid, x, y, z, yaw, pitch, headYaw, onGround}]}`. |
| 9 `SWING` | The subject swung its arm. |
| 10 `DIG` | JSON `{x, y, z, ms}` when digging starts, or `{end: true}`. |
| 11 `EQUIPMENT` | JSON `{slots: [hex × 6]}`: main hand, offhand, feet, legs, chest, head (raw item stacks). |
| 12 `OFFLINE` | JSON `{reason}`: the subject left. A new `HELLO` follows when it's back. |
| 13 `INVENTORY` | JSON `{slots: [hex × 46]}` in player-window order. |
| 14 `TIME` | `u64` unix milliseconds: when the subject received the packets that follow, until the next `TIME`. Optional. |
| 15 `CONTAINER` | JSON `{t, at: [x, y, z], also?, block, dim, menu, title?, size, slots: [hex], packed?}`: a container window the subject has open, with the block it belongs to (`also` is the other half of a double chest), the container's own slots as raw item stacks, and `packed`, `[[item id, count]]` for everything inside the shulker boxes and bundles among them. Sent when the window's contents arrive and again when they change. Optional. |

To the tap: `0x81` with JSON `{req}` asks for a `POSITIONS` reply. Joins use it to place every entity exactly where the subject sees it, in stream order.

Frame types a side doesn't know are skipped, so a newer tap works with an older server and the other way round. A tap that sends `TIME` sends one whenever the second changes, in the replay and live. Without it everything is dated by when the server heard it, which after a reconnect is the time of the replay. The tap's clock and the server's should agree; they usually run on the same machine.

The mineflayer feeder fills `doing` from its `activity` option, a function the embedding bot supplies: `start(bot, { activity: (bot) => 'mining diamonds' })`. The lobby shows at most 48 characters of it, on one line, to approved spectators only. Without it the label says which dimension the subject is in.

Packets must be the exact bytes the server sent. mineflayer's protocol library rewrites `set_equipment` buffers while parsing them, so the mineflayer feeder puts those bits back.

## Development

```bash
mise trust
mise run setup       # bundle the web map (Bun), then build the Rust server that embeds it
mise run web:check   # type-check, test and bundle the web map
mise run mod:build   # Java 25, Gradle wrapper, tests and a jar in feeders/fabric/build/libs
mise run mod:test    # Fabric feeder tests
mise run bot:setup   # install the patched dependencies for the bot checks
mise run check       # Rust formatting, Clippy, tests, bot checks and the Fabric build
```

The [offline multiplayer test](feeders/fabric/TESTING.md) exercises the packaged mod, the camera and a vanilla spectator. The Fabric feeder retains 96 MiB of replay history. After that fills, it keeps configuration, login and recent play packets. A camera connecting much later can miss older chunks or entities until the game server sends them again.

Every packet spectators builds itself is pinned byte for byte by golden tests in `src/protocol/packets.rs`. The expected bytes come from the real 26.3 encoders: a small Java harness runs the server jar's own codecs ([`tools/vanilla/`](tools/vanilla/README.md)).

### Building a space

The island design lives in `src/lobby/island.rs` and uses world coordinates. Where things stand (the portals, the landing spot, the stepping stones) is worked out in `src/lobby/layout.rs`, and [`src/lobby/sketch.txt`](src/lobby/sketch.txt) shows the result from above; a test keeps that drawing true, so a change to the layout shows up in it. `cargo test hub_sketches -- --ignored --nocapture` draws the island for other numbers of feeds.

A structure is an ordinary function that takes a `&mut Structure` and an origin. For example, a lookout with a light on each corner:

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

To use it:
- Call `lookout(&mut b, (4, FLOOR + 3, 0))` in `island::build`, and use `b.ring(...)` for circular decoration.
- Block constants live in `protocol/ids.rs`. To add a state, run `python3 tools/block-state.py /path/to/reports/blocks.json 'purpur_pillar[axis=x]'`.
- The island fixture checks the complete packet stream, so an intentional redesign needs a new reviewed fixture, and a new sketch.

Floating decorations are `Display::new(id, (x, y, z))` in `lobby/mod.rs`, using `display.text(caption, scale)` or `display.item(item, scale)`. The maps beside the portals are in `lobby/maps.rs`: a `Painter` draws a feed's `Picture` with the game's own map colours ([`map-colors-26.3.txt`](crates/atlas/data/map-colors-26.3.txt), printed from the game by `tools/vanilla/MapColors.java`), and each session sends its client the pixels that changed. What a portal says about its feed is a `Plaque`; each session compares the plaques its client is showing with the feeds twice a second and sends what changed, so anything added to a plaque stays current by itself.

Each command in `session/commands.rs` declares its aliases, availability, completion source, help, optional menu button and handler:

```rust
command!(["echo_player"], Admin, OnlinePlayer, "Echo a player name.", None,
    |s, name| s.say(Text::new(name.to_owned())).await),
```

A sidebar line is a row in `sidebar_packets`:

```rust
lines.push(row(Text::block("grass_block_side"), format!("Altitude {:.0}", s.y)));
```

### Layout

```
src/
  main.rs          CLI: run, ctl
  config.rs        spectators.toml
  protocol/        codec (varints, framing), text (components, icons), crypto, ids, packets
  net.rs           framed, compressed, encrypted connections
  feed.rs          the link to the tap
  world.rs         the subject's world: what's cached, what's forwarded
  terrain.rs       live chunks, and the hand-over to the world archive
  map/             the map index (tiles, places, coverage, pins), who's in view, and its HTTP server
  hub.rs           shared state and events
  session/         a spectator: login, play loop, commands, the other subjects in the world (shared.rs)
  space.rs         space state, player membership and gameplay input
  lobby/           the hub island: layout, portals and their labels, the maps beside them, display entities
  access.rs        admins and approvals
  control.rs       the ctl socket
crates/
  archive/         the world archive: region files, recovery, compaction
  atlas/           chunk packets into map tiles, points of interest and structure placement
web/               the map in the browser (TypeScript, WebGL 2, built with Bun)
feeders/
  fabric/          the client-only Fabric mod for human players
  mineflayer.js    the tap for mineflayer bots
bot/               the survival bot we built this for (optional)
```

## License

[MIT](LICENSE). The bundled bot builds on [PrismarineJS](https://github.com/PrismarineJS) and on the authors of the unmerged 26.3 pull requests it pins. Thank you all.
