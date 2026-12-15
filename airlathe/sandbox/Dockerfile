# Build from the root of a trusted checkout. The build context uses an allowlist.
FROM rust:1.94-slim-bookworm AS native
WORKDIR /src/core
COPY core/Cargo.toml core/Cargo.lock ./
COPY core/src/*.rs ./src/
COPY core/src/processor/*.rs core/src/processor/*.h core/src/processor/*.rs.in ./src/processor/
COPY core/examples/processors/*.json ./examples/processors/
COPY LICENSE-MIT LICENSE-APACHE /licenses/
COPY core/src/batch/*.rs ./src/batch/
COPY core/src/session/*.rs ./src/session/
COPY airlathe/project.schema.json airlathe/capabilities.json /src/airlathe/
COPY examples/studio.rs examples/takes.rs examples/live.json /src/examples/
COPY examples/pulse/sound.rs /src/examples/pulse/
COPY examples/glass/space.rs examples/glass/instruments.rs /src/examples/glass/
COPY examples/trial/voices.rs /src/examples/trial/
RUN cargo build --release --locked --no-default-features --lib --bins

FROM debian:bookworm-slim
COPY --from=native /src/core/target/release/airlathe-audio /opt/airlathe/core/target/release/airlathe-audio
COPY --from=native /src/core/target/release/airlathe /opt/airlathe/core/target/release/airlathe
COPY --from=native /licenses /licenses
USER 65534:65534
WORKDIR /tmp
