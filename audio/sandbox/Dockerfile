# Build from the Philoop root. Only the context allowlist is visible here.
FROM rust:1.98-slim-bookworm AS native
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
# Cargo discovers targets for every workspace manifest, even with -p.
COPY app/Cargo.toml ./app/
COPY app/src/lib.rs app/src/main.rs ./app/src/
COPY app/tests/providers.rs ./app/tests/
COPY music/Cargo.toml ./music/
COPY music/src/lib.rs ./music/src/
COPY audio/python-compiler/Cargo.toml ./audio/python-compiler/
COPY audio/python-compiler/src/main.rs ./audio/python-compiler/src/
COPY audio/Cargo.toml ./audio/
COPY audio/src/*.rs ./audio/src/
COPY audio/src/processor/*.rs audio/src/processor/*.h audio/src/processor/*.rs.in ./audio/src/processor/
COPY audio/src/batch/*.rs ./audio/src/batch/
COPY audio/src/session/*.rs ./audio/src/session/
COPY audio/src/processor/reed.json ./audio/src/processor/
COPY audio/schema/project.schema.json audio/schema/capabilities.json ./audio/schema/
COPY audio/examples/studio.rs ./audio/examples/
COPY audio/LICENSE-MIT audio/LICENSE-APACHE /licenses/
RUN cargo build -p philoop-engine --release --locked --no-default-features --lib --bins

FROM debian:bookworm-slim
COPY --from=native /src/target/release/philoop-output /src/target/release/philoop-render /opt/philoop/bin/
COPY --from=native /licenses /licenses
USER 65534:65534
WORKDIR /tmp
