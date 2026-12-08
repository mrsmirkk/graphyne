#!/usr/bin/env bash
# Every debugger, the way the IDE drives it: dap_check (crates/graphyne-dap/examples)
# stops at a breakpoint, reads `total`, evaluates it, steps a line and runs each program in
# .github/debug-fixtures to its end. Adapters are downloaded into a fresh state folder, as on a
# new computer. A language whose toolchain is missing here is skipped, not failed. Runs in
# bash on Linux and macOS and in Git Bash on Windows.
#
#   debuggers.sh <dap_check binary> <fixtures folder> [language…]
set -u
check="$(realpath "$1")"
fixtures="$(realpath "$2")"
shift 2

# Paths for the programs themselves: C:\… under Git Bash, as the IDE has them (netcoredbg
# binds no breakpoint given C:/…).
native() {
  if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s\n' "$1"; fi
}

work="${RUNNER_TEMP:-/tmp}/graphyne-debuggers"
rm -rf "$work"
mkdir -p "$work/logs"
cp -r "$fixtures" "$work/src"
GRAPHYNE_STATE_DIR="$(native "$work/state")"
export GRAPHYNE_STATE_DIR
# macOS has no `timeout`; Homebrew's coreutils has it as gtimeout.
tmo=timeout
command -v timeout >/dev/null 2>&1 || tmo=gtimeout

# language | file | breakpoint line | tools it needs (a/b: either) | variables for the check
cases='
python|python/app.py|3|python3/python|
c|c/app.c|5|gcc|
c-lldb|c/app.c|5|gcc|GRAPHYNE_C_DEBUGGER=lldb
cpp|cpp/app.cpp|5|g++|
rust|rust/src/main.rs|3|cargo|
go|go/main.go|7|go|
js|js/app.js|3|node|
ts|ts/app.ts|3|node|
ruby|ruby/app.rb|3|ruby|
php|php/app.php|3|php|
lua|lua/app.lua|3||
csharp|csharp/Program.cs|6|dotnet|
java|java/App.java|4|javac|
kotlin|kotlin/app.kt|3|kotlinc java|
scala|scala/app.scala|4|scala-cli|
dart|dart/app.dart|3|dart|
'

summary="${GITHUB_STEP_SUMMARY:-/dev/null}"
{
  echo "### Debuggers on $(uname -s | sed -e 's/^MINGW.*/Windows/' -e 's/^Darwin$/macOS/')"
  echo
  echo "| Language | Result | Adapter | Time |"
  echo "|---|---|---|---|"
} >>"$summary"

failed=0
while IFS='|' read -r lang file line tools vars; do
  [ -z "$lang" ] && continue
  if [ $# -gt 0 ] && ! printf '%s\n' "$@" | grep -qx "$lang"; then
    continue
  fi
  missing=""
  for t in $tools; do
    found=""
    for alt in ${t//\// }; do
      # Windows: scala-cli.bat and the like.
      for name in "$alt" "$alt.bat" "$alt.cmd"; do
        command -v "$name" >/dev/null 2>&1 && found=1
      done
    done
    [ -n "$found" ] || missing="$missing $t"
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
  # CodeLLDB's launcher on Windows needs a real console for the program's output.
  case "$(uname -s)/$lang" in
    MINGW*/rust | MINGW*/c-lldb) vars="$vars DAP_CHECK_OUTPUT_OPTIONAL=1" ;;
  esac
  # shellcheck disable=SC2086 # $vars: NAME=value words
  env DAP_CHECK_VERBOSE=1 GRAPHYNE_DAP_TRACE=1 $vars "$tmo" 900 "$check" "$(native "$case_dir")" "$(native "$work/src/$file")" "$line" total 42 graphyne-dap-ok >"$log" 2>&1
  code=$?
  took=$(( $(date +%s) - start ))
  adapter=$(sed -n 's/^· adapter \([^ ]*\).*/\1/p' "$log" | head -n1)
  if [ $code -eq 0 ] && grep -q '^PASS' "$log"; then
    note=""
    grep -q "output wasn't checked" "$log" && note=" (program output not checked)"
    echo "   PASS ($adapter, ${took} s)$note"
    echo "| $lang | ✅ passed$note | $adapter | ${took} s |" >>"$summary"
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
    echo "-----"
  fi
done <<<"$cases"

mkdir -p debuggers
cp "$work"/logs/*.log debuggers/ 2>/dev/null || true
exit $(( failed > 0 ))
