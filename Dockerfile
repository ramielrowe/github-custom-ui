# Two images. The last stage is the production image: the backend, and the frontend with the plugins from
# `custom-ui.json`. The stage `builder` is for teams that build a frontend with their own plugins, from another
# repo. `docs/plugins.md` says how. The development stack uses neither.

FROM node:26-slim AS builder
WORKDIR /app
COPY LICENSE package.json package-lock.json tsconfig.base.json custom-ui.json ./
COPY packages packages
COPY examples examples
RUN --mount=type=cache,id=github-custom-ui-npm,target=/root/.npm npm ci --no-audit --no-fund
RUN printf '#!/bin/sh\nexec node /app/packages/shell/build-ui.ts "$@"\n' > /usr/local/bin/build-ui \
    && chmod +x /usr/local/bin/build-ui
WORKDIR /ui

FROM builder AS frontend
WORKDIR /app
# Another config file than `custom-ui.json`, relative to the root of the repo. It has to be in `packages` or
# `examples`, like the plugins.
ARG CUSTOM_UI_CONFIG=custom-ui.json
RUN CUSTOM_UI_CONFIG="$CUSTOM_UI_CONFIG" npm run build

# This stage does not depend on the frontend, so a change to a plugin does not compile the backend again.
# It has to use the same Debian release as the final image.
FROM rust:1.100.1-slim-trixie AS backend
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates crates
# `target` is not a cache mount on purpose. Cargo compares times of files, and with a cache that several
# checkouts share, it could take the binary of another one.
RUN --mount=type=cache,id=github-custom-ui-cargo,target=/usr/local/cargo/registry,sharing=locked \
    cargo build --release --locked -p backend && crates/notices.sh > THIRD-PARTY-NOTICES
RUN mkdir /data

# Has glibc and the certificates of public authorities, but no shell. It runs as the user 65532.
FROM gcr.io/distroless/cc-debian13:nonroot
COPY LICENSE /usr/share/licenses/github-custom-ui/
COPY --from=backend /app/THIRD-PARTY-NOTICES /usr/share/licenses/github-custom-ui/
COPY --from=backend /app/target/release/backend /usr/local/bin/backend
COPY --from=frontend /app/packages/shell/dist /srv/frontend
# A new volume at /data gets this owner.
COPY --from=backend --chown=65532:65532 --chmod=700 /data /data
# Without a terminal, the codes for colors only make the log harder to read.
ENV FRONTEND_DIR=/srv/frontend NO_COLOR=1
EXPOSE 4000
ENTRYPOINT ["backend"]
