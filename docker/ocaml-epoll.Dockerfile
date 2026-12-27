# Stock-OCaml build of the epoll gateway. This compiles the SAME source tree
# as docker/ocaml-oxcaml-epoll.Dockerfile (services/ocaml-oxcaml-epoll) with
# the upstream OCaml compiler instead of OxCaml, so the two images differ
# only in the compiler/runtime. Do not fork the source, and keep the dune
# profile and flags identical to the OxCaml build. The single stock-only file
# is services/ocaml-epoll/compat/sys.ml, a shim for OxCaml's `Sys.Safe`.

ARG OPAM_BASE_IMAGE=ocaml/opam:debian-12-ocaml-5.4@sha256:32b5cf76c63c12391c01c177a03a3ea8dbc1b53272e64da36e8493d7a09d7530
ARG DEBIAN_RUNTIME_IMAGE=debian:12-slim@sha256:99c0b25c46d0214d5a2091092e7908907dcaecd6a962cde0ac700acee222b6f3
# Build-tool and library versions match what the OxCaml image resolves (dune
# 3.24.2, yojson 2.2.2+ox, alcotest 1.9.0+ox) so a library bump is not
# confounded with the compiler. Keep in sync with versions.lock.toml
# [ocaml_stock_epoll.dependencies].
ARG DUNE_VERSION=3.24.2
ARG YOJSON_VERSION=2.2.2
ARG ALCOTEST_VERSION=1.9.0

# ---- Stage 1: deps + gateway build --------------------------------------
FROM ${OPAM_BASE_IMAGE} AS build

ARG DUNE_VERSION
ARG YOJSON_VERSION
ARG ALCOTEST_VERSION

USER root
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
    build-essential \
    ca-certificates \
    pkg-config \
 && rm -rf /var/lib/apt/lists/*

USER opam
WORKDIR /app

# No `opam update`: every pinned version is in the opam-repository snapshot
# bundled with the digest-pinned base image, which keeps this layer
# reproducible.
RUN --mount=type=cache,target=/home/opam/.opam/download-cache,uid=1000,gid=1000 \
    opam install --yes \
    dune.${DUNE_VERSION} \
    yojson.${YOJSON_VERSION} \
    alcotest.${ALCOTEST_VERSION} \
 && opam clean

COPY services/ocaml-oxcaml-epoll/dune-project ./dune-project
COPY services/ocaml-oxcaml-epoll/dune ./dune
COPY services/ocaml-oxcaml-epoll/stt_ocaml_oxcaml_epoll.opam ./stt_ocaml_oxcaml_epoll.opam
COPY services/ocaml-oxcaml-epoll/.ocamlformat ./.ocamlformat
COPY services/ocaml-oxcaml-epoll/lib ./lib
COPY services/ocaml-oxcaml-epoll/linux ./linux
COPY services/ocaml-oxcaml-epoll/bin ./bin
COPY services/ocaml-oxcaml-epoll/test ./test
# Stock-only: OxCaml's stdlib has `Sys.Safe`, upstream's does not. The shim
# shadows `Sys` in the two directories whose modules call it.
COPY services/ocaml-epoll/compat/sys.ml ./linux/sys.ml
COPY services/ocaml-epoll/compat/sys.ml ./test/sys.ml

RUN eval "$(opam env)" \
 && dune build --root . --profile release \
 && dune runtest --root . --profile release

# ---- Stage 2: slim runtime ----------------------------------------------
FROM ${DEBIAN_RUNTIME_IMAGE}

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
    ca-certificates \
 && rm -rf /var/lib/apt/lists/*

COPY --from=build /app/_build/default/bin/main.exe /usr/local/bin/stt-ocaml-epoll

ENV PORT=9300
EXPOSE 9300

ENTRYPOINT ["/usr/local/bin/stt-ocaml-epoll"]
