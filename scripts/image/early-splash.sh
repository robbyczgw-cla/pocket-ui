# The early picture's files on a card's FAT partition (docs/BOOT-SPLASH.md, "The early picture"; deploy/image/post-flash.sh
# runs them). Sourced by scripts/image/build.sh (assemble) and the image checks. Plain sh, no bashisms.
#
#   pocket-ui-splash/pocket-splash-early   deploy/image/early-splash/pocket-splash-early (its sha256 pinned in build.sh there)
#   pocket-ui-splash/card.rle              the card's handheld (cards.txt), or for a generic card the picture without a line
#   pocket-ui-splash/note-<W>x<H>.rle      the first start's line, every size
#   pocket-ui-splash/index, <key>.rle      generic cards only: every row of the family's table, picked by the device tree
#
# REPO is the repository (/repo in the tools container).

early_splash_key() { # FAMILY MODEL: the handheld's short name from cards.txt ("generic" for a card of several), or fails
  awk -v f="$1" -v m="$2" '$1 !~ /^#/ && $1 == f && $2 == m { print $3; found = 1 } END { exit !found }' "$REPO/deploy/image/early-splash/cards.txt"
}

early_splash_pin() {
  sed -n 's/^PIN=\([0-9a-f]\{64\}\)$/\1/p' "$REPO/deploy/image/early-splash/build.sh"
}

# The files below pocket-ui-splash/ for FAMILY MODEL, one name a line, with their source in the repository after a space.
early_splash_files() { # FAMILY MODEL
  es_key=$(early_splash_key "$1" "$2") || return 1
  es_art=$REPO/deploy/image/early-splash/art
  echo "pocket-splash-early $REPO/deploy/image/early-splash/pocket-splash-early"
  if [ "$es_key" = generic ]; then
    es_fam=$(echo "$1" | tr 'A-Z' 'a-z')
    echo "card.rle $es_art/plain.rle"
    echo "index $es_art/index-$es_fam"
    for es_k in $(awk '{ print $2 }' "$es_art/index-$es_fam" | sort -u); do echo "$es_k.rle $es_art/$es_k.rle"; done
  else
    echo "card.rle $es_art/$es_key.rle"
  fi
  for es_n in "$es_art"/note-*.rle; do echo "${es_n##*/} $es_n"; done
}

# Copies them into DIR (made), after checking the program against its pin. Fails when the card has no line in cards.txt.
early_splash_install() { # FAMILY MODEL DIR
  es_list=$(early_splash_files "$1" "$2") || { echo "early-splash: $1 $2 has no line in deploy/image/early-splash/cards.txt" >&2; return 1; }
  [ "$(sha256sum "$REPO/deploy/image/early-splash/pocket-splash-early" | cut -d' ' -f1)" = "$(early_splash_pin)" ] ||
    { echo "early-splash: pocket-splash-early is not the pinned build" >&2; return 1; }
  mkdir -p "$3"
  echo "$es_list" | while read -r es_name es_src; do
    [ -f "$es_src" ] || { echo "early-splash: missing $es_src" >&2; exit 1; }
    cp "$es_src" "$3/$es_name" || exit 1
  done || return 1
  chmod 755 "$3/pocket-splash-early"
}
