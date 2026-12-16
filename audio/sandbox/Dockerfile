# Build from the Philoop root. Only the context allowlist is visible here.
FROM rust:1.98-slim-bookworm AS native
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
# Cargo discovers targets for every workspace manifest, even with -p.
COPY src/lib.rs src/main.rs ./src/
COPY tests/providers.rs ./tests/
COPY music/core/Cargo.toml ./music/core/
COPY music/core/src/lib.rs ./music/core/src/
COPY audio/python-compiler/Cargo.toml ./audio/python-compiler/
COPY audio/python-compiler/src/main.rs ./audio/python-compiler/src/
COPY audio/core/Cargo.toml ./audio/core/
COPY audio/core/src/*.rs ./audio/core/src/
COPY audio/core/src/processor/*.rs audio/core/src/processor/*.h audio/core/src/processor/*.rs.in ./audio/core/src/processor/
COPY audio/core/src/batch/*.rs ./audio/core/src/batch/
COPY audio/core/src/session/*.rs ./audio/core/src/session/
COPY audio/core/examples/processors/reed.json ./audio/core/examples/processors/
COPY audio/schema/project.schema.json audio/schema/capabilities.json ./audio/schema/
COPY audio/examples/studio.rs ./audio/examples/
COPY audio/LICENSE-MIT audio/LICENSE-APACHE /licenses/
RUN cargo build -p philoop-engine --release --locked --no-default-features --lib --bins

FROM debian:bookworm-slim
COPY --from=native /src/target/release/philoop-output /src/target/release/philoop-render /opt/audio/core/target/release/
COPY --from=native /licenses /licenses
USER 65534:65534
WORKDIR /tmp
