#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Real X11 input against Bevy, with save/checkpoint assertions. Run in Xvfb.
set -euo pipefail
cd "${CYTOVILLE_ACCEPTANCE_ROOT:-$(dirname "$0")/..}"
: "${DISPLAY:?Run under xvfb-run with a 1440x960 screen}"
unset WAYLAND_DISPLAY
out="${CYTOVILLE_ACCEPTANCE_OUTPUT:?Set a directory for screenshots and receipt}"
mkdir -p "$out"
out="$(realpath "$out")"
coverage_mode=${CYTOVILLE_ACCEPTANCE_COVERAGE:-0}
[[ $coverage_mode == 0 || $coverage_mode == 1 ]] || exit 2
smoke_seconds=600
if [[ $coverage_mode == 1 ]]; then
  : "${LLVM_PROFILE_FILE:?Coverage requires LLVM instrumentation}"
  # The existing application timer exits through AppExit and flushes LLVM data.
  # SIGTERM cleanup must never masquerade as a measured graphical journey.
  smoke_seconds=90
fi
cargo build -p cytoville-bevy -p cytoville-runtime --locked
target="$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)"
scratch="$(mktemp -d)"
export XDG_RUNTIME_DIR="$scratch/xdg"
mkdir -m 700 "$XDG_RUNTIME_DIR"
game_pid="" server_pid=""
cleanup() {
  for pid in "$game_pid" "$server_pid"; do
    if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  done
  rm -rf -- "$scratch"
}
trap cleanup EXIT
wait_for() {
  local description=$1; shift
  for _ in $(seq 1 150); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep .2
  done
  echo "FAIL: $description" >&2
  return 1
}
launch() {
  "$target/debug/cytoville-bevy" --seed 7 --smoke-seconds "$smoke_seconds" --settings "$scratch/preferences.json" "$@" > "$scratch/game.log" 2>&1 &
  game_pid=$!
  if ! wait_for 'Bevy window' xdotool search --pid "$game_pid" --name '^CYTOVILLE'; then
    # Startup stderr has no private ticket/checkpoint contents. Surface it so
    # missing renderer or window-system prerequisites cannot become opaque.
    tail -60 "$scratch/game.log" >&2
    return 1
  fi
  window="$(xdotool search --pid "$game_pid" --name '^CYTOVILLE' | head -1)"
  xdotool windowfocus --sync "$window"
  sleep 2
}
stop_game() {
  if [[ $coverage_mode == 1 || ${1:-} == profile ]]; then
    # Bound the wait independently of the application's own timer.
    for _ in $(seq 1 120); do
      kill -0 "$game_pid" 2>/dev/null || break
      sleep 1
    done
    if kill -0 "$game_pid" 2>/dev/null; then
      echo 'FAIL: instrumented game did not exit normally' >&2
      return 1
    fi
    wait "$game_pid" # A crash or nonzero exit fails acceptance.
    if [[ $coverage_mode == 0 ]]; then
      game_pid=""
      return 0
    fi
    local pattern=${LLVM_PROFILE_FILE//%p/$game_pid} profile found=0
    [[ $LLVM_PROFILE_FILE == *%p* ]] || { echo 'FAIL: profile lacks process identity' >&2; return 1; }
    # show-env uses nextest-style merge pools, e.g. %2m, as well as plain %m.
    while [[ $pattern =~ %[0-9]*m ]]; do
      pattern=${pattern//${BASH_REMATCH[0]}/*}
    done
    while IFS= read -r profile; do
      if [[ -s $profile ]]; then found=1; fi
    done < <(compgen -G "$pattern" || true)
    [[ $found == 1 ]] || { echo 'FAIL: game exited without coverage profile' >&2; return 1; }
    printf '%s\n' "PASS: game $game_pid exited normally and emitted LLVM coverage" >> "$out/profiles.txt"
  else
    kill "$game_pid"; wait "$game_pid" || true
  fi
  game_pid=""
}
click() { xdotool mousemove --sync --window "$window" "$1" "$2"; xdotool mousedown 1; sleep .2; xdotool mouseup 1; sleep .5; }
key() { xdotool windowfocus --sync "$window"; xdotool key --clearmodifiers --delay 150 "$@"; sleep .5; }
shot() {
  if [[ -n "${CYTOVILLE_XWD_FRAMEBUFFER:-}" ]]; then
    magick-im7.q16 "xwd:$CYTOVILLE_XWD_FRAMEBUFFER" "$out/$1.png"
  else
    import -window "$window" "$out/$1.png"
  fi
}
game_is_visible() {
  # Wait for an actual rendered gameplay frame, not just a queued Begin input.
  # This point is inside the offline Save button; the menu has only background
  # here. The fixed 1440x960 journey already depends on these control positions.
  local visible
  if [[ -n "${CYTOVILLE_XWD_FRAMEBUFFER:-}" ]]; then
    visible=$(magick-im7.q16 "xwd:$CYTOVILLE_XWD_FRAMEBUFFER" -format '%[fx:p{1330,32}.g>0.15]' info:)
  else
    visible=$(import -window "$window" -format '%[fx:p{1330,32}.g>0.15]' info:)
  fi
  [[ "$visible" == 1 ]]
}
save="$scratch/offline.json"
state() { jq -e "$1" "$save"; }
launch --save "$save"
shot 01-menu
click 448 183 # Amoeba
click 63 490 # Gentle
click 95 551 # Begin
wait_for 'first gameplay frame rendered' game_is_visible
shot 02-begin
click 866 290 # Pattern
wait_for 'selected specimen, difficulty and customisation' state '.game.actors[0].specimen == "amoeba" and .game.actors[0].atp == 102 and .game.looks[0].pattern == "spots"'
click 1040 290 # Rename
xdotool type --clearmodifiers --delay 80 Acceptance
key Return
wait_for 'rename committed through keyboard' state '.game.actors[0].name == "AmoebaAcceptance"'
shot 03-customisation
click 135 285 # University illustration, not its name card.
wait_for 'travel cost' state '.game.actors[0].atp == 90'
before="$(jq -c .game "$save")"
click 135 285 # Already here: feedback without another command or cost.
[[ "$(jq -c .game "$save")" == "$before" ]] || { echo 'FAIL: repeated destination changed game state'; exit 1; }
shot 03b-map-picture
click 1085 294 # Locked tier two
[[ "$(jq -c .game "$save")" == "$before" ]] || { echo 'FAIL: disabled course changed game state'; exit 1; }
click 1085 232 # Basal metabolism
wait_for 'course cost and progress' state '.game.actors[0] | .atp == 78 and .biomass == 100 and .courseProgress.bc1 == 1'
shot 04-study
click 938 548 # Next course page
shot 05-course-pagination
key space
wait_for 'cycle and native rival advanced' state '.game.turn == 2 and .ai_tick > 0 and (.trace.events | length) > 0'
shot 06-cycle-and-encounter
click 1100 229 # Repair UV encounter
wait_for 'encounter resolved' state '.game.actors[0] | .atp == 78 and .stress == 5'
key F5
before="$(jq -c . "$save")"
stop_game
launch --save "$save"
key F9
key F5 # Serialize the loaded in-memory runtime before comparing it.
shot 07-restored
[[ "$(jq -c . "$save")" == "$before" ]] || { echo 'FAIL: loading changed saved runtime'; exit 1; }
# Prove the restored UI accepts commands, rather than merely retaining a file.
click 140 348
wait_for 'restored game remains playable' state '.game.actors[0].atp == 66'

# Finish the restored run using the real keyboard handler and the native rival.
# An idle cell cannot build its vacuole. Both a rival victory and timeout are losses.
revision="$(jq .game.revision "$save")"
key F1
shot 07a-field-guide
key space
key F1
key h
wait_for 'guide blocks gameplay and H travels home' state \
  ".game.revision == $((revision + 1)) and .game.actors[0].location == \"home\""
for _ in $(seq 1 40); do
  [[ "$(jq -r .game.status "$save")" == playing ]] || break
  revision="$(jq .game.revision "$save")"
  case "$(jq -r .game.pendingEvent "$save")" in
    null) key space ;;
    anoxicpocket) key 2 ;;
    grazer|osmotic|motor) key 3 ;;
    *) key 1 ;;
  esac
  wait_for 'action or encounter checkpoint' state ".game.revision > $revision"
