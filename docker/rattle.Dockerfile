# The Rattle gateway. Only x86-64 Linux can build or run it.
#
# Everything but Debian's packages comes in by commit or checksum, and the steps that compile, test or prove have no network.
# An image for real x86-64 is built only if Rattle's check of the whole program passes. `--target proof` checks each
# library alone, with a clearer error, and that broken versions of our own code are refused.
ARG DEBIAN_RUNTIME_IMAGE="debian:12-slim@sha256:99c0b25c46d0214d5a2091092e7908907dcaecd6a962cde0ac700acee222b6f3"

FROM ${DEBIAN_RUNTIME_IMAGE} AS toolchain
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates g++ gcc git libc6-dev python3 xz-utils zstd \
  && rm -rf /var/lib/apt/lists/*
RUN useradd --create-home --uid 1000 dev && mkdir -p /src /cache && chown dev:dev /src /cache

ARG BAZELISK_VERSION="1.31.0"
ARG BAZELISK_SHA256="37c6c243a5a0d2cb6a16a74012c108c47ae9eb5c0455251881e66e7f393a4ce1"
ADD --checksum=sha256:${BAZELISK_SHA256} --chmod=755 \
  https://github.com/bazelbuild/bazelisk/releases/download/v${BAZELISK_VERSION}/bazelisk-linux-amd64 /usr/local/bin/bazel
ARG BAZEL_SHA256="7f775b54bbec487efaf0f49ccda1d2ed02cd34f582edfdd6aeeec76e39ef585c"
ENV BAZELISK_HOME=/cache/bazelisk BAZELISK_VERIFY_SHA256=${BAZEL_SHA256}

ARG RATTLE_COMMIT="3237c1496bb7566637d2bacf51c67d8c984d4e56"
ARG RATTLEWIRE_COMMIT="3600c892e5b8a398b624a0a30703167dcc5c8652"
ARG RATTLE_ASYNC_COMMIT="b3e9dbb2e6fc472162be2df2112baa20f6716a5a"
ARG RATTLE_H2_COMMIT="b1a559c449aa892f3f2f8d2b3c90b0bc77afbf9d"
ARG RATTLE_TRANSPORT_COMMIT="ae14c39e2d4f3d3bde0e6ab04fcce929b25b9eb4"
ADD --chown=dev:dev https://github.com/anthropics/rattle.git#${RATTLE_COMMIT} /src/rattle
ADD --chown=dev:dev https://github.com/relationalproof/RattleWire.git#${RATTLEWIRE_COMMIT} /src/rattlewire
ADD --chown=dev:dev https://github.com/by77er/rattle-async.git#${RATTLE_ASYNC_COMMIT} /src/rattle-async
ADD --chown=dev:dev https://github.com/by77er/rattle-h2.git#${RATTLE_H2_COMMIT} /src/rattle-h2
ADD --chown=dev:dev https://github.com/by77er/rattle-transport.git#${RATTLE_TRANSPORT_COMMIT} /src/rattle-transport

# Rattle publishes no binaries, and its bootstrap takes hours. This one was built from the same commit by a third
# party, and isn't signed: services/rattle/BENCHMARK.md says what that means.
ARG RATTLE_COMPILER_URL="https://github.com/CS21B043/rattle-bench/releases/download/rattle-3237c1496/rattle-3237c1496-x86_64-linux.tar.zst"
ARG RATTLE_COMPILER_SHA256="05c736b843a8db2713e532f3c047bb35ba4d3f7d05e24341dc5c36dc4b74af8d"
ADD --checksum=sha256:${RATTLE_COMPILER_SHA256} --chown=dev:dev ${RATTLE_COMPILER_URL} /src/compiler.tar.zst
USER dev
RUN mkdir -p /src/rattle/rattle/build \
  && tar --zstd -xf /src/compiler.tar.zst -C /src/rattle/rattle/build --strip-components=1 --wildcards '*/rattle' \
  && rm /src/compiler.tar.zst

COPY --chown=dev:dev services/rattle/patches /src/patches
RUN cd /src/rattle-async && git apply /src/patches/rattle-async-skip-empty-read.patch \
  && cd /src/rattle-h2 && git apply /src/patches/rattle-h2-no-self-wake.patch
# Rosetta crashes on the way that rattle-async stops watching a socket. The patch for that breaks rattle-async's proof, so
# only a build that has to run on a Mac may set this. The justfile does.
ARG ROSETTA="0"
RUN if [ "$ROSETTA" = 1 ]; then cd /src/rattle-async && git apply /src/patches/rosetta-epoll-delete.patch; fi

WORKDIR /src/gateway
COPY --chown=dev:dev services/rattle/MODULE.bazel services/rattle/MODULE.bazel.lock services/rattle/.bazelrc services/rattle/.bazelversion ./
# The shutdown matters on the node's rootless builder: its steps share processes, and the next one can't stop this server.
RUN echo 'startup --output_user_root=/cache/bazel' > ~/.bazelrc \
  && bazel build --nobuild @rattle//library/std @rattle_async//kit:async_kit @rattle_async//runtime:rattle_async \
    @rattle_h2//server:rattle_h2 @rattlewire//wire-core:wire_core \
  && bazel shutdown

# Checks everything that has a proof, from nothing: Rattle warns that its checker has accepted false statements from old
# files. The patched libraries come first, so that a patch that breaks one of their proofs fails here.
FROM toolchain AS proof
RUN --network=none bazel build @rattle//library/std
RUN --network=none bazel build @rattle_async//core:async_core @rattle_async//kit:async_kit @rattle_async//runtime:rattle_async
RUN --network=none bazel build @rattle_h2//core:h2_core @rattle_h2//server:rattle_h2 \
  @rattlewire//wire-core:wire_core @rattle_transport//transport:rattle_transport
COPY --chown=dev:dev services/rattle/core ./core/
COPY --chown=dev:dev services/rattle/protocol ./protocol/
COPY --chown=dev:dev services/rattle/gateway ./gateway/
COPY --chown=dev:dev services/rattle/tests/mutants.sh ./tests/
RUN --network=none bazel build //core:stt_core //protocol:stt_protocol
RUN --network=none tests/mutants.sh bazel

# The image's executable is the one that the check of the whole program gives, unless this is for a Mac.
FROM toolchain AS build
ARG ROSETTA="0"
COPY --chown=dev:dev services/rattle/core ./core/
COPY --chown=dev:dev services/rattle/protocol ./protocol/
COPY --chown=dev:dev services/rattle/gateway ./gateway/
RUN --network=none if [ "$ROSETTA" = 1 ]; then target=gateway_unproved; else target=gateway; fi \
  && bazel test --test_output=errors //protocol:protocol_test && bazel build "//gateway:$target" \
  && cp "bazel-bin/gateway/$target" /src/stt-rattle

FROM ${DEBIAN_RUNTIME_IMAGE}
COPY --from=build /src/stt-rattle /usr/local/bin/stt-rattle
ENV PORT=9500
EXPOSE 9500
CMD ["stt-rattle"]
