FROM node:26-bookworm-slim AS node26-tools
FROM ghcr.io/nil-studio/oasis7/ci-rust-full-regression@sha256:b6bf45ef5857af321c5d3ef28b045037ee2ae72633dd5c1f4ddcda2571787e9e AS runtime-base
COPY --from=node26-tools /usr/local/bin/node /usr/local/bin/node
RUN apt-get update && apt-get install -y --no-install-recommends libatomic1 && rm -rf /var/lib/apt/lists/*
COPY --from=node26-tools /usr/local/bin/node /opt/oasis7-node26/bin/node
COPY --from=node26-tools /usr/local/lib/node_modules/npm /opt/oasis7-node26/lib/node_modules/npm
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /opt/oasis7-node26/bin/npm && ln -s ../lib/node_modules/npm/bin/npx-cli.js /opt/oasis7-node26/bin/npx

FROM runtime-base AS distributions
COPY artifacts.json prepare.py /opt/package-runtime-build/
RUN python3 /opt/package-runtime-build/prepare.py fetch /tmp/package-distributions

FROM runtime-base AS python-tools
COPY --from=distributions /tmp/package-distributions /tmp/package-distributions
COPY artifacts.json prepare.py /opt/package-runtime-build/
RUN --network=none python3 /opt/package-runtime-build/prepare.py install-python /tmp/package-distributions /opt/oasis7-package-python

FROM runtime-base AS worker-tools
ENV CARGO_HOME=/tmp/package-worker-cargo
ENV RUSTUP_AUTO_INSTALL=0
COPY --from=distributions /tmp/package-distributions /tmp/package-distributions
COPY artifacts.json prepare.py /opt/package-runtime-build/
RUN --network=none python3 /opt/package-runtime-build/prepare.py extract-worker /tmp/package-distributions /tmp/package-worker-source
RUN cargo fetch --locked --manifest-path /tmp/package-worker-source/Cargo.toml
RUN --network=none cargo install --locked --offline --path /tmp/package-worker-source --root /opt/oasis7-worker

FROM runtime-base AS rust-package-runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends netcat-openbsd \
        -o 'Dpkg::Options::=--path-include=/usr/share/doc/netcat-openbsd/*' \
        -o 'Dpkg::Options::=--path-include=/usr/share/man/man1/nc_openbsd.1.gz' \
        -o 'Dpkg::Options::=--path-include=/usr/share/man/man1/nc.openbsd.1.gz' \
    && rm -rf /var/lib/apt/lists/*
COPY --from=python-tools /opt/oasis7-package-python /opt/oasis7-package-python
COPY --from=worker-tools /opt/oasis7-worker/bin/worker-build /opt/oasis7-worker/bin/worker-build
COPY --from=worker-tools /tmp/package-worker-source/Cargo.lock /opt/oasis7-package-proof/worker-build.Cargo.lock
COPY artifacts.json smoke.py /opt/oasis7-package-proof/
ENV PATH=/opt/oasis7-package-python/bin:/opt/oasis7-worker/bin:/opt/oasis7-node26/bin:$PATH
ENV PYTHONNOUSERSITE=1