done
state '.game.status == "lost" and .ai_tick > 0' >/dev/null
shot 07b-final-score
before="$(jq -c . "$save")"
key space
key Return
wait_for 'replay returns to the map' game_is_visible
[[ "$(jq -c . "$save")" == "$before" ]] || { echo 'FAIL: replay overwrote result'; exit 1; }
key u
wait_for 'replay accepts a first trip' state \
  '.game.turn == 1 and .game.status == "playing" and .game.actors[0].location == "university" and .game.actors[0].specimen == "amoeba"'
shot 07c-replay
stop_game

# The graphical client now uses the real Elixir host over verified loopback TLS.
openssl req -x509 -newkey rsa:2048 -sha256 -nodes -days 1 \
  -subj /CN=localhost -addext subjectAltName=DNS:localhost \
  -keyout "$scratch/key.pem" -out "$scratch/cert.pem" 2> "$scratch/certificate.log"
chmod 600 "$scratch/key.pem"
export CYTOVILLE_WORKER="$target/debug/cytoville-server"
export CYTOVILLE_PORT=0 CYTOVILLE_READY_FILE="$scratch/port"
export CYTOVILLE_CHECKPOINT_DIR="$scratch/checkpoints"
export CYTOVILLE_TLS_CERT="$scratch/cert.pem" CYTOVILLE_TLS_KEY="$scratch/key.pem" CYTOVILLE_CA_CERT="$scratch/cert.pem"
(cd server && exec mix run --no-halt) > "$scratch/server.log" 2>&1 &
server_pid=$!
if ! wait_for 'Elixir TLS listener' test -s "$scratch/port"; then
  # No client has connected yet: surface startup diagnostics, not private
  # tickets/checkpoints, before the cleanup trap removes the scratch directory.
  tail -60 "$scratch/server.log" >&2
  exit 1
