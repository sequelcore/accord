#!/usr/bin/env bash
# Downloads the pinned Z3 and cvc5 releases for this platform into a folder,
# verifies the downloaded archives and installed binaries, and prints the
# ACCORD_Z3 and ACCORD_CVC5 values to use. Under GitHub Actions it also
# writes them to $GITHUB_ENV.
#
# Usage: scripts/install-solvers.sh <folder>
set -euo pipefail

dir="${1:?usage: scripts/install-solvers.sh <folder>}"
z3_tag="z3-5.4.1"
cvc5_tag="cvc5-1.5.0"

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64)
    z3_asset="z3-5.4.1-x64-glibc-2.39.zip"; z3_sum="b548bac48ef2452b4e09ea2945cf4b011d5f43fcf39e4799df268ee7e0769d85"
    cvc5_asset="cvc5-Linux-x86_64-static.zip"; cvc5_sum="1627d6a1debbb64d1f7ae3659233d8e14e1ac53db22c1f4e5663da8972ddd6a6"
    z3_bin_sum="daac633b800042767a5cbee12e5a5085bccba44dcb3f96d45b556069ecb798fd"
    cvc5_bin_sum="394af9aa2e381ac9820ba828c348ef1f1573b0a6a5c6155d244dabe9d168d2f4"
    exe=""
    # Ubuntu ships unzip; GNU tar doesn't read zip archives.
    unpack=(unzip -q -o) ;;
  Darwin-arm64)
    z3_asset="z3-5.4.1-arm64-osx-13.3.zip"; z3_sum="a4a878121e81dfc297d027dd0b51dc4f08feb4296d6ecace42bfbc87a29d6d58"
    cvc5_asset="cvc5-macOS-arm64-static.zip"; cvc5_sum="6958a0816f2dffda05ba1fa576e4614fceeaf58651132c5e5100860f304694de"
    z3_bin_sum="cbc5b4dcbfd6acd80c2393a748717a2524c5a64dfd22548e1597452b0124c830"
    cvc5_bin_sum="be692b4e1bfc9a38dfcc5467a3527a0d919aad3b2f211cd42b43ef5af65a193d"
    exe=""
    # macOS's own tar is bsdtar, which reads zip archives.
    unpack=(/usr/bin/tar -xf) ;;
  MINGW*-x86_64 | MSYS*-x86_64 | CYGWIN*-x86_64)
    z3_asset="z3-5.4.1-x64-win.zip"; z3_sum="f16e991e1c883b0cee30c78eb445343e1a3f49c142aa7dead7d6c35f9cc44934"
    cvc5_asset="cvc5-Win64-x86_64-static.zip"; cvc5_sum="0a7a62acbe96f09834ff1b537594a7d459ad96db0cd722eaf85456515ad80043"
    z3_bin_sum="5b162b0ad96db884ae8b0d1c191074a5eb2d8c4aacdb07f53a22b025b3d9d907"
    cvc5_bin_sum="0ffc7b78e0d9f8e28ef97ac5978c33d47cfcdea69b29cfd9efd87524bf8da048"
    exe=".exe"
    # Windows' own tar is bsdtar, which reads zip archives. Git's tar, first
    # on Git Bash's PATH, is GNU tar, which doesn't, and the runner images
    # don't promise unzip.
    unpack=("${SYSTEMROOT:-C:/Windows}/System32/tar.exe" -xf) ;;
  *) echo "no pinned solvers for $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac

# Hashes from stdin: with a file name, sha256sum on Windows escapes the name
# and prefixes the hash with a backslash.
sha256() { if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi | cut -d' ' -f1; }

# Pin the bin tree as well as the ZIP, since the cache can supply executables
# and adjacent DLLs without the ZIP. Hash sorted "checksum  path" lines.
bin_sha256() (
  cd "$1" || exit 1
  export LC_ALL=C
  find bin \( -type f -o -type l \) -print | sort |
    while IFS= read -r file; do
      if [ -L "$file" ]; then
        target="$(readlink "$file")" || exit 1
        sum="$(printf '%s' "$target" | sha256)" || exit 1
      else
        sum="$(sha256 < "$file")" || exit 1
      fi
      printf '%s  %s\n' "$sum" "$file"
    done | sha256
)

install_solver() { # repo tag asset archive checksum, bin checksum, executable
  local target="$dir/$2" root="$dir/$2/${3%.zip}" got
  if [ -f "$root/bin/$6" ] && got="$(bin_sha256 "$root")" && [ "$got" = "$5" ]; then
    echo "$3: using verified cached binaries"
    return
  fi
  mkdir -p "$target"
  curl -fsSL --retry 3 --retry-all-errors -o "$target/$3" "https://github.com/$1/releases/download/$2/$3"
  got="$(sha256 < "$target/$3")"
  if [ "$got" != "$4" ]; then echo "$3: archive checksum mismatch ($got)" >&2; exit 1; fi
  ( cd "$target" && "${unpack[@]}" "$3" )
  got="$(bin_sha256 "$root")"
  if [ "$got" != "$5" ]; then echo "$3: installed binary checksum mismatch ($got)" >&2; exit 1; fi
  rm "$target/$3"
}

install_solver Z3Prover/z3 "$z3_tag" "$z3_asset" "$z3_sum" "$z3_bin_sum" "z3$exe"
install_solver cvc5/cvc5 "$cvc5_tag" "$cvc5_asset" "$cvc5_sum" "$cvc5_bin_sum" "cvc5$exe"

z3="$dir/$z3_tag/${z3_asset%.zip}/bin/z3$exe"
cvc5="$dir/$cvc5_tag/${cvc5_asset%.zip}/bin/cvc5$exe"
chmod +x "$z3" "$cvc5"
z3_version="$("$z3" --version)"
cvc5_version="$("$cvc5" --version)"
cvc5_version="${cvc5_version%%$'\n'*}"
case "$z3_version" in
  "Z3 version ${z3_tag#z3-} "*) ;;
  *) echo "Unexpected Z3 version: $z3_version" >&2; exit 1 ;;
esac
case "$cvc5_version" in
  "cvc5 ${cvc5_tag#cvc5-} "*) ;;
  *) echo "Unexpected cvc5 version: $cvc5_version" >&2; exit 1 ;;
esac
printf '%s\n' "$z3_version" "$cvc5_version"

echo "ACCORD_Z3=$z3"
echo "ACCORD_CVC5=$cvc5"
if [ -n "${GITHUB_ENV:-}" ]; then
  { echo "ACCORD_Z3=$z3"; echo "ACCORD_CVC5=$cvc5"; } >> "$GITHUB_ENV"
fi
