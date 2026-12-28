#!/bin/sh
# Takes the pictures for the docs: shoot.sh STAGE FOLDER [NAME...]
# STAGE is what stage.mjs made. A Hyprland of its own shows the app: $INSTANCE names it, and $WAYLAND_DISPLAY its
# screen. The app gets no network, no home and no message bus of the viewer.
set -eu
[ $# -ge 2 ] || { echo "usage: shoot.sh STAGE FOLDER [NAME...]" >&2; exit 2; }
stage=$1 folder=$2
shift 2
wanted=" $* "
app=$(readlink -f "${APP:-target/release/app}")
fonts=$(readlink -f "$HOME/.nix-profile/share/fonts")
all="nightferry foggygecko papertiger midnight_comet"

# shoot NAME WIDTHxHEIGHT SCALE KEYS CHANNELS [OPTIONS...]
shoot() {
  name=$1 size=$2 scale=$3 keys=$4 channels=$5
  shift 5
  case $wanted in "  " | *" $name "*) ;; *) return 0 ;; esac
  hyprctl --instance "$INSTANCE" repl \
    "hl.monitor({ output = \"HEADLESS-2\", mode = \"$size@60\", position = \"5000x0\", scale = $scale })" >/dev/null
  # shellcheck disable=SC2016,SC2086
  bwrap --die-with-parent --unshare-net --dev-bind / / --tmpfs /tmp --size 400000000000 --tmpfs /home \
    --tmpfs /run/user/1000 --ro-bind "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" /run/user/1000/wayland-0 \
    --ro-bind "$fonts" /home/viewer/.local/share/fonts --ro-bind "$stage" /home/viewer/stage \
    --ro-bind "$app" /home/viewer/app --clearenv --setenv HOME /home/viewer --setenv PATH /usr/bin \
    --setenv XDG_RUNTIME_DIR /run/user/1000 --setenv WAYLAND_DISPLAY wayland-0 \
    sh -c 'mkdir -p ~/Videos ~/.config/app && cp -r ~/stage/recordings ~/Videos/ &&
      printf "keys.preset \"vim\"\nchat.merged-limit 20\n" >~/.config/app/settings.kdl &&
      exec dbus-run-session ~/app "$@"' sh \
    --stage /home/viewer/stage/live --mute --seconds 5 --keys "$keys" "$@" $channels >"$folder/$name.log" 2>&1 &
  typing=$!
  until grep -q 'all keys are typed' "$folder/$name.log"; do
    kill -0 "$typing" || { cat "$folder/$name.log" >&2; exit 1; }
    sleep 0.2
  done
  sleep 2
  grim -o HEADLESS-2 "$folder/$name.png"
  wait
}

shoot watching 1920x1200 1.5 '$' "$all"
shoot first-launch 1920x1200 1.5 'Escape' ""
shoot picker 1920x1200 1.5 '$ Space Space' "$all"
shoot search 1920x1200 1.5 '$ / l e f t' "$all"
shoot rewind 1920x1200 1.5 '$ h h' "$all"
shoot recording 1920x1200 1.5 '$ q' "$all" --layout rail
shoot recordings 1920x1200 1.5 'Space r' "$all"
shoot settings 1920x1200 1.5 'Space , J J J J J J J' "$all"
shoot key-hints 1920x1200 1.5 '$ Space' "$all"
shoot schemes 1920x1200 1.5 'Space , J j j j j Enter r o s e' "$all"
for layout in rail film cinema wall; do shoot "layout-$layout" 1920x1200 1.5 '$' "$all" --layout "$layout"; done
shoot layout-stack 1080x1728 1.2 '$ L' "$all" --layout stack
shoot layout-desk 2560x1040 1 '$ L' "$all" --layout desk
shoot layout-tile 1280x960 2 '$' "$all" --layout tile
for theme in paper roomy terminal; do shoot "theme-$theme" 1920x1200 1.5 '$' "$all" --layout rail --theme "$theme"; done
