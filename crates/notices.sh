#!/bin/sh
# Prints the license texts of every crate in the backend, and of Rust's own library. For the production image.
# Stops when a crate has none, so that nobody publishes an image without them.
set -eu
cd "$(dirname "$0")/.."
sources=${CARGO_HOME:-$HOME/.cargo}/registry/src

echo "Third-party software in the backend of GitHub Custom UI"
crates=$(cargo tree --locked --package backend --edges normal --prefix none --format '{p}|{l}')
echo "$crates" | sed 's/ (\*)$//; s/ (proc-macro)//' | sort -u | grep -v '^backend ' | while IFS='|' read -r crate license; do
  folder=$(echo "$sources"/*/"${crate%% v*}-${crate##* v}")
  [ -d "$folder" ] || { echo "The source of $crate is missing" >&2; exit 1; }
  printf '\n\n======== %s (%s)\n' "$crate" "$license"
  files=$(find "$folder" -type f \( -iname 'licen[cs]e*' -o -iname 'copying*' -o -iname 'copyright*' \
    -o -iname 'unlicense*' -o -iname 'notice*' \) ! -name '*.rs' | sort)
  if [ -n "$files" ]; then
    echo "$files" | while read -r file; do
      printf '\n-------- %s\n\n' "${file#"$folder"/}"
      cat "$file"
    done
  else
    case $license in
      *Apache-2.0*) echo "Used under the Apache License 2.0, whose text is in the file LICENSE." ;;
      *) echo "$crate has no license text" >&2; exit 1 ;;
    esac
  fi
done

printf '\n\n======== The Rust standard library\n\n'
cat "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html"
