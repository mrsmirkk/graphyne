#!/usr/bin/env bash
# Every debugger on Linux, the way the IDE drives it: dap_check (crates/graphyne-dap/examples)
# stops at a breakpoint, reads `total`, evaluates it, steps a line and runs each program in
# .github/debug-fixtures to its end. Adapters are downloaded into a fresh state folder, as on a
# new computer. A language whose toolchain is missing here is skipped, not failed.
#
#   linux-debuggers.sh <dap_check binary> <fixtures folder> [language…]
set -u
check="$(realpath "$1")"
fixtures="$(realpath "$2")"
shift 2

work="${RUNNER_TEMP:-/tmp}/graphyne-debuggers"
rm -rf "$work"
mkdir -p "$work/logs"
cp -r "$fixtures" "$work/src"
export GRAPHYNE_STATE_DIR="$work/state"

# language | file | breakpoint line | tools it needs
cases='
python|python/app.py|3|python3
c|c/app.c|5|gcc
cpp|cpp/app.cpp|5|g++
rust|rust/src/main.rs|3|cargo
go|go/main.go|7|go
js|js/app.js|3|node
ts|ts/app.ts|3|node
ruby|ruby/app.rb|3|ruby
php|php/app.php|3|php
lua|lua/app.lua|3|
csharp|csharp/Program.cs|6|dotnet
java|java/App.java|4|javac
kotlin|kotlin/app.kt|3|kotlinc java
scala|scala/app.scala|4|scala-cli
dart|dart/app.dart|3|dart
'

summary="${GITHUB_STEP_SUMMARY:-/dev/null}"
{
  echo "### Debuggers on Linux"
  echo
  echo "| Language | Result | Adapter | Time |"
  echo "|---|---|---|---|"
} >>"$summary"

failed=0
while IFS='|' read -r lang file line tools; do
  [ -z "$lang" ] && continue
  if [ $# -gt 0 ] && ! printf '%s\n' "$@" | grep -qx "$lang"; then
    continue
  fi
  missing=""
  for t in $tools; do
    command -v "$t" >/dev/null 2>&1 || missing="$missing $t"
  done
  if [ -n "$missing" ]; then
    echo "== $lang: SKIP (not installed:$missing)"
    echo "| $lang | skipped (no$missing) | | |" >>"$summary"
    continue
  fi
  case_dir="$work/src/${file%%/*}"
  log="$work/logs/$lang.log"
  echo "== $lang"
  start=$(date +%s)
  DAP_CHECK_VERBOSE=1 GRAPHYNE_DAP_TRACE=1 timeout 900 "$check" "$case_dir" "$work/src/$file" "$line" total 42 graphyne-dap-ok >"$log" 2>&1
  code=$?
  took=$(( $(date +%s) - start ))
  adapter=$(sed -n 's/^· adapter \([^ ]*\).*/\1/p' "$log" | head -n1)
  if [ $code -eq 0 ] && grep -q '^PASS' "$log"; then
    echo "   PASS ($adapter, ${took} s)"
    echo "| $lang | ✅ passed | $adapter | ${took} s |" >>"$summary"
  else
    failed=$((failed + 1))
    reason=$(grep '^FAIL' "$log" | head -n1)
    [ -z "$reason" ] && reason="exit code $code"
    echo "   FAIL ($adapter, ${took} s): $reason"
    echo "| $lang | ❌ ${reason//|/\\|} | $adapter | ${took} s |" >>"$summary"
    echo "----- $lang log (last 80 lines; the whole one is in the artifact) -----"
    tail -n 80 "$log" | cut -c1-400
    if [ -d "$GRAPHYNE_STATE_DIR/adapters" ]; then
      echo "----- adapters folder -----"
      find "$GRAPHYNE_STATE_DIR/adapters" -maxdepth 4 \( -path '*/node_modules' -prune -o -print \) | sed "s|$GRAPHYNE_STATE_DIR/||" | head -n 60
    fi
    # TEMPORARY: what lua-debug does with an initialize request.
    if [ "$lang" = lua ] && command -v strace >/dev/null; then
      echo "----- lua-debug under strace -----"
      body='{"seq":1,"type":"request","command":"initialize","arguments":{"adapterID":"lua"}}'
      ld="$GRAPHYNE_STATE_DIR/adapters/lua-debug-2.3.0/extension"
      ls -la "$ld/bin" | head -n 20
      printf 'Content-Length: %d\r\n\r\n%s' "${#body}" "$body" >"$work/init.msg"
      (sleep 8; cat /dev/null) | cat "$work/init.msg" - | strace -f -s 120 -e 'trace=!openat,mmap,mprotect,munmap,brk,newfstatat,fstat,lseek,close' -o "$work/logs/lua-strace.log" timeout 10 "$ld/bin/lua-debug"
      echo "exit $?"
      head -c 3000 "$work/logs/lua-strace.log" | tail -n 25 | cut -c1-250
      echo "..."
      tail -n 50 "$work/logs/lua-strace.log" | cut -c1-250
      echo "----- lua-debug client.log -----"
      cat "$ld/client.log" 2>/dev/null | tail -n 30
    fi
    echo "-----"
  fi
done <<<"$cases"

mkdir -p debuggers
cp "$work"/logs/*.log debuggers/ 2>/dev/null || true
exit $(( failed > 0 ))
