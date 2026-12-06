# The 26.3 dependency build

From the repository root, run `bash scripts/setup-deps.sh`. With mise, `mise run setup` also builds spectators. Setup never logs in to Minecraft. A plain npm installation provides the released JavaScript packages and lint tools. Run setup again after replacing `node_modules/` to restore 26.3 support.

| Upstream | Integrated pull requests |
| --- | --- |
| minecraft-data | [1345](https://github.com/PrismarineJS/minecraft-data/pull/1345), [1346](https://github.com/PrismarineJS/minecraft-data/pull/1346), [1348](https://github.com/PrismarineJS/minecraft-data/pull/1348), [1353](https://github.com/PrismarineJS/minecraft-data/pull/1353), [1354](https://github.com/PrismarineJS/minecraft-data/pull/1354) |
| node-minecraft-protocol | [1553](https://github.com/PrismarineJS/node-minecraft-protocol/pull/1553) |
| mineflayer | [4206](https://github.com/PrismarineJS/mineflayer/pull/4206), [4245](https://github.com/PrismarineJS/mineflayer/pull/4245), [4257](https://github.com/PrismarineJS/mineflayer/pull/4257) |
| prismarine-chunk | [347](https://github.com/PrismarineJS/prismarine-chunk/pull/347) |

The setup script pins each PR to a full commit ID and integrates it in a shallow checkout under `deps/`. The data merge ignores trailing whitespace because two branches edited the same YAML flags. Completed checkouts are reused on subsequent runs. If you have an older hand-built checkout in that directory, move it aside before running setup.

The root lockfile supplies the npm dependencies. Setup links the three JavaScript checkouts into `node_modules/`, links the merged data inside the `minecraft-data` wrapper, and regenerates its version index. The separate viewer project uses its own lockfile and prismarine-viewer ^1.33.0 under `deps/viewer` so translating blocks for the browser does not replace the bot's protocol data.

Two small fixes sit on top:

- The [digging patch](mineflayer-digging-enchants.patch) treats non-array enchantments as an empty list. This keeps Mineflayer's dig-time calculation working for 26.3 item components.
- The npm release of prismarine-physics 1.11.1 needs 26.2 and 26.3 in its `proportionalLiquidGravity` and `climbUsingJump` feature lists. Setup updates those lists idempotently. See [physics PR 157](https://github.com/PrismarineJS/prismarine-physics/pull/157).
