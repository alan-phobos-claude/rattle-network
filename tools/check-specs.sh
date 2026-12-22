#!/bin/bash
# SPDX-License-Identifier: MIT
#
# check-specs.sh [ANTT-OPTION...]: checks wire's specs/ and lemmas/ with AnTT alone, so it needs no Rattle compiler.
# The code in src/ and the answers in proofs/ need the compiler, and aren't checked here.
#
# RATTLE is a checkout of Rattle, and ANTT the checker that its bootstrap builds in stage 0.

set -euo pipefail
cd "$(dirname "$0")/.."
RATTLE=$(realpath "${RATTLE:-../rattle}")
ANTT=${ANTT:-$RATTLE/rattle/build/cargo/release/antt}
out=$PWD/build/specs

rm -rf "$out/src"
mkdir -p "$out/src/specs/Lemmas"
ln -s "$PWD"/wire/specs/*.antt "$out/src/specs/"
ln -s "$PWD"/wire/lemmas/*.antt "$out/src/specs/Lemmas/"
rm "$out/src/specs/Lib.antt"
ln -s "$PWD/wire/specs/Lib.antt" "$out/src/specs.antt"
# The compiler generates `types` from the structs in src/. This stand-in has to match them.
ln -s "$PWD/tools/types.antt" "$out/src/types.antt"
printf 'pub mod types\npub mod specs\n' > "$out/src/Lib.antt"
cat > "$out/antt-project.json" <<END
{
  "name": "Mounted_wire",
  "mounts": {
    "Rattle.wire": ".",
    "native": "$RATTLE/antt/lib/native",
    "std": "$RATTLE/antt/lib"
  },
  "native-extensions": ["nat"]
}
END
export ANTT_CACHE_DIR=${ANTT_CACHE_DIR:-$PWD/build/antt-cache}
"$ANTT" check "$@" "$out/src"
