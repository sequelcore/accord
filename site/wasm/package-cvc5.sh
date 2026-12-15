#!/bin/sh
# Run inside the exact builder that produced the worker. Never export a
# working directory, compiler cache, CMake log or host environment.
set -eu
mkdir /distribution /kit/deps
cp build/deps/src/*.tar.* /kit/deps/
test "$(ls /kit/deps | wc -l)" -eq 5
sdk=/emsdk/upstream/emscripten
for file in COPYING AUTHORS licenses/* \
  build/deps/src/CaDiCaL-EP/LICENSE build/deps/src/SymFPU-EP/LICENSE-BSD \
  build/deps/src/SymFPU-EP/AUTHORS build/deps/src/Poly-EP/LICENCE \
  build/deps/src/GMP-EP/AUTHORS build/deps/src/MPFR-EP/AUTHORS \
  "$sdk"/LICENSE "$sdk"/AUTHORS "$sdk"/system/lib/libc/musl/COPYRIGHT \
  "$sdk"/system/lib/*/LICENSE.TXT; do
  test -s "$file"
  printf '\n===== %s =====\n' "$file"
  cat "$file"
done > /distribution/cvc5-notices.txt

# Reuse the actual configure flags. Seed CMake's verified download cache
# with the original archives before it starts the dependency builds.
sed '/^COPY src.tar.gz/,$d; /^RUN cmake --build/i COPY deps/ build/deps/src/' \
  /kit/cvc5.Dockerfile > /kit/Dockerfile
printf '%s\n' 'FROM scratch' >> /kit/Dockerfile
grep '^COPY --from=0 .*build/bin/' /kit/cvc5.Dockerfile >> /kit/Dockerfile
tar -C /kit -czf /distribution/cvc5-source.tar.gz src.tar.gz deps Dockerfile

# Also ship the exact link inputs separately so a library replacement
# does not require recompiling the entire solver.
cd build
printf '%s\n' '#!/bin/sh' 'set -eu' 'mkdir -p bin' > relink.sh
ninja -t commands cvc5-bin | tail -1 >> relink.sh
grep -q 'em++ .* -o bin/cvc5.js .*libgmp.a' relink.sh
XZ_OPT=-3 tar -cJf /distribution/cvc5-relink.tar.xz relink.sh \
  src/main/CMakeFiles/main.dir/*.o src/main/CMakeFiles/cvc5-bin.dir/*.o \
  src/libcvc5.a src/parser/libcvc5parser.a deps/lib/*.a
cd bin
sha256sum cvc5.js cvc5.wasm > /distribution/SHA256SUMS
cd /distribution
sha256sum cvc5-notices.txt cvc5-source.tar.gz cvc5-relink.tar.xz >> SHA256SUMS
