FROM debian:trixie-20260421-slim AS builder
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates clang curl git
WORKDIR /build
COPY versions.lock.toml ./
COPY scripts/common.sh scripts/ensure-blood.sh scripts/
RUN bash scripts/ensure-blood.sh
ENV PATH="/build/.tools/bin:${PATH}"
WORKDIR /build/services/blood-vein
COPY services/blood-vein/package.blood services/blood-vein/package.lock ./
RUN blood pkg fetch
COPY services/blood-vein/ ./
RUN blood build --release --frozen -o /build/stt-blood

FROM debian:trixie-20260421-slim
COPY --from=builder /build/stt-blood /usr/local/bin/
USER 65534:65534
EXPOSE 9400
ENTRYPOINT ["/usr/local/bin/stt-blood"]
