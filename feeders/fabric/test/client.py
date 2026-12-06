"""Start an offline 26.3 subject or vanilla viewer in its own fixture directory."""
import argparse
import json
import os
from pathlib import Path
import shutil
import urllib.request

from minecraft_launcher_lib import command, install

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("directory", type=Path, help="isolated test game directory")
parser.add_argument("--viewer", action="store_true", help="launch unmodified Minecraft on 35566")
parser.add_argument("--jar", type=Path, help="packaged Fabric feeder for the subject")
args = parser.parse_args()
game = args.directory.resolve()
game.mkdir(parents=True, exist_ok=True)
version = "26.3"
if not args.viewer:
    if not args.jar:
        parser.error("--jar is required for the subject")
    version = "fabric-loader-0.20.1-26.3"
    profile = game / "versions" / version / f"{version}.json"
    if not profile.exists():
        profile.parent.mkdir(parents=True, exist_ok=True)
        with urllib.request.urlopen("https://meta.fabricmc.net/v2/versions/loader/26.3/0.20.1/profile/json") as src:
            profile.write_bytes(src.read())
    (game / "mods").mkdir(exist_ok=True)
    shutil.copyfile(args.jar, game / "mods" / "spectators.jar")
    (game / "config").mkdir(exist_ok=True)
    (game / "config" / "spectators.json").write_text(json.dumps({"enabled": True, "address": "127.0.0.1:35567"}))
install.install_minecraft_version(version, str(game))
options = {
    "username": "VanillaViewer" if args.viewer else "FabricSubject",
    "uuid": "eba573441d8144bd905ba46b070d559d" if args.viewer else "0bed36728d094db09c32d22cfed95237",
    "token": "0",
    "executablePath": str(Path(os.environ["JAVA_HOME"]) / "bin" / "java"),
    "jvmArguments": ["-Xmx1500m", "-XX:ActiveProcessorCount=4",
                     "-Dhttp.proxyHost=offline.invalid", "-Dhttps.proxyHost=offline.invalid"],
}
if not (game / "options.txt").exists():
    (game / "options.txt").write_text("onboardAccessibility:false\nrenderDistance:3\nmaxFps:30\npauseOnLostFocus:false\n")
launch = command.get_minecraft_command(version, str(game), options)
launch += ["--quickPlayMultiplayer", f"127.0.0.1:{35566 if args.viewer else 35565}"]
os.chdir(game)
os.execv(launch[0], launch)
