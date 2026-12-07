# Nexti server: REST API, remote MCP, sign-in and sync, in one binary.
#
#   docker build -t nexti-server .
#   docker run -d -p 7878:7878 -v nexti:/data nexti-server
#   docker exec -it <container> nexti-server user add joe
#
# See docs/self-hosting.md.

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
# The desktop apps pull in GUI toolkits (and a large git dependency); the
# server needs none of it.
RUN rm -rf crates/nexti-desktop crates/nexti-tauri \
 && cargo build --release -p nexti-server -p nexti-cli \
 && strip target/release/nexti-server target/release/nexti

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home-dir /data nexti \
 && mkdir -p /data && chown nexti /data
# Root certificates, for anything the server fetches over HTTPS.
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
COPY --from=build /src/target/release/nexti-server /src/target/release/nexti /usr/local/bin/
USER nexti
ENV NEXTI_DATA_DIR=/data \
    NEXTI_ADDR=0.0.0.0:7878
VOLUME /data
EXPOSE 7878
ENTRYPOINT ["nexti-server"]