fi
launch --server "tls://localhost:$(cat "$scratch/port")" --host --native-rival \
  --session graphical-acceptance --connection-file "$scratch/ticket.json"
checkpoint="$scratch/checkpoints/$(printf graphical-acceptance | sha256sum | cut -d' ' -f1).json"
key space
wait_for 'graphical TLS command reached authoritative native runtime' jq -e \
  '.data.runtime | .game.turn == 2 and .ai_tick > 0 and (.trace.events | length) > 0' "$checkpoint"
before="$(jq -c .data.runtime.game "$checkpoint")"
stop_game
launch --resume-file "$scratch/ticket.json" --connection-file "$scratch/resumed-ticket.json"
[[ "$(jq -c .data.runtime.game "$checkpoint")" == "$before" ]] || { echo 'FAIL: resume changed authoritative game'; exit 1; }
# Resume has no invitation key on screen. Never publish tickets, keys or checkpoints.
shot 08-tls-resumed
revision="$(jq .data.runtime.game.revision "$checkpoint")"
click 1100 274 # Resolve the resumed Euglena encounter.
wait_for 'resumed graphical client can still command the host' jq -e \
  ".data.runtime.game.revision > $revision" "$checkpoint"
stop_game
launch --play --technology-settings --save "$scratch/technology.json"
key space # Settings must not advance the authoritative game.
key Up # Switch from quantum annealing to reversible computing.
key Return # Open the contribution explanation without opening an external URL.
key h # Bounded reference work runs separately from the UI and cannot mutate the game.
shot 09-future-computing
key Right # Accessibility; changing presentation must not change the game.
key Return # High contrast.
key Down
key Return # Reduced motion.
shot 10-accessibility
key Right # Video.
key Return # V-sync off.
shot 11-video
key Right # Game.
key Return # Next game uses the baseline rival.
shot 12-game-options
key Right # Players.
key Return # AI capability: thorough -> casual.
key Down
key Return # Edit name.
key BackSpace BackSpace BackSpace BackSpace BackSpace
xdotool type --clearmodifiers --delay 80 Ada
key Return
shot 13-players
wait_for 'preferences saved from real settings input' jq -e \
  '.high_contrast and .reduced_motion and (.vsync | not) and (.rival.inject_weevil | not) and .rival.capability == 0 and .rival.name == "Ada"' "$scratch/preferences.json"
