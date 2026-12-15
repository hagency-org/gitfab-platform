FROM rust:1.99.0-bookworm@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
# Static binary so the runtime image needs no libc.
RUN --network=none RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --locked --offline

FROM busybox:1.36@sha256:73aaf090f3d85aa34ee199857f03fa3a95c8ede2ffd4cc2cdb5b94e566b11662
ARG GITFAB_RELEASE=v0.0.0
ARG GITFAB_COMMIT=0000000000000000000000000000000000000000
ENV DEMO_RELEASE_VERSION=$GITFAB_RELEASE \
    DEMO_GIT_SHA=$GITFAB_COMMIT \
    PORT=8080
COPY --from=build /src/target/release/demo01 /usr/local/bin/demo01
USER 65534:65534
EXPOSE 8080
HEALTHCHECK --interval=5s --timeout=3s --start-period=5s --retries=3 \
    CMD wget -q -O /dev/null "http://127.0.0.1:${PORT}/health" || exit 1
ENTRYPOINT ["/usr/local/bin/demo01"]
