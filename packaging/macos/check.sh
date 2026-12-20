#!/bin/bash
# Records for real on a Mac and checks every file: sh packaging/macos/check.sh <output dir>
# Needs ffmpeg, a release build of opr and of the engine example "session", and the permission to record the
# screen. It plays a test picture and a tone, moves the keyboard focus and writes the clipboard: for a build machine, not for
# a Mac in use. Pictures of every step are left in the output directory: look at them, "ok" alone is not proof.
out=$1
mkdir -p "$out"
session=target/release/examples/session
failed=0
verdict() { # <name> <status> [detail]
  if [ "$2" = 0 ]; then echo "ok      $1 $3"; else echo "FAILED  $1 $3"; fi | tee -a "$out/summary.txt"
  [ "$2" = 0 ] || failed=$((failed + 1))
}

# The frame counts are low on purpose: the virtual Macs of GitHub wake a thread about 30 ms late.
# <name> <file> <least frames> <width> <height>; 0 stands for any size
verify() {
  local name=$1 file=$2 frames=$3 w=$4 h=$5 got bad volume
  if [ ! -s "$file" ]; then verdict "$name" 1 "no file"; return; fi
  ffprobe -v error -count_frames -show_entries stream=codec_name,profile,width,height,nb_read_frames,start_time,duration -of json "$file" > "$out/$name.json"
  got=$(ffprobe -v error -select_streams v -count_frames -show_entries stream=width,height,nb_read_frames -of csv=p=0 "$file" | tr -d '\r')
  bad=$(ffmpeg -v error -xerror -i "$file" -map 0:v -fps_mode passthrough -enc_time_base:v demux -f rawvideo -y /dev/null -map 0:a -f null - 2>&1 | head -3)
  # Presentation times must rise.
  ffprobe -v error -select_streams v -show_entries packet=pts_time -of csv=p=0 "$file" | tr -d ',' | awk 'NR>1 && $1<=last {bad=1} {last=$1} END {exit bad}' || bad="$bad pts"
  volume=$(ffmpeg -hide_banner -i "$file" -af volumedetect -vn -f null - 2>&1 | sed -n 's/.*mean_volume: //p')
  ffmpeg -v error -ss 2 -i "$file" -frames:v 1 -y "$out/$name.png"
  local gw gh gf
  IFS=, read -r gw gh gf <<< "$got"
  [ "${gf:-0}" -ge "$frames" ] && { [ "$w" = 0 ] || { [ "$gw" = "$w" ] && [ "$gh" = "$h" ]; }; } && [ -z "$bad" ]
  verdict "$name" $? "${gw}x$gh, $gf frames, volume $volume $bad"
}

# <name> <least frames> <w> <h> <stdin script> <session arguments...>
record() {
  local name=$1 frames=$2 w=$3 h=$4 script=$5
  shift 5
  eval "$script" | /usr/bin/time -l "$session" --out "$out/$name.mp4" "$@" > "$out/$name.txt" 2> "$out/$name.err"
  verify "$name" "$out/$name.mp4" "$frames" "$w" "$h"
  grep -E '^(BACKEND|STOPPED)|real|maximum resident|^session|^warning' "$out/$name.txt" "$out/$name.err" | sed 's/^[^:]*://' | sed 's/^/          /'
}
plain='echo go; sleep 10; echo stop'

ffplay -v error -window_title OPR-TEST -f lavfi "testsrc2=size=960x540:rate=30[out0];sine=frequency=440[out1]" 2> "$out/ffplay.txt" &
player=$!
sleep 4
screencapture -x "$out/screen.png"
"$session" --list | tee "$out/devices.txt"
display=$(sed -n 's/^display \([0-9]*\) .*/\1/p' "$out/devices.txt" | head -1)
window=$(sed -n 's/^window \([0-9]*\) .*OPR-TEST.*/\1/p' "$out/devices.txt" | head -1)

record display 70 0 0 "$plain"
record software 70 0 0 "$plain" --software
record high60 70 0 0 "$plain" --quality high --fps 60
record region 70 640 360 "$plain" --region "$display,200,150,640,360"
# 99x41 rounds to 100x42, more than 1 % off in shape: the BGRA path, which converts only the listed changed rectangles.
record region-bgra 70 100 42 "$plain" --region "$display,300,300,99,41"
record pause 50 0 0 'echo go; sleep 4; echo pause; sleep 5; echo resume; sleep 4; echo stop'
if [ -n "$window" ]; then record window 70 0 0 "$plain" --window "$window"; else verdict window 1 "the test window is not listed"; fi
if grep -q ^microphone "$out/devices.txt"; then record microphone 70 0 0 "$plain" --microphone ""; else echo "skipped microphone: none" | tee -a "$out/summary.txt"; fi
if grep -q ^camera "$out/devices.txt"; then record camera 70 0 0 "$plain" --camera ""; else echo "skipped camera: none" | tee -a "$out/summary.txt"; fi
# The recorded window closes in the middle: the file must be kept.
if [ -n "$window" ]; then
  (sleep 6; kill "$player") &
  record window-closed 40 0 0 'echo go; sleep 9; echo stop' --window "$window"
  wait "$player" 2> /dev/null
fi

# The application itself, driven with its shortcut.
export OPR_CONFIG_DIR="$PWD/$out/config"
mkdir -p "$OPR_CONFIG_DIR" "$out/videos"
echo "{\"countdown\": false, \"folder\": \"$PWD/$out/videos\"}" > "$OPR_CONFIG_DIR/settings.json"
press() { osascript -e "tell application \"System Events\" to key code $1 using {control down, option down}" 2>> "$out/keys.txt"; } # 15 is R, 35 is P
ffplay -v error -window_title OPR-TEST -f lavfi "testsrc2=size=960x540:rate=30[out0];sine=frequency=440[out1]" 2>> "$out/ffplay.txt" &
player=$!
sleep 2
record sound-again 40 0 0 'echo go; sleep 5; echo stop'
start_app() { target/release/opr 2>> "$out/app.txt" & app=$!; sleep 5; }
start_app
screencapture -x "$out/app.png"
kill -0 "$app"; verdict "app runs" $? "$(ps -o rss=,%cpu= -p "$app") (KB, % CPU)"
press 15; sleep 4; screencapture -x "$out/app-recording.png"
ps -o rss=,%cpu= -p "$app" > "$out/app-recording.txt"
sleep 4; press 15; sleep 3
screencapture -x "$out/app-saved.png"
verify app "$(ls "$out"/videos/*.mp4 2> /dev/null | head -1)" 60 0 0
# Killed while recording: the next start repairs the file.
kill "$app"; wait "$app" 2> /dev/null
rm -f "$out"/videos/*
start_app; press 15; sleep 12; kill -9 "$app"; wait "$app" 2> /dev/null
ls -l "$out/videos" >> "$out/app.txt"
start_app; sleep 2; screencapture -x "$out/app-recovered.png"
verify recovered "$(ls "$out"/videos/*.mp4 2> /dev/null | head -1)" 70 0 0
# A polite end while recording finishes the file.
rm -f "$out"/videos/*
press 15; sleep 6; kill -TERM "$app"; sleep 3
ls -l "$out/videos" >> "$out/app.txt"
kill "$player" "$app" 2> /dev/null

cat "$out/summary.txt"
exit "$((failed > 0))"