key Right
shot 14-server
key Escape
key F5
wait_for 'settings keyboard input preserves the game turn' jq -e '.game.turn == 1' "$scratch/technology.json"
stop_game
launch --play --save "$scratch/configured.json"
key space
key F5
wait_for 'new game applies persisted rival settings' jq -e \
  '.game.turn == 2 and .game.actors[1].name == "Ada" and .ai_tick == 0 and (.rival_settings.inject_weevil | not) and .rival_settings.capability == 0 and any(.trace.tropes[]; .kind == "baseline-intent")' "$scratch/configured.json"
shot 15-configured-game
# Retain compact-window evidence separately from the fixed-coordinate journey.
# Page navigation changes presentation only; it must not advance the runtime.
before="$(jq -c . "$scratch/configured.json")"
xdotool windowsize --sync "$window" 1280 720
sleep 2
shot 16-compact-game
key Next
shot 17-compact-checklist
key Prior
key Escape
shot 18-compact-selection
key Next
shot 19-compact-objectives
# Changing a next-game choice must retain the selection screen's scroll offset.
# The second scenario is visible here after Page Down in the 720p window.
click 250 220
shot 20-compact-scrolled-selection-change
# The unchanged specimen heading at the top must remain at the same offset.
# Compare only that static strip, excluding changed scenario text and hover.
image_tool=convert
[[ -z "${CYTOVILLE_XWD_FRAMEBUFFER:-}" ]] || image_tool=magick-im7.q16
strip_before=$("$image_tool" "$out/19-compact-objectives.png" -crop 700x120+20+0 +repage -format '%#' info:)
strip_after=$("$image_tool" "$out/20-compact-scrolled-selection-change.png" -crop 700x120+20+0 +repage -format '%#' info:)
[[ -n "$strip_before" && "$strip_before" == "$strip_after" ]] || { echo 'FAIL: scenario change moved the scrolled selection viewport'; exit 1; }
# A missed click also leaves the viewport unchanged. Require the selection
# markers to change, excluding the pointer and the hovered button's border.
marker_before=$("$image_tool" "$out/19-compact-objectives.png" -crop 20x100+32+160 +repage -format '%#' info:)
marker_after=$("$image_tool" "$out/20-compact-scrolled-selection-change.png" -crop 20x100+32+160 +repage -format '%#' info:)
[[ -n "$marker_before" && -n "$marker_after" && "$marker_before" != "$marker_after" ]] || { echo 'FAIL: scenario selection marker did not change'; exit 1; }
mv "$scratch/configured.json" "$scratch/configured-before-layout.json"
key F5
wait_for 'viewport navigation state saved from memory' test -s "$scratch/configured.json"
[[ "$(jq -c . "$scratch/configured.json")" == "$before" ]] || { echo 'FAIL: viewport navigation changed saved game'; exit 1; }
# The default university is blue. At 720p, automatic aspect fitting used to draw
# it about 75 pixels to the right of its target. Require both paint and input.
icon_blue=$("$image_tool" "$out/16-compact-game.png" -crop 64x30+90+235 +repage -channel B -separate -format '%[fx:maxima>0.75]' info:)
[[ "$icon_blue" == 1 ]] || { echo 'FAIL: university artwork missed its compact hit target'; exit 1; }
key Escape
key 1
wait_for 'compact encounter response' jq -e '.game.pendingEvent == null' "$scratch/configured.json"
click 123 227
wait_for 'compact university illustration accepts a click' jq -e \
  '.game.actors[0].location == "university"' "$scratch/configured.json"
shot 21-compact-university
stop_game

