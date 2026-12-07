# Checking against the real game

These run the 26.3 **server jar's own codecs**, so the protocol details in this repo don't rest on
anyone's reading of the format.

- `Golden.java` prints the exact bytes vanilla encodes for every packet spectators builds itself; the
  golden tests in `src/protocol/packets.rs` hold the Rust builders to them.
- `Decode.java` decodes a captured session (`<state> <packet id> <hex>` per line, as written by a raw
  test client) with the vanilla codecs, rebuilding the synced registries from the capture's own
  configuration packets, and reports any packet that doesn't decode cleanly. The session tests
  write such a capture when asked: `SPECTATORS_CAPTURE=capture.txt cargo test session:: -- --test-threads=1` records
  everything their scripted clients are sent, the lobby included.

`Placement.java` prints random-spread candidates and obfuscated seeds for the atlas golden tests.
`AtlasChunk.java` emits their synthetic chunk packet body as hex (`CHUNK`), the same chunk with
light (`LIT`) and a light update for it (`LIGHT`). Compile and run both like `Golden`.

`SpawnFloors.java` asks the game where a monster may spawn, for every block state, and prints
`crates/atlas/data/spawn-26.3.txt` (`java -cp ".:$CP" SpawnFloors > spawn-26.3.txt`).

`MapColors.java` asks the game which colour a map item draws every block state in, and prints
`crates/atlas/data/map-colors-26.3.txt` the same way: the lobby's maps are drawn from it.

Setup: get the 26.3 server jar, run `java -DbundlerMainClass=net.minecraft.data.Main -jar server.jar --reports`
once (it unpacks the real jar to `versions/26.3/` and its libraries to `libraries/`), then:

```sh
CP="versions/26.3/server-26.3.jar:$(find libraries -name '*.jar' | tr '\n' ':')"
javac -cp "$CP" Golden.java Decode.java
java -cp ".:$CP" Golden
java -cp ".:$CP" Decode capture.txt
```
