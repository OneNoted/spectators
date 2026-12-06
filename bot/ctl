#!/usr/bin/env bash
# ./ctl status | stop | log [n] | shot | cmd '<command>' | eval '<js>'
case "$1" in
  status) curl -s 127.0.0.1:3007/status ;;
  stop)   curl -s 127.0.0.1:3007/stop ;;
  log)    curl -s "127.0.0.1:3007/log?n=${2:-40}" ;;
  shot)   curl -s -m 90 127.0.0.1:3007/shot ;;
  cmd)    curl -s -m "${CTL_TIMEOUT:-60}" -X POST --data-binary "$2" 127.0.0.1:3007/cmd ;;
  eval)   curl -s -m "${CTL_TIMEOUT:-600}" -X POST --data-binary "js $2" 127.0.0.1:3007/cmd ;;
  *) echo "usage: ctl status|stop|log [n]|shot|cmd '<command>'|eval '<js>'" ;;
esac
echo