# Play the winning route in fresh_daughter_can_be_won_after_resuming_a_save
# with real window input. Only the initial preferences are supplied. Every
# checkpoint comes from the client, including the one restored mid-game.
save="$scratch/victory.json"
printf '%s\n' '{"difficulty":0,"rival":{"inject_weevil":true,"capability":0}}' > "$scratch/preferences.json"
smoke_seconds=120
launch --play --save "$save" --profile "$scratch/victory-profile.json"
key F5
wait_for 'fresh native-rival game' state \
  '.game.turn == 1 and .game.difficulty == "gentle" and .game.actors[0].specimen == "euglena" and .rival_settings.inject_weevil and .rival_settings.capability == 0'
move_cell() {
  local previous
  if ! state '.game.status == "playing"' >/dev/null; then return 0; fi
  previous="$(jq .game.revision "$save")"
  key "$1"
  wait_for "checkpoint after $2 (key $1, revision $previous)" state ".game.revision > $previous"
}
resolve_encounter() {
  # First unlocked choice for Euglena on this route. The vacuole handles
  # osmotic shifts, but the grazer cannot be outrun at starting motility.
  case "$(jq -r .game.pendingEvent "$save")" in
    null) ;;
    grazer) move_cell 3 hide ;;
    anoxicpocket) move_cell 2 respire ;;
    *) move_cell 1 encounter ;;
  esac
}
for cycle in $(seq 1 18); do
  if ! state '.game.status == "playing"' >/dev/null; then break; fi
  state ".game.turn == $cycle" >/dev/null
  if [[ $cycle == 3 ]]; then
    cp "$save" "$scratch/cycle-three.json"
    key F1
    shot 22-euglena-guide
    key F1
  fi
  resolve_encounter
  if [[ $cycle == 1 ]]; then move_cell 3 'photo phenotype'; fi
  move_cell s 'solar plant'
  if [[ $cycle == 3 ]]; then
    # Rewind a real move. F5 must reserialize the restored runtime exactly.
    mv "$scratch/cycle-three.json" "$save"
    before="$(jq -c . "$save")"
    key F9
    mv "$save" "$scratch/loaded.json"
    key F5
    wait_for 'restored cycle three' test -s "$save"
    [[ "$(jq -c . "$save")" == "$before" ]] || { echo 'FAIL: victory route reload diverged'; exit 1; }
    resolve_encounter
    move_cell s 'solar plant after resume'
  fi
  move_cell 1 'first shift'
  move_cell 1 'second shift'
  move_cell 2 'light shift'
  if [[ $cycle == 1 ]]; then
    move_cell g boutique
    key Right
    move_cell 4 'contractile vacuole'
    state '.game.actors[0].organelles | index("vacuole") != null' >/dev/null
  fi
  move_cell f diner
  if state '.game.actors[0].nutrition < 100 and .game.actors[0].biomass >= (42 * .content.WEATHER[.game.weather].dinerMult | round) and .game.actors[0].atp >= 5' >/dev/null; then
    move_cell 3 broth
  fi
  move_cell h home
  move_cell space 'end cycle'
done
state '.game.status == "won" and .game.winner == 0 and .ai_tick > 0 and (.game.actors[0].done | length) == 4' >/dev/null
shot 23-victory
stop_game profile
jq -e '.local_submit_ms.count > 0 and .local_completion_wait_ms.count > 0 and .frame_interval_ms.count > 0 and .local_shutdown_drain_ms.count == 1' "$scratch/victory-profile.json" >/dev/null
cp "$scratch/victory-profile.json" "$out/victory-profile.json"
jq -c '{turn: .game.turn, winner: .game.winner, goals: .game.actors[0].done, native_ticks: .ai_tick}' "$save" > "$out/victory.json"
printf '%s\n' 'PASS: real Bevy input, offline save/reload, guide, loss and replay, resumed victory, native rival, loopback TLS command and resume, all settings tabs, presentation persistence and configured baseline rival.' \
  'Scope: 1440x960 X11 journey plus 1280x720 layout screenshots; not a frame-rate, art-quality or accessibility certification.' | tee "$out/receipt.txt"
