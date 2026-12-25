# Match cvc5's unrestricted WebAssembly release and SDK. Compile the CLI
# for dedicated workers and expose a new module instance for every query.
FROM emscripten/emsdk:6.0.13@sha256:fb7864e398acfda863dfcea78b8bc8adad359fa60c6a0bbeb845931de64aa68a
RUN apt-get update && apt-get install -y --no-install-recommends m4 ninja-build python3-venv python3-pyparsing
WORKDIR /src
ADD src.tar.gz .
WORKDIR /src/cvc5-cvc5-1.4.2
RUN ./configure.sh unrestricted --ninja --static --static-binary --auto-download --wasm=JS --wasm-flags="-sENVIRONMENT=worker -sMODULARIZE=1 -sEXPORT_ES6=1 -sINVOKE_RUN=1 -sEXIT_RUNTIME=0 -sASSERTIONS=1 -fexceptions -sALLOW_MEMORY_GROWTH=1 -sMAXIMUM_MEMORY=2147483648" && test -f build/build.ninja
RUN cmake --build build --parallel 6 --target cvc5-bin
COPY src.tar.gz cvc5.Dockerfile package-cvc5.sh /kit/
RUN sh /kit/package-cvc5.sh
FROM scratch
COPY --from=0 /distribution/ /distribution/
COPY --from=0 /src/cvc5-cvc5-1.4.2/build/bin/cvc5.js /cvc5.js
COPY --from=0 /src/cvc5-cvc5-1.4.2/build/bin/cvc5.wasm /cvc5.wasm
