# Test a packaged feeder offline

Use three free loopback ports. This fixture uses 35565 for the vanilla server, 35566 for spectators and 35567 for the mod. Run the commands from the repository root in Bash. Set `T`, `JAVA_HOME` and `SERVER_JAR` to the same values in each terminal. `JAVA_HOME` is a Java 25 JDK, and `SERVER_JAR` is the vanilla 26.3 server jar from Mojang. The test uses a new world, a dedicated control socket and separate game profiles.

```bash
export JAVA_HOME=/path/to/jdk-25
export SERVER_JAR=/path/to/server-26.3.jar
export T=$(mktemp -d)
mkdir -p "$T/server"
mise run mod:build
mise run bot:setup
cargo build --locked
python -m venv "$T/venv"
"$T/venv/bin/pip" install minecraft-launcher-lib==8.0
cat >"$T/server/server.properties" <<'PROPERTIES'
server-ip=127.0.0.1
server-port=35565
white-list=false
online-mode=false
enforce-secure-profile=false
difficulty=peaceful
view-distance=3
simulation-distance=3
PROPERTIES
cat >"$T/spectators.toml" <<TOML
listen = "127.0.0.1:35566"
online_mode = false
control_socket = "$T/camera.sock"
[feed]
addr = "127.0.0.1:35567"
TOML
```

After accepting Minecraft’s server EULA, launch the 26.3 server in the fixture directory. The debug options enable the vanilla reconfiguration test command.

```bash
echo eula=true > "$T/server/eula.txt"
(cd "$T/server" && "$JAVA_HOME/bin/java" -DMC_DEBUG_ENABLED=true -DMC_DEBUG_DEV_COMMANDS=true -Xmx1G -jar "$SERVER_JAR" nogui)
```

In separate terminals, start the camera and the subject. The launcher downloads public game files, uses a dummy offline identity and connects only to the fixture. The test requires Xvfb or an existing display. For an existing display, omit `xvfb-run -a`.

```bash
target/debug/spectators --config "$T/spectators.toml"
```

```bash
LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a "$T/venv/bin/python" feeders/fabric/test/client.py "$T/subject" --jar feeders/fabric/build/libs/spectators-fabric-0.2.0.jar
```

When the server console reports that FabricSubject joined, set two identifiable items from that console.

```text
item replace entity FabricSubject hotbar.0 with minecraft:diamond[minecraft:custom_name="Spectator test"] 7
item replace entity FabricSubject armor.head with minecraft:diamond_helmet
```

Check the camera status, then use a spectator built on the bot’s pinned protocol decoder. It verifies a terrain payload, the subject’s player entity and UUID, and both items through the spectator’s `/inv` command, including the diamond stack’s custom-name component.

```bash
target/debug/spectators --config "$T/spectators.toml" ctl status
mise exec -- node feeders/fabric/test/watch.cjs
```

To join with an unmodified graphical client, run:

```bash
LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a "$T/venv/bin/python" feeders/fabric/test/client.py "$T/viewer" --viewer
```

Stop and restart only the fixture camera while the subject stays connected. Run the protocol check again to exercise late replay. To test reconfiguration, enter `debugconfig config FabricSubject` in the upstream console, followed by `debugconfig unconfig 636f49d0-c677-386a-8754-0720e32d1321`. Re-run the spectator check. To exercise the uncompressed pipeline, set `network-compression-threshold=-1` in the fixture server properties, restart that server, and reconnect the subject. Leaving multiplayer should change the camera status to offline.

For Windows, omit `control_socket` from the test TOML and run `spectators.exe -c spectators.toml ctl status` to exercise the default local named pipe.
